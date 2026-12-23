//! When the event loop wakes up. The periodic checks (a file changed on
//! disk, the review's agent went on) keep their own interval, whatever
//! else needs shorter waits (docs/decisions/
//! 0026-placement-notifications-scratchpad.md §3, "The event loop").

use std::time::{Duration, Instant};

pub struct Checks {
    interval: Duration,
    next: Instant,
}

impl Checks {
    pub fn every(interval: Duration, now: Instant) -> Self {
        Checks {
            interval,
            next: now + interval,
        }
    }

    /// How long to wait for an event: until the next check, or less if
    /// something else comes first.
    pub fn wait(&self, sooner: impl IntoIterator<Item = Duration>, now: Instant) -> Duration {
        let next = self.next.saturating_duration_since(now);
        sooner.into_iter().fold(next, Duration::min)
    }

    /// Whether it is time to check; if so, the next one is an interval
    /// away.
    pub fn due(&mut self, now: Instant) -> bool {
        let due = now >= self.next;
        if due {
            self.next = now + self.interval;
        }
        due
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ae_history::clock;

    #[test]
    fn checks_keep_their_interval_while_a_border_drains() {
        let start = clock::now();
        let mut now = start;
        let mut checks = Checks::every(Duration::from_secs(3), now);
        let mut checked = Vec::new();
        while now < start + Duration::from_secs(10) {
            now += checks.wait([Duration::from_millis(110)], now);
            if checks.due(now) {
                checked.push((now - start).as_secs());
            }
        }
        assert_eq!(checked, [3, 6, 9]);
    }

    #[test]
    fn with_nothing_to_draw_it_wakes_only_to_check() {
        let now = clock::now();
        let checks = Checks::every(Duration::from_secs(3), now);
        assert_eq!(checks.wait([], now), Duration::from_secs(3));
        let later = now + Duration::from_secs(5);
        assert_eq!(checks.wait([], later), Duration::ZERO);
    }
}
