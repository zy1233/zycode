//! `<home>/daemon/companion.json`: what all sessions do, for a program that draws the bar or the
//! background of a desktop (the Omarchy plugin in `packaging/omarchy`). Off by default:
//! `status_file = true` in `[avatar]` of `<home>/agent.toml` turns it on, also while the daemon runs.
//!
//! The file holds a state, the name of a tool, counts and the name of a folder: never the text of a
//! prompt, a command or an error. Only the user can read it. It changes when the state changes, and
//! at least every [`HEARTBEAT`], so a reader sees that a daemon died without a word.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use serde::Serialize;
use tokio::time::Instant;
use zycode_protocol::companion::{
    CompanionLinkState, CompanionOverview, CompanionSession, derive_companion_overview,
};
use zycode_protocol::{SessionMeta, SessionStatus, inspect_avatar_config};

use crate::DaemonState;
use crate::lifecycle::{atomic_write_private, now_unix_ms};

/// How soon a change of a session is in the file.
const CHECK: Duration = Duration::from_millis(500);
/// How soon a change of `agent.toml` counts.
const CHECK_SETTING: Duration = Duration::from_secs(5);
/// The longest time between two writes.
const HEARTBEAT: Duration = Duration::from_secs(30);
/// How long a turn that ended shows. The daemon cannot know whether the user has seen it.
const ENDED_FOR: Duration = Duration::from_secs(60);

/// The version of the format of the file.
const VERSION: u32 = 1;

#[derive(Serialize)]
struct StatusFile<'a> {
    version: u32,
    pid: u32,
    updated_at_ms: u64,
    /// A reader shows "offline" when `updated_at_ms` is older than this.
    stale_after_ms: u64,
    /// The name that the user gave the companion.
    name: &'a str,
    #[serde(flatten)]
    overview: &'a CompanionOverview,
}

/// Write the file until the daemon ends, and then remove it.
pub(crate) async fn run(state: Arc<DaemonState>) {
    let path = zycode_protocol::companion_status_path(&state.home);
    // A daemon that was killed left it.
    remove(&path);
    tokio::select! {
        () = state.wait_shutdown() => {}
        () = write_changes(&state, &path) => {}
    }
    remove(&path);
}

async fn write_changes(state: &Arc<DaemonState>, path: &Path) {
    let mut setting = Setting::new(&state.home);
    let mut ended = EndedTurns::default();
    let mut last: Option<(Instant, String, CompanionOverview)> = None;
    let mut failed = false;
    loop {
        let Some(name) = setting.name() else {
            if last.take().is_some() {
                remove(path);
            }
            tokio::time::sleep(CHECK_SETTING).await;
            continue;
        };
        let overview = overview(state, &mut ended).await;
        let now = Instant::now();
        let same = last.as_ref().is_some_and(|(at, old_name, old)| {
            *old_name == name && *old == overview && now - *at < HEARTBEAT
        });
        if !same {
            let file = StatusFile {
                version: VERSION,
                pid: std::process::id(),
                updated_at_ms: now_unix_ms(),
                stale_after_ms: 3 * u64::try_from(HEARTBEAT.as_millis()).unwrap_or(u64::MAX),
                name: &name,
                overview: &overview,
            };
            let written = serde_json::to_vec(&file)
                .map_err(|error| error.to_string())
                .and_then(|bytes| {
                    atomic_write_private(path, &bytes).map_err(|error| error.to_string())
                });
            match written {
                Ok(()) => {
                    last = Some((now, name, overview));
                    failed = false;
                }
                // Try again at the next check: a reader can hold the file open on Windows.
                Err(error) if !failed => {
                    tracing::warn!(%error, "could not write companion.json");
                    failed = true;
                }
                Err(_) => {}
            }
        }
        tokio::time::sleep(CHECK).await;
    }
}

async fn overview(state: &Arc<DaemonState>, ended: &mut EndedTurns) -> CompanionOverview {
    let mut sessions = Vec::new();
    for (id, bus) in state.session_buses().await {
        let (meta, input) = bus.companion_input().await;
        let ended_unseen = ended.shows(&id, &meta, Instant::now());
        sessions.push(CompanionSession {
            session_id: id,
            label: folder_name(&meta),
            input,
            ended_unseen,
        });
    }
    ended
        .0
        .retain(|id, _| sessions.iter().any(|session| session.session_id == *id));
    // The map of the sessions has no order, and the first of two equal sessions wins.
    sessions.sort_by(|a, b| a.session_id.cmp(&b.session_id));
    derive_companion_overview(CompanionLinkState::Online, &sessions)
}

fn folder_name(meta: &SessionMeta) -> String {
    let path = meta
        .worktree_path
        .as_deref()
        .or(meta.workspace_root.as_deref())
        .unwrap_or(&meta.cwd);
    path.rsplit(['/', '\\'])
        .find(|part| !part.is_empty())
        .unwrap_or_default()
        .to_owned()
}

/// Which sessions ended a turn a short time ago.
#[derive(Default)]
struct EndedTurns(HashMap<String, LastTurn>);

enum LastTurn {
    Runs,
    Ended(Instant),
}

impl EndedTurns {
    fn shows(&mut self, id: &str, meta: &SessionMeta, now: Instant) -> bool {
        if meta.status != SessionStatus::Idle {
            self.0.insert(id.to_owned(), LastTurn::Runs);
            return false;
        }
        match self.0.get(id) {
            None => false,
            Some(LastTurn::Ended(at)) => now - *at < ENDED_FOR,
            // A turn that the user stopped is no news for the user.
            Some(LastTurn::Runs) if meta.last_stop_reason.as_deref() == Some("cancelled") => {
                self.0.remove(id);
                false
            }
            Some(LastTurn::Runs) => {
                self.0.insert(id.to_owned(), LastTurn::Ended(now));
                true
            }
        }
    }
}

/// `[avatar]` of `agent.toml`, read again only when the file changed.
struct Setting {
    home: PathBuf,
    changed: Option<SystemTime>,
    checked: Option<Instant>,
    /// The name of the companion while `status_file` is on.
    name: Option<String>,
}

impl Setting {
    fn new(home: &Path) -> Self {
        Self {
            home: home.to_owned(),
            changed: None,
            checked: None,
            name: None,
        }
    }

    fn name(&mut self) -> Option<String> {
        let now = Instant::now();
        if self.checked.is_none_or(|at| now - at >= CHECK_SETTING) {
            self.checked = Some(now);
            let changed = std::fs::metadata(self.home.join("agent.toml"))
                .and_then(|file| file.modified())
                .ok();
            if changed.is_none() || changed != self.changed {
                self.changed = changed;
                let config = inspect_avatar_config(&self.home);
                self.name = config.status_file.then_some(config.name);
            }
        }
        self.name.clone()
    }
}

fn remove(path: &Path) {
    if let Err(error) = std::fs::remove_file(path)
        && error.kind() != std::io::ErrorKind::NotFound
    {
        tracing::warn!(%error, "could not remove companion.json");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn meta(status: SessionStatus, stop: Option<&str>) -> SessionMeta {
        SessionMeta {
            status,
            last_stop_reason: stop.map(str::to_owned),
            ..SessionMeta::default()
        }
    }

    #[test]
    fn a_turn_that_ended_shows_for_a_minute_and_a_stopped_one_not_at_all() {
        let mut ended = EndedTurns::default();
        let t0 = Instant::now();
        let idle = meta(SessionStatus::Idle, Some("end_turn"));
        assert!(!ended.shows("s", &idle, t0), "an old session");
        assert!(!ended.shows("s", &meta(SessionStatus::Busy, None), t0));
        assert!(ended.shows("s", &idle, t0));
        assert!(ended.shows("s", &idle, t0 + ENDED_FOR - CHECK));
        assert!(!ended.shows("s", &idle, t0 + ENDED_FOR));

        assert!(!ended.shows("s", &meta(SessionStatus::Busy, None), t0));
        let stopped = meta(SessionStatus::Idle, Some("cancelled"));
        assert!(!ended.shows("s", &stopped, t0));
        assert!(!ended.shows("s", &stopped, t0 + CHECK));
    }

    #[test]
    fn the_folder_name_is_the_last_part_of_either_kind_of_path() {
        let of = |cwd: &str| {
            folder_name(&SessionMeta {
                cwd: cwd.to_owned(),
                ..SessionMeta::default()
            })
        };
        assert_eq!(of("/home/me/shop/"), "shop");
        assert_eq!(of("C:\\work\\shop"), "shop");
        assert_eq!(of("/"), "");
    }
}
