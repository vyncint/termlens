//! The deadline/backoff engine behind every `wait_*`.
//!
//! One [`Monitor`] pairs the shared emulator state with who is waiting for
//! it. The PTY reader thread mutates and announces the change; waiting calls
//! sleep until one is announced, with a bounded timeout, so time-based
//! conditions (deadlines, quiet periods) fire even when no bytes ever
//! arrive.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError, TryLockError};
use std::thread;
use std::time::{Duration, Instant};

/// Upper bound on any single condvar sleep inside a wait loop. Wakes are
/// normally notification-driven; the cap guarantees deadline checks can
/// never be postponed indefinitely by a silent child.
pub(crate) const POLL_CAP: Duration = Duration::from_millis(50);

/// How long at most the producer stands back for the threads that want the
/// state, each time it is about to take it: see [`Taken::apply`]. Such a
/// thread needs a few microseconds on an idle machine; on a busy one it may
/// not run for longer than this, and the PTY has to be drained all the same.
/// Each time it is passed over the producer stands back for twice as long,
/// up to [`LONGEST_TURN`], so that it does get to run.
const TURN: Duration = Duration::from_millis(5);
const LONGEST_TURN: Duration = Duration::from_millis(80);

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
    /// Nothing yet, and look again at this time: a look put off by its cost,
    /// which nothing that changes before then brings forward.
    WaitUntil(Instant),
}

/// Marker error: the deadline expired inside [`Monitor::wait_until`].
#[derive(Debug)]
pub(crate) struct Expired;

/// What a wait for stillness owes the input the producer held when the
/// wait last found the state unchanged long enough (#893).
///
/// While the waiter holds the lock nothing can be applied, so time passes
/// with the state unchanged and input waiting. That is not stillness: the
/// input may change the state. But output that never pauses always has
/// some input held, so a wait that settled only with none held never
/// settled under output that changes nothing, such as a bell rung in a
/// loop. So the input held at that look is owed instead: once it is
/// applied with the state still unchanged, everything taken in before the
/// look has been seen to leave the state as it was, and input taken in
/// since came after the stillness the look found.
#[derive(Debug, Default)]
pub(crate) struct Owed(Option<u64>);

impl Owed {
    /// Forget what is owed: the state changed, and the stillness it was
    /// owed for with it.
    pub(crate) fn clear(&mut self) {
        self.0 = None;
    }

    /// Whether a state found unchanged long enough has settled, given how
    /// much input the producer has `taken` in and how much of it it has
    /// `applied`: when nothing is held, or once what was held at the first
    /// such look since the last change is applied. Owes what is held when
    /// nothing is owed yet.
    pub(crate) fn settled(&mut self, taken: u64, applied: u64) -> bool {
        if applied >= taken {
            return true;
        }
        match self.0 {
            Some(owed) => applied >= owed,
            None => {
                self.0 = Some(taken);
                false
            }
        }
    }
}

/// Who sleeps until the state changes, and who wants it now.
#[derive(Debug, Default)]
struct Turns {
    /// The changes announced so far. A thread sleeps until this is no longer
    /// what it was when the thread last held the state.
    changes: u64,
    /// Threads asleep until the next change, which makes them `wanting`.
    asleep: usize,
    /// Threads that want the state and have not had it yet: blocked on its
    /// lock, or woken and on their way to it.
    wanting: usize,
    /// How often the producer has taken the state before them, since there
    /// last were none.
    passed_over: u32,
}

/// The shared state, who is waiting for it, and poison recovery.
///
/// The state's lock is not fair: a thread that unlocks it and locks it again
/// at once usually wins against one asleep waiting for it. The producer does
/// exactly that while more output is already there, one `read(2)` between
/// two locks, so a waiter could be kept out for seconds and miss its own
/// deadline, and `screen()` or a send blocked as long (#910). So every
/// thread that wants the state is counted, and the producer stands back for
/// them before it takes the state again ([`Taken::apply`]). That includes
/// the threads a change has just woken, which is why they sleep on a condvar
/// of their own: `Condvar::wait` on the state's lock takes that lock again
/// by itself as it wakes, uncounted.
pub(crate) struct Monitor<S> {
    state: Mutex<S>,
    /// May be locked while the state is held. Nothing locks the state while
    /// holding this.
    turns: Mutex<Turns>,
    /// With `turns`: a change was announced.
    changed: Condvar,
    /// With `turns`: no thread wants the state any more.
    served: Condvar,
    /// How many inputs the producer has taken in, one per
    /// [`take`](Self::take), and how many of them it has applied under the
    /// lock. They differ while it holds input it has not applied: from when
    /// it took the input in until it has applied it. See
    /// [`input_held`](Self::input_held).
    taken: AtomicU64,
    applied: AtomicU64,
}

impl<S> Monitor<S> {
    pub(crate) fn new(state: S) -> Self {
        Self {
            state: Mutex::new(state),
            turns: Mutex::new(Turns::default()),
            changed: Condvar::new(),
            served: Condvar::new(),
            taken: AtomicU64::new(0),
            applied: AtomicU64::new(0),
        }
    }

    /// Lock the state. Poisoning is swallowed deliberately: if the reader
    /// thread died panicking, the state it left behind is still the best
    /// available evidence for error reports.
    pub(crate) fn lock(&self) -> MutexGuard<'_, S> {
        match self.state.try_lock() {
            Ok(guard) => guard,
            Err(TryLockError::Poisoned(poisoned)) => poisoned.into_inner(),
            Err(TryLockError::WouldBlock) => {
                self.turns().wanting += 1;
                self.lock_wanted()
            }
        }
    }

    /// Lock the state for a thread counted as `wanting`, which it is not
    /// any more once it has it.
    fn lock_wanted(&self) -> MutexGuard<'_, S> {
        let guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let mut turns = self.turns();
        turns.wanting -= 1;
        if turns.wanting == 0 {
            turns.passed_over = 0;
            self.served.notify_all();
        }
        guard
    }

    fn turns(&self) -> MutexGuard<'_, Turns> {
        self.turns.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Wake every thread that sleeps until the next change. Each of them
    /// wants the state from now on, and is counted here rather than as it
    /// wakes: the producer may ask for the state again before then.
    fn announce(&self) {
        let mut turns = self.turns();
        turns.changes += 1;
        if turns.asleep > 0 {
            turns.wanting += std::mem::take(&mut turns.asleep);
            self.changed.notify_all();
        }
    }

    /// Wait until no thread wants the state, for as long as the producer
    /// stands back.
    fn stand_back(&self) {
        let turns = self.turns();
        let turn = LONGEST_TURN.min(TURN * 2u32.saturating_pow(turns.passed_over));
        let (mut turns, _) = self
            .served
            .wait_timeout_while(turns, turn, |turns| turns.wanting > 0)
            .unwrap_or_else(PoisonError::into_inner);
        if turns.wanting > 0 {
            turns.passed_over = turns.passed_over.saturating_add(1);
        }
    }

    /// Mutate under the lock, then wake all waiters. Returns the closure's
    /// value so callers can carry work out of the critical section (the
    /// reader thread uses this to build query replies under the lock but
    /// write them to the PTY after releasing it).
    pub(crate) fn mutate<R>(&self, f: impl FnOnce(&mut S) -> R) -> R {
        let value = f(&mut self.lock());
        self.announce();
        value
    }

    /// Input the caller has just taken in and must apply: it counts as held
    /// from now until [`Taken::apply`] has applied it, so a waiter can tell
    /// its own hold of the lock is keeping input out.
    pub(crate) fn take(&self) -> Taken<'_, S> {
        self.taken.fetch_add(1, Ordering::SeqCst);
        Taken(self)
    }

    /// Whether the producer holds input it has not applied yet. A waiter
    /// holding the lock that sees this is what keeps the input out, so
    /// nothing it finds unchanged has been shown to stay so (#893).
    pub(crate) fn input_held(&self) -> bool {
        let (taken, applied) = self.input_counts();
        taken != applied
    }

    /// Whether a state found unchanged long enough has settled, by
    /// [`Owed::settled`], from the input taken in and applied now. Called
    /// with the lock held, which keeps what is applied as it is.
    pub(crate) fn input_settled(&self, owed: &mut Owed) -> bool {
        let (taken, applied) = self.input_counts();
        owed.settled(taken, applied)
    }

    /// The inputs taken in and applied, applied read first: what is taken
    /// is counted before it is applied, so read in this order the first is
    /// never behind the second.
    pub(crate) fn input_counts(&self) -> (u64, u64) {
        let applied = self.applied.load(Ordering::SeqCst);
        (self.taken.load(Ordering::SeqCst), applied)
    }

    /// One bounded sleep, until the next change or for `dur`; returns the
    /// reacquired guard.
    pub(crate) fn wait_timeout<'a>(
        &'a self,
        guard: MutexGuard<'a, S>,
        dur: Duration,
    ) -> MutexGuard<'a, S> {
        // The state is still held, so a change this thread has not seen is
        // announced after this, and ends the sleep.
        let mut turns = self.turns();
        let seen = turns.changes;
        turns.asleep += 1;
        drop(guard);
        let (mut turns, _) = self
            .changed
            .wait_timeout_while(turns, dur, |turns| turns.changes == seen)
            .unwrap_or_else(PoisonError::into_inner);
        if turns.changes == seen {
            // The time ended the sleep, and no change has counted it.
            turns.asleep -= 1;
            turns.wanting += 1;
        }
        drop(turns);
        self.lock_wanted()
    }

    /// Sleep for `dur`, whatever changes: for a look put off by its cost
    /// (#854). The producer does not stand back for it, since the look was
    /// put off so that the producer gets on.
    pub(crate) fn sleep<'a>(
        &'a self,
        guard: MutexGuard<'a, S>,
        dur: Duration,
    ) -> MutexGuard<'a, S> {
        drop(guard);
        thread::sleep(dur);
        self.lock()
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
    /// to be left alone until a time of its own, after putting off a look it
    /// will want to take then ([`sleep`](Self::sleep)).
    pub(crate) fn wait_paced<T>(
        &self,
        deadline: Instant,
        mut check: impl FnMut(&mut S) -> Check<T>,
    ) -> Result<T, Expired> {
        let mut guard = self.lock();
        loop {
            let put_off = match check(&mut guard) {
                Check::Done(value) => return Ok(value),
                Check::Wait => None,
                Check::WaitUntil(by) => Some(by.min(deadline)),
            };
            let now = Instant::now();
            if now >= deadline {
                return Err(Expired);
            }
            let sleep = put_off
                .unwrap_or(deadline)
                .saturating_duration_since(now)
                .min(POLL_CAP);
            guard = if put_off.is_some() {
                self.sleep(guard, sleep)
            } else {
                self.wait_timeout(guard, sleep)
            };
        }
    }
}

/// Input the producer has taken in and not applied yet, from
/// [`Monitor::take`]. Dropped, it counts as applied, so that a panic cannot
/// leave it held for good.
pub(crate) struct Taken<'a, S>(&'a Monitor<S>);

impl<S> Taken<'_, S> {
    /// Apply the input under the lock, then wake all waiters.
    ///
    /// The threads that want the state have it first (#910): the producer
    /// waits until each of them has had it, for [`TURN`] at most. One that
    /// is asleep without having asked to be woken, a look put off by its
    /// cost, is not waited for.
    pub(crate) fn apply<R>(self, f: impl FnOnce(&mut S) -> R) -> R {
        let monitor = self.0;
        monitor.stand_back();
        let value = {
            let mut guard = monitor.state.lock().unwrap_or_else(PoisonError::into_inner);
            // Dropped before the guard, so the count moves under the lock.
            let _applied = self;
            f(&mut guard)
        };
        monitor.announce();
        value
    }
}

impl<S> Drop for Taken<'_, S> {
    fn drop(&mut self) {
        self.0.applied.fetch_add(1, Ordering::SeqCst);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::panic::{self, AssertUnwindSafe};
    use std::sync::Arc;

    #[test]
    fn input_is_held_while_the_producer_waits_for_the_lock() {
        let monitor = Arc::new(Monitor::new(0u32));
        let guard = monitor.lock();
        assert!(!monitor.input_held());
        let m2 = Arc::clone(&monitor);
        let producer = thread::spawn(move || m2.take().apply(|v| *v += 1));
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
            monitor
                .take()
                .apply(|_| panic!("the producer died applying its input"))
        }));
        assert!(applied.is_err());
        assert!(!monitor.input_held());
    }

    /// What is held at the first look is owed, and settles a later look
    /// once applied, whatever has been taken in since (#893).
    #[test]
    fn owed_input_settles_once_applied_whatever_is_taken_in_since() {
        let mut owed = Owed::default();
        // Nothing held: settled at once.
        assert!(owed.settled(3, 3));
        // Held: what was taken in by then, 4, is owed, and nothing settles
        // until it is applied, however much more is taken in.
        assert!(!owed.settled(4, 3));
        assert!(!owed.settled(9, 3));
        assert!(owed.settled(9, 4));
        // A change clears it, and what is held at the next look is owed.
        owed.clear();
        assert!(!owed.settled(12, 9));
        assert!(!owed.settled(15, 11));
        assert!(owed.settled(15, 12));
    }

    /// A producer that never pauses holds input at every look made while it
    /// waits for the lock, so a waiter that settled only with nothing held
    /// never settled; owing what was held, it settles once that is applied
    /// (#893). Every look here is made with input held, as such output
    /// leaves no gap to look in.
    #[test]
    fn input_that_never_pauses_settles_once_what_was_held_is_applied() {
        use std::sync::atomic::AtomicBool;

        let monitor = Arc::new(Monitor::new(0u64));
        let stop = Arc::new(AtomicBool::new(false));
        let producer = {
            let (monitor, stop) = (Arc::clone(&monitor), Arc::clone(&stop));
            thread::spawn(move || {
                while !stop.load(Ordering::SeqCst) {
                    monitor.take().apply(|applied| *applied += 1);
                }
            })
        };
        let start = Instant::now();
        let mut owed = Owed::default();
        let mut looks = 0;
        let mut guard = monitor.lock();
        loop {
            while !monitor.input_held() {
                assert!(start.elapsed() < Duration::from_secs(10), "never held");
                thread::yield_now();
            }
            looks += 1;
            if monitor.input_settled(&mut owed) {
                break;
            }
            assert!(
                start.elapsed() < Duration::from_secs(10),
                "never settled, after {looks} looks"
            );
            guard = monitor.wait_timeout(guard, Duration::from_millis(1));
        }
        let applied = *guard;
        drop(guard);
        stop.store(true, Ordering::SeqCst);
        producer.join().unwrap();
        assert!(looks >= 2, "the first look owes what is held: {looks}");
        assert!(applied >= 1);
    }

    /// A thread that wants the state has it next, however busy the producer
    /// is (#910). The producer applies one input after another with nothing
    /// in between, each holding the state for a millisecond, and used to
    /// have it back before a thread asleep on it could run, a hundred times
    /// in a row and more. Two ways to want it: a lock asked for while the
    /// producer holds it, and a sleep until the next change.
    ///
    /// The producer stands back for `TURN` at first, and a loaded machine can
    /// take longer than that to run a thread it has woken, so the claim is
    /// about most of the tries.
    #[test]
    fn a_thread_that_wants_the_state_is_next_however_busy_the_producer() {
        use std::sync::atomic::AtomicBool;

        const TRIES: usize = 40;
        let monitor = Arc::new(Monitor::new(0u64));
        let stop = Arc::new(AtomicBool::new(false));
        let producer = {
            let (monitor, stop) = (Arc::clone(&monitor), Arc::clone(&stop));
            thread::spawn(move || {
                while !stop.load(Ordering::SeqCst) {
                    monitor.take().apply(|applied| {
                        *applied += 1;
                        thread::sleep(Duration::from_millis(1));
                    });
                }
            })
        };
        let applied = || monitor.applied.load(Ordering::SeqCst);
        let mut missed = Vec::new();
        let mut on_time = 0;
        let mut guard = monitor.lock();
        for _ in 0..TRIES {
            drop(guard);
            // The producer is at it again before the lock is asked for.
            let left = applied();
            while applied() == left {
                thread::yield_now();
            }
            let asked = applied();
            guard = monitor.lock();
            let for_the_lock = *guard - asked;

            let slept = *guard;
            guard = monitor.wait_timeout(guard, Duration::from_secs(10));
            let asleep = *guard - slept;

            // Each has at most the input being applied before it, and a
            // sleeper the one that wakes it.
            if for_the_lock <= 1 && asleep <= 1 {
                on_time += 1;
            }
            missed.push((for_the_lock, asleep));
        }
        drop(guard);
        stop.store(true, Ordering::SeqCst);
        producer.join().unwrap();
        assert!(
            on_time > TRIES / 2,
            "the inputs applied while the state was wanted, by a lock and by a \
             sleep: {missed:?}"
        );
    }

    /// Nobody is counted once they have the state, whichever way they asked
    /// for it: a count left behind would make the producer stand back for
    /// `TURN` at every input from then on.
    #[test]
    fn nobody_is_counted_once_served() {
        let monitor = Arc::new(Monitor::new(0u32));
        let counted = || {
            let turns = monitor.turns();
            assert!(turns.wanting > 0 || turns.passed_over == 0);
            (turns.asleep, turns.wanting)
        };
        let guard = monitor.lock();
        assert_eq!(counted(), (0, 0), "an uncontended lock");
        let other = {
            let monitor = Arc::clone(&monitor);
            thread::spawn(move || {
                let guard = monitor.lock();
                drop(monitor.wait_timeout(guard, Duration::from_secs(10)));
            })
        };
        while counted() != (0, 1) {
            thread::yield_now();
        }
        drop(guard);
        while counted() != (1, 0) {
            thread::yield_now();
        }
        monitor.take().apply(|v| *v += 1);
        other.join().unwrap();
        assert_eq!(counted(), (0, 0), "a sleep a change ended");
        let guard = monitor.lock();
        drop(monitor.wait_timeout(guard, Duration::from_millis(1)));
        assert_eq!(counted(), (0, 0), "a sleep the time ended");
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
