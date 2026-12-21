//! Failed sign-ins, counted per email over a sliding window.
//!
//! Argon2 already makes each guess slow; this makes a run of them stop. The
//! key is the email, not the address the request came from: behind the
//! console's proxy every request comes from the same address, and one person
//! mistyping must not lock out the rest of the plant.

use std::collections::{HashMap, VecDeque};
use std::time::Duration;

pub use std::time::Instant;

use super::store::normalise_email;

pub struct Throttle {
    limit: usize,
    window: Duration,
    failures: HashMap<String, VecDeque<Instant>>,
}

/// Five failures in fifteen minutes.
impl Default for Throttle {
    fn default() -> Self {
        Throttle::new(5, Duration::from_secs(15 * 60))
    }
}

impl Throttle {
    pub fn new(limit: u32, window: Duration) -> Self {
        Throttle {
            limit: limit as usize,
            window,
            failures: HashMap::new(),
        }
    }

    /// Whether another attempt for this email may be checked at all. A
    /// refusal holds even when the password would have been right.
    pub fn allowed(&mut self, email: &str, now: Instant) -> bool {
        let key = normalise_email(email);
        match self.failures.get_mut(&key) {
            Some(times) => {
                Self::prune(times, now, self.window);
                let locked = times.len() >= self.limit;
                if times.is_empty() {
                    self.failures.remove(&key);
                }
                !locked
            }
            None => true,
        }
    }

    /// `allowed` and `failed` in one step: when the attempt may go ahead it
    /// is counted as a failure at once, and `succeeded` clears it if the
    /// password turns out right. Checking and counting separately would let
    /// every request in flight pass the check before any was counted.
    pub fn reserve(&mut self, email: &str, now: Instant) -> bool {
        if !self.allowed(email, now) {
            return false;
        }
        self.failed(email, now);
        true
    }

    pub fn failed(&mut self, email: &str, now: Instant) {
        let times = self.failures.entry(normalise_email(email)).or_default();
        Self::prune(times, now, self.window);
        times.push_back(now);
    }

    pub fn succeeded(&mut self, email: &str) {
        self.failures.remove(&normalise_email(email));
    }

    fn prune(times: &mut VecDeque<Instant>, now: Instant, window: Duration) {
        while let Some(first) = times.front() {
            if now.saturating_duration_since(*first) > window {
                times.pop_front();
            } else {
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    const WINDOW: Duration = Duration::from_secs(15 * 60);

    #[test]
    fn the_sixth_attempt_inside_the_window_is_refused() {
        let mut t = Throttle::new(5, WINDOW);
        let now = Instant::now();
        for i in 0..5 {
            assert!(t.allowed("a@x", now), "attempt {} was refused", i + 1);
            t.failed("a@x", now);
        }
        assert!(!t.allowed("a@x", now));
    }

    #[test]
    fn the_window_passing_lets_attempts_through_again() {
        let mut t = Throttle::new(5, WINDOW);
        let t0 = Instant::now();
        for _ in 0..5 {
            t.failed("a@x", t0);
        }
        assert!(!t.allowed("a@x", t0 + WINDOW - Duration::from_millis(1)));
        assert!(t.allowed("a@x", t0 + WINDOW + Duration::from_millis(1)));
    }

    #[test]
    fn one_email_does_not_lock_another() {
        let mut t = Throttle::new(5, WINDOW);
        let now = Instant::now();
        for _ in 0..5 {
            t.failed("a@x", now);
        }
        assert!(t.allowed("b@x", now));
        t.succeeded("b@x");
        assert!(!t.allowed("a@x", now), "b signing in unlocked a");
    }

    #[test]
    fn success_clears_that_email() {
        let mut t = Throttle::new(5, WINDOW);
        let now = Instant::now();
        for _ in 0..4 {
            t.failed("a@x", now);
        }
        t.succeeded("a@x");
        for _ in 0..4 {
            t.failed("a@x", now);
        }
        assert!(t.allowed("a@x", now));
    }

    #[test]
    fn the_key_is_the_normalised_email() {
        let mut t = Throttle::new(5, WINDOW);
        let now = Instant::now();
        for _ in 0..5 {
            t.failed(" A@X ", now);
        }
        assert!(
            !t.allowed("a@x", now),
            "spelling the email differently got round the throttle"
        );
    }
}

#[cfg(test)]
mod reserve_tests {
    use super::*;

    #[test]
    fn a_reservation_counts_before_the_check_finishes() {
        let mut t = Throttle::new(5, Duration::from_secs(900));
        let now = Instant::now();
        for i in 0..5 {
            assert!(t.reserve("a@x", now), "reservation {} refused", i + 1);
        }
        assert!(
            !t.reserve("a@x", now),
            "a sixth attempt in flight was let through"
        );
        t.succeeded("a@x");
        assert!(
            t.reserve("a@x", now),
            "success did not clear the reservations"
        );
    }
}
