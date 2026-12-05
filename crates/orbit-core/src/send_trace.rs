//! Opt-in timings for one synchronous send on the UI storage worker.
//! Scope by thread so concurrent turn saves are never attributed to this send.
use std::{
    cell::RefCell,
    io::{self, Write},
    time::{Duration, Instant},
};

struct Timings {
    phase: &'static str,
    since: Instant,
    elapsed: Vec<(&'static str, Duration)>,
}

impl Timings {
    fn finish_phase(&mut self, now: Instant) {
        self.elapsed.push((self.phase, now - self.since));
        self.since = now;
    }
}

thread_local! {
    static ACTIVE: RefCell<Option<Timings>> = const { RefCell::new(None) };
}

pub fn queued() -> Option<Instant> {
    std::env::var_os("ORBIT_TRACE_SEND").map(|_| Instant::now())
}

pub fn run<T, E>(queued: Option<Instant>, submit: impl FnOnce() -> Result<T, E>) -> Result<T, E> {
    let Some(start) = queued else { return submit() };
    let now = Instant::now();
    let previous = ACTIVE.replace(Some(Timings {
        phase: "workspace check",
        since: now,
        elapsed: vec![("storage queue", now - start)],
    }));
    let restore = scopeguard::guard(previous, |prev| {
        ACTIVE.set(prev);
    });
    let result = submit();
    let times = ACTIVE.take();
    drop(restore);
    if let Some(mut times) = times {
        let now = Instant::now();
        times.finish_phase(now);
        // Emit after releasing DB/lifecycle guards, including on a failed acceptance.
        let status = if result.is_ok() { "ok" } else { "error" };
        let _ = writeln!(
            io::stderr().lock(),
            "orbit send ({status}, total {:?}): {:?}",
            now - start,
            times.elapsed
        );
    }
    result
}

pub(crate) fn phase(name: &'static str) {
    ACTIVE.with_borrow_mut(|active| {
        if let Some(times) = active {
            times.finish_phase(Instant::now());
            times.phase = name;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reentrant_and_panicking_runs_restore_thread_local_state() {
        let outer = run(Some(Instant::now()), || {
            phase("outer");
            let inner: Result<(), ()> = run(Some(Instant::now()), || {
                phase("inner");
                Ok(())
            });
            assert!(inner.is_ok());
            phase("outer-after");
            Ok::<_, ()>(())
        });
        assert!(outer.is_ok());
        let panicked = std::panic::catch_unwind(|| {
            let _: Result<(), ()> = run(Some(Instant::now()), || panic!("boom"));
        });
        assert!(panicked.is_err());
        assert!(ACTIVE.with_borrow(|active| active.is_none()));
    }
}
