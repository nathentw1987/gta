//! One tracing setup for every binary.
//!
//! Filter with `LARP_LOG` (falls back to `RUST_LOG`), e.g.
//! `LARP_LOG=larp_loader=trace,info`. A plain release build logs info
//! and above whatever the filter asks for; a build with the `diagnostics`
//! feature can log every level and by default logs the layer's own debug
//! lines too.
//!
//! # Levels
//!
//! - `error`: something failed and has consequences the layer cannot
//!   cover (the device is removed, a call with no fallback fails).
//! - `warn`: something went wrong or is not supported and the layer fell
//!   back in a way that may show (a feature refused, a file missing, a view
//!   left null). Once per kind, with a count if it repeats; never for an
//!   expected event.
//! - `info`, what a release build shows: what is running (build, console,
//!   title, device, the settings and switches in effect, the upscaler),
//!   milestones (the world is running, the title exited), and the periodic
//!   frame line with the presents' timing. A few dozen lines at the start,
//!   then a few lines each report.
//! - `debug`, what a diagnostics build shows: the periodic reports of
//!   counters, once-per-kind notes, the debugging switches' states, and
//!   events that come at most a few hundred times a run.
//! - `trace`: one line per object, call or frame beyond that; shown only
//!   when `LARP_LOG` asks for it.
//!
//! # Form
//!
//! - A message starts with its subject and a colon (`copy queue: ...`,
//!   `pipelines: ...`): the thing it is about, in plain words, not the
//!   module, which the target already names.
//! - Then what happened, in plain words. A report says what it counts and
//!   over what (`per frame`, `since the last line`).
//! - Every number has a label and a unit (`sent 12.3 MB/frame`,
//!   `waited 0.4 ms`); identifiers are fields (`hash=...`).
//! - No history and no commentary: no "as before", run names, or why the
//!   code is as it is. That is for comments.
//! - A count that shows a wrong premise when it is not 0 says `expected 0`.
//! - A long report continues on lines indented two spaces; no line much
//!   past 200 characters.

use tracing_subscriber::EnvFilter;
use tracing_subscriber::filter::LevelFilter;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;

/// The most verbose level this build can log.
const CAP: LevelFilter = if cfg!(feature = "diagnostics") {
    LevelFilter::TRACE
} else {
    LevelFilter::INFO
};

/// The filter without `LARP_LOG`: info, and in a diagnostics build the
/// debug lines of the layer's own crates (every target starting `larp`).
const DEFAULT: &str = if cfg!(feature = "diagnostics") {
    "info,larp=debug"
} else {
    "info"
};

/// Parse the raw filter value. Returns the filter to install (the default
/// when `raw` is absent or fails to parse) and the raw value when it failed
/// to parse, so the caller can warn about it.
fn filter_from(raw: Option<&str>) -> (EnvFilter, Option<&str>) {
    match raw {
        None => (EnvFilter::new(DEFAULT), None),
        Some(v) => match EnvFilter::try_new(v) {
            Ok(filter) => (filter, None),
            Err(_) => (EnvFilter::new(DEFAULT), Some(v)),
        },
    }
}

pub fn init() {
    let raw = std::env::var("LARP_LOG")
        .or_else(|_| std::env::var("RUST_LOG"))
        .ok();
    let (filter, failed) = filter_from(raw.as_deref());
    if let Some(v) = failed {
        eprintln!("larp: LARP_LOG/RUST_LOG value {v:?} could not be parsed; using the default filter");
    }
    let _ = tracing_subscriber::registry()
        .with(CAP)
        .with(filter)
        .with(
            tracing_subscriber::fmt::layer()
                .with_target(true)
                .with_writer(std::io::stderr),
        )
        .try_init();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn absent_filter_installs_default_without_warning() {
        let (filter, warned) = filter_from(None);
        assert!(warned.is_none(), "absent input must not warn");
        // The installed filter still matches the default's directives.
        for directive in DEFAULT.split(',') {
            assert!(filter.to_string().contains(directive));
        }
    }

    #[test]
    fn valid_filter_installs_without_warning() {
        let (filter, warned) = filter_from(Some("info"));
        assert!(warned.is_none(), "a valid filter must not warn");
        assert_eq!(filter.to_string(), "info");
    }

    #[test]
    fn invalid_filter_warns_and_falls_back_to_default() {
        let raw = "larp_gpu=trac";
        let (filter, warned) = filter_from(Some(raw));
        assert_eq!(
            warned,
            Some(raw),
            "an unparseable filter must be reported so init() can warn"
        );
        // Fallback keeps the default's directives, not the bad value.
        assert!(filter.to_string().contains("info"));
        assert!(!filter.to_string().contains("trac"));
    }
}
