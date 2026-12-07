//! Named ranges on the host's lists (`LARP_GPU_MARKERS=1`, or with
//! `LARP_PIX`): `BeginEvent` and `EndEvent` on the D3D12 list, which PIX,
//! Nsight Graphics, Nsight Systems' D3D12 trace and RenderDoc show as the
//! frame's passes, and which DRED's breadcrumbs keep as the place where a
//! removed device's work was.
//!
//! A range opens where [`crate::cardzones`] marks the list: where its work
//! becomes another kind (draws into another set of targets, a dispatch of
//! another program, work of the layer's own) or the title's next render
//! phase begins. It runs to the next such place or to the list's close,
//! so a list's ranges never nest in each other and never cross its close.
//! The layer's own lists are one range each, from their start to their
//! close.
//!
//! The title's own PIX events (`LARP_PIX_MARKERS`, [`crate::pix`]) go on
//! the same host lists, counted by the list's PIX depth
//! (`HostList::pix_begin_event`/`pix_end_event`). A range here keeps the
//! depth it was opened at, so that an `EndEvent` of ours never ends one of
//! the title's:
//! - at a mark, ours is ended and the next one begun only while no event of
//!   the title's is open on top of it; otherwise the range open goes on
//!   (no range for that span) and a later mark tries again;
//! - before the title ends the event just under ours, ours is ended first
//!   ([`before_title_end`]), and the next mark opens a new one;
//! - at the list's close the title's open events are ended from the top
//!   down, ours among them where it lies ([`close`]).
//!
//! The text is the event's legacy form (metadata 0: a null-terminated
//! UTF-16 string), which every one of those tools reads and none needs
//! `WinPixEventRuntime.dll` for. Nothing is recorded without the switch.

use std::cell::RefCell;
use std::ffi::OsStr;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use windows::Win32::Graphics::Direct3D12::ID3D12GraphicsCommandList;
use windows::core::Interface;

use crate::host::HostList;

/// The event's data is a null-terminated UTF-16 string
/// (`WINPIX_EVENT_UNICODE_VERSION`).
const UNICODE: u32 = 0;

/// Whether lists take named ranges in this run: `LARP_GPU_MARKERS` on, or
/// unset and PIX's capture library asked for (`LARP_PIX` on), whose
/// captures are hard to read without them. Both are read as switches
/// ([`larp_core::switch`]), so `LARP_PIX=0` is off, as it is for the
/// capture library.
#[inline(always)]
pub(crate) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = markers_on(
            std::env::var_os("LARP_GPU_MARKERS").as_deref(),
            std::env::var_os("LARP_PIX").as_deref(),
        );
        if on {
            tracing::info!("GPU markers (LARP_GPU_MARKERS): named ranges on the host's lists");
        }
        on
    })
}

/// [`on`] from the two variables' values.
fn markers_on(markers: Option<&OsStr>, pix: Option<&OsStr>) -> bool {
    match markers {
        Some(value) => larp_core::switch::value_on("LARP_GPU_MARKERS", Some(value)),
        None => larp_core::switch::value_on("LARP_PIX", pix),
    }
}

/// `text` as the event's data: UTF-16, null-terminated.
fn wide(scope: Option<&str>, name: &str) -> Vec<u16> {
    let mut out: Vec<u16> = Vec::with_capacity(name.len() + scope.map_or(0, |s| s.len() + 3) + 1);
    if let Some(scope) = scope {
        out.extend(scope.encode_utf16());
        out.extend(" / ".encode_utf16());
    }
    out.extend(name.encode_utf16());
    out.push(0);
    out
}

/// Opens a range named `name` (under the title's phase `scope`, where one
/// is named) on `list`.
fn begin(list: &ID3D12GraphicsCommandList, scope: Option<&str>, name: &str) {
    let text = wide(scope, name);
    let bytes = (text.len() * 2) as u32;
    // SAFETY: an open list; the runtime copies the data before it returns.
    unsafe { list.BeginEvent(UNICODE, Some(text.as_ptr().cast()), bytes) };
}

/// The range open on a host list: the key of the mark that opened it (0:
/// none) and the title's PIX depth on the list when it was opened. Kept
/// with the list's marks ([`crate::cardzones::OnList`]).
#[derive(Default)]
pub(crate) struct Open {
    key: AtomicU64,
    depth: AtomicU32,
}

impl Open {
    /// Whether the range open now is the one for `key`.
    #[inline(always)]
    pub(crate) fn is(&self, key: u64) -> bool {
        self.key.load(Ordering::Relaxed) == key
    }

    /// For a list taken into use again: what was open went with its last
    /// recording.
    pub(crate) fn reset(&self) {
        self.key.store(0, Ordering::Relaxed);
        self.depth.store(0, Ordering::Relaxed);
    }
}

/// At a mark of `list` for `key`: closes the range open there and opens
/// one for the mark. While an event of the title's is open on top of ours,
/// ours cannot be ended without ending the title's: then nothing is done,
/// and the range open goes on.
pub(crate) fn mark(list: &HostList, key: u64, scope: Option<&str>, name: &str) {
    let open = &list.zones.event;
    let depth = list.title_pix_depth();
    if open.key.load(Ordering::Relaxed) != 0 {
        if open.depth.load(Ordering::Relaxed) != depth {
            return;
        }
        // SAFETY: an open list whose innermost open event is ours.
        unsafe { list.list.EndEvent() };
    }
    begin(&list.list, scope, name);
    open.key.store(key, Ordering::Relaxed);
    open.depth.store(depth, Ordering::Relaxed);
}

/// Before the title's `EndEvent` on `list` while `depth` of its events
/// are open: if ours is open on top of the one ending, ours is ended
/// first, so the title's ends its own.
pub(crate) fn before_title_end(list: &HostList, depth: u32) {
    let open = &list.zones.event;
    if open.key.load(Ordering::Relaxed) != 0 && open.depth.load(Ordering::Relaxed) == depth {
        open.key.store(0, Ordering::Relaxed);
        // SAFETY: an open list whose innermost open event is ours.
        unsafe { list.list.EndEvent() };
    }
}

/// At the close of `list`, after the title's open events are ended
/// (`HostList::close`, which ends ours on the way where it lies under
/// one of them): closes the range open there.
pub(crate) fn close(list: &HostList) {
    let open = &list.zones.event;
    if open.key.swap(0, Ordering::Relaxed) != 0 {
        // SAFETY: an open list; no event of the title's is open any more,
        // so the innermost open event is ours.
        unsafe { list.list.EndEvent() };
    }
}

thread_local! {
    /// The layer's own lists with a range open on this thread, by pointer
    /// ([`layer`], [`layer_close`]).
    static LAYERS: RefCell<Vec<usize>> = const { RefCell::new(Vec::new()) };
}

/// At the start of a list of the layer's own: one range for all of it.
pub(crate) fn layer(list: &ID3D12GraphicsCommandList, name: &str) {
    begin(list, None, name);
    LAYERS.with(|l| l.borrow_mut().push(list.as_raw() as usize));
}

/// Before a list of the layer's own is closed: closes the range [`layer`]
/// opened on it, if it did.
pub(crate) fn layer_close(list: &ID3D12GraphicsCommandList) {
    let at = list.as_raw() as usize;
    let had = LAYERS.with(|l| {
        let mut l = l.borrow_mut();
        l.iter()
            .rposition(|&x| x == at)
            .map(|i| l.swap_remove(i))
            .is_some()
    });
    if had {
        // SAFETY: an open list with the range `layer` opened on it.
        unsafe { list.EndEvent() };
    }
}

#[cfg(test)]
mod tests {
    use super::{markers_on, wide};
    use crate::host::pix_test_support::{MockListPixOp, mock_host_list};
    use std::ffi::OsStr;

    #[test]
    fn text_is_null_terminated_utf16_under_its_phase() {
        let text = wide(Some("Shadows"), "draws");
        assert_eq!(text.last(), Some(&0));
        assert_eq!(
            String::from_utf16(&text[..text.len() - 1]).unwrap(),
            "Shadows / draws"
        );
        assert_eq!(
            String::from_utf16(&wide(None, "present copy")[..12]).unwrap(),
            "present copy"
        );
    }

    /// Replays `ops` as PIX would nest them: each `EndEvent` ends the
    /// innermost open event. Returns the names in the order they were ended;
    /// panics on an `EndEvent` with nothing open or an event left open at
    /// the close.
    fn ended_in_order(ops: &[MockListPixOp]) -> Vec<String> {
        let (mut open, mut ended) = (Vec::new(), Vec::new());
        for op in ops {
            match op {
                MockListPixOp::BeginEvent(name) => open.push(name.clone()),
                MockListPixOp::EndEvent => {
                    ended.push(open.pop().expect("EndEvent with no event open"))
                }
                MockListPixOp::Close => assert!(open.is_empty(), "open at the close: {open:?}"),
                MockListPixOp::SetMarker(_) => {}
            }
        }
        ended
    }

    #[test]
    fn a_kind_change_under_the_titles_events_never_ends_one_of_them() {
        let (list, log) = mock_host_list();
        super::mark(&list, 3, None, "draws A");
        list.pix_begin_event("title outer");
        list.pix_begin_event("title inner");
        // Another kind of work while the title's events are open on top of
        // ours: ours cannot end without ending theirs, so nothing happens.
        super::mark(&list, 5, None, "draws B");
        list.pix_end_event();
        // Still under the title's outer event.
        super::mark(&list, 7, None, "draws C");
        list.pix_end_event();
        // None of the title's open: the range changes.
        super::mark(&list, 9, None, "draws D");
        list.close();
        log.assert_no_failures();
        let ops = log.ops.lock().unwrap().clone();
        assert_eq!(
            ended_in_order(&ops),
            ["title inner", "title outer", "draws A", "draws D"],
        );
        assert_eq!(list.pix_depth(), 0);
    }

    #[test]
    fn ours_on_top_of_a_title_event_ends_before_it_does() {
        let (list, log) = mock_host_list();
        list.pix_begin_event("title outer");
        super::mark(&list, 3, None, "draws A");
        list.pix_begin_event("title inner");
        list.pix_end_event();
        // A kind change between the title's events: ours is innermost.
        super::mark(&list, 5, None, "draws B");
        // The title ends the event under ours: ours ends first.
        list.pix_end_event();
        super::mark(&list, 7, None, "draws C");
        list.pix_begin_event("title open at the close");
        list.close();
        log.assert_no_failures();
        let ops = log.ops.lock().unwrap().clone();
        assert_eq!(
            ended_in_order(&ops),
            [
                "title inner",
                "draws A",
                "draws B",
                "title outer",
                "title open at the close",
                "draws C"
            ],
        );
        let begins = ops
            .iter()
            .filter(|op| matches!(op, MockListPixOp::BeginEvent(_)))
            .count();
        let ends = ops
            .iter()
            .filter(|op| matches!(op, MockListPixOp::EndEvent))
            .count();
        assert_eq!(begins, ends);
    }

    #[test]
    fn a_layer_list_not_sent_still_ends_its_range() {
        let (list, log) = mock_host_list();
        // `sync_list` when `sync_on` fails: the range opened, the list not sent.
        super::layer(&list.list, "layer: not sent");
        crate::cardzones::layer_end(&list.list, false);
        list.close();
        log.assert_no_failures();
        let ops = log.ops.lock().unwrap().clone();
        assert_eq!(ended_in_order(&ops), ["layer: not sent"]);
        // The list is kept for reuse: no pointer of it is left to end later.
        assert!(super::LAYERS.with(|l| l.borrow().is_empty()));
    }

    #[test]
    fn larp_pix_is_read_as_a_switch() {
        let v = |s: &'static str| Some(OsStr::new(s));
        // `LARP_PIX=0` (and the other off words) opens no range.
        assert!(!markers_on(None, v("0")));
        assert!(!markers_on(None, v(" off ")));
        assert!(!markers_on(None, v("")));
        assert!(!markers_on(None, None));
        assert!(markers_on(None, v("1")));
        // `LARP_GPU_MARKERS` decides when it is set.
        assert!(!markers_on(v("0"), v("1")));
        assert!(markers_on(v("1"), v("0")));
        assert!(markers_on(v("yes"), None));
    }
}
