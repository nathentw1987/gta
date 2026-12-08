//! Auto mode hides the stationary Windows pointer on a physical pad gesture.
//! The window thread owns the cursor. Mouse movement resumes normal Windows
//! handling, even if the controller stays connected throughout.
use std::cell::Cell;

use windows_sys::Win32::Foundation::{HWND, POINT, RECT};
use windows_sys::Win32::Graphics::Gdi::{PtInRect, ScreenToClient};
use windows_sys::Win32::UI::WindowsAndMessaging as wm;

const REFRESH: u32 = wm::WM_APP + 0x50;
type Anchor = (usize, i32, i32);

thread_local! {
    static HIDDEN_AT: Cell<Option<Anchor>> = const { Cell::new(None) };
}

fn position() -> Option<POINT> {
    let mut p = POINT::default();
    // SAFETY: valid output buffer.
    (unsafe { wm::GetCursorPos(&mut p) } != 0).then_some(p)
}

pub(super) fn queue(target: usize) {
    let hwnd = target as HWND;
    if hwnd.is_null() || unsafe { wm::GetForegroundWindow() } != hwnd {
        return;
    }
    if let Some(p) = position() {
        // SAFETY: asynchronous value-only notification to the foreground input window.
        unsafe { wm::PostMessageW(hwnd, REFRESH, p.x as usize, p.y as isize) };
    }
}

fn still_at(anchor: &Cell<Option<Anchor>>, current: Option<Anchor>) -> bool {
    if anchor.get().is_some() && anchor.get() == current {
        true
    } else {
        anchor.set(None);
        false
    }
}

pub(super) fn handle(hwnd: HWND, message: u32, wparam: usize, lparam: isize) -> bool {
    let target = hwnd as usize;
    if message == REFRESH {
        let Some(p) = position() else { return true };
        // Ignore a queued gesture if the mouse moved, focus changed, or a menu
        // opened before this window's thread got to it.
        if (p.x, p.y) != (wparam as i32, lparam as i32)
            || unsafe { wm::GetForegroundWindow() } != hwnd
            || crate::settings::is_open()
            || !super::mnk_enabled()
        {
            return true;
        }
        let under = unsafe { wm::WindowFromPoint(p) };
        if under.is_null() || (under != hwnd && unsafe { wm::IsChild(hwnd, under) } == 0) {
            return true;
        }
        // Check the actual client under the pointer without calling another
        // window's procedure. Preserve caption and resize cursors.
        let mut client = p;
        let mut bounds = RECT::default();
        // SAFETY: the queries take live window handles and writable stack values.
        if unsafe {
            wm::GetClientRect(under, &mut bounds) != 0
                && ScreenToClient(under, &mut client) != 0
                && PtInRect(&bounds, client) != 0
        } {
            HIDDEN_AT.set(Some((target, p.x, p.y)));
            unsafe { wm::SetCursor(std::ptr::null_mut()) };
        }
        return true;
    }

    if HIDDEN_AT.get().is_none_or(|(owner, _, _)| owner != target) {
        return false;
    }
    match message {
        wm::WM_SETCURSOR | wm::WM_MOUSEMOVE => {
            let current = position().map(|p| (target, p.x, p.y));
            let stationary = HIDDEN_AT.with(|anchor| still_at(anchor, current));
            if stationary
                && message == wm::WM_SETCURSOR
                && lparam as u16 == wm::HTCLIENT as u16
                && unsafe { wm::GetForegroundWindow() } == hwnd
                && !crate::settings::is_open()
            {
                unsafe { wm::SetCursor(std::ptr::null_mut()) };
                return true;
            }
        }
        wm::WM_ACTIVATE if wparam & 0xffff == wm::WA_INACTIVE as usize => HIDDEN_AT.set(None),
        wm::WM_KILLFOCUS
        | wm::WM_DESTROY
        | wm::WM_NCDESTROY
        | wm::WM_LBUTTONDOWN
        | wm::WM_RBUTTONDOWN
        | wm::WM_MBUTTONDOWN
        | wm::WM_XBUTTONDOWN
        | wm::WM_MOUSEWHEEL
        | wm::WM_KEYDOWN
        | wm::WM_SYSKEYDOWN => HIDDEN_AT.set(None),
        _ => {}
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stationary_refresh_keeps_the_cursor_hidden_until_the_mouse_moves() {
        let start = Some((1, -125, 56));
        let anchor = Cell::new(start);
        assert!(still_at(&anchor, start));
        assert!(still_at(&anchor, start));
        assert!(!still_at(&anchor, Some((1, -124, 56))));
        assert!(!still_at(&anchor, start));
        anchor.set(start);
        assert!(!still_at(&anchor, None));
    }
}
