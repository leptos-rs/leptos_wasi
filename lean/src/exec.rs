//! Runs futures to completion inside the guest without asking the host
//! for a pollable. A future that needs host I/O is reported as stalled.

use any_spawner::{CustomExecutor, Executor, PinnedFuture, PinnedLocalFuture};
use leptos::prelude::Owner;
use std::{
    cell::RefCell,
    collections::VecDeque,
    future::Future,
    pin::pin,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    task::{Context, Poll, Wake, Waker},
};

thread_local! {
    static TASKS: RefCell<VecDeque<PinnedLocalFuture<()>>> = const { RefCell::new(VecDeque::new()) };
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

pub fn init() {
    let _ = Executor::init_local_custom_executor(Queue);
}

struct Flag(AtomicBool);

impl Wake for Flag {
    fn wake(self: Arc<Self>) {
        self.0.store(true, Ordering::Relaxed);
    }
}

/// Polls `future` and every spawned task until `future` is ready.
/// Returns `None` if nothing can make progress without the host.
pub fn block_on<T>(
    owner: &Owner,
    future: impl Future<Output = T>,
) -> Option<T> {
    let flag = Arc::new(Flag(AtomicBool::new(false)));
    let waker = Waker::from(flag.clone());
    let mut cx = Context::from_waker(&waker);
    let mut future = pin!(future);
    loop {
        flag.0.store(false, Ordering::Relaxed);
        if let Poll::Ready(value) = owner.with(|| future.as_mut().poll(&mut cx))
        {
            TASKS.with(|tasks| tasks.borrow_mut().clear());
            return Some(value);
        }
        let pending =
            TASKS.with(|tasks| std::mem::take(&mut *tasks.borrow_mut()));
        let mut progressed = false;
        for mut task in pending {
            match task.as_mut().poll(&mut cx) {
                Poll::Ready(()) => progressed = true,
                Poll::Pending => {
                    TASKS.with(|tasks| tasks.borrow_mut().push_back(task))
                }
            }
        }
        if !progressed && !flag.0.load(Ordering::Relaxed) {
            TASKS.with(|tasks| tasks.borrow_mut().clear());
            return None;
        }
    }
}
