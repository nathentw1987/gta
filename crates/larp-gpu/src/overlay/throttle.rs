//! A brief notification updated by input, with no timer thread or idle painting.
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

const SHOW_MS: u64 = 2_500;

// The deadline in milliseconds and the percentage share one atomic.
struct Notice(AtomicU64);
static NOTICE: Notice = Notice(AtomicU64::new(0));
static START: OnceLock<Instant> = OnceLock::new();

fn now_ms() -> u64 {
    START.get_or_init(Instant::now).elapsed().as_millis() as u64
}

impl Notice {
    fn update(&self, percent: u8, now: u64) {
        self.0.store(((now + SHOW_MS) << 8) | u64::from(percent), Ordering::Relaxed);
    }

    fn current(&self, now: impl FnOnce() -> u64) -> Option<u8> {
        let mut stamp = self.0.load(Ordering::Relaxed);
        if stamp == 0 {
            return None;
        }
        let now = now();
        while stamp != 0 && now >= stamp >> 8 {
            match self.0.compare_exchange(stamp, 0, Ordering::Relaxed, Ordering::Relaxed) {
                Ok(_) => return None,
                Err(updated) => stamp = updated,
            }
        }
        (stamp != 0).then_some(stamp as u8)
    }
}

/// Shows the selected gas level, renewing the time until it disappears.
pub fn show(percent: u8) {
    NOTICE.update(percent.min(100), now_ms());
}

pub(super) fn current() -> Option<u8> {
    NOTICE.current(now_ms)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn latest_level_renews_visibility_and_idle_needs_no_clock() {
        let notice = Notice(AtomicU64::new(0));
        assert_eq!(notice.current(|| panic!("idle clock")), None);
        notice.update(40, 100);
        assert_eq!(notice.current(|| 2_500), Some(40));
        notice.update(0, 2_500);
        assert_eq!(notice.current(|| 4_999), Some(0));
        assert_eq!(notice.current(|| 5_000), None);
        assert_eq!(notice.current(|| panic!("expired clock")), None);
    }
}
