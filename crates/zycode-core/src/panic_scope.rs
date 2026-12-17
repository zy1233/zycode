//! Agent scopes: where a panic of the agent is caught, so that it does not end the program that
//! embeds the agent.
//!
//! `pi-rust` catches panics in a few places (a tool call becomes an error result, a turn ends
//! with an error), with `catch_unwind`. That works only when the program unwinds. `zypi` runs
//! the agent in its own process (Phase 3, `docs/specs/2026-12-15-phase3-in-process-pi-rust.md`,
//! decision B3): it unwinds, and its panic hook ends the process after a panic in its own code,
//! as `panic = "abort"` did. The hook asks [`in_agent_scope`] first: a panic in an agent scope
//! unwinds to the `catch_unwind` of the agent, and the program goes on.
//!
//! A scope is per thread. So:
//! - [`catch`] and [`catch_future`] enter a scope around the code that they catch (a future
//!   enters it on each poll, as it can move between threads);
//! - [`spawn`] and [`spawn_blocking`] enter a scope in the task, because a new task does not
//!   have the scope of the code that started it. A panic in such a task ends that task, and
//!   its `JoinHandle` gives the error, as `tokio` does.
//!
//! The scope only says that a panic is expected to be caught. Without a hook that asks it, as
//! in the `pi-rust` program, it changes nothing.

use std::any::Any;
use std::cell::Cell;
use std::future::Future;
use std::pin::Pin;
use std::task::{Context, Poll};

use futures::FutureExt;

thread_local! {
    static DEPTH: Cell<u32> = const { Cell::new(0) };
}

/// `true` when this thread runs code of the agent in a scope: a panic here is caught by the
/// agent. A panic hook of the program that embeds the agent asks it.
pub fn in_agent_scope() -> bool {
    DEPTH.with(|depth| depth.get() > 0)
}

/// Enter an agent scope on this thread until the guard is dropped. Scopes nest.
#[must_use = "the scope ends when the guard is dropped"]
pub fn enter() -> ScopeGuard {
    DEPTH.with(|depth| depth.set(depth.get() + 1));
    ScopeGuard {
        _not_send: std::marker::PhantomData,
    }
}

/// The guard of [`enter`]. It stays on the thread that made it.
pub struct ScopeGuard {
    _not_send: std::marker::PhantomData<*const ()>,
}

impl Drop for ScopeGuard {
    fn drop(&mut self) {
        DEPTH.with(|depth| depth.set(depth.get().saturating_sub(1)));
    }
}

/// Run `f` outside every agent scope of this thread, then enter them again. For code of the
/// client that the agent calls back (the events and questions of `zypi`'s pager): a panic there is
/// a panic of the pager, and the panic hook ends the process for it, as for any other.
pub fn outside<R>(f: impl FnOnce() -> R) -> R {
    struct Restore(u32);
    impl Drop for Restore {
        fn drop(&mut self) {
            let depth = self.0;
            DEPTH.with(|d| d.set(depth));
        }
    }
    let _restore = Restore(DEPTH.with(|d| d.replace(0)));
    f()
}

/// Run `f` in an agent scope; a panic comes back as `Err` with its payload.
pub fn catch<R>(f: impl FnOnce() -> R) -> std::thread::Result<R> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _scope = enter();
        f()
    }))
}

/// Run `fut` in an agent scope; a panic comes back as `Err` with its payload.
pub async fn catch_future<T>(fut: impl Future<Output = T>) -> std::thread::Result<T> {
    std::panic::AssertUnwindSafe(scoped(fut))
        .catch_unwind()
        .await
}

/// The text of a panic payload (`panic!` with a literal or with a format).
pub fn panic_text(payload: &(dyn Any + Send)) -> String {
    payload
        .downcast_ref::<&str>()
        .map(|s| s.to_string())
        .or_else(|| payload.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "unknown panic".into())
}

/// `fut`, polled in an agent scope. It does not catch the panic.
pub fn scoped<F: Future>(fut: F) -> Scoped<F> {
    Scoped {
        inner: Box::pin(fut),
    }
}

/// The future of [`scoped`].
pub struct Scoped<F> {
    inner: Pin<Box<F>>,
}

impl<F: Future> Future for Scoped<F> {
    type Output = F::Output;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<F::Output> {
        let _scope = enter();
        self.inner.as_mut().poll(cx)
    }
}

/// `tokio::spawn`, with the task in an agent scope.
pub fn spawn<F>(fut: F) -> tokio::task::JoinHandle<F::Output>
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
{
    tokio::spawn(scoped(fut))
}

/// `tokio::task::spawn_blocking`, with the closure in an agent scope.
pub fn spawn_blocking<F, R>(f: F) -> tokio::task::JoinHandle<R>
where
    F: FnOnce() -> R + Send + 'static,
    R: Send + 'static,
{
    tokio::task::spawn_blocking(move || {
        let _scope = enter();
        f()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scopes_nest_end_with_their_guards_and_are_per_thread() {
        assert!(!in_agent_scope());
        let outer = enter();
        let inner = enter();
        drop(inner);
        assert!(in_agent_scope());
        assert!(!std::thread::spawn(in_agent_scope).join().unwrap());
        drop(outer);
        assert!(!in_agent_scope());
    }

    #[test]
    fn catch_is_a_scope_and_gives_the_panic_text() {
        assert!(catch(in_agent_scope).unwrap());
        let payload = catch(|| panic!("bad {}", 1)).unwrap_err();
        assert_eq!(panic_text(payload.as_ref()), "bad 1");
        assert!(!in_agent_scope(), "the scope ended with the panic");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn futures_and_tasks_run_in_a_scope() {
        assert!(catch_future(async { in_agent_scope() }).await.unwrap());
        assert!(spawn(async { in_agent_scope() }).await.unwrap());
        assert!(spawn_blocking(in_agent_scope).await.unwrap());
        assert!(!tokio::spawn(async { in_agent_scope() }).await.unwrap());
        let payload = catch_future(async { panic!("in a future") })
            .await
            .unwrap_err();
        assert_eq!(panic_text(payload.as_ref()), "in a future");
        assert!(
            spawn(async { panic!("in a task") })
                .await
                .unwrap_err()
                .is_panic()
        );
    }

    #[test]
    fn outside_leaves_every_scope_and_enters_them_again() {
        let _one = enter();
        let _two = enter();
        assert!(!outside(in_agent_scope));
        assert!(in_agent_scope());
        let caught = catch(|| outside(|| panic!("in the client")));
        assert!(caught.is_err());
        assert!(
            in_agent_scope(),
            "a panic in `outside` gives the scopes back"
        );
        drop(_two);
        drop(_one);
        assert!(!in_agent_scope());
    }
}
