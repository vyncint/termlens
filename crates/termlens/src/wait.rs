//! The deadline/backoff engine behind every `wait_*`.
//!
//! One [`Monitor`] pairs the shared emulator state with a condvar. The PTY
//! reader thread mutates-and-notifies; waiting calls block on the condvar
//! with a bounded timeout, so time-based conditions (deadlines, quiet
//! periods) fire even when no bytes ever arrive.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// Upper bound on any single condvar sleep inside a wait loop. Wakes are
/// normally notification-driven; the cap guarantees deadline checks can
/// never be postponed indefinitely by a silent child.
pub(crate) const POLL_CAP: Duration = Duration::from_millis(50);

/// First step of the poll ladder used where no condvar applies
/// (e.g. `try_wait`-polling the child process).
pub(crate) const INITIAL_BACKOFF: Duration = Duration::from_millis(1);

/// Exponential backoff, capped so a late-exiting child is still observed
/// within ~20ms of exiting.
pub(crate) fn next_backoff(current: Duration) -> Duration {
    (current * 2).min(Duration::from_millis(20))
}

/// The instant `timeout` from now, or the furthest the clock can represent
/// when that is past its range.
///
/// `Duration::MAX` is the usual way to say "no deadline", and `Instant + it`
/// panics with "overflow when adding duration to instant", in every wait and
/// in every default-deadline wait of a builder given it (#629). Halving keeps
/// the answer within a factor of two of the furthest representable instant,
/// which is centuries away on every platform, so the wait is as unbounded as
/// asked; it ends at zero, which always adds.
pub(crate) fn deadline_after(timeout: Duration) -> Instant {
    let now = Instant::now();
    let mut step = timeout;
    loop {
        if let Some(deadline) = now.checked_add(step) {
            return deadline;
        }
        step /= 2;
    }
}

/// What a [`Monitor::wait_paced`] check found.
pub(crate) enum Check<T> {
    /// The wait is over.
    Done(T),
    /// Nothing yet: look again on the next change or poll tick.
    Wait,
    /// Nothing yet, and look again by this time even if nothing changes.
    WaitUntil(Instant),
}

/// Marker error: the deadline expired inside [`Monitor::wait_until`].
#[derive(Debug)]
pub(crate) struct Expired;

/// State + condvar, with poison recovery.
pub(crate) struct Monitor<S> {
    state: Mutex<S>,
    cond: Condvar,
    /// Set while the producer holds input it has not applied: from when it
    /// took the input in until it has applied it under the lock. See
    /// [`input_held`](Self::input_held).
    held: AtomicBool,
}

impl<S> Monitor<S> {
    pub(crate) fn new(state: S) -> Self {
        Self {
            state: Mutex::new(state),
            cond: Condvar::new(),
            held: AtomicBool::new(false),
        }
    }

    /// Lock the state. Poisoning is swallowed deliberately: if the reader
    /// thread died panicking, the state it left behind is still the best
    /// available evidence for error reports.
    pub(crate) fn lock(&self) -> MutexGuard<'_, S> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Mutate under the lock, then wake all waiters. Returns the closure's
    /// value so callers can carry work out of the critical section (the
    /// reader thread uses this to build query replies under the lock but
    /// write them to the PTY after releasing it).
    pub(crate) fn mutate<R>(&self, f: impl FnOnce(&mut S) -> R) -> R {
        let value = {
            let mut guard = self.lock();
            f(&mut guard)
        };
        self.cond.notify_all();
        value
    }

    /// [`mutate`](Self::mutate) for input the caller has already taken in
    /// and must apply: it counts as held from now until `f` has applied it,
    /// so a waiter can tell its own hold of the lock is keeping input out.
    pub(crate) fn mutate_held<R>(&self, f: impl FnOnce(&mut S) -> R) -> R {
        /// Clears the flag when dropped, so a panic in `f` cannot leave
        /// input marked held for good.
        struct Applied<'a>(&'a AtomicBool);
        impl Drop for Applied<'_> {
            fn drop(&mut self) {
                self.0.store(false, Ordering::SeqCst);
            }
        }
        self.held.store(true, Ordering::SeqCst);
        let value = {
            let mut guard = self.lock();
            // Dropped before the guard, so the flag clears under the lock.
            let _applied = Applied(&self.held);
            f(&mut guard)
        };
        self.cond.notify_all();
        value
    }

    /// Whether the producer holds input it has not applied yet. A waiter
    /// holding the lock that sees this is what keeps the input out, so
    /// nothing it finds unchanged has been shown to stay so (#893).
    pub(crate) fn input_held(&self) -> bool {
        self.held.load(Ordering::SeqCst)
    }

    /// One bounded condvar sleep; returns the reacquired guard.
    pub(crate) fn wait_timeout<'a>(
        &self,
        guard: MutexGuard<'a, S>,
        dur: Duration,
    ) -> MutexGuard<'a, S> {
        self.cond
            .wait_timeout(guard, dur)
            .unwrap_or_else(PoisonError::into_inner)
            .0
    }

    /// Block until `check` yields `Some`, or `deadline` passes.
    ///
    /// `check` runs under the lock on every wake (notification or poll
    /// tick), so it must stay cheap.
    pub(crate) fn wait_until<T>(
        &self,
        deadline: Instant,
        mut check: impl FnMut(&mut S) -> Option<T>,
    ) -> Result<T, Expired> {
        self.wait_paced(deadline, |state| match check(state) {
            Some(value) => Check::Done(value),
            None => Check::Wait,
        })
    }

    /// [`wait_until`](Self::wait_until), with a `check` that can also ask
    /// to be woken by a time of its own, sooner than the poll tick, after
    /// putting off a look it will want to take then (#854).
    pub(crate) fn wait_paced<T>(
        &self,
        deadline: Instant,
        mut check: impl FnMut(&mut S) -> Check<T>,
    ) -> Result<T, Expired> {
        let mut guard = self.lock();
        loop {
            let wake = match check(&mut guard) {
                Check::Done(value) => return Ok(value),
                Check::Wait => deadline,
                Check::WaitUntil(by) => by.min(deadline),
            };
            let now = Instant::now();
            if now >= deadline {
                return Err(Expired);
            }
            let sleep = wake.saturating_duration_since(now).min(POLL_CAP);
            guard = self.wait_timeout(guard, sleep);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::panic::{self, AssertUnwindSafe};
    use std::sync::Arc;
    use std::thread;

    #[test]
    fn input_is_held_while_the_producer_waits_for_the_lock() {
        let monitor = Arc::new(Monitor::new(0u32));
        let guard = monitor.lock();
        assert!(!monitor.input_held());
        let m2 = Arc::clone(&monitor);
        let producer = thread::spawn(move || m2.mutate_held(|v| *v += 1));
        let start = Instant::now();
        while !monitor.input_held() {
            assert!(
                start.elapsed() < Duration::from_secs(10),
                "never marked held"
            );
            thread::yield_now();
        }
        drop(guard);
        producer.join().unwrap();
        assert!(!monitor.input_held());
        assert_eq!(*monitor.lock(), 1);
    }

    #[test]
    fn a_panic_while_applying_leaves_nothing_held() {
        let monitor = Monitor::new(0u32);
        let applied = panic::catch_unwind(AssertUnwindSafe(|| {
            monitor.mutate_held(|_| panic!("the producer died applying its input"))
        }));
        assert!(applied.is_err());
        assert!(!monitor.input_held());
    }

    #[test]
    fn wait_until_wakes_on_notification() {
        let monitor = Arc::new(Monitor::new(0u32));
        let m2 = Arc::clone(&monitor);
        let handle = thread::spawn(move || {
            m2.mutate(|v| *v = 7);
        });
        let got = monitor
            .wait_until(Instant::now() + Duration::from_secs(5), |v| {
                (*v == 7).then_some(*v)
            })
            .ok();
        handle.join().unwrap();
        assert_eq!(got, Some(7));
    }

    /// A check that puts off a look is woken by the time it asked for,
    /// sooner than the poll tick and with nothing notified (#854).
    ///
    /// A timed sleep can overrun by tens of milliseconds on a loaded
    /// machine (a macOS runner overran 45 ms), so the claim is that one of
    /// ten attempts wakes before the poll tick. A wait that slept to the
    /// tick would make none of them: nothing notifies here, and a timed
    /// sleep never ends early.
    #[test]
    fn a_paced_wait_wakes_by_the_time_its_check_asked_for() {
        let monitor = Monitor::new(());
        let mut took = Vec::new();
        for _ in 0..10 {
            let start = Instant::now();
            let by = start + Duration::from_millis(5);
            let mut looks = 0;
            let woke = monitor
                .wait_paced(start + Duration::from_secs(5), |()| {
                    looks += 1;
                    if Instant::now() >= by {
                        Check::Done(Instant::now())
                    } else {
                        Check::WaitUntil(by)
                    }
                })
                .unwrap();
            assert!(woke >= by);
            assert!(looks >= 2);
            took.push(woke - start);
            if woke - start < POLL_CAP {
                return;
            }
        }
        panic!("every attempt slept to the poll tick or past it: {took:?}");
    }

    #[test]
    fn wait_until_expires_at_the_deadline() {
        let monitor = Monitor::new(());
        let start = Instant::now();
        let res = monitor.wait_until(start + Duration::from_millis(60), |()| None::<()>);
        assert!(res.is_err());
        assert!(start.elapsed() >= Duration::from_millis(60));
    }

    #[test]
    fn a_deadline_past_the_clock_s_range_is_the_furthest_it_can_say() {
        let before = Instant::now();
        let far = deadline_after(Duration::MAX);
        // A hundred years is past any wait and well inside every clock.
        assert!(far > before + Duration::from_secs(100 * 365 * 24 * 3600));
        let near = deadline_after(Duration::from_secs(1));
        assert!(near >= before + Duration::from_secs(1) && near < far);
    }

    #[test]
    fn backoff_doubles_and_caps() {
        let mut d = INITIAL_BACKOFF;
        let mut seen = Vec::new();
        for _ in 0..8 {
            seen.push(d.as_millis());
            d = next_backoff(d);
        }
        assert_eq!(seen, vec![1, 2, 4, 8, 16, 20, 20, 20]);
    }

    #[test]
    fn lock_recovers_from_poison() {
        let monitor = Arc::new(Monitor::new(41u32));
        let m2 = Arc::clone(&monitor);
        let _ = thread::spawn(move || {
            let _guard = m2.lock();
            panic!("poison the mutex");
        })
        .join();
        let mut guard = monitor.lock();
        *guard += 1;
        assert_eq!(*guard, 42);
    }
}
