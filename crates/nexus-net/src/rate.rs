//! Bandwidth limiting with a token bucket.
//!
//! The limiter is consulted before bytes are read or written, and returns how
//! long the caller must wait. It never sleeps inside the lock.

use std::sync::Mutex;

use crate::error::NetError;

/// Download and upload ceilings. Zero means unlimited.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct BandwidthLimit {
    /// Download ceiling in bytes per second. Zero is unlimited.
    pub download_bps: u64,
    /// Upload ceiling in bytes per second. Zero is unlimited.
    pub upload_bps: u64,
}

/// Decides when the next chunk may be transferred.
pub trait RateLimiter: Send + Sync {
    /// Reserves `bytes` at `now_ms`.
    ///
    /// Returns `None` when unlimited, otherwise the number of milliseconds the
    /// caller must wait before the transfer (zero means now).
    fn reserve(&self, bytes: u64, now_ms: u64) -> Option<u64>;
    /// Changes the rate. `0` disables the limiter.
    fn set_rate(&self, bytes_per_second: u64);
}

#[derive(Debug)]
struct BucketState {
    tokens: f64,
    last_ms: u64,
}

/// Token bucket with a one-second burst.
#[derive(Debug)]
pub struct TokenBucket {
    rate_bps: Mutex<f64>,
    capacity: f64,
    state: Mutex<BucketState>,
}

impl TokenBucket {
    /// Creates a limiter at `bytes_per_second` with a one-second burst.
    ///
    /// `0` means unlimited. `now_ms` seeds the bucket full, so a new limiter
    /// does not stall the first request.
    pub fn new(bytes_per_second: u64, now_ms: u64) -> Result<Self, NetError> {
        let rate = bytes_per_second as f64;
        Ok(Self {
            rate_bps: Mutex::new(rate),
            capacity: rate.max(1.0),
            state: Mutex::new(BucketState {
                tokens: rate.max(1.0),
                last_ms: now_ms,
            }),
        })
    }

    fn rate(&self) -> f64 {
        *self
            .rate_bps
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn state(&self) -> std::sync::MutexGuard<'_, BucketState> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

impl RateLimiter for TokenBucket {
    fn reserve(&self, bytes: u64, now_ms: u64) -> Option<u64> {
        let rate = self.rate();
        if rate <= 0.0 {
            return None;
        }
        let mut state = self.state();
        let elapsed = now_ms.saturating_sub(state.last_ms) as f64;
        state.tokens = (state.tokens + elapsed * rate / 1000.0).min(self.capacity);
        state.last_ms = now_ms;

        let needed = bytes as f64;
        if state.tokens >= needed {
            state.tokens -= needed;
            return Some(0);
        }
        // Not enough yet: report the wait and keep the tokens already refilled.
        // Wiping them here made a caller that sleeps and retries lose progress
        // every round and spin forever on unlucky rounding.
        let deficit = needed - state.tokens;
        let wait_ms = (deficit / rate * 1000.0).ceil();
        Some(u64::try_from(wait_ms as u128).unwrap_or(u64::MAX).max(1))
    }

    fn set_rate(&self, bytes_per_second: u64) {
        let mut rate = self
            .rate_bps
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *rate = bytes_per_second as f64;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zero_rate_is_unlimited() {
        let bucket = TokenBucket::new(0, 0).expect("unlimited bucket");
        assert_eq!(bucket.reserve(10_000_000, 0), None);
    }

    #[test]
    fn burst_within_capacity_is_immediate() {
        let bucket = TokenBucket::new(1_000, 0).expect("bucket");
        assert_eq!(bucket.reserve(500, 0), Some(0));
    }

    #[test]
    fn over_capacity_reports_the_wait() {
        let bucket = TokenBucket::new(1_000, 0).expect("bucket");
        assert_eq!(bucket.reserve(500, 0), Some(0));
        assert_eq!(bucket.reserve(700, 0), Some(200));
    }

    #[test]
    fn a_shortfall_keeps_the_refilled_tokens() {
        let bucket = TokenBucket::new(1_000, 0).expect("bucket");
        assert_eq!(bucket.reserve(500, 0), Some(0));
        assert_eq!(bucket.reserve(700, 0), Some(200));
        // 500 tokens were kept and 200 ms refilled 200 more: 700 are available.
        assert_eq!(bucket.reserve(700, 200), Some(0));
    }

    #[test]
    fn refill_after_wait_allows_the_transfer() {
        let bucket = TokenBucket::new(1_000, 0).expect("bucket");
        assert_eq!(bucket.reserve(1_000, 0), Some(0));
        assert_eq!(bucket.reserve(1_000, 0), Some(1_000));
        assert_eq!(bucket.reserve(1_000, 1_000), Some(0));
    }

    #[test]
    fn set_rate_zero_disables_the_limiter() {
        let bucket = TokenBucket::new(1_000, 0).expect("bucket");
        bucket.set_rate(0);
        assert_eq!(bucket.reserve(u64::MAX, 0), None);
    }
}
