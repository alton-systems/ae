//! The one place ae reads the time. Everything that asks what time it
//! is, in any of its crates, asks here, so a test can say what time it
//! is: `clippy.toml` refuses `Instant::now` and `SystemTime::now`
//! anywhere else. (`ashilla` is on its own: it times real work.)
//!
//! It is in `ae-history` because that is the crate all the others that
//! read the time already share.

#![allow(clippy::disallowed_methods)]

use std::cell::Cell;
use std::marker::PhantomData;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

thread_local! {
    /// What [`SetClock`] says, on its thread. `None`: the real time.
    static SET: Cell<Option<(Instant, SystemTime)>> = const { Cell::new(None) };
}

/// Now, to measure how long something takes or lasts.
pub fn now() -> Instant {
    SET.get().map_or_else(Instant::now, |(instant, _)| instant)
}

/// Now, as the system's clock has it.
pub fn system_now() -> SystemTime {
    SET.get().map_or_else(SystemTime::now, |(_, system)| system)
}

/// Now, in seconds since the Unix epoch: the time the history keeps.
pub fn now_unix() -> u64 {
    since_epoch().as_secs()
}

pub(crate) fn since_epoch() -> Duration {
    system_now().duration_since(UNIX_EPOCH).unwrap_or_default()
}

/// A clock that only moves when told to, for tests: while it lives, it
/// is the time on the thread that made it, and on no other.
pub struct SetClock {
    /// Not `Send`: dropped elsewhere, it would leave its thread's clock
    /// stopped.
    _this_thread: PhantomData<*const ()>,
}

impl SetClock {
    /// It is `system`, and stays so.
    pub fn at(system: SystemTime) -> Self {
        SET.set(Some((Instant::now(), system)));
        SetClock {
            _this_thread: PhantomData,
        }
    }

    pub fn advance(&self, by: Duration) {
        SET.set(
            SET.get()
                .map(|(instant, system)| (instant + by, system + by)),
        );
    }
}

impl Drop for SetClock {
    fn drop(&mut self) {
        SET.set(None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_set_clock_moves_only_when_told_and_only_on_its_thread() {
        let clock = SetClock::at(UNIX_EPOCH + Duration::from_millis(1_500));
        let start = now();
        assert_eq!((now_unix(), now()), (1, start));
        clock.advance(Duration::from_millis(500));
        assert_eq!((now_unix(), now()), (2, start + Duration::from_millis(500)));
        let elsewhere = std::thread::spawn(now_unix).join().unwrap();
        assert!(elsewhere > 1_000_000);

        drop(clock);
        assert!(now_unix() > 1_000_000, "the real time again");
    }
}
