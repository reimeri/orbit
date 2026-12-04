//! Two-tier priority mutex (foreground ahead of background, FIFO within each tier).
use std::{
    collections::VecDeque,
    fmt,
    ops::{Deref, DerefMut},
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, Thread},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Priority {
    Foreground,
    Background,
}

struct Waiter {
    granted: AtomicBool,
    thread: Thread,
}

#[derive(Default)]
struct Queue {
    locked: bool,
    foreground: VecDeque<Arc<Waiter>>,
    background: VecDeque<Arc<Waiter>>,
}

pub(crate) struct PriorityMutex<T> {
    queue: Mutex<Queue>,
    #[cfg(test)]
    queued: std::sync::Condvar,
    value: Mutex<T>,
}

impl<T> PriorityMutex<T> {
    pub(crate) fn new(value: T) -> Self {
        Self {
            queue: Mutex::new(Queue::default()),
            #[cfg(test)]
            queued: Default::default(),
            value: Mutex::new(value),
        }
    }

    pub(crate) fn lock(&self, priority: Priority) -> PriorityGuard<'_, T> {
        let waiter = {
            let mut queue = self.queue.lock().expect("priority queue lock");
            if !queue.locked {
                queue.locked = true;
                None
            } else {
                let waiter = Arc::new(Waiter {
                    granted: AtomicBool::new(false),
                    thread: thread::current(),
                });
                match priority {
                    Priority::Foreground => queue.foreground.push_back(Arc::clone(&waiter)),
                    Priority::Background => queue.background.push_back(Arc::clone(&waiter)),
                }
                #[cfg(test)]
                self.queued.notify_all();
                Some(waiter)
            }
        };
        if let Some(waiter) = waiter {
            while !waiter.granted.load(Ordering::Acquire) {
                thread::park();
            }
        }
        let guard = self.value.lock().expect("priority mutex poisoned");
        PriorityGuard {
            guard: Some(guard),
            mutex: self,
        }
    }

    #[cfg(test)]
    pub(crate) fn wait_queued(&self, priority: Priority, count: usize) {
        let _queue = self
            .queued
            .wait_while(self.queue.lock().unwrap(), |q| match priority {
                Priority::Foreground => q.foreground.len() < count,
                Priority::Background => q.background.len() < count,
            })
            .unwrap();
    }
    pub(crate) fn foreground(&self) -> PriorityGuard<'_, T> {
        self.lock(Priority::Foreground)
    }

    pub(crate) fn background(&self) -> PriorityGuard<'_, T> {
        self.lock(Priority::Background)
    }
}

impl<T: fmt::Debug> fmt::Debug for PriorityMutex<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PriorityMutex").finish_non_exhaustive()
    }
}

pub(crate) struct PriorityGuard<'a, T> {
    guard: Option<MutexGuard<'a, T>>,
    mutex: &'a PriorityMutex<T>,
}

impl<T> Deref for PriorityGuard<'_, T> {
    type Target = T;
    fn deref(&self) -> &T {
        self.guard.as_deref().expect("live priority guard")
    }
}

impl<T> DerefMut for PriorityGuard<'_, T> {
    fn deref_mut(&mut self) -> &mut T {
        self.guard.as_deref_mut().expect("live priority guard")
    }
}

impl<T> Drop for PriorityGuard<'_, T> {
    fn drop(&mut self) {
        let panicking = thread::panicking();
        // Release (and poison on panic) `value` before waking any waiter.
        drop(self.guard.take());
        let next = {
            let mut queue = self.mutex.queue.lock().expect("priority queue lock");
            if panicking {
                queue.locked = false;
                let mut waiters =
                    Vec::with_capacity(queue.foreground.len() + queue.background.len());
                waiters.extend(queue.foreground.drain(..));
                waiters.extend(queue.background.drain(..));
                for waiter in &waiters {
                    waiter.granted.store(true, Ordering::Release);
                }
                drop(queue);
                for waiter in waiters {
                    waiter.thread.unpark();
                }
                return;
            }
            if let Some(waiter) = queue
                .foreground
                .pop_front()
                .or_else(|| queue.background.pop_front())
            {
                // Keep `locked = true` for strict handoff so new arrivals cannot barge.
                waiter.granted.store(true, Ordering::Release);
                Some(waiter)
            } else {
                queue.locked = false;
                None
            }
        };
        if let Some(waiter) = next {
            waiter.thread.unpark();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    #[test]
    fn foreground_waiters_preempt_queued_background_waiters_in_fifo_order() {
        let mutex = Arc::new(PriorityMutex::new(Vec::<&'static str>::new()));
        let guard = mutex.foreground();

        let spawn = |priority: Priority, label: &'static str| {
            let mutex = Arc::clone(&mutex);
            thread::spawn(move || {
                let mut g = mutex.lock(priority);
                g.push(label);
            })
        };

        let bg1 = spawn(Priority::Background, "bg1");
        mutex.wait_queued(Priority::Background, 1);
        let bg2 = spawn(Priority::Background, "bg2");
        mutex.wait_queued(Priority::Background, 2);

        let fg1 = spawn(Priority::Foreground, "fg1");
        mutex.wait_queued(Priority::Foreground, 1);
        let fg2 = spawn(Priority::Foreground, "fg2");
        mutex.wait_queued(Priority::Foreground, 2);

        drop(guard);
        for handle in [bg1, bg2, fg1, fg2] {
            handle.join().unwrap();
        }
        assert_eq!(*mutex.foreground(), vec!["fg1", "fg2", "bg1", "bg2"]);
    }

    #[test]
    fn panic_under_guard_wakes_and_poisons_waiters() {
        let mutex = Arc::new(PriorityMutex::new(()));
        let m1 = Arc::clone(&mutex);
        let (locked_tx, locked_rx) = mpsc::channel();
        let (panic_tx, panic_rx) = mpsc::channel();
        let holder = thread::spawn(move || {
            let _g = m1.foreground();
            locked_tx.send(()).unwrap();
            panic_rx.recv().unwrap();
            panic!("intentional holder panic");
        });
        locked_rx.recv().unwrap();
        let m2 = Arc::clone(&mutex);
        let waiter = thread::spawn(move || {
            let _g = m2.background();
        });
        mutex.wait_queued(Priority::Background, 1);
        panic_tx.send(()).unwrap();
        assert!(holder.join().is_err());
        assert!(waiter.join().is_err());
    }
}
