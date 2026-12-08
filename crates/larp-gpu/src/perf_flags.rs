//! Environment-variable and live-toggleable feature flags for GPU/CPU overhead
//! optimizations.
//!
//! Core CPU-path flags default to ON (set `<FLAG>=0`, `off`, `false`, or `no`
//! to disable); experimental caches default to OFF (set `<FLAG>=1`, `on`,
//! `true`, or `yes` to enable). Values initialize lazily from environment
//! variables on first read and can be toggled live from the F10 settings menu
//! via `set_*`.

use std::ffi::OsStr;
use std::sync::atomic::{AtomicU8, Ordering};

const UNINIT: u8 = 0;
const OFF: u8 = 1;
const ON: u8 = 2;

/// Lock-free live boolean flag lazily initialized from an environment variable
/// and safely overridable at runtime.
struct LiveFlag {
    state: AtomicU8,
}

impl LiveFlag {
    const fn new() -> Self {
        Self {
            state: AtomicU8::new(UNINIT),
        }
    }

    #[inline]
    fn get(&self, var: &str, default_on: bool, label: &str) -> bool {
        let v = self.state.load(Ordering::Relaxed);
        if v != UNINIT {
            return v == ON;
        }
        self.init(var, default_on, label)
    }

    #[cold]
    fn init(&self, var: &str, default_on: bool, label: &str) -> bool {
        let on = parse_flag(std::env::var_os(var).as_deref(), default_on);
        let desired = if on { ON } else { OFF };
        match self
            .state
            .compare_exchange(UNINIT, desired, Ordering::Release, Ordering::Acquire)
        {
            Ok(_) => {
                tracing::info!(on, "perf: {label} ({var})");
                on
            }
            Err(existing) => existing == ON,
        }
    }

    fn set(&self, on: bool) {
        self.state
            .store(if on { ON } else { OFF }, Ordering::Release);
    }
}

/// Parses an environment flag value with either default-ON or default-OFF semantics.
/// Default-ON flags stay enabled unless set to `0`, `off`, `false`, or `no`.
/// Default-OFF flags stay disabled unless set to `1`, `on`, `true`, or `yes`.
fn parse_flag(value: Option<&OsStr>, default_on: bool) -> bool {
    let Some(v) = value.and_then(|v| v.to_str()).map(str::trim) else {
        return default_on;
    };
    if default_on {
        !matches!(v.to_ascii_lowercase().as_str(), "0" | "off" | "false" | "no")
    } else {
        matches!(v.to_ascii_lowercase().as_str(), "1" | "on" | "true" | "yes")
    }
}

static FAST_HEAP_TABLES: LiveFlag = LiveFlag::new();
static OPT_COPY_BATCH: LiveFlag = LiveFlag::new();
static OPT_VIEW_MIRROR: LiveFlag = LiveFlag::new();
static OPT_LIST_REUSE: LiveFlag = LiveFlag::new();
static OPT_RELEASE_HELD: LiveFlag = LiveFlag::new();
static TEXTURE_AT_CACHE: LiveFlag = LiveFlag::new();
static COPY_MEMO: LiveFlag = LiveFlag::new();
static REFLEX_SLEEP: LiveFlag = LiveFlag::new();
static OPT_SKIP_UNTOUCHED_LISTS: LiveFlag = LiveFlag::new();

#[inline]
pub fn fast_heap_tables() -> bool {
    FAST_HEAP_TABLES.get("LARP_FAST_HEAP_TABLES", true, "fast heap table cache")
}

pub fn set_fast_heap_tables(on: bool) {
    FAST_HEAP_TABLES.set(on);
}

#[inline]
pub fn opt_copy_batch() -> bool {
    OPT_COPY_BATCH.get(
        "LARP_OPT_COPY_BATCH",
        true,
        "copy-upload batching & coalescing",
    )
}

pub fn set_opt_copy_batch(on: bool) {
    OPT_COPY_BATCH.set(on);
}

#[inline]
pub fn opt_view_mirror() -> bool {
    OPT_VIEW_MIRROR.get(
        "LARP_OPT_VIEW_MIRROR",
        true,
        "descriptor view mirror fast path",
    )
}

pub fn set_opt_view_mirror(on: bool) {
    OPT_VIEW_MIRROR.set(on);
}

#[inline]
pub fn opt_list_reuse() -> bool {
    OPT_LIST_REUSE.get("LARP_OPT_LIST_REUSE", true, "command-list reset/recycle fast path")
}

pub fn set_opt_list_reuse(on: bool) {
    OPT_LIST_REUSE.set(on);
}

#[inline]
pub fn opt_release_held() -> bool {
    OPT_RELEASE_HELD.get(
        "LARP_OPT_RELEASE_HELD",
        true,
        "non-blocking release_held + bounded COM reaper",
    )
}

pub fn set_opt_release_held(on: bool) {
    OPT_RELEASE_HELD.set(on);
}

#[inline]
pub fn texture_at_cache() -> bool {
    TEXTURE_AT_CACHE.get(
        "LARP_TEXTURE_AT_CACHE",
        false,
        "per-thread texture_at cache",
    )
}

pub fn set_texture_at_cache(on: bool) {
    TEXTURE_AT_CACHE.set(on);
}

#[inline]
pub fn copy_memo() -> bool {
    COPY_MEMO.get("LARP_COPY_MEMO", false, "per-list weak shadow copy memo")
}

pub fn set_copy_memo(on: bool) {
    COPY_MEMO.set(on);
}

#[inline]
pub fn reflex_sleep() -> bool {
    REFLEX_SLEEP.get("LARP_REFLEX_SLEEP", true, "Reflex pre-tick CPU sleep")
}

pub fn set_reflex_sleep(on: bool) {
    REFLEX_SLEEP.set(on);
}

#[inline]
pub(crate) fn opt_skip_untouched_lists() -> bool {
    OPT_SKIP_UNTOUCHED_LISTS.get(
        "LARP_OPT_SKIP_UNTOUCHED_LISTS",
        true,
        "skip submitting untouched title command lists",
    )
}

#[cfg(test)]
mod tests {
    use super::{LiveFlag, parse_flag};
    use std::ffi::OsStr;

    #[test]
    fn unset_or_other_values_leave_the_optimization_on() {
        assert!(parse_flag(None, true));
        assert!(parse_flag(Some(OsStr::new("1")), true));
        assert!(parse_flag(Some(OsStr::new("on")), true));
        assert!(parse_flag(Some(OsStr::new("")), true));
    }

    #[test]
    fn zero_or_off_turn_it_off_even_with_spaces() {
        for v in ["0", "off", "OFF", "Off", "0 ", " 0", "off ", "\t0\r\n", "false", "no"] {
            assert!(
                !parse_flag(Some(OsStr::new(v)), true),
                "{v:?} should turn the flag off"
            );
        }
    }

    #[test]
    fn default_off_requires_explicit_truthy_value() {
        assert!(!parse_flag(None, false));
        assert!(!parse_flag(Some(OsStr::new("0")), false));
        assert!(!parse_flag(Some(OsStr::new("off")), false));
        assert!(!parse_flag(Some(OsStr::new("")), false));
        for v in ["1", "on", "ON", "true", "YES", " 1 "] {
            assert!(parse_flag(Some(OsStr::new(v)), false), "{v:?} should enable");
        }
    }

    #[test]
    fn live_flag_supports_live_toggle_and_preinit_set() {
        let f = LiveFlag::new();
        assert!(f.get("LARP_NONEXISTENT_FLAG_TEST_1", true, "test1"));
        f.set(false);
        assert!(!f.get("LARP_NONEXISTENT_FLAG_TEST_1", true, "test1"));
        f.set(true);
        assert!(f.get("LARP_NONEXISTENT_FLAG_TEST_1", true, "test1"));

        let f2 = LiveFlag::new();
        f2.set(true);
        assert!(f2.get("LARP_NONEXISTENT_FLAG_TEST_2", false, "test2"));
    }
}
