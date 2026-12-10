//! Reconnect delays for the direct clients (Telegram poll, Discord gateway, Slack Socket Mode).
//!
//! The delay doubles after each failure, from `base` up to `max`, with up to 20% random jitter so that many
//! connections that fail together do not retry together. A connection that worked resets it.
use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};
use std::time::Duration;

/// How the `run` loop of a direct client ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClientEnd {
    /// The caller cancelled it.
    Cancelled,
    /// The platform refused the token: retrying does not help until the user gives a new one.
    Refused,
}

/// The longest wait between two attempts unless the caller sets another one.
pub const DEFAULT_MAX_DELAY: Duration = Duration::from_secs(60);

#[derive(Debug, Clone)]
pub struct Backoff {
    base: Duration,
    max: Duration,
    failures: u32,
}

impl Backoff {
    pub fn new(base: Duration, max: Duration) -> Self {
        Self {
            base,
            max: max.max(base),
            failures: 0,
        }
    }

    /// The wait before the next attempt (counts one failure).
    pub fn next_delay(&mut self) -> Duration {
        let shift = self.failures.min(16);
        self.failures = self.failures.saturating_add(1);
        let plain = self.base.saturating_mul(1u32 << shift).min(self.max);
        let jitter = plain.mul_f64(0.2 * random_fraction());
        plain.saturating_sub(jitter)
    }

    /// The connection worked: the next failure waits `base` again.
    pub fn reset(&mut self) {
        self.failures = 0;
    }

    pub fn failures(&self) -> u32 {
        self.failures
    }
}

/// A number in [0, 1). Not for cryptography: only spreads retries.
pub(crate) fn random_fraction() -> f64 {
    let mut hasher = RandomState::new().build_hasher();
    hasher.write_u64(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos() as u64),
    );
    (hasher.finish() >> 11) as f64 / (1u64 << 53) as f64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn doubles_up_to_the_cap_with_jitter_below_the_plain_delay() {
        let mut backoff = Backoff::new(Duration::from_secs(1), Duration::from_secs(10));
        let plain = [1, 2, 4, 8, 10, 10];
        for seconds in plain {
            let delay = backoff.next_delay();
            let full = Duration::from_secs(seconds);
            assert!(delay <= full, "{delay:?} > {full:?}");
            assert!(
                delay >= full.mul_f64(0.8),
                "{delay:?} too short for {full:?}"
            );
        }
        assert_eq!(backoff.failures(), 6);
        backoff.reset();
        assert!(backoff.next_delay() <= Duration::from_secs(1));
    }

    #[test]
    fn a_cap_below_the_base_is_raised_to_the_base() {
        let mut backoff = Backoff::new(Duration::from_millis(50), Duration::ZERO);
        assert!(backoff.next_delay() <= Duration::from_millis(50));
        assert!(backoff.next_delay() <= Duration::from_millis(50));
    }

    #[test]
    fn many_failures_do_not_overflow() {
        let mut backoff = Backoff::new(Duration::from_secs(30), Duration::from_secs(300));
        for _ in 0..100 {
            assert!(backoff.next_delay() <= Duration::from_secs(300));
        }
    }
}
