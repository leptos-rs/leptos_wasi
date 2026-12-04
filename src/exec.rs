//! Runs futures inside the guest. The host is only asked to wait when
//! nothing can make progress and a future has registered a pollable.

use any_spawner::{CustomExecutor, Executor, PinnedFuture, PinnedLocalFuture};
use leptos::prelude::Owner;
use std::{
    cell::RefCell,
    collections::VecDeque,
    future::Future,
    pin::{Pin, pin},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    task::{Context, Poll, Wake, Waker},
};
use wasi::io::poll::Pollable;

thread_local! {
    static TASKS: RefCell<VecDeque<PinnedLocalFuture<()>>> = const { RefCell::new(VecDeque::new()) };
    // One waker per thread: building it per `drive` call costs an allocation.
    static FLAG: (Arc<Flag>, Waker) = {
        let flag = Arc::new(Flag(AtomicBool::new(false)));
        (Arc::clone(&flag), Waker::from(flag))
    };
    static WAITS: RefCell<Waits> = const { RefCell::new(Waits { next: 0, entries: Vec::new() }) };
}

struct Waits {
    next: u64,
    entries: Vec<Entry>,
}

struct Entry {
    id: u64,
    pollable: Pollable,
    waker: Waker,
    ready: bool,
}

struct Queue;

impl CustomExecutor for Queue {
    fn spawn(&self, fut: PinnedFuture<()>) {
        TASKS.with(|tasks| tasks.borrow_mut().push_back(fut));
    }
    fn spawn_local(&self, fut: PinnedLocalFuture<()>) {
        TASKS.with(|tasks| tasks.borrow_mut().push_back(fut));
    }
    fn poll_local(&self) {}
}

pub(crate) fn init() {
    let _ = Executor::init_local_custom_executor(Queue);
}

/// Drops every task spawned during the request.
pub(crate) fn reset() {
    let tasks = TASKS.with(|tasks| std::mem::take(&mut *tasks.borrow_mut()));
    drop(tasks);
}

struct Flag(AtomicBool);

impl Wake for Flag {
    fn wake(self: Arc<Self>) {
        self.0.store(true, Ordering::Relaxed);
    }
}

/// Polls `future` and every spawned task until `future` is ready.
///
/// When nothing can progress, `on_stall` runs (to flush output produced so
/// far) and the host waits on the registered pollables in one `poll` call.
/// Returns `None` if nothing is registered either: the future can never
/// finish.
pub(crate) fn drive<T>(
    owner: Option<&Owner>,
    future: impl Future<Output = T>,
    mut on_stall: impl FnMut(),
) -> Option<T> {
    let (flag, waker) = FLAG.with(Clone::clone);
    let mut cx = Context::from_waker(&waker);
    let mut future = pin!(future);
    loop {
        flag.0.store(false, Ordering::Relaxed);
        let polled = match owner {
            Some(owner) => owner.with(|| future.as_mut().poll(&mut cx)),
            None => future.as_mut().poll(&mut cx),
        };
        if let Poll::Ready(value) = polled {
            return Some(value);
        }
        let pending =
            TASKS.with(|tasks| std::mem::take(&mut *tasks.borrow_mut()));
        let mut progressed = false;
        for mut task in pending {
            match task.as_mut().poll(&mut cx) {
                Poll::Ready(()) => progressed = true,
                Poll::Pending => {
                    TASKS.with(|tasks| tasks.borrow_mut().push_back(task));
                }
            }
        }
        if !progressed && !flag.0.load(Ordering::Relaxed) {
            let queued = TASKS.with(|tasks| tasks.borrow().len());
            on_stall();
            // `on_stall` itself may have woken the future or spawned work.
            if flag.0.load(Ordering::Relaxed)
                || TASKS.with(|tasks| tasks.borrow().len()) != queued
            {
                continue;
            }
            if !wait_for_host() {
                return None;
            }
        }
    }
}

fn wait_for_host() -> bool {
    WAITS.with_borrow_mut(|waits| {
        let pending: Vec<usize> = (0..waits.entries.len())
            .filter(|i| !waits.entries[*i].ready)
            .collect();
        if pending.is_empty() {
            return false;
        }
        let pollables: Vec<&Pollable> = pending
            .iter()
            .map(|i| &waits.entries[*i].pollable)
            .collect();
        let ready = wasi::io::poll::poll(&pollables);
        drop(pollables);
        for index in ready {
            let entry = &mut waits.entries[pending
                [usize::try_from(index).expect("a poll index fits in usize")]];
            entry.ready = true;
            entry.waker.wake_by_ref();
        }
        true
    })
}

/// Resolves once the host reports `pollable` ready. Costs no host call of
/// its own: all waiting futures share one `poll`.
pub struct Wait(State);

impl std::fmt::Debug for Wait {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let state = match self.0 {
            State::New(_) => "new",
            State::Registered(_) => "registered",
            State::Done => "done",
        };
        f.debug_tuple("Wait").field(&state).finish()
    }
}

enum State {
    New(Pollable),
    Registered(u64),
    Done,
}

/// Waits for a `wasi:io` pollable.
pub fn wait(pollable: Pollable) -> Wait {
    Wait(State::New(pollable))
}

impl Future for Wait {
    type Output = ();

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        match std::mem::replace(&mut self.0, State::Done) {
            State::New(pollable) => {
                let id = WAITS.with_borrow_mut(|waits| {
                    let id = waits.next;
                    waits.next += 1;
                    waits.entries.push(Entry {
                        id,
                        pollable,
                        waker: cx.waker().clone(),
                        ready: false,
                    });
                    id
                });
                self.0 = State::Registered(id);
                Poll::Pending
            }
            State::Registered(id) => {
                let ready = WAITS.with_borrow_mut(|waits| {
                    let at = waits.entries.iter().position(|e| e.id == id);
                    match at {
                        Some(at) if waits.entries[at].ready => {
                            waits.entries.swap_remove(at);
                            true
                        }
                        Some(at) => {
                            waits.entries[at].waker.clone_from(cx.waker());
                            false
                        }
                        None => true,
                    }
                });
                if ready {
                    Poll::Ready(())
                } else {
                    self.0 = State::Registered(id);
                    Poll::Pending
                }
            }
            State::Done => Poll::Ready(()),
        }
    }
}

impl Drop for Wait {
    fn drop(&mut self) {
        if let State::Registered(id) = self.0 {
            let _ = WAITS.try_with(|waits| {
                waits.borrow_mut().entries.retain(|entry| entry.id != id);
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::future::{pending, ready};

    #[test]
    fn ready_future_finishes_without_stalling() {
        let mut stalls = 0;
        assert_eq!(drive(None, ready(7), || stalls += 1), Some(7));
        assert_eq!(stalls, 0);
    }

    #[test]
    fn spawned_tasks_feed_the_main_future() {
        init();
        let (tx, rx) = futures::channel::oneshot::channel();
        Executor::spawn_local(async move {
            let _ = tx.send(5);
        });
        assert_eq!(drive(None, rx, || {}), Some(Ok(5)));
    }

    #[test]
    fn future_with_nothing_to_wait_for_is_reported() {
        let mut stalls = 0;
        assert_eq!(drive(None, pending::<()>(), || stalls += 1), None);
        assert_eq!(stalls, 1);
    }
}
