//! What a panic does in a binary that is built with `panic = "unwind"`.
//!
//! The release and dev profiles of this workspace used `panic = "abort"`: every
//! panic ended the process with `SIGABRT`, and [`crate::install`] wrote a crash
//! report. Phase 3 (`docs/specs/2026-12-15-phase3-in-process-pi-rust.md`, decision
//! B3) runs the `pi-rust` agent inside `zypi`, so the profiles now unwind, and this
//! module keeps the old behavior for every panic that is not in an agent scope.
//!
//! [`install_abort_on_panic`] wraps the current panic hook. The wrapped hook runs
//! first (the pager's hook restores the terminal; the default hook prints the
//! message), then the process aborts, as it did with `panic = "abort"`. The crash
//! handler sees `SIGABRT` and writes its report, as before.
//!
//! An agent scope ([`enter_agent_scope`]) is the one exception: there the hook only
//! runs the wrapped hook and lets the panic unwind, so that a `catch_unwind` of the
//! agent can end one turn and keep the pager alive. Nothing enters an agent scope
//! yet; Phase 3 step S5 marks the agent code. The scope is per thread: code that
//! moves between threads (a task on a multi-thread tokio runtime) has to enter it on
//! each poll.

use std::cell::Cell;
use std::sync::Once;

thread_local! {
    static AGENT_SCOPE_DEPTH: Cell<u32> = const { Cell::new(0) };
}

static INSTALL: Once = Once::new();

/// Wrap the current panic hook so that a panic outside an agent scope aborts the
/// process after the wrapped hook. Call it at the start of `main`, before other
/// code sets a hook: a hook that is set later wraps this one, and runs first.
/// A second call does nothing.
pub fn install_abort_on_panic() {
    INSTALL.call_once(|| {
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            previous(info);
            if !in_agent_scope() {
                std::process::abort();
            }
        }));
    });
}

/// `true` when the current thread is inside an agent scope.
pub fn in_agent_scope() -> bool {
    AGENT_SCOPE_DEPTH.with(|depth| depth.get() > 0)
}

/// Enter an agent scope on this thread until the guard is dropped. A panic in the
/// scope unwinds instead of aborting the process. Scopes nest.
#[must_use = "the scope ends when the guard is dropped"]
pub fn enter_agent_scope() -> AgentScopeGuard {
    AGENT_SCOPE_DEPTH.with(|depth| depth.set(depth.get() + 1));
    AgentScopeGuard {
        _not_send: std::marker::PhantomData,
    }
}

/// The guard of [`enter_agent_scope`]. It stays on the thread that made it.
pub struct AgentScopeGuard {
    _not_send: std::marker::PhantomData<*const ()>,
}

impl Drop for AgentScopeGuard {
    fn drop(&mut self) {
        AGENT_SCOPE_DEPTH.with(|depth| depth.set(depth.get().saturating_sub(1)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scopes_nest_and_end_with_their_guards() {
        assert!(!in_agent_scope());
        let outer = enter_agent_scope();
        assert!(in_agent_scope());
        let inner = enter_agent_scope();
        drop(inner);
        assert!(in_agent_scope());
        drop(outer);
        assert!(!in_agent_scope());
    }

    #[test]
    fn a_scope_is_per_thread() {
        let _scope = enter_agent_scope();
        let other = std::thread::spawn(in_agent_scope).join().unwrap();
        assert!(!other);
        assert!(in_agent_scope());
    }
}
