//! The SDK initialization queue must complete before proxy resize or retirement.
//! A timed-out wait keeps the same fence value and all owners for a later retry.
use std::time::{Duration, Instant};

#[derive(Default)]
pub(super) struct Completion { value: u64, pending: bool }
impl Completion {
    pub(super) fn wait(&mut self, signal: impl FnOnce(u64) -> bool, completed: impl Fn() -> u64, budget: Duration) -> bool {
        if !self.pending {
            let next = self.value + 1;
            if !signal(next) { return false; }
            self.value = next;
            self.pending = true;
        }
        let deadline = Instant::now() + budget;
        loop {
            let done = completed();
            if done == u64::MAX { return false; } // removed device
            if done >= self.value { self.pending = false; return true; }
            if Instant::now() >= deadline { return false; }
            std::thread::sleep(Duration::from_millis(1));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn timeout_and_device_removal_keep_the_original_fence_pending() {
        let mut c = Completion::default();
        assert!(!c.wait(|n| n == 1, || 0, Duration::ZERO));
        assert!(!c.wait(|_| panic!("must not signal again"), || u64::MAX, Duration::ZERO));
        assert!(c.wait(|_| panic!("must not signal again"), || 1, Duration::ZERO));
        assert!(c.wait(|n| n == 2, || 2, Duration::ZERO));
    }
    #[test]
    fn a_failed_signal_does_not_advance_the_fence() {
        let mut c = Completion::default();
        assert!(!c.wait(|n| { assert_eq!(n, 1); false }, || panic!("not signalled"), Duration::ZERO));
        assert!(c.wait(|n| n == 1, || 1, Duration::ZERO));
    }
}
