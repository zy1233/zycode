//! A long answer, to measure the screen of a phone with it (S2 of the plan).

use std::sync::Arc;
use std::time::Duration;

use tokio::time::{MissedTickBehavior, interval};
use zycode_protocol::{EventEnvelope, SessionEventKind, SessionMeta, SessionStatus};

use super::{Link, Shared};

pub(super) const LINES: usize = 2_000;
/// Pieces of text in a second.
const RATE: u32 = 60;

/// Ten lines, as an answer has them. The model writes some words at a time.
const BLOCK: &str = "\
## Step {n}: read the file

The agent reads `src/main.rs` and finds the place of the error. 然后它修改代码，并再次运行测试。

- The test `parses_an_empty_line` fails.
- 原因：函数没有处理空行。

```rust
fn parse(line: &str) -> Option<&str> { line.split('=').next() } // {n}
```
";

pub(super) fn text() -> String {
    let blocks = LINES / BLOCK.lines().count();
    let blocks = (1..=blocks).map(|n| BLOCK.replace("{n}", &n.to_string()));
    blocks.collect()
}

/// The pieces of the answer: about three for each line.
fn pieces(text: &str) -> impl Iterator<Item = String> {
    let characters: Vec<char> = text.chars().collect();
    let size = characters.len() / (3 * LINES);
    let pieces: Vec<String> = characters
        .chunks(size)
        .map(|piece| piece.iter().collect())
        .collect();
    pieces.into_iter()
}

pub(super) async fn write(shared: Arc<Shared>) {
    let status = |status| SessionEventKind::SessionMetaUpdated {
        meta: SessionMeta {
            status,
            ..SessionMeta::default()
        },
    };
    let mut seq = 0;
    let mut tell = |event| {
        seq += 1;
        let event = EventEnvelope {
            session_id: "rehearsal".to_owned(),
            daemon_epoch: "rehearsal".to_owned(),
            seq,
            timestamp_ms: 0,
            event,
        };
        let _ = shared.change(|session, _| session.apply_event(&event));
    };
    tell(status(SessionStatus::Busy));
    shared.set(Link::Online);
    let mut clock = interval(Duration::from_secs(1) / RATE);
    clock.set_missed_tick_behavior(MissedTickBehavior::Burst);
    for delta in pieces(&text()) {
        clock.tick().await;
        tell(SessionEventKind::TextDelta { delta });
    }
    tell(status(SessionStatus::Idle));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::RemoteStore;
    use crate::phone::{Asking, Change, NotConfirmed, Owner, Phone, Row, RowKind};
    use tokio::time::Instant;

    #[derive(Debug)]
    struct Nobody;

    impl Owner for Nobody {
        fn confirm(&self, _title: &str, _text: &str) -> Asking {
            Box::pin(async { Err(NotConfirmed::NoScreenLock) })
        }
    }

    fn put(rows: &mut Vec<Row>, change: Change) {
        let end = rows.len() - change.tail;
        rows.splice(change.head..end, change.rows);
    }

    /// S2: 60 pieces a second become 25 changes a second at most, each of them is small, and the
    /// screen has the whole answer at the end. The clock is a pretended one.
    #[tokio::test(start_paused = true)]
    async fn a_long_answer_is_few_and_small_changes() {
        let home = tempfile::tempdir().unwrap();
        let phone = Phone::new(RemoteStore::new(home.path()), Arc::new(Nobody), "phone");
        let watch = phone.rehearse();
        let (mut rows, mut changes, mut largest) = (Vec::new(), 0, 0);
        let began = Instant::now();
        loop {
            let change = watch.next().await.expect("a change");
            changes += 1;
            largest = largest.max(change.rows.len());
            let done = change.status.as_ref().is_some_and(|status| !status.busy);
            let online = change.status.as_ref().map(|s| s.link == Link::Online);
            put(&mut rows, change);
            if done && online == Some(true) && !rows.is_empty() {
                break;
            }
        }
        let seconds = began.elapsed().as_secs_f64();
        assert!((90.0..130.0).contains(&seconds), "{seconds} seconds");
        let each_second = f64::from(changes) / seconds;
        assert!(
            (20.0..=25.1).contains(&each_second),
            "{each_second} changes"
        );
        assert!(largest <= 3, "a change of {largest} rows");

        let text = text();
        assert_eq!(text.lines().count(), LINES);
        assert!(rows.iter().all(|row| row.kind == RowKind::Assistant));
        let shown: String = rows.iter().map(|row| row.text.as_str()).collect();
        let words = |text: &str| {
            text.split_whitespace()
                .map(str::to_owned)
                .collect::<Vec<_>>()
        };
        let shown_words: String = words(&shown).concat();
        assert_eq!(shown_words, words(&text).concat());
    }

    /// Nobody draws the changes, as on a phone in the pocket: then there is one, with everything.
    #[tokio::test(start_paused = true)]
    async fn a_screen_that_was_away_gets_one_change() {
        let home = tempfile::tempdir().unwrap();
        let phone = Phone::new(RemoteStore::new(home.path()), Arc::new(Nobody), "phone");
        let watch = phone.rehearse();
        tokio::time::sleep(Duration::from_secs(200)).await;
        let change = watch.next().await.expect("a change");
        assert!(!change.status.expect("the state").busy);
        assert!(change.rows.len() > 500, "{} rows", change.rows.len());
        let more = tokio::time::timeout(Duration::from_secs(5), watch.next()).await;
        assert!(more.is_err(), "{more:?}");
    }
}
