//! RM-1 mandatory integration tests:
//! 1. Over 2,500 offline events overflowing the 2,048-event ring buffer + pending approval + pending steer
//!    yields `gap: true` with an authoritative `SessionStateSnapshot` matching an online client.
//! 2. `ApprovalBroker` single-winner arbitration under concurrent client responses.

use std::sync::Arc;

use serde_json::json;
use zycode_daemon::session_bus::{RingConfig, SessionBus};
use zycode_protocol::{DEFAULT_RING_MAX_EVENTS, SessionEventKind, SessionMeta, SessionStatus};

fn test_meta(session_id: &str) -> SessionMeta {
    SessionMeta {
        session_id: session_id.to_owned(),
        cwd: "/tmp/proj".to_owned(),
        status: SessionStatus::Idle,
        engine: "mock".to_owned(),
        model: Some("mock-model".to_owned()),
        thinking_level: "medium".to_owned(),
        permission_mode: "ask".to_owned(),
        worktree_path: None,
        models: Vec::new(),
        thinking_levels: Vec::new(),
        commands: Vec::new(),
    }
}

#[tokio::test]
async fn rm1_buffer_overflow_returns_gap_true_and_preserves_approval_and_steer() {
    let bus = Arc::new(SessionBus::new(
        "epoch-01".to_owned(),
        test_meta("sess-rm1"),
        RingConfig::default(),
    ));

    // Client B receives initial seq=1 then goes offline.
    let first = bus
        .emit(SessionEventKind::TextDelta {
            delta: "start:".to_owned(),
        })
        .await;
    assert_eq!(first.seq, 1);

    // While Client B is offline, emit 1 approval + 1 steer + 2,505 text deltas (>2,048 ring limit).
    let (_ap_env, _waiter) = bus
        .request_approval(
            "req-42".to_owned(),
            "bash".to_owned(),
            "rm -rf build/".to_owned(),
            json!({"command": "rm -rf build/"}),
        )
        .await;
    bus.emit(SessionEventKind::SteerQueued {
        steer_id: "st-9".to_owned(),
        preview: "focus on tests".to_owned(),
    })
    .await;

    for idx in 0..2505u32 {
        bus.emit(SessionEventKind::TextDelta {
            delta: (idx % 10).to_string(),
        })
        .await;
    }

    let (oldest, latest, ring_len) = bus.ring_bounds().await;
    assert_eq!(ring_len, DEFAULT_RING_MAX_EVENTS);
    assert_eq!(latest, 2508);
    assert!(oldest > first.seq + 10);

    // Client B reconnects with stale cursor -> MUST get gap:true + complete authoritative snapshot.
    let (resp, _rx) = bus.attach(Some("epoch-01"), Some(first.seq)).await;
    assert!(resp.gap);
    assert_eq!(resp.current_epoch, "epoch-01");
    assert_eq!(resp.snapshot_seq, Some(latest));

    let snap = resp.snapshot.expect("snapshot required on gap:true");
    assert_eq!(snap, bus.snapshot().await);
    assert_eq!(snap.pending_approvals.len(), 1);
    assert_eq!(snap.pending_approvals[0].request_id, "req-42");
    assert_eq!(snap.pending_steers.len(), 1);
    assert_eq!(snap.pending_steers[0].steer_id, "st-9");
    assert_eq!(
        snap.in_flight_assistant.unwrap().text.len(),
        "start:".len() + 2505
    );
}

#[tokio::test]
async fn rm1_approval_broker_allows_exactly_one_winning_client() {
    let bus = Arc::new(SessionBus::new(
        "epoch-ap".to_owned(),
        test_meta("sess-ap"),
        RingConfig::default(),
    ));

    let (_env, waiter) = bus
        .request_approval(
            "req-race".to_owned(),
            "bash".to_owned(),
            "cargo test".to_owned(),
            json!({"command": "cargo test"}),
        )
        .await;
    assert_eq!(bus.pending_approval_count().await, 1);

    let b1 = Arc::clone(&bus);
    let b2 = Arc::clone(&bus);
    let (r1, r2) = tokio::join!(
        b1.respond_approval("req-race", "allow_once".to_owned()),
        b2.respond_approval("req-race", "reject".to_owned()),
    );

    assert_ne!(r1, r2, "exactly one concurrent responder must win");
    assert_eq!(bus.pending_approval_count().await, 0);
    let winning_decision = waiter.await.expect("waiter must receive winning decision");
    if r1 {
        assert_eq!(winning_decision, "allow_once");
    } else {
        assert_eq!(winning_decision, "reject");
    }
}

#[tokio::test]
async fn rm1_concurrent_emits_deliver_strictly_monotonic_seq_on_live_broadcast() {
    let bus = Arc::new(SessionBus::new(
        "epoch-order".to_owned(),
        test_meta("sess-order"),
        RingConfig::default(),
    ));
    let (_resp, mut rx) = bus.attach(None, None).await;

    let mut handles = Vec::new();
    for worker in 0..8usize {
        let b = Arc::clone(&bus);
        handles.push(tokio::spawn(async move {
            for i in 0..50usize {
                b.emit(SessionEventKind::TextDelta {
                    delta: format!("{worker}:{i}"),
                })
                .await;
            }
        }));
    }
    for h in handles {
        h.await.expect("emit task");
    }

    for expected_seq in 1..=400u64 {
        let env = rx.recv().await.expect("broadcast event");
        assert_eq!(
            env.seq, expected_seq,
            "live broadcast must deliver strictly ordered seq (no out-of-order frames)"
        );
    }
}

#[tokio::test]
async fn rm1_cancel_pending_approvals_clears_state_and_resolves_waiters() {
    let bus = Arc::new(SessionBus::new(
        "epoch-cancel".to_owned(),
        test_meta("sess-cancel"),
        RingConfig::default(),
    ));
    let (_env1, waiter1) = bus
        .request_approval(
            "ap-1".to_owned(),
            "bash".to_owned(),
            "ls".to_owned(),
            json!({}),
        )
        .await;
    let (_env2, waiter2) = bus
        .request_approval(
            "ap-2".to_owned(),
            "bash".to_owned(),
            "pwd".to_owned(),
            json!({}),
        )
        .await;
    assert_eq!(bus.pending_approval_count().await, 2);

    let cleared = bus.cancel_pending_approvals("cancelled").await;
    assert_eq!(cleared, 2);
    assert_eq!(bus.pending_approval_count().await, 0);
    assert_eq!(waiter1.await.expect("waiter 1"), "cancelled");
    assert_eq!(waiter2.await.expect("waiter 2"), "cancelled");
}
