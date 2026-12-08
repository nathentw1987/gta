//! HDR10 presentation (`LARP_HDR=1`): queries the host display's HDR luminance
//! via `IDXGIOutput6::GetDesc1` for `XDisplayTryEnableHdrMode` and configures
//! the swap chain color space (`DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020`).
//!
//! Ported from Darner (`host/hdr.rs`, GPL-3.0-or-later).

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020, DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709,
    DXGI_FORMAT, DXGI_FORMAT_R10G10B10A2_UNORM,
};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, DXGI_OUTPUT_DESC1, IDXGIFactory1, IDXGIOutput6, IDXGISwapChain3,
};
use windows::core::Interface;

static HDR_ACTIVE: AtomicBool = AtomicBool::new(false);

/// Whether HDR10 output was opted in via `LARP_HDR=1`.
pub fn hdr_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        std::env::var("LARP_HDR").is_ok_and(|v| asked_on(&v))
            || std::env::var("DARNER_HDR").is_ok_and(|v| asked_on(&v))
    })
}

/// Whether a `LARP_HDR` value asks for HDR10: `1`, the spaces around it
/// left out (a cmd line's `set LARP_HDR=1 && ...` leaves `1 `, which kept
/// HDR off with nothing said), as `LARP_HDR_PAPER_WHITE` is read.
fn asked_on(value: &str) -> bool {
    value.trim() == "1"
}

#[cfg(test)]
mod tests {
    use super::{OutputCandidate, asked_on, is_primary_rect, pick_output};

    #[test]
    fn hdr_is_asked_for_by_1_with_spaces_around_it() {
        // `set LARP_HDR=1 && larp.exe ...` in cmd leaves `1 `.
        for v in ["1", "1 ", " 1", "\t1\r\n"] {
            assert!(asked_on(v), "{v:?} asks for HDR");
        }
        for v in ["", "0", " 0 ", "10", "on"] {
            assert!(!asked_on(v), "{v:?} does not");
        }
    }

    fn out(attached: bool, primary: bool, hdr: bool) -> OutputCandidate {
        OutputCandidate {
            attached,
            primary,
            hdr,
        }
    }

    #[test]
    fn pick_output_prefers_attached_primary_hdr_then_any_hdr_then_attached_sdr() {
        // Only the second display (e.g. second monitor or another adapter) is in HDR10.
        assert_eq!(
            pick_output(&[out(true, true, false), out(true, false, true)]),
            Some(1)
        );

        // Both displays are in HDR10, and the primary monitor is second: pick primary
        // so its peak luminance is reported rather than a secondary display's.
        assert_eq!(
            pick_output(&[out(true, false, true), out(true, true, true)]),
            Some(1)
        );

        // An attached HDR10 display beats a detached output reporting HDR10.
        assert_eq!(
            pick_output(&[out(false, false, true), out(true, false, true)]),
            Some(1)
        );

        // Ties keep the earliest enumerated output.
        assert_eq!(
            pick_output(&[out(true, false, true), out(true, false, true)]),
            Some(0)
        );

        // No display in HDR10: prefer the attached primary SDR display so the caller
        // logs "not in HDR mode" for the primary screen instead of "could not query".
        assert_eq!(
            pick_output(&[
                out(false, false, false),
                out(true, false, false),
                out(true, true, false),
            ]),
            Some(2),
        );

        // Defensive fallback: a driver/Wine stub reporting HDR10 without AttachedToDesktop.
        assert_eq!(pick_output(&[out(false, false, true)]), Some(0));

        // No outputs at all: nothing to query.
        assert_eq!(pick_output(&[]), None);
    }

    #[test]
    fn primary_rect_requires_origin_and_positive_extent() {
        assert!(is_primary_rect(0, 0, 2560, 1440));
        // Zero-initialized/empty rects must not count as the primary monitor.
        assert!(!is_primary_rect(0, 0, 0, 0));
        assert!(!is_primary_rect(0, 0, 2560, 0));
        // Offset secondary monitors are not primary.
        assert!(!is_primary_rect(2560, 0, 5120, 1440));
        assert!(!is_primary_rect(-1920, 0, 0, 1080));
    }
}

/// Whether the swap chain is currently presenting in HDR10 (PQ / BT.2020).
pub fn hdr_active() -> bool {
    HDR_ACTIVE.load(Ordering::Relaxed)
}

/// SDR UI paper white brightness in nits on an HDR10 output (`LARP_HDR_PAPER_WHITE`, 80..=500, default 150).
pub fn paper_white() -> f32 {
    static NITS: OnceLock<f32> = OnceLock::new();
    *NITS.get_or_init(|| {
        std::env::var("LARP_HDR_PAPER_WHITE")
            .or_else(|_| std::env::var("DARNER_HDR_PAPER_WHITE"))
            .ok()
            .and_then(|s| s.trim().parse::<f32>().ok())
            .filter(|v| v.is_finite())
            .unwrap_or(150.0)
            .clamp(80.0, 500.0)
    })
}

/// Returns whether a Win32 desktop coordinate rectangle corresponds to the
/// primary monitor (origin at `(0, 0)` with non-empty extent).
fn is_primary_rect(left: i32, top: i32, right: i32, bottom: i32) -> bool {
    left == 0 && top == 0 && right > 0 && bottom > 0
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct OutputCandidate {
    attached: bool,
    primary: bool,
    hdr: bool,
}

impl OutputCandidate {
    fn from_desc(desc: &DXGI_OUTPUT_DESC1) -> Self {
        let attached = desc.AttachedToDesktop.as_bool();
        let r = desc.DesktopCoordinates;
        Self {
            attached,
            primary: attached && is_primary_rect(r.left, r.top, r.right, r.bottom),
            hdr: desc.ColorSpace == DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020,
        }
    }

    fn rank(self) -> (bool, bool, bool) {
        (self.hdr, self.attached, self.primary)
    }
}

/// Picks the best DXGI output candidate:
/// 1. Attached primary monitor currently in HDR10 mode
/// 2. Any other attached output currently in HDR10 mode
/// 3. Any output reporting HDR10 mode (defensive fallback for virtual/Wine drivers)
/// 4. Attached primary SDR output, then any attached SDR output, then any output
///    (so callers still log "not in HDR mode" instead of "could not query").
///
/// Ties keep the earliest enumerated output.
fn pick_output(candidates: &[OutputCandidate]) -> Option<usize> {
    let mut best: Option<(usize, (bool, bool, bool))> = None;
    for (idx, candidate) in candidates.iter().enumerate() {
        let rank = candidate.rank();
        if best.is_none_or(|(_, best_rank)| rank > best_rank) {
            best = Some((idx, rank));
        }
    }
    best.map(|(idx, _)| idx)
}

fn output_name(desc: &DXGI_OUTPUT_DESC1) -> String {
    let end = desc
        .DeviceName
        .iter()
        .position(|&c| c == 0)
        .unwrap_or(desc.DeviceName.len());
    String::from_utf16_lossy(&desc.DeviceName[..end])
}

fn output_desc() -> Option<DXGI_OUTPUT_DESC1> {
    // SAFETY: `CreateDXGIFactory1` returns a newly created COM factory;
    // `EnumAdapters1` and `EnumOutputs` terminate with `DXGI_ERROR_NOT_FOUND`;
    // `IDXGIOutput6::GetDesc1` writes into a stack-allocated `DXGI_OUTPUT_DESC1`.
    let descs = unsafe {
        let factory: IDXGIFactory1 = CreateDXGIFactory1().ok()?;
        // Enumerate every output across every DXGI adapter: adapter 0 may have
        // no attached outputs (multi-GPU, passthrough VM with the display on
        // another card, or an iGPU enumerated before the dGPU), and on
        // multi-monitor setups the HDR10 display may not be output 0.
        let mut descs = Vec::new();
        for adapter_idx in 0.. {
            let Ok(adapter) = factory.EnumAdapters1(adapter_idx) else {
                break;
            };
            for output_idx in 0.. {
                let Ok(output) = adapter.EnumOutputs(output_idx) else {
                    break;
                };
                if let Some(desc) = output
                    .cast::<IDXGIOutput6>()
                    .ok()
                    .and_then(|o6| o6.GetDesc1().ok())
                {
                    descs.push(desc);
                }
            }
        }
        descs
    };
    let candidates: Vec<OutputCandidate> = descs.iter().map(OutputCandidate::from_desc).collect();
    pick_output(&candidates).map(|idx| descs[idx])
}

/// Host display HDR luminance `[min, max, max_full_frame]` in nits when
/// `LARP_HDR=1` and the Windows display is in HDR mode.
pub fn display_info() -> Option<[f32; 3]> {
    static INFO: OnceLock<Option<[f32; 3]>> = OnceLock::new();
    *INFO.get_or_init(|| {
        if !hdr_enabled() {
            return None;
        }
        let Some(d) = output_desc() else {
            tracing::warn!("HDR: could not query DXGI output; falling back to SDR");
            return None;
        };
        let name = output_name(&d);
        tracing::info!(
            output = %name,
            attached = d.AttachedToDesktop.as_bool(),
            color_space = d.ColorSpace.0,
            min_nits = d.MinLuminance,
            max_nits = d.MaxLuminance,
            max_full_nits = d.MaxFullFrameLuminance,
            "HDR display output queried via DXGI"
        );
        if d.ColorSpace != DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020 {
            tracing::warn!(
                output = %name,
                color_space = d.ColorSpace.0,
                "HDR: Windows display is not in HDR mode; falling back to SDR"
            );
            return None;
        }
        let override_max = std::env::var("LARP_HDR_MAX_NITS")
            .or_else(|_| std::env::var("DARNER_HDR_MAX_NITS"))
            .ok()
            .and_then(|v| v.trim().parse::<f32>().ok())
            .map(|n| n.clamp(200.0, 10_000.0));
        let min = if d.MinLuminance > 0.0 && d.MinLuminance.is_finite() {
            d.MinLuminance
        } else {
            0.001
        };
        let mut max = if d.MaxLuminance > 100.0 && d.MaxLuminance.is_finite() {
            d.MaxLuminance
        } else {
            1000.0
        };
        let mut max_full = if d.MaxFullFrameLuminance > 100.0 && d.MaxFullFrameLuminance.is_finite() {
            d.MaxFullFrameLuminance
        } else {
            max
        };
        if let Some(m) = override_max {
            max = m;
            max_full = max_full.min(m);
        }
        Some([min, max, max_full])
    })
}

/// Configures the swap chain color space for HDR10 when `LARP_HDR=1` is active
/// and the back buffer is 10-bit (`DXGI_FORMAT_R10G10B10A2_UNORM`).
pub(crate) fn apply_swap_chain(swap_chain: &IDXGISwapChain3, format: DXGI_FORMAT) {
    let want_hdr = display_info().is_some() && format == DXGI_FORMAT_R10G10B10A2_UNORM;
    let cs = if want_hdr {
        DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020
    } else {
        DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709
    };
    let ok = unsafe { swap_chain.SetColorSpace1(cs) }.is_ok();
    HDR_ACTIVE.store(want_hdr && ok, Ordering::Relaxed);
    if want_hdr {
        if ok {
            tracing::info!("swap chain: HDR10 (DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020) active");
        } else {
            tracing::warn!("swap chain: SetColorSpace1(HDR10) failed; presenting SDR");
        }
    }
}
