//! A walk that reads folders on worker threads and gives them to the caller in a fixed order.
//!
//! `find` and `grep` spend most of their time in the operating system: reading folders and
//! opening files. Worker threads do that work ahead of the caller. The caller gets the result
//! of each folder in depth-first pre-order (a folder, then its sub-folders in the order that
//! `read` gave them), so the output does not depend on which thread was first. When the caller
//! stops (it has enough results, or the call is aborted), the workers stop at their next folder
//! and the folders they read ahead are dropped.
//!
//! The results that wait for the caller are limited: when their weight (the caller says what
//! a result weighs) reaches `max_held`, the workers read only the folder the caller waits for.

use std::collections::HashMap;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::sync::{Condvar, Mutex, MutexGuard};
use std::time::Duration;

use tokio_util::sync::CancellationToken;

pub(crate) const ABORTED: &str = "Operation aborted";

/// A folder to read: its path, its path relative to the search root (empty for the root,
/// otherwise with a trailing `/`), and what the caller passes from a folder to its sub-folders.
pub(crate) struct Folder<C> {
    pub path: PathBuf,
    pub prefix: String,
    pub ctx: C,
}

/// Worker threads for one walk: one less than the processors (the caller reads folders too
/// while it waits), from 1 to 7. More threads than processors were slower: the threads also
/// wait on each other in the kernel, where each open and close takes the process's table of
/// file descriptors.
fn worker_count() -> usize {
    std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(2)
        .saturating_sub(1)
        .clamp(1, 7)
}

struct State<C, T> {
    /// Folders to read; the last one is read next.
    queue: Vec<(u64, Folder<C>)>,
    /// Folders read and not yet given to the caller: their sub-folders' ids, their result and
    /// its weight.
    done: HashMap<u64, (Vec<u64>, T, usize)>,
    /// The sum of the weights in `done`.
    held: usize,
    /// The folder the caller waits for.
    needed: u64,
    next_id: u64,
    stop: bool,
    failed: bool,
}

fn lock<C, T>(state: &Mutex<State<C, T>>) -> MutexGuard<'_, State<C, T>> {
    // A worker that panicked set `failed` before it let go of the lock; the data is consistent.
    state.lock().unwrap_or_else(|e| e.into_inner())
}

/// Give ids to `children` and put them on the queue with the first child on top, so the workers
/// take folders in about the order the caller needs them.
fn enqueue<C, T>(state: &mut State<C, T>, children: Vec<Folder<C>>) -> Vec<u64> {
    let first = state.next_id;
    state.next_id += children.len() as u64;
    let ids: Vec<u64> = (first..state.next_id).collect();
    state.queue.extend(ids.iter().copied().zip(children).rev());
    ids
}

/// How a walk reads its folders.
pub(crate) struct Reader<R, W> {
    /// Runs on worker threads: reads one folder and returns the sub-folders to walk, in order,
    /// and the folder's result.
    pub read: R,
    /// What a result weighs while it waits for the caller.
    pub weight: W,
    /// The weight of the waiting results at which the workers read only what the caller needs.
    pub max_held: usize,
}

/// Walk from `root`. `visit` runs on this thread, once per folder, in depth-first pre-order;
/// when it returns `false` the walk stops.
pub(crate) fn ordered_walk<C, T, R, W, V>(
    root: Folder<C>,
    signal: &CancellationToken,
    reader: Reader<R, W>,
    mut visit: V,
) -> Result<(), String>
where
    C: Send,
    T: Send,
    R: Fn(&Folder<C>) -> (Vec<Folder<C>>, T) + Sync,
    W: Fn(&T) -> usize + Sync,
    V: FnMut(T) -> bool,
{
    let read = &reader.read;
    if signal.is_cancelled() {
        return Err(ABORTED.into());
    }
    // The root on this thread: a folder without sub-folders needs no threads.
    let (children, result) = read(&root);
    if !visit(result) || children.is_empty() {
        return Ok(());
    }
    let state = Mutex::new(State {
        queue: Vec::new(),
        done: HashMap::new(),
        held: 0,
        needed: 0,
        next_id: 0,
        stop: false,
        failed: false,
    });
    let work = Condvar::new();
    let ready = Condvar::new();
    let mut stack: Vec<u64> = enqueue(&mut lock(&state), children);
    stack.reverse();
    std::thread::scope(|scope| {
        for _ in 0..worker_count() {
            scope.spawn(|| worker(&state, &work, &ready, &reader));
        }
        // However this thread leaves (also by a panic in `visit`), the workers stop; the scope
        // waits for them.
        let _stop = StopOnDrop {
            state: &state,
            work: &work,
        };
        (|| {
            while let Some(id) = stack.pop() {
                if signal.is_cancelled() {
                    return Err(ABORTED.to_string());
                }
                let (child_ids, result) = {
                    let mut s = lock(&state);
                    s.needed = id;
                    if s.held >= reader.max_held {
                        // The workers may be waiting for room; one of them reads this folder.
                        work.notify_all();
                    }
                    loop {
                        if let Some((child_ids, result, weight)) = s.done.remove(&id) {
                            s.held -= weight;
                            if s.held < reader.max_held {
                                work.notify_all();
                            }
                            break (child_ids, result);
                        }
                        if s.failed {
                            return Err("the folder walk failed".to_string());
                        }
                        if signal.is_cancelled() {
                            return Err(ABORTED.to_string());
                        }
                        // Help while waiting: one more thread reads folders.
                        if let Some(job) = take_job(&mut s, reader.max_held) {
                            drop(s);
                            run_job(&state, &work, &ready, &reader, job);
                            s = lock(&state);
                            continue;
                        }
                        s = ready
                            .wait_timeout(s, Duration::from_millis(20))
                            .unwrap_or_else(|e| e.into_inner())
                            .0;
                    }
                };
                if !visit(result) {
                    return Ok(());
                }
                stack.extend(child_ids.into_iter().rev());
            }
            Ok(())
        })()
    })
}

struct StopOnDrop<'a, C, T> {
    state: &'a Mutex<State<C, T>>,
    work: &'a Condvar,
}

impl<C, T> Drop for StopOnDrop<'_, C, T> {
    fn drop(&mut self) {
        lock(self.state).stop = true;
        self.work.notify_all();
    }
}

/// The next folder to read: the top of the queue, or, when too much waits for the caller,
/// only the folder the caller waits for.
fn take_job<C, T>(s: &mut State<C, T>, max_held: usize) -> Option<(u64, Folder<C>)> {
    if s.stop {
        return None;
    }
    if s.held < max_held {
        return s.queue.pop();
    }
    let needed = s.needed;
    let at = s.queue.iter().rposition(|(id, _)| *id == needed)?;
    Some(s.queue.remove(at))
}

/// Read one folder and store its result; a panic in `read` fails the walk.
fn run_job<C, T, R, W>(
    state: &Mutex<State<C, T>>,
    work: &Condvar,
    ready: &Condvar,
    reader: &Reader<R, W>,
    (id, folder): (u64, Folder<C>),
) where
    R: Fn(&Folder<C>) -> (Vec<Folder<C>>, T),
    W: Fn(&T) -> usize,
{
    let read = || {
        let (children, result) = (reader.read)(&folder);
        let weight = (reader.weight)(&result);
        (children, result, weight)
    };
    let outcome = catch_unwind(AssertUnwindSafe(read));
    let mut s = lock(state);
    let Ok((children, result, weight)) = outcome else {
        s.failed = true;
        s.stop = true;
        drop(s);
        ready.notify_all();
        work.notify_all();
        return;
    };
    if s.stop {
        return;
    }
    let more = !children.is_empty();
    let ids = enqueue(&mut s, children);
    s.done.insert(id, (ids, result, weight));
    s.held += weight;
    drop(s);
    ready.notify_all();
    if more {
        work.notify_all();
    }
}

fn worker<C, T, R, W>(
    state: &Mutex<State<C, T>>,
    work: &Condvar,
    ready: &Condvar,
    reader: &Reader<R, W>,
) where
    R: Fn(&Folder<C>) -> (Vec<Folder<C>>, T),
    W: Fn(&T) -> usize,
{
    loop {
        let job = {
            let mut s = lock(state);
            loop {
                if s.stop {
                    return;
                }
                if let Some(job) = take_job(&mut s, reader.max_held) {
                    break job;
                }
                s = work.wait(s).unwrap_or_else(|e| e.into_inner());
            }
        };
        run_job(state, work, ready, reader, job);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder<C>(prefix: String, ctx: C) -> Folder<C> {
        Folder {
            path: PathBuf::new(),
            prefix,
            ctx,
        }
    }

    /// Walk a fixed tree; stop after `stop_after` folders; hold at most `max_held` folders.
    fn walk_tree(stop_after: usize, max_held: usize) -> Vec<String> {
        let tree: HashMap<&str, Vec<&str>> = HashMap::from([
            ("", vec!["a", "b", "c"]),
            ("a/", vec!["a1", "a2"]),
            ("a/a1/", vec![]),
            ("a/a2/", vec!["deep"]),
            ("a/a2/deep/", vec![]),
            ("b/", vec![]),
            ("c/", vec!["c1"]),
            ("c/c1/", vec![]),
        ]);
        let mut seen = Vec::new();
        let read = |f: &Folder<()>| {
            // Make later folders finish first, so the order cannot come from timing.
            std::thread::sleep(Duration::from_millis((5 - f.prefix.len().min(5)) as u64));
            let children = tree[f.prefix.as_str()]
                .iter()
                .map(|n| folder(format!("{}{n}/", f.prefix), ()))
                .collect();
            (children, f.prefix.clone())
        };
        let reader = Reader {
            read,
            weight: |_: &String| 1,
            max_held,
        };
        ordered_walk(
            folder(String::new(), ()),
            &CancellationToken::new(),
            reader,
            |prefix| {
                seen.push(prefix);
                seen.len() < stop_after
            },
        )
        .unwrap();
        seen
    }

    const ORDER: [&str; 8] = [
        "",
        "a/",
        "a/a1/",
        "a/a2/",
        "a/a2/deep/",
        "b/",
        "c/",
        "c/c1/",
    ];

    #[test]
    fn folders_come_in_depth_first_order() {
        assert_eq!(walk_tree(usize::MAX, usize::MAX), ORDER);
    }

    #[test]
    fn a_full_hold_still_reads_what_the_caller_needs() {
        assert_eq!(walk_tree(usize::MAX, 1), ORDER);
        assert_eq!(walk_tree(usize::MAX, 0), ORDER);
    }

    #[test]
    fn the_caller_can_stop_early() {
        assert_eq!(walk_tree(3, usize::MAX), ["", "a/", "a/a1/"]);
    }

    /// A chain of `depth` folders below the root.
    fn chain(depth: u32, read: impl Fn(&Folder<u32>) + Sync) -> Result<(), String> {
        let reader = Reader {
            read: |f: &Folder<u32>| {
                read(f);
                let children = if f.ctx < depth {
                    vec![folder(String::new(), f.ctx + 1)]
                } else {
                    vec![]
                };
                (children, ())
            },
            weight: |_: &()| 1,
            max_held: usize::MAX,
        };
        ordered_walk(
            folder(String::new(), 0u32),
            &CancellationToken::new(),
            reader,
            |_| true,
        )
    }

    #[test]
    fn a_cancelled_walk_returns_an_error() {
        let signal = CancellationToken::new();
        let reader = Reader {
            read: |f: &Folder<u32>| {
                signal.cancel();
                let children = if f.ctx < 3 {
                    vec![folder(String::new(), f.ctx + 1)]
                } else {
                    vec![]
                };
                (children, ())
            },
            weight: |_: &()| 1,
            max_held: usize::MAX,
        };
        let result = ordered_walk(folder(String::new(), 0u32), &signal, reader, |_| true);
        assert_eq!(result, Err(ABORTED.to_string()));
    }

    #[test]
    fn a_panic_in_a_worker_is_an_error() {
        assert_eq!(chain(3, |_| ()), Ok(()));
        let result = chain(3, |f| assert!(f.ctx < 1, "boom"));
        assert_eq!(result, Err("the folder walk failed".to_string()));
    }
}
