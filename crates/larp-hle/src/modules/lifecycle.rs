//! The title's life cycle. A console title is never told it is closing:
//! quitting it or launching a new game first suspends it (its suspend
//! routines run, and it has a second to save) and then ends the process.
//! Closing the title's window does the same here; a new launch then starts
//! `larp` again, which waits for this process to be gone.
#![allow(non_snake_case)]
#![allow(clippy::not_unsafe_ptr_arg_deref)]
#![allow(clippy::too_many_arguments)]

use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Condvar, LazyLock, Mutex};
use std::thread::ThreadId;
use std::time::Duration;

use windows_sys::Win32::Foundation::{
    GetLastError, HINSTANCE, HWND, LPARAM, LRESULT, RECT, SetLastError, WPARAM,
};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, TerminateProcess};
use windows_sys::Win32::UI::WindowsAndMessaging::{self as wm, HMENU};
use windows_sys::core::{PCSTR, PCWSTR};

use crate::{HleModule, hle_export};

type Routine = extern "system" fn(quiesced: u8, context: *mut c_void);

// Port of VIctory's constrained-before-quiesced delivery. A desktop host
// does not deliver the constrained notification on a title window close.
type Registration = (usize, Routine, usize);
struct Subscribers {
    entries: Vec<Registration>,
    running: Vec<(usize, ThreadId)>,
}
struct Notifications {
    subscribers: Mutex<Subscribers>,
    done: Condvar,
}
impl Notifications {
    const fn new() -> Self {
        Self { subscribers: Mutex::new(Subscribers { entries: Vec::new(), running: Vec::new() }), done: Condvar::new() }
    }

    fn register(&self, routine: Option<Routine>, context: *mut c_void, out: *mut usize) -> u32 {
        let Some(routine) = routine else { return ERROR_INVALID_PARAMETER };
        if out.is_null() { return ERROR_INVALID_PARAMETER; }
        static NEXT: AtomicUsize = AtomicUsize::new(1);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let mut state = self.subscribers.lock().unwrap_or_else(|e| e.into_inner());
        // SAFETY: the title provides room for its token; publish it before the callback can run.
        unsafe { out.write(id) };
        state.entries.push((id, routine, context as usize));
        0
    }

    fn unregister(&self, id: usize) {
        let me = std::thread::current().id();
        let mut state = self.subscribers.lock().unwrap_or_else(|e| e.into_inner());
        state.entries.retain(|entry| entry.0 != id);
        while state.running.iter().any(|t| t.0 == id && t.1 != me) {
            state = self.done.wait(state).unwrap_or_else(|e| e.into_inner());
        }
    }

    fn notify(&self) {
        let ids: Vec<_> = self.subscribers.lock().unwrap_or_else(|e| e.into_inner()).entries.iter().map(|e| e.0).collect();
        let me = std::thread::current().id();
        for id in ids {
            let mut state = self.subscribers.lock().unwrap_or_else(|e| e.into_inner());
            let Some((_, routine, context)) = state.entries.iter().find(|e| e.0 == id).copied() else { continue };
            state.running.push((id, me));
            drop(state);
            routine(1, context as *mut c_void);
            let mut state = self.subscribers.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(i) = state.running.iter().rposition(|v| *v == (id, me)) { state.running.swap_remove(i); }
            drop(state);
            self.done.notify_all();
        }
    }
}

static CONSTRAINED: Notifications = Notifications::new();
static ROUTINES: Notifications = Notifications::new();

fn constrain_then_suspend(constrained: &Notifications, suspend: &Notifications) {
    constrained.notify();
    suspend.notify();
}

#[cfg(test)]
mod paint_tests {
    use super::*;
    use windows_sys::Win32::Graphics::Gdi::{GetUpdateRect, InvalidateRect, ValidateRect};
    use windows_sys::core::w;

    /// What the test procedure does with a WM_PAINT.
    #[derive(Clone, Copy)]
    enum Title {
        /// Answers it without painting (a console procedure).
        Ignores,
        /// Passes it on to the default procedure (ours, as the title's
        /// import is bound), then asks for another paint of the same area.
        PassesOnThenInvalidates,
        /// Answers it without painting, but something invalidates another
        /// area of the window meanwhile.
        IgnoresWhileInvalidated,
        /// Answers it without painting while another thread invalidates
        /// part of the very area the paint was for.
        IgnoresWhileOverlapInvalidated,
    }

    thread_local! {
        static TITLE: std::cell::Cell<Title> = const { std::cell::Cell::new(Title::Ignores) };
        /// The WM_PAINTs the test procedure was handed.
        static PAINTS: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
    }

    const ELSEWHERE: RECT = RECT {
        left: 40,
        top: 40,
        right: 50,
        bottom: 50,
    };

    /// Inside the area the overlap test's paint is for.
    const INSIDE: RECT = RECT {
        left: 2,
        top: 2,
        right: 6,
        bottom: 6,
    };

    extern "system" fn title_proc(
        hwnd: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        if message == wm::WM_PAINT {
            PAINTS.set(PAINTS.get() + 1);
            // SAFETY: our test window, on this thread.
            unsafe {
                match TITLE.get() {
                    Title::Ignores => {}
                    Title::PassesOnThenInvalidates => {
                        DefWindowProcW(hwnd, message, wparam, lparam);
                        InvalidateRect(hwnd, std::ptr::null(), 0);
                    }
                    Title::IgnoresWhileInvalidated => {
                        InvalidateRect(hwnd, &ELSEWHERE, 0);
                    }
                    Title::IgnoresWhileOverlapInvalidated => {
                        let window = hwnd as usize;
                        std::thread::spawn(move || {
                            // SAFETY: the window outlives this join.
                            InvalidateRect(window as HWND, &INSIDE, 0);
                        })
                        .join()
                        .unwrap();
                    }
                }
            }
            return 0;
        }
        // SAFETY: the system's default for everything else.
        unsafe { wm::DefWindowProcW(hwnd, message, wparam, lparam) }
    }

    /// A window of class `title_proc` behind our procedure, put there by
    /// `hook`, doing `what` with a WM_PAINT.
    fn window(what: Title) -> HWND {
        TITLE.set(what);
        // SAFETY: a window of this test's thread, destroyed by the caller.
        unsafe {
            let class = w!("larp-paint-test");
            let wc = wm::WNDCLASSW {
                lpfnWndProc: Some(title_proc),
                lpszClassName: class,
                ..std::mem::zeroed()
            };
            wm::RegisterClassW(&wc);
            let hwnd = wm::CreateWindowExW(
                // Shown (a hidden window has no update region) but off every
                // monitor, never activated and kept off the taskbar.
                wm::WS_EX_TOOLWINDOW | wm::WS_EX_NOACTIVATE,
                class,
                w!(""),
                wm::WS_POPUP | wm::WS_VISIBLE,
                -32000,
                -32000,
                64,
                64,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null(),
            );
            assert!(!hwnd.is_null());
            hook(hwnd);
            assert_eq!(
                wm::GetWindowLongPtrW(hwnd, wm::GWLP_WNDPROC),
                window_proc as *const () as isize
            );
            hwnd
        }
    }

    /// The bounds of `hwnd`'s update region, `None` with nothing pending.
    fn pending(hwnd: HWND) -> Option<(i32, i32, i32, i32)> {
        let mut r = RECT {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
        // SAFETY: our window, on this thread.
        (unsafe { GetUpdateRect(hwnd, &mut r, 0) } != 0)
            .then_some((r.left, r.top, r.right, r.bottom))
    }

    #[test]
    fn a_paint_the_title_declines_is_validated() {
        let hwnd = window(Title::Ignores);
        // SAFETY: our window, on this thread.
        unsafe {
            InvalidateRect(hwnd, std::ptr::null(), 0);
            assert!(pending(hwnd).is_some());
            wm::SendMessageW(hwnd, wm::WM_PAINT, 0, 0);
            assert_eq!(pending(hwnd), None);
            wm::DestroyWindow(hwnd);
        }
    }

    #[test]
    fn a_paint_passed_on_then_asked_for_again_stays_pending() {
        let hwnd = window(Title::PassesOnThenInvalidates);
        // SAFETY: our window, on this thread.
        unsafe {
            InvalidateRect(hwnd, std::ptr::null(), 0);
            wm::SendMessageW(hwnd, wm::WM_PAINT, 0, 0);
            // The title painted (through the default procedure) and asked
            // for the next paint: that request is not ours to clear.
            assert_eq!(pending(hwnd), Some((0, 0, 64, 64)));
            wm::DestroyWindow(hwnd);
        }
    }

    #[test]
    fn only_the_declined_area_is_validated() {
        let hwnd = window(Title::IgnoresWhileInvalidated);
        // SAFETY: our window, on this thread.
        unsafe {
            let declined = RECT {
                left: 0,
                top: 0,
                right: 10,
                bottom: 10,
            };
            InvalidateRect(hwnd, &declined, 0);
            wm::SendMessageW(hwnd, wm::WM_PAINT, 0, 0);
            // The area invalidated while the title ran is still pending.
            assert_eq!(pending(hwnd), Some((40, 40, 50, 50)));
            wm::DestroyWindow(hwnd);
        }
    }

    #[test]
    fn a_request_overlapping_the_declined_area_while_the_title_runs_stays_pending() {
        let hwnd = window(Title::IgnoresWhileOverlapInvalidated);
        // SAFETY: our window, on this thread.
        unsafe {
            let declined = RECT {
                left: 0,
                top: 0,
                right: 10,
                bottom: 10,
            };
            InvalidateRect(hwnd, &declined, 0);
            wm::SendMessageW(hwnd, wm::WM_PAINT, 0, 0);
            // Another thread asked for part of the same area while the title
            // ran: that request is still pending, the rest was validated.
            assert_eq!(pending(hwnd), Some((2, 2, 6, 6)));
            wm::DestroyWindow(hwnd);
        }
    }

    /// Delivers what this thread's queue holds for `hwnd`, as a message
    /// loop does (the system makes a WM_PAINT when nothing else is queued
    /// and the window has an update region); stops after `most` messages, so
    /// a paint that never ends shows as `most` paints instead of a hang.
    /// The WM_PAINTs the title was handed.
    fn pump(hwnd: HWND, most: u32) -> u32 {
        PAINTS.set(0);
        // SAFETY: our window's messages, on this thread.
        unsafe {
            let mut message: wm::MSG = std::mem::zeroed();
            for _ in 0..most {
                if wm::PeekMessageW(&mut message, hwnd, 0, 0, wm::PM_REMOVE) == 0 {
                    break;
                }
                wm::DispatchMessageW(&message);
            }
        }
        PAINTS.get()
    }

    #[test]
    fn the_system_s_paints_after_a_resize_a_restore_and_a_request_reach_a_declining_title_once_each() {
        let hwnd = window(Title::Ignores);
        // SAFETY: our window, on this thread.
        unsafe {
            // On a monitor, which a window off every monitor never is
            // invalidated for, but unseen: layered at alpha 0, and clicks
            // pass through it.
            let ex = wm::GetWindowLongPtrW(hwnd, wm::GWL_EXSTYLE);
            wm::SetWindowLongPtrW(hwnd, wm::GWL_EXSTYLE, ex | (wm::WS_EX_LAYERED | wm::WS_EX_TRANSPARENT) as isize);
            wm::SetLayeredWindowAttributes(hwnd, 0, 0, wm::LWA_ALPHA);
            wm::SetWindowPos(hwnd, std::ptr::null_mut(), 0, 0, 64, 64, wm::SWP_NOZORDER | wm::SWP_NOACTIVATE);
            pump(hwnd, 100);
            // Larger: the system invalidates the new area.
            wm::SetWindowPos(hwnd, std::ptr::null_mut(), 0, 0, 128, 128, wm::SWP_NOMOVE | wm::SWP_NOZORDER | wm::SWP_NOACTIVATE);
            assert_eq!(pump(hwnd, 100), 1, "after the resize");
            assert_eq!(pending(hwnd), None);
            // Hidden then shown again, as a restore does: the whole window.
            wm::ShowWindow(hwnd, wm::SW_HIDE);
            wm::ShowWindow(hwnd, wm::SW_SHOWNA);
            assert_eq!(pump(hwnd, 100), 1, "after the restore");
            assert_eq!(pending(hwnd), None);
            // A later request is delivered again, not lost.
            InvalidateRect(hwnd, &INSIDE, 0);
            assert_eq!(pump(hwnd, 100), 1, "after a new request");
            assert_eq!(pending(hwnd), None);
            wm::DestroyWindow(hwnd);
        }
    }

    #[test]
    fn nothing_pending_is_left_alone() {
        let hwnd = window(Title::Ignores);
        // SAFETY: our window, on this thread.
        unsafe {
            // Validated already: the extra WM_PAINT finds nothing to do.
            ValidateRect(hwnd, std::ptr::null());
            wm::SendMessageW(hwnd, wm::WM_PAINT, 0, 0);
            assert_eq!(pending(hwnd), None);
            // Other messages never validate a pending region.
            InvalidateRect(hwnd, std::ptr::null(), 0);
            wm::SendMessageW(hwnd, wm::WM_NULL, 0, 0);
            assert!(pending(hwnd).is_some());
            wm::DestroyWindow(hwnd);
        }
    }
}

#[cfg(test)]
mod suspend_tests {
    use super::*;

    #[test]
    fn constrain_precedes_quiesce_and_can_cancel_a_later_callback() {
        struct State { suspend: Notifications, cancel: usize, calls: Mutex<Vec<u8>> }
        extern "system" fn prepare(flag: u8, ctx: *mut c_void) {
            // SAFETY: these callbacks run on this test's thread while the state lives.
            let s = unsafe { &*ctx.cast::<State>() };
            s.calls.lock().unwrap().push(flag);
            s.suspend.unregister(s.cancel);
        }
        extern "system" fn save(flag: u8, ctx: *mut c_void) {
            // SAFETY: same caller-owned test context as `prepare`.
            unsafe { &*ctx.cast::<State>() }.calls.lock().unwrap().push(1 + flag);
        }
        let mut s = State { suspend: Notifications::new(), cancel: 0, calls: Default::default() };
        let ctx = std::ptr::from_mut(&mut s).cast();
        let constrained = Notifications::new();
        let mut id = 0;
        assert_eq!(constrained.register(Some(prepare), ctx, &mut id), 0);
        assert_eq!(s.suspend.register(Some(save), ctx, &mut s.cancel), 0);
        assert_eq!(s.suspend.register(Some(save), ctx, &mut id), 0);
        constrain_then_suspend(&constrained, &s.suspend);
        assert_eq!(*s.calls.lock().unwrap(), [1, 2]);
    }
}

/// How long the console lets suspend routines run before it ends the title.
const SUSPEND_DEADLINE: Duration = Duration::from_secs(1);

const ERROR_INVALID_PARAMETER: u32 = 87;

pub extern "system" fn RegisterAppStateChangeNotification(
    routine: Option<Routine>,
    context: *mut c_void,
    registration: *mut usize,
) -> u32 {
    ROUTINES.register(routine, context, registration)
}

pub extern "system" fn UnregisterAppStateChangeNotification(registration: usize) {
    ROUTINES.unregister(registration);
}

pub extern "system" fn RegisterAppConstrainedChangeNotification(
    routine: Option<Routine>, context: *mut c_void, registration: *mut usize,
) -> u32 {
    CONSTRAINED.register(routine, context, registration)
}

pub extern "system" fn UnregisterAppConstrainedChangeNotification(registration: usize) {
    CONSTRAINED.unregister(registration);
}

/// The window procedure each subclassed title window had before ours, keyed by
/// `hwnd as usize`. Kept in process-local storage rather than a Win32 window
/// property (`SetPropW`), because `SetPropW` allocates a global atom and fails
/// with `ERROR_NOT_ENOUGH_MEMORY` when the session's global atom table is
/// exhausted (#2155).
static TITLE_PROCS: LazyLock<Mutex<HashMap<usize, isize>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

pub extern "system" fn CreateWindowExW(
    ex_style: u32,
    class: PCWSTR,
    name: PCWSTR,
    style: u32,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    parent: HWND,
    menu: HMENU,
    instance: HINSTANCE,
    param: *const c_void,
) -> HWND {
    let (x, y, width, height) = fit(parent, x, y, width, height);
    // SAFETY: the title's own arguments, forwarded (the size fitted).
    let hwnd = unsafe {
        wm::CreateWindowExW(
            ex_style, class, name, style, x, y, width, height, parent, menu, instance, param,
        )
    };
    hook(hwnd);
    hwnd
}

/// See [`CreateWindowExW`].
pub extern "system" fn CreateWindowExA(
    ex_style: u32,
    class: PCSTR,
    name: PCSTR,
    style: u32,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    parent: HWND,
    menu: HMENU,
    instance: HINSTANCE,
    param: *const c_void,
) -> HWND {
    let (x, y, width, height) = fit(parent, x, y, width, height);
    // SAFETY: the title's own arguments, forwarded (the size fitted).
    let hwnd = unsafe {
        wm::CreateWindowExA(
            ex_style, class, name, style, x, y, width, height, parent, menu, instance, param,
        )
    };
    hook(hwnd);
    hwnd
}

/// A console title sizes its window to its render target (
/// the title: 3840x2160 on a Series X), which can exceed the host's screen.
/// A top-level window larger than the work area is shrunk to fit, keeping
/// its proportions, and centred; what it shows is scaled to it (the swap
/// chain stretches).
fn fit(parent: HWND, x: i32, y: i32, width: i32, height: i32) -> (i32, i32, i32, i32) {
    let mut area = RECT::default();
    // SAFETY: `area` receives the primary monitor's work area.
    let known =
        unsafe { wm::SystemParametersInfoW(wm::SPI_GETWORKAREA, 0, (&raw mut area).cast(), 0) };
    let fitted = fit_into(&area, width, height);
    if !parent.is_null() || known == 0 || fitted == (width, height) {
        return (x, y, width, height);
    }
    tracing::debug!(width, height, to = ?fitted, "title window: fitted to the screen");
    let (w, h) = fitted;
    let left = area.left + (area.right - area.left - w) / 2;
    let top = area.top + (area.bottom - area.top - h) / 2;
    (left, top, w, h)
}

/// `width` x `height` scaled down to fit `area`, or unchanged if it fits
/// (or is `CW_USEDEFAULT`).
fn fit_into(area: &RECT, width: i32, height: i32) -> (i32, i32) {
    let (aw, ah) = (area.right - area.left, area.bottom - area.top);
    if width <= 0 || height <= 0 || aw <= 0 || ah <= 0 || (width <= aw && height <= ah) {
        return (width, height);
    }
    let scale = f64::min(
        f64::from(aw) / f64::from(width),
        f64::from(ah) / f64::from(height),
    );
    (
        (f64::from(width) * scale) as i32,
        (f64::from(height) * scale) as i32,
    )
}

/// Puts our procedure in front of the title's.
fn hook(hwnd: HWND) {
    #[cfg(windows)]
    {
        larp_gpu::on_presenter_message(Some(super::gameinput::mouse::handle_window_message));
    }
    if hwnd.is_null() {
        return;
    }
    let ours = window_proc as *const () as isize;
    // SAFETY: a window this thread just created. The title's procedure is
    // recorded before installing `window_proc`, so every forwarded message
    // reaches it without relying on Win32 window properties (`SetPropW`).
    unsafe {
        let previous = wm::GetWindowLongPtrW(hwnd, wm::GWLP_WNDPROC);
        if previous == 0 || previous == ours {
            return;
        }
        TITLE_PROCS
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(hwnd as usize, previous);
        SetLastError(0);
        let replaced = wm::SetWindowLongPtrW(hwnd, wm::GWLP_WNDPROC, ours);
        if replaced == 0 && GetLastError() != 0 {
            TITLE_PROCS
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&(hwnd as usize));
            tracing::warn!(
                hwnd = hwnd as usize,
                error = %std::io::Error::last_os_error(),
                "title window: failed to install window procedure; leaving original intact"
            );
            return;
        }
        if replaced != 0 && replaced != previous && replaced != ours {
            TITLE_PROCS
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(hwnd as usize, replaced);
        }
    }
    super::theme::apply(hwnd);
    detach_ime(hwnd);
}

/// Detaches the Windows IME from `hwnd` so CJK input methods (MS Pinyin,
/// Sogou, etc.) never pop up candidate boxes or intercept WASD/Shift keys
/// during gameplay. Opt out with `LARP_IME_DETACH=0`.
fn detach_ime(hwnd: HWND) {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    let enabled = *ENABLED.get_or_init(|| {
        std::env::var("LARP_IME_DETACH").ok().as_deref().map(str::trim) != Some("0")
    });
    if !enabled || hwnd.is_null() {
        return;
    }
    #[link(name = "imm32")]
    unsafe extern "system" {
        fn ImmAssociateContextEx(hwnd: HWND, himc: *mut c_void, flags: u32) -> i32;
    }
    // SAFETY: `hwnd` is a valid window handle on this thread; passing a null
    // HIMC with flags=0 detaches the IME only from this window.
    unsafe {
        let _ = ImmAssociateContextEx(hwnd, std::ptr::null_mut(), 0);
    }
}

extern "system" fn window_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    // A user close (close button, Alt+F4, window or taskbar menu); a
    // console title never sees one, nor a WM_CLOSE from it.
    if message == wm::WM_SYSCOMMAND && wparam & 0xFFF0 == wm::SC_CLOSE as usize {
        end_title("window closed", Box::new(|| {}));
        return 0;
    }
    // Alt or F10 puts a window into menu mode: the system runs a modal menu
    // loop on the thread that owns the window, which is the title's. The
    // title then stops (no frames, no input) until a key ends the loop, and
    // nothing shows it, since the window has no menu bar;
    // the title aborts itself about half a minute later. A console has no window
    // menu. The mouse still opens it from the title bar.
    if message == wm::WM_SYSCOMMAND && wparam & 0xFFF0 == wm::SC_KEYMENU as usize {
        return 0;
    }
    // Alt+Enter is the layer's (a console title has no such key): the
    // window the picture is shown in becomes a borderless one over its
    // monitor, or goes back.
    if message == wm::WM_SETTINGCHANGE {
        super::theme::apply_for_setting(hwnd, lparam);
    }
    if message == wm::WM_SETFOCUS {
        detach_ime(hwnd);
    }
    if larp_gpu::alt_enter(hwnd, message, wparam, lparam) {
        return 0;
    }
    if super::gameinput::mouse::handle_window_message(hwnd, message, wparam, lparam) {
        return 0;
    }
    let title = {
        let mut procs = TITLE_PROCS.lock().unwrap_or_else(|e| e.into_inner());
        if message == wm::WM_NCDESTROY {
            procs.remove(&(hwnd as usize))
        } else {
            procs.get(&(hwnd as usize)).copied()
        }
    };
    // SAFETY: `title` is the procedure or Win32 ANSI/Unicode call-proc token
    // saved by `hook`. Fall back to `DefWindowProcW` if absent rather than
    // calling `CallWindowProcW(NULL, ...)`.
    unsafe {
        match title.filter(|&p| p != 0) {
            Some(proc) => {
                let proc = std::mem::transmute::<isize, wm::WNDPROC>(proc);
                if message == wm::WM_PAINT {
                    paint(hwnd, proc, wparam, lparam)
                } else {
                    wm::CallWindowProcW(proc, hwnd, message, wparam, lparam)
                }
            }
            None => wm::DefWindowProcW(hwnd, message, wparam, lparam),
        }
    }
}

thread_local! {
    /// Set when the title passes a `WM_PAINT` on to the system's default
    /// procedure (our [`DefWindowProcA`] / [`DefWindowProcW`]), which
    /// paints it: the title answered it. Per thread, as a window's
    /// messages are.
    static PAINT_PASSED_ON: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// The title's `DefWindowProcA` (its only way to paint: it imports no
/// `BeginPaint`, `ValidateRect` or `InvalidateRect`); notes a `WM_PAINT`
/// passed on for [`paint`].
pub extern "system" fn DefWindowProcA(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if message == wm::WM_PAINT {
        PAINT_PASSED_ON.set(true);
    }
    // SAFETY: the title's call, passed on as it is.
    unsafe { wm::DefWindowProcA(hwnd, message, wparam, lparam) }
}

/// See [`DefWindowProcA`].
pub extern "system" fn DefWindowProcW(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if message == wm::WM_PAINT {
        PAINT_PASSED_ON.set(true);
    }
    // SAFETY: the title's call, passed on as it is.
    unsafe { wm::DefWindowProcW(hwnd, message, wparam, lparam) }
}

/// A `WM_PAINT` for the title's procedure `title`. A console window
/// procedure answers it without painting and without passing it on, so
/// the update region stays pending, the system posts the same `WM_PAINT`
/// again every time the queue is empty, and a title thread that drains its
/// messages until none are left never stops (#2155). If the title neither
/// painted nor passed the message on, the region that was pending when it
/// got the message is the paint it declined. That region is validated before
/// the title's procedure runs, as `BeginPaint` does at a paint's start, so
/// whatever is invalidated while it runs (by it, another thread or the
/// system) goes into a fresh update region and stays pending, even where it
/// overlaps the one validated. A paint passed on to the default procedure
/// finds that region validated already; its `BeginPaint` has nothing left to
/// do, and the end state is the one it would have left.
///
/// # Safety
/// `hwnd` is a window of this thread and `title` its procedure.
unsafe fn paint(hwnd: HWND, title: wm::WNDPROC, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    use windows_sys::Win32::Graphics::Gdi::{
        CreateRectRgn, DeleteObject, GetUpdateRgn, NULLREGION,
    };
    // SAFETY: as the caller says.
    unsafe {
        let declined = CreateRectRgn(0, 0, 0, 0);
        let pending = !declined.is_null() && GetUpdateRgn(hwnd, declined, 0) > NULLREGION;
        if pending {
            start_paint(hwnd, declined);
        }
        let outer = PAINT_PASSED_ON.replace(false);
        let result = wm::CallWindowProcW(title, hwnd, wm::WM_PAINT, wparam, lparam);
        let passed_on = PAINT_PASSED_ON.replace(outer);
        if pending && !passed_on {
            said_declined();
        }
        if !declined.is_null() {
            DeleteObject(declined);
        }
        result
    }
}

/// Validates `region`, `hwnd`'s update region as a `WM_PAINT` for it is
/// handed to the title ([`paint`]).
fn start_paint(hwnd: HWND, region: windows_sys::Win32::Graphics::Gdi::HRGN) {
    use windows_sys::Win32::Graphics::Gdi::ValidateRgn;
    // SAFETY: a window of this thread and a region of ours.
    unsafe { ValidateRgn(hwnd, region) };
}

/// Says, once a run, that the title declined a paint ([`paint`]).
fn said_declined() {
    static SAID: AtomicBool = AtomicBool::new(false);
    if !SAID.swap(true, Ordering::Relaxed) {
        tracing::info!(
            "window: the title left a paint pending; validated it as the system's default procedure would"
        );
    }
}

/// Suspends the title as the console does when it ends it, runs `then`
/// (once), then ends the process. Returns at once; later calls do nothing.
pub(crate) fn end_title(why: &'static str, then: Box<dyn FnOnce() + Send>) {
    static ENDING: AtomicBool = AtomicBool::new(false);
    if ENDING.swap(true, Ordering::SeqCst) {
        return;
    }
    tracing::info!("title: constraining then suspending ({why})");
    // Whoever comes first (the routines or the deadline) runs `then`; the
    // other waits for it, so the process never ends halfway through.
    let then = std::sync::Arc::new(Mutex::new(Some(then)));
    let finish = move |how: &str| {
        let mut then = then.lock().unwrap_or_else(|e| e.into_inner());
        tracing::info!("title: ending ({how})");
        if let Some(then) = then.take() {
            then();
        }
        end();
    };
    let late = finish.clone();
    // Not on the calling thread: titles hand the suspend to their window
    // thread and wait for it inside the routine.
    std::thread::spawn(move || {
        larp_tracy::thread_name("larp: title suspend routines");
        super::placement::title_thread();
        constrain_then_suspend(&CONSTRAINED, &ROUTINES);
        finish("suspended");
    });
    std::thread::spawn(move || {
        std::thread::sleep(SUSPEND_DEADLINE);
        late("did not finish suspending in time");
    });
}

/// Set in the environment of a relaunched `larp`: an inherited handle
/// of the process it replaces.
const RELAUNCHED_FROM: &str = "LARP_RELAUNCHED_FROM";

/// Starts `larp` again with `args` (after the title has suspended); the
/// new process waits until this one has ended.
pub(crate) fn relaunch(args: Vec<std::ffi::OsString>) {
    use windows_sys::Win32::Foundation::{DUPLICATE_SAME_ACCESS, DuplicateHandle, HANDLE};
    let mut me: HANDLE = std::ptr::null_mut();
    // SAFETY: an inheritable duplicate of our own process handle.
    let duplicated = unsafe {
        DuplicateHandle(
            GetCurrentProcess(),
            GetCurrentProcess(),
            GetCurrentProcess(),
            &mut me,
            0,
            1,
            DUPLICATE_SAME_ACCESS,
        )
    } != 0;
    let spawned = std::env::current_exe().and_then(|exe| {
        let mut command = std::process::Command::new(exe);
        command.args(&args);
        if duplicated {
            command.env(RELAUNCHED_FROM, (me as usize).to_string());
        }
        command.spawn()
    });
    match spawned {
        Ok(child) => tracing::info!(pid = child.id(), ?args, "relaunch: started"),
        Err(e) => tracing::warn!(%e, "relaunch: failed, the title just ends"),
    }
}

/// In a relaunched `larp`: waits (30 s at most) for the process it
/// replaces to be gone, so the two never share the title's files.
pub fn wait_for_previous() {
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::System::Threading::WaitForSingleObject;
    let Some(handle) = std::env::var(RELAUNCHED_FROM)
        .ok()
        .and_then(|h| h.parse::<usize>().ok())
    else {
        return;
    };
    // SAFETY: removing our own variable before any other thread reads it.
    unsafe { std::env::remove_var(RELAUNCHED_FROM) };
    let handle = handle as HANDLE;
    // SAFETY: the inherited process handle the previous process gave us.
    unsafe {
        WaitForSingleObject(handle, 30_000);
        CloseHandle(handle);
    }
}

fn end() {
    // Release any stiff DualSense triggers and stop pad rumble before terminating.
    super::gameinput::shutdown();
    // Compiled host pipelines kept for the next run.
    larp_gpu::pipeline::save_pipeline_cache();
    // SAFETY: ends this process, as the console ends a suspended title.
    unsafe { TerminateProcess(GetCurrentProcess(), 0) };
}

pub(crate) fn module() -> HleModule {
    HleModule {
        name: "lifecycle",
        dlls: &[
            "api-ms-win-core-psm-appnotify-*",
            "ext-ms-win-rtcore-ntuser-window-*",
        ],
        exports: vec![
            hle_export!(RegisterAppStateChangeNotification),
            hle_export!(UnregisterAppStateChangeNotification),
            hle_export!(RegisterAppConstrainedChangeNotification),
            hle_export!(UnregisterAppConstrainedChangeNotification),
            hle_export!(CreateWindowExW),
            hle_export!(CreateWindowExA),
            hle_export!(DefWindowProcA),
            hle_export!(DefWindowProcW),
        ],
    }
}

#[cfg(test)]
mod wndproc_tests {
    use super::*;
    use std::ffi::CString;
    use windows_sys::Win32::Graphics::Gdi::{
        BeginPaint, EndPaint, GetUpdateRect, InvalidateRect, PAINTSTRUCT,
    };
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleA;
    use windows_sys::core::w;

    const CUSTOM_MSG: u32 = wm::WM_APP + 0x42;
    static PAINT_COUNT: AtomicUsize = AtomicUsize::new(0);
    static CUSTOM_COUNT: AtomicUsize = AtomicUsize::new(0);

    extern "system" fn ansi_title_proc(
        hwnd: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        if message == wm::WM_PAINT {
            PAINT_COUNT.fetch_add(1, Ordering::SeqCst);
            let mut ps = PAINTSTRUCT::default();
            // SAFETY: valid HWND inside WM_PAINT.
            unsafe {
                BeginPaint(hwnd, &mut ps);
                EndPaint(hwnd, &ps);
            }
            return 0;
        }
        if message == CUSTOM_MSG {
            CUSTOM_COUNT.fetch_add(1, Ordering::SeqCst);
            return 0x1234;
        }
        // SAFETY: forwarding unhandled messages to the ANSI default procedure.
        unsafe { wm::DefWindowProcA(hwnd, message, wparam, lparam) }
    }

    #[test]
    fn subclassed_ansi_window_forwards_paint_and_cleans_up_without_window_props() {
        PAINT_COUNT.store(0, Ordering::SeqCst);
        CUSTOM_COUNT.store(0, Ordering::SeqCst);

        let class_name = CString::new(format!("larp_lifecycle_test_{}", std::process::id())).unwrap();
        // SAFETY: registering a temporary ANSI window class for this test process.
        let instance = unsafe { GetModuleHandleA(std::ptr::null()) };
        let wc = wm::WNDCLASSA {
            lpfnWndProc: Some(ansi_title_proc),
            hInstance: instance,
            lpszClassName: class_name.as_ptr().cast(),
            ..Default::default()
        };
        let atom = unsafe { wm::RegisterClassA(&wc) };
        assert_ne!(atom, 0, "RegisterClassA failed: {}", std::io::Error::last_os_error());

        // CreateWindowExA hooks the window via `hook(hwnd)` and produces a
        // Win32 ANSI->Unicode call-proc handle from `GetWindowLongPtrW`.
        let hwnd = CreateWindowExA(
            0,
            class_name.as_ptr().cast(),
            c"larp-test".as_ptr().cast(),
            wm::WS_OVERLAPPEDWINDOW,
            0,
            0,
            64,
            64,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            instance,
            std::ptr::null(),
        );
        assert!(!hwnd.is_null(), "CreateWindowExA failed: {}", std::io::Error::last_os_error());

        // Must not depend on `SetPropW(hwnd, L"larp.wndproc", ...)`.
        // SAFETY: querying property on a live HWND we own.
        assert!(unsafe { wm::GetPropW(hwnd, w!("larp.wndproc")) }.is_null());

        // Invalidate and dispatch WM_PAINT: must reach `ansi_title_proc` and
        // clear the pending update region.
        // SAFETY: valid HWND we own.
        unsafe {
            InvalidateRect(hwnd, std::ptr::null(), 0);
            wm::SendMessageW(hwnd, wm::WM_PAINT, 0, 0);
        }
        assert_eq!(PAINT_COUNT.load(Ordering::SeqCst), 1);
        let mut rect = RECT::default();
        // SAFETY: valid HWND we own.
        assert_eq!(unsafe { GetUpdateRect(hwnd, &mut rect, 0) }, 0, "update region must be validated");

        // Custom message reaches the original ANSI procedure.
        // SAFETY: valid HWND we own.
        assert_eq!(unsafe { wm::SendMessageW(hwnd, CUSTOM_MSG, 0, 0) }, 0x1234);
        assert_eq!(CUSTOM_COUNT.load(Ordering::SeqCst), 1);

        // Hooking the same window a second time must be a no-op (no recursion).
        hook(hwnd);
        // SAFETY: valid HWND we own.
        assert_eq!(unsafe { wm::SendMessageW(hwnd, CUSTOM_MSG, 0, 0) }, 0x1234);
        assert_eq!(CUSTOM_COUNT.load(Ordering::SeqCst), 2);

        // Destroying the window removes its entry on WM_NCDESTROY.
        // SAFETY: valid HWND we own.
        assert_ne!(unsafe { wm::DestroyWindow(hwnd) }, 0);
        assert!(
            !TITLE_PROCS.lock().unwrap_or_else(|e| e.into_inner()).contains_key(&(hwnd as usize)),
            "WM_NCDESTROY must remove the TITLE_PROCS entry"
        );

        // SAFETY: unregistering our test class after its window is destroyed.
        unsafe { wm::UnregisterClassA(class_name.as_ptr().cast(), instance) };
    }
}
