//! The virtual HUD's stage and per-present UI state, and the experimental
//! minimap placement and scale, applied before HUD composition.
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, Ordering};
use std::sync::OnceLock;

static EDGES: AtomicBool = AtomicBool::new(false);
static SCALE: AtomicU32 = AtomicU32::new(1.0f32.to_bits());
static LIVE: AtomicBool = AtomicBool::new(false);
static ACTIVE_STAGE: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum HudState {
    #[default]
    OtherMenu,
    Gameplay,
    Pause,
    Startup,
    Loading,
    Video,
    Map,
}

#[derive(Clone, Copy, Default)]
pub(crate) struct Frame {
    pub state: HudState,
    pub canvas: Option<(u32, u32)>,
    pub centered: bool,
}

static PROBE: OnceLock<fn() -> HudState> = OnceLock::new();
static FRAME: AtomicU8 = AtomicU8::new(HudState::OtherMenu as u8);
static MOVIE_UNTIL: AtomicU64 = AtomicU64::new(0);
static INTRO_UNTIL: AtomicU64 = AtomicU64::new(0);
static MAP_UNTIL: AtomicU64 = AtomicU64::new(0);

pub fn set_state_probe(probe: fn() -> HudState) {
    if PROBE.set(probe).is_err() {
        tracing::warn!("virtual HUD: a second UI state probe was refused; the first stays");
    }
}

pub fn note_movie() {
    if PROBE.get().is_some() {
        MOVIE_UNTIL.fetch_max(crate::queue::presented().saturating_add(4), Ordering::Relaxed);
    }
}

pub fn note_map_cursor() {
    MAP_UNTIL.fetch_max(crate::queue::presented().saturating_add(2), Ordering::Relaxed);
}

pub fn note_intro() {
    let frame = crate::queue::presented();
    let previous = INTRO_UNTIL.fetch_max(frame.saturating_add(4), Ordering::Relaxed);
    #[cfg(feature = "diagnostics")]
    if previous == 0 || previous < frame {
        tracing::debug!(frame, "virtual HUD intro playback detected");
    }
    #[cfg(not(feature = "diagnostics"))]
    let _ = previous;
}

pub(crate) fn sample_hud(frame: u64) {
    if let Some(probe) = PROBE.get() {
        let state = presented_state(
            probe(),
            frame,
            MOVIE_UNTIL.load(Ordering::Relaxed),
            INTRO_UNTIL.load(Ordering::Relaxed),
            MAP_UNTIL.load(Ordering::Relaxed),
        );
        #[cfg(feature = "diagnostics")]
        if FRAME.load(Ordering::Relaxed) != state as u8 {
            tracing::debug!(frame, ?state, "virtual HUD state changed");
        }
        FRAME.store(state as u8, Ordering::Relaxed);
    }
}

fn presented_state(state: HudState, frame: u64, movie_until: u64, intro_until: u64, map_until: u64) -> HudState {
    match state {
        _ if intro_until != 0 && frame <= intro_until => HudState::Video,
        HudState::Startup if movie_until != 0 && frame <= movie_until => HudState::Video,
        HudState::Pause if map_until != 0 && frame <= map_until => HudState::Map,
        state => state,
    }
}

pub(crate) fn frame() -> Frame {
    Frame {
        state: state(),
        canvas: active_virtual_size(),
        centered: !selected_edges(),
    }
}

pub(crate) fn state() -> HudState {
    match FRAME.load(Ordering::Relaxed) {
        n if n == HudState::Gameplay as u8 => HudState::Gameplay,
        n if n == HudState::Pause as u8 => HudState::Pause,
        n if n == HudState::Startup as u8 => HudState::Startup,
        n if n == HudState::Loading as u8 => HudState::Loading,
        n if n == HudState::Video as u8 => HudState::Video,
        n if n == HudState::Map as u8 => HudState::Map,
        _ => HudState::OtherMenu,
    }
}

pub fn enable_live(stage: (u32, u32)) {
    set_active_virtual_size(stage);
    LIVE.store(true, Ordering::Release);
}

pub fn live() -> bool {
    LIVE.load(Ordering::Acquire)
}

pub fn set_active_virtual_size(stage: (u32, u32)) {
    ACTIVE_STAGE.store(u64::from(stage.0) | u64::from(stage.1) << 32, Ordering::Release);
}

pub fn active_virtual_size() -> Option<(u32, u32)> {
    let value = ACTIVE_STAGE.load(Ordering::Acquire);
    (value != 0).then_some((value as u32, (value >> 32) as u32))
}

pub fn ask_placement(value: f64) {
    EDGES.store(value == 1.0, Ordering::Relaxed);
}

pub fn ask_scale(value: f64) {
    let value = if value.is_finite() { value.clamp(0.5, 1.5) as f32 } else { 1.0 };
    SCALE.store(value.to_bits(), Ordering::Relaxed);
}

/// Whether the virtual HUD is wanted for the run: on unless
/// `LARP_EXPERIMENTAL_VIRTUAL_HUD` is an off word. It applies only once
/// installed ([`active_virtual_size`]).
pub fn virtual_hud() -> bool {
    static VIRTUAL: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *VIRTUAL.get_or_init(|| larp_core::switch::on_by_default("LARP_EXPERIMENTAL_VIRTUAL_HUD"))
}

pub(crate) fn active() -> bool {
    active_virtual_size().is_none()
        && larp_core::NATIVE_OUTPUT.get().is_some()
        && (EDGES.load(Ordering::Relaxed) || f32::from_bits(SCALE.load(Ordering::Relaxed)) != 1.0)
}

/// Virtual dimensions used for layout. A larger virtual surface makes the
/// authored UI proportionally smaller when the title maps it to the output.
/// The centered mode uses the 16:9 authored stage, while the edge mode
/// spans the actual output aspect ratio.
pub(crate) fn virtual_size(output: (u32, u32), edges: bool, scale: f32) -> Option<(u32, u32)> {
    let (width, height) = output;
    if width == 0 || height == 0 || !scale.is_finite() || !(0.5..=1.5).contains(&scale) {
        return None;
    }
    let base_height = 2160.0_f64 / f64::from(scale);
    let base_width = if edges {
        base_height * f64::from(width) / f64::from(height)
    } else {
        base_height * 16.0 / 9.0
    };
    if base_width > 16384.0 || base_height > 16384.0 {
        return None;
    }
    Some((base_width.round() as u32, base_height.round() as u32))
}

/// Whether the screen-edge layout was selected for this run.
pub fn selected_edges() -> bool {
    EDGES.load(Ordering::Relaxed)
}

/// Read the choices fixed for this run before title initialization.
pub fn selected_virtual_size(output: (u32, u32)) -> Option<(u32, u32)> {
    virtual_size(output, true, f32::from_bits(SCALE.load(Ordering::Relaxed)))
}

pub(crate) fn viewport(
    original: windows::Win32::Graphics::Direct3D12::D3D12_VIEWPORT,
    minimap: bool,
) -> Option<windows::Win32::Graphics::Direct3D12::D3D12_VIEWPORT> {
    if !active() { return None; }
    let &(width, height) = larp_core::NATIVE_OUTPUT.get()?;
    let (stage_width, stage_height) = virtual_size((width, height), false, 1.0)?;
    let ratio = (height as f32 * stage_width as f32) / (width as f32 * stage_height as f32);
    let scale = if minimap { f32::from_bits(SCALE.load(Ordering::Relaxed)) } else { 1.0 };
    let edges = minimap && EDGES.load(Ordering::Relaxed);
    virtual_size((width, height), edges, scale)?;
    let left = if edges { 0.0 } else { 1920.0 * (1.0 - ratio) };
    Some(windows::Win32::Graphics::Direct3D12::D3D12_VIEWPORT {
        TopLeftX: left,
        TopLeftY: 2160.0 * (1.0 - scale),
        Width: 3840.0 * ratio * scale,
        Height: 2160.0 * scale,
        ..original
    })
}


#[cfg(test)]
mod tests {
    use super::{HudState, presented_state, virtual_size};

    #[test]
    fn recent_video_only_marks_startup_and_leaves_composed_loading_alone() {
        assert_eq!(presented_state(HudState::Startup, 0, 0, 0, 0), HudState::Startup);
        assert_eq!(presented_state(HudState::Startup, 8, 8, 0, 0), HudState::Video);
        assert_eq!(presented_state(HudState::Startup, 9, 8, 0, 0), HudState::Startup);
        assert_eq!(presented_state(HudState::Loading, 8, 8, 0, 0), HudState::Loading);
    }

    #[test]
    fn decoded_intro_does_not_depend_on_the_startup_hud_phase() {
        assert_eq!(presented_state(HudState::OtherMenu, 8, 0, 8, 0), HudState::Video);
        assert_eq!(presented_state(HudState::OtherMenu, 9, 0, 8, 0), HudState::OtherMenu);
        assert_eq!(presented_state(HudState::Loading, 8, 0, 8, 0), HudState::Video);
        assert_eq!(presented_state(HudState::Loading, 9, 0, 8, 0), HudState::Loading);
    }

    #[test]
    fn map_cursor_signal_cannot_reclassify_gameplay_or_a_closed_map() {
        assert_eq!(presented_state(HudState::Pause, 8, 0, 0, 8), HudState::Map);
        assert_eq!(presented_state(HudState::Pause, 9, 0, 0, 8), HudState::Pause);
        assert_eq!(presented_state(HudState::Gameplay, 8, 0, 0, 8), HudState::Gameplay);
    }

    #[test]
    fn virtual_dimensions_preserve_layout_across_aspects_and_scales() {
        assert_eq!(virtual_size((3440, 1440), false, 1.0), Some((3840, 2160)));
        assert_eq!(virtual_size((3440, 1440), true, 1.0), Some((5160, 2160)));
        assert_eq!(virtual_size((3440, 1440), true, 0.75), Some((6880, 2880)));
        assert_eq!(virtual_size((5120, 1440), true, 1.0), Some((7680, 2160)));
        assert_eq!(virtual_size((2560, 1440), true, 1.0), Some((3840, 2160)));
        assert_eq!(virtual_size((0, 1440), true, 1.0), None);
        assert_eq!(virtual_size((3440, 1440), true, f32::NAN), None);
        assert_eq!(virtual_size((16384, 360), true, 0.5), None);
    }
}
