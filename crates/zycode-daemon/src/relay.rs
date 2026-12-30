//! The way through a relay (Phase 4, step M4.3; design
//! `docs/specs/2026-12-22-phase4-remote-protocol-design.md` §12).
//!
//! The daemon opens no port for it. It keeps one connection to the relay of `[daemon.remote]`
//! ([`DeskLine`]), and the relay tells it there that a device waits. For each device the daemon
//! makes a connection of its own to the relay, and from there on that device is as one that came
//! through the port ([`serve_in_place`]).

use std::sync::Arc;
use std::time::Duration;

use tokio::time::Instant;
use zycode_remote::relay::{DeskLine, DeskToken, RelayError, RelayUrl, accept_device};

use crate::DaemonState;
use crate::remote::{HandshakePlace, RelayLimits, serve_in_place};

/// Keep the connection to the relay until the daemon ends.
pub(crate) async fn run(state: Arc<DaemonState>, relay: RelayUrl) {
    tokio::select! {
        () = state.wait_shutdown() => {}
        () = stay_connected(&state, &relay) => {}
    }
}

async fn stay_connected(state: &Arc<DaemonState>, relay: &RelayUrl) {
    let limits = state
        .remote
        .config()
        .map_or_else(Default::default, |config| config.limits.relay);
    let mut pause = Pause::new(limits);
    loop {
        let token = match state.with_remote(|remote| remote.relay_token()).await {
            Ok(token) => token,
            Err(error) => {
                // A file that the user has to look at.
                show(state, relay, Err(error.to_string()));
                tokio::time::sleep(limits.longest).await;
                continue;
            }
        };
        let began = Instant::now();
        let why = match DeskLine::open(relay, &token).await {
            Ok(mut line) => {
                show(state, relay, Ok(()));
                loop {
                    match line.next().await {
                        Ok(id) => serve_device(state, relay, &token, id),
                        Err(why) => break why,
                    }
                }
            }
            Err(why) => why,
        };
        let wait = pause.after(&why, began.elapsed());
        show(state, relay, Err(why.to_string()));
        tokio::time::sleep(wait).await;
    }
}

/// Tell the user, and write one line for each new state, not one for each try.
fn show(state: &DaemonState, relay: &RelayUrl, now: Result<(), String>) {
    if !state.remote.set_relay(now.clone()) {
        return;
    }
    match now {
        Ok(()) => tracing::info!(%relay, "connected to the relay for paired devices"),
        Err(why) => tracing::warn!(why, "no way through the relay now; the daemon tries again"),
    }
}

fn serve_device(state: &Arc<DaemonState>, relay: &RelayUrl, token: &DeskToken, id: String) {
    // Before the daemon does any work for it: whoever has the token of a device can knock as often
    // as they like.
    let Some(place) = HandshakePlace::take(state) else {
        return;
    };
    let (state, relay, token) = (Arc::clone(state), relay.clone(), token.clone());
    tokio::spawn(async move {
        match accept_device(&relay, &token, &id).await {
            Ok(stream) => serve_in_place(stream, state, place).await,
            Err(error) => tracing::debug!(%error, "a device at the relay could not be reached"),
        }
    });
}

/// How long to wait before the next try: twice as long each time, so that a relay that comes back
/// is not busy with desks alone.
struct Pause {
    limits: RelayLimits,
    next: Duration,
}

impl Pause {
    fn new(limits: RelayLimits) -> Self {
        Self {
            limits,
            next: limits.first,
        }
    }

    /// The connection ended with `why`, `worked` after its first try.
    fn after(&mut self, why: &RelayError, worked: Duration) -> Duration {
        if worked >= self.limits.longest {
            self.next = self.limits.first;
        }
        if *why == RelayError::Replaced {
            // Two daemons with one token would take the place of each other for ever.
            self.next = self.limits.longest;
        }
        let wait = self.next;
        self.next = (wait * 2).min(self.limits.longest);
        // Many desks lose a relay in the same moment. They must not all come back in one.
        wait.mul_f64(0.75 + 0.5 * random_part())
    }
}

/// From 0 to 1.
fn random_part() -> f64 {
    let mut byte = [0u8; 1];
    let _ = getrandom::fill(&mut byte);
    f64::from(byte[0]) / 255.0
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECOND: Duration = Duration::from_secs(1);

    /// The wait without the random part: that is between 3/4 and 5/4 of it.
    fn is_about(wait: Duration, expected: Duration) -> bool {
        (expected.mul_f64(0.75)..=expected.mul_f64(1.25)).contains(&wait)
    }

    #[test]
    fn the_wait_grows_to_a_minute_and_starts_again_after_a_connection_that_held() {
        let mut pause = Pause::new(RelayLimits::default());
        let gone = RelayError::Ended;
        for seconds in [1, 2, 4, 8, 16, 32, 60, 60] {
            let wait = pause.after(&gone, SECOND);
            assert!(
                is_about(wait, seconds * SECOND),
                "{wait:?}, not {seconds} s"
            );
        }
        // The relay started again after hours: the desk is back at once.
        let wait = pause.after(&gone, 3600 * SECOND);
        assert!(is_about(wait, SECOND), "{wait:?}");
        // A relay that takes the connection and ends it at once is no reason to be fast.
        let wait = pause.after(&gone, SECOND);
        assert!(is_about(wait, 2 * SECOND), "{wait:?}");
    }

    #[test]
    fn two_daemons_with_one_token_do_not_push_each_other_out_all_the_time() {
        let mut pause = Pause::new(RelayLimits::default());
        for worked in [SECOND, 3600 * SECOND] {
            let wait = pause.after(&RelayError::Replaced, worked);
            assert!(is_about(wait, 60 * SECOND), "{wait:?}");
        }
    }
}
