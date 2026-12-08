//! Keeps the display awake only while the presentation window is foreground.
//!
//! Uses `SetThreadExecutionState(ES_CONTINUOUS | ES_DISPLAY_REQUIRED)` on the
//! window-owning thread (via [`crate::alt_enter`]), scoped to the presentation
//! HWND — not every window of the process. Cleared on focus loss, minimize,
//! hide (`WM_SHOWWINDOW`), and destroy. No timer or polling loop.

use std::cell::Cell;

use windows::Win32::Foundation::HWND;
use windows::Win32::System::Power::{ES_CONTINUOUS, ES_DISPLAY_REQUIRED, SetThreadExecutionState};
use windows::Win32::UI::WindowsAndMessaging::{
    GetForegroundWindow, IsIconic, IsWindowVisible, SIZE_MINIMIZED, WA_INACTIVE, WM_ACTIVATE,
    WM_DESTROY, WM_NCDESTROY, WM_SHOWWINDOW, WM_SIZE,
};

/// Posted when the presentation HWND is first known so the window thread can
/// apply the display request (the render thread must not own that state).
pub(crate) const WM_APP_DISPLAY_AWAKE: u32 = 0x8000 + 0x4E;

thread_local! {
    /// Per-thread: `SetThreadExecutionState` requests belong to the calling thread.
    static DISPLAY_REQUIRED: Cell<bool> = const { Cell::new(false) };
}

/// Pure policy: require the display only for the shown, visible, foreground,
/// non-minimized presentation window.
pub(crate) fn want_display_required(
    shown: bool,
    foreground: bool,
    minimized: bool,
    visible: bool,
) -> bool {
    shown && foreground && !minimized && visible
}

/// Maps a window message to the desired display-required state for the
/// presentation HWND. `None` means this message does not change the request.
///
/// Inputs other than `message`/`wparam` are already-resolved window facts so
/// tests can cover transitions without a live desktop.
pub(crate) fn display_state(
    message: u32,
    wparam: usize,
    shown: bool,
    foreground: bool,
    minimized: bool,
    visible: bool,
) -> Option<bool> {
    if !shown {
        return None;
    }
    match message {
        WM_APP_DISPLAY_AWAKE => Some(want_display_required(true, foreground, minimized, visible)),
        WM_ACTIVATE => {
            let active = (wparam & 0xFFFF) != WA_INACTIVE as usize;
            Some(want_display_required(true, active, minimized, visible))
        }
        WM_SIZE => {
            if wparam as u32 == SIZE_MINIMIZED {
                Some(false)
            } else {
                Some(want_display_required(true, foreground, false, visible))
            }
        }
        WM_SHOWWINDOW => {
            // wParam FALSE: hidden without necessarily becoming iconic / inactive.
            if wparam == 0 {
                Some(false)
            } else {
                Some(want_display_required(true, foreground, minimized, true))
            }
        }
        WM_DESTROY | WM_NCDESTROY => Some(false),
        _ => None,
    }
}

fn apply(want: bool) {
    DISPLAY_REQUIRED.with(|state| {
        if state.get() == want {
            return;
        }
        let flags = if want {
            ES_CONTINUOUS | ES_DISPLAY_REQUIRED
        } else {
            ES_CONTINUOUS
        };
        // SAFETY: documented flags for this thread's display-only request.
        let previous = unsafe { SetThreadExecutionState(flags) };
        if previous.0 == 0 {
            tracing::warn!("display power request could not be updated");
            return;
        }
        state.set(want);
        tracing::info!(display_required = want, "display power: presentation window keep-awake updated");
    });
}

/// Clears any display request held by the current thread (fallback window
/// `pump()` exit, or process teardown on that thread).
pub(crate) fn clear_for_thread() {
    apply(false);
}

fn window_facts(hwnd: HWND) -> (bool, bool, bool) {
    // SAFETY: inspects the desktop state for our presentation HWND.
    let foreground = unsafe { GetForegroundWindow() } == hwnd;
    let minimized = unsafe { IsIconic(hwnd) }.as_bool();
    let visible = unsafe { IsWindowVisible(hwnd) }.as_bool();
    (foreground, minimized, visible)
}

/// Called from the shared window message path for every message. Only the
/// presentation HWND ([`shown_in`]) can turn the display request on.
pub(crate) fn on_window_message(
    hwnd: *mut std::ffi::c_void,
    message: u32,
    wparam: usize,
    shown_in: usize,
) {
    if shown_in == 0 || hwnd as usize != shown_in {
        return;
    }
    let hwnd = HWND(hwnd);
    let (foreground, minimized, visible) = window_facts(hwnd);
    if let Some(want) = display_state(message, wparam, true, foreground, minimized, visible) {
        apply(want);
    }
}

#[cfg(test)]
mod tests {
    use super::{display_state, want_display_required, WM_APP_DISPLAY_AWAKE};
    use windows::Win32::UI::WindowsAndMessaging::{
        SIZE_MINIMIZED, WA_ACTIVE, WA_CLICKACTIVE, WA_INACTIVE, WM_ACTIVATE, WM_DESTROY,
        WM_NCDESTROY, WM_SHOWWINDOW, WM_SIZE,
    };

    #[test]
    fn display_request_needs_shown_foreground_visible_and_not_minimized() {
        assert!(want_display_required(true, true, false, true));
        assert!(!want_display_required(true, true, true, true));
        assert!(!want_display_required(true, false, false, true));
        assert!(!want_display_required(false, true, false, true));
        assert!(!want_display_required(true, true, false, false));
    }

    #[test]
    fn message_transitions_drive_display_request() {
        // message, wparam, shown, foreground, minimized, visible -> expected
        let cases: &[(u32, usize, bool, bool, bool, bool, Option<bool>)] = &[
            // WM_ACTIVATE: WA_ACTIVE / WA_CLICKACTIVE restore; WA_INACTIVE clears.
            (WM_ACTIVATE, WA_ACTIVE as usize, true, false, false, true, Some(true)),
            (WM_ACTIVATE, WA_CLICKACTIVE as usize, true, false, false, true, Some(true)),
            (WM_ACTIVATE, WA_INACTIVE as usize, true, true, false, true, Some(false)),
            (WM_ACTIVATE, WA_ACTIVE as usize, true, false, true, true, Some(false)),
            (WM_ACTIVATE, WA_ACTIVE as usize, false, true, false, true, None),
            // WM_SIZE: minimize clears; restore re-evaluates foreground.
            (WM_SIZE, SIZE_MINIMIZED as usize, true, true, false, true, Some(false)),
            (WM_SIZE, 0, true, true, false, true, Some(true)),
            (WM_SIZE, 0, true, false, false, true, Some(false)),
            // WM_SHOWWINDOW: hide clears even when still "foreground"/not iconic.
            (WM_SHOWWINDOW, 0, true, true, false, true, Some(false)),
            (WM_SHOWWINDOW, 1, true, true, false, false, Some(true)),
            (WM_SHOWWINDOW, 1, true, false, false, false, Some(false)),
            // Sync / destroy.
            (WM_APP_DISPLAY_AWAKE, 0, true, true, false, true, Some(true)),
            (WM_APP_DISPLAY_AWAKE, 0, true, true, false, false, Some(false)),
            (WM_DESTROY, 0, true, true, false, true, Some(false)),
            (WM_NCDESTROY, 0, true, true, false, true, Some(false)),
            // Unrelated message: no change.
            (0x000F, 0, true, true, false, true, None),
        ];
        for (i, &(message, wparam, shown, foreground, minimized, visible, expected)) in
            cases.iter().enumerate()
        {
            assert_eq!(
                display_state(message, wparam, shown, foreground, minimized, visible),
                expected,
                "case {i}: message={message:#x} wparam={wparam}"
            );
        }
    }
}
