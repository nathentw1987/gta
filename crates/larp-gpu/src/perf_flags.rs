//! Environment-variable feature flags for GPU CPU-overhead optimizations.
//! Every optimization defaults to ON; set `<FLAG>=0` or `<FLAG>=off` to
//! disable it for A/B testing without rebuilding.

use std::sync::OnceLock;

#[inline]
pub(crate) fn env_bool(cell: &OnceLock<bool>, var: &str, label: &str) -> bool {
    *cell.get_or_init(|| {
        let on = flag_on(std::env::var_os(var).as_deref());
        tracing::info!(on, "perf: {label} ({var})");
        on
    })
}

/// Whether a flag's value leaves its optimization on: unset, or anything but
/// `0` / `off`. The value is trimmed first: `set LARP_OPT_COPY_BATCH=0 ` in a
/// `.cmd` keeps the space, and the switch must still turn the path off.
fn flag_on(value: Option<&std::ffi::OsStr>) -> bool {
    value
        .and_then(|v| v.to_str())
        .map(str::trim)
        .is_none_or(|v| v != "0" && !v.eq_ignore_ascii_case("off"))
}

#[inline]
pub(crate) fn fast_heap_tables() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_bool(&ON, "LARP_FAST_HEAP_TABLES", "fast heap table cache")
}

#[inline]
pub(crate) fn opt_copy_batch() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_bool(&ON, "LARP_OPT_COPY_BATCH", "copy-upload batching & coalescing")
}

#[inline]
pub(crate) fn opt_view_mirror() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_bool(&ON, "LARP_OPT_VIEW_MIRROR", "descriptor view mirror fast path")
}

#[inline]
pub(crate) fn opt_list_reuse() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_bool(&ON, "LARP_OPT_LIST_REUSE", "command-list reset/recycle fast path")
}

#[inline]
pub(crate) fn opt_release_held() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_bool(
        &ON,
        "LARP_OPT_RELEASE_HELD",
        "non-blocking release_held + bounded COM reaper",
    )
}

#[inline]
pub(crate) fn opt_skip_untouched_lists() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_bool(
        &ON,
        "LARP_OPT_SKIP_UNTOUCHED_LISTS",
        "skip submitting untouched title command lists",
    )
}

/// `LARP_UPLOAD_PRERESERVE` read: the number of heaps it asks for, and whether the value was not
/// understood (to be said once). A number is that many heaps, and one over 16 is 16 (the most the
/// flag documents); `0`, `off` and an empty value are none; only the words `on`, `true` and `yes`
/// (any case) are 6, the value the flag has always meant when it is a switch; anything else is
/// none, warned: `-1`, `1.5`, `0x6` and `abc` are not numbers of this flag, and a typo must not
/// cost 6 heaps of the user's memory.
fn parse_prereserve(v: &str) -> (usize, bool) {
    let v = v.trim();
    match v.parse::<usize>() {
        Ok(n) => (n.min(16), false),
        Err(_) if v.is_empty() || v.eq_ignore_ascii_case("off") => (0, false),
        Err(_) if ["on", "true", "yes"].iter().any(|w| v.eq_ignore_ascii_case(w)) => (6, false),
        Err(_) => (0, true),
    }
}

/// `LARP_UPLOAD_PRERESERVE=N` (off by default): N heaps, 1 to 16 (`=1` is one heap, not "on"; over
/// 16 is 16); `0` and `off` are none; the words `on`, `true` and `yes` read as 6, and so does
/// nothing else ([`parse_prereserve`]). N heaps of upload memory are made when the host starts, and
/// `put_back` never releases one while that leaves fewer than N, so no `CreateHeap` of 128 MiB (50
/// to 80 ms in the queue) falls in the middle of a scene.
#[inline]
pub(crate) fn upload_prereserve() -> usize {
    static N: OnceLock<usize> = OnceLock::new();
    *N.get_or_init(|| {
        let v = std::env::var("LARP_UPLOAD_PRERESERVE").unwrap_or_default();
        let (n, warned) = parse_prereserve(&v);
        if warned {
            tracing::warn!(
                value = %v,
                "perf: LARP_UPLOAD_PRERESERVE is not a number of heaps, `off`, or `on`/`true`/`yes`: no upload heaps are pre-reserved"
            );
        }
        n
    })
}

#[cfg(test)]
mod tests {
    use super::{flag_on, parse_prereserve};
    use std::ffi::OsStr;

    #[test]
    fn unset_or_other_values_leave_the_optimization_on() {
        assert!(flag_on(None));
        assert!(flag_on(Some(OsStr::new("1"))));
        assert!(flag_on(Some(OsStr::new("on"))));
        assert!(flag_on(Some(OsStr::new(""))));
    }

    #[test]
    fn zero_or_off_turn_it_off_even_with_spaces() {
        for v in ["0", "off", "OFF", "Off", "0 ", " 0", "off ", "\t0\r\n"] {
            assert!(
                !flag_on(Some(OsStr::new(v))),
                "{v:?} should turn the flag off"
            );
        }
    }

    #[test]
    fn prereserve_reads_a_number_of_heaps() {
        assert_eq!(parse_prereserve(""), (0, false), "unset or empty: off");
        assert_eq!(parse_prereserve("0"), (0, false));
        assert_eq!(parse_prereserve("1"), (1, false), "one heap, not \"on\"");
        assert_eq!(parse_prereserve("6"), (6, false));
        assert_eq!(parse_prereserve("16"), (16, false));
        assert_eq!(parse_prereserve("17"), (16, false), "over 16 is 16, as documented");
        assert_eq!(parse_prereserve(" 6 "), (6, false), "trimmed like the other flags");
    }

    #[test]
    fn prereserve_reads_only_the_switch_words() {
        assert_eq!(parse_prereserve("off"), (0, false));
        assert_eq!(parse_prereserve("OFF"), (0, false));
        assert_eq!(parse_prereserve("on"), (6, false));
        assert_eq!(parse_prereserve("TRUE"), (6, false));
        assert_eq!(parse_prereserve("yes"), (6, false));
    }

    #[test]
    fn prereserve_refuses_anything_else_with_a_warning() {
        for v in ["-1", "1.5", "0x6", "abc", "trueish", "16 heaps"] {
            assert_eq!(parse_prereserve(v), (0, true), "{v:?} should be off, warned");
        }
    }
}
