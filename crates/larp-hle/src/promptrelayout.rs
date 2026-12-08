//! The text elements that draw input icons lay out again when the device in
//! use changes (build 1.0.2.1, RVAs from the preferred base `0x140000000`).
//! `LARP_PROMPT_RELAYOUT` (on with `LARP_PROMPT_ICONS`; `=0` off).
//!
//! Measured 07/12 (session 4, `LARP_PROMPT_REFRESH_PROBE`): after a device
//! change the prompts' data source (`0x74dbb28`) is told it changed
//! (`crate::prompticons`, `0x22603d0`) and every bound list fills again
//! (`0x59d960`, the icons of the device in use). On the Terms screen the text
//! element then lays out again and makes the new icon objects (`0x2a52d80`
//! icons 30/27, then 521 back on the keyboard). On the start screen nothing
//! lays out (no icon object after the fill, frames 4975 and 8545): its text
//! element is not marked dirty by the fill.
//!
//! Read from the 1.0.2.1 binary for this module:
//! - `0x530d7a0(element)`, an element's update, reads its dirty flags at
//!   `element + 0x14c`; with none it returns; else, when `0x530e200([element
//!   + 0x148])` says it may, it calls `0x5913a0(element, &mask)` (mask -1) and
//!   keeps `~mask` as the flags left.
//! - `0x5913a0` lays the element's text out (through `[vtable + 0xf8]`);
//!   inside it `0x1be3da0` makes the icon objects of the text's input tags
//!   through `0x2a52d80` (its only caller; measured callers `0x141be3fcc,
//!   0x1458c96dc, 0x1405913f7`, the last the return after `0x5913a0`'s
//!   `[vtable + 0xf8]`).
//! - `0x2a52d80` has one owner of its detour: `crate::keymapscreen` when its
//!   page places one (it hands each draw to [`note_icon_draw`]), else this
//!   module ([`install_icon_draws`], after every module that may detour it:
//!   their jump makes the byte check fail, and this module leaves it).
//!
//! What it does: a detour on `0x5913a0` notes, per call, the element and its
//! dirty flags; a call during which icon objects were made keeps the element
//! (its vtable and those flags; at most [`KEPT_MAX`]). On each change of the
//! device in use (`crate::prompticons`, after the source is told), every kept
//! element whose vtable is still the one kept gets those flags or'ed back at
//! `+0x14c` (a `lock or`), so the title's own update lays it out again with
//! the icons of the device in use. An element whose vtable changed (freed,
//! reused) is dropped. Nothing else of the title's is written.

use std::cell::Cell;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{LazyLock, Mutex};

const PREFERRED: usize = 0x1_4000_0000;

/// A text element's layout `0x5913a0(element, &mask)`, detoured.
const LAYOUT: usize = 0x0059_13a0;
/// `push r14; push rsi; push rdi; push rbx`.
const LAYOUT_PROLOGUE: [u8; 5] = [0x41, 0x56, 0x56, 0x57, 0x53];
const LAYOUT_CODE: [u8; 0x20] = [
    0x41, 0x56, 0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x48, 0x48, 0x8d, 0xb9, 0xc8, 0x00, 0x00, 0x00,
    0x48, 0x8d, 0x05, 0x89, 0x56, 0xd8, 0x05, 0x4c, 0x8d, 0x74, 0x24, 0x28, 0x48, 0x89, 0xcb, 0x48,
];
/// `0x530d7a0`'s use of the dirty flags (`mov edi, [rcx+0x14c]` ... the call
/// to `0x5913a0` ... `mov [rbx+0x14c], eax`), compared at install.
const ELEMENT_UPDATE: usize = 0x0530_d7c8;
const ELEMENT_UPDATE_CODE: [u8; 0x70] = [
    0x8b, 0xb9, 0x4c, 0x01, 0x00, 0x00, 0x85, 0xff, 0x75, 0x08, 0x48, 0x83, 0xc4, 0x30, 0x5b, 0x5f,
    0x5e, 0xc3, 0x48, 0x89, 0xcb, 0x8b, 0x89, 0x48, 0x01, 0x00, 0x00, 0xe8, 0x18, 0x0a, 0x00, 0x00,
    0x84, 0xc0, 0x75, 0x2c, 0x80, 0xbb, 0x55, 0x01, 0x00, 0x00, 0x00, 0x75, 0xdd, 0x48, 0x89, 0xd8,
    0x40, 0xf6, 0xc7, 0x01, 0x75, 0x3c, 0x40, 0xf6, 0xc7, 0x20, 0x74, 0xce, 0x48, 0x89, 0xc1, 0x48,
    0x89, 0xc6, 0xe8, 0x81, 0x43, 0x28, 0xfb, 0x80, 0xa6, 0x4c, 0x01, 0x00, 0x00, 0xdf, 0xeb, 0xba,
    0x48, 0x8d, 0x74, 0x24, 0x2c, 0x48, 0x89, 0xd9, 0x48, 0x89, 0xf2, 0xc7, 0x06, 0xff, 0xff, 0xff,
    0xff, 0xe8, 0x72, 0x3b, 0x28, 0xfb, 0x8b, 0x06, 0xf7, 0xd0, 0x89, 0x83, 0x4c, 0x01, 0x00, 0x00,
];
/// The element's dirty flags.
const ELEMENT_FLAGS: usize = 0x14c;
/// Elements kept at most (the oldest goes first).
const KEPT_MAX: usize = 32;

static ON: LazyLock<bool> = LazyLock::new(|| {
    larp_core::switch::tri("LARP_PROMPT_RELAYOUT").unwrap_or_else(larp_game::prompts::native_requested)
});
static READY: AtomicBool = AtomicBool::new(false);
static BASE: AtomicUsize = AtomicUsize::new(0);
/// The frame + 1 of the second pass after a change (0: none due): the lists
/// fill in the UI's update, which may come after the element's own update of
/// the frame of the change, so the flags are or'ed again a few frames later.
static AGAIN_AT: AtomicU64 = AtomicU64::new(0);
const AGAIN_AFTER_FRAMES: u64 = 4;
static ORIGINAL_LAYOUT: AtomicUsize = AtomicUsize::new(0);
static KEEP_LINES: AtomicU64 = AtomicU64::new(0);
static RELAYOUT_LINES: AtomicU64 = AtomicU64::new(0);
static LAYOUTS: AtomicU64 = AtomicU64::new(0);
static LAST_FLAGS: AtomicU32 = AtomicU32::new(0);

std::thread_local! {
    /// The element this thread lays out now (innermost).
    static LAYING_OUT: Cell<usize> = const { Cell::new(0) };
    /// Icon objects were made during that layout.
    static DREW: Cell<bool> = const { Cell::new(false) };
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Kept {
    element: usize,
    vtable: usize,
    flags: u32,
}

static KEPT: Mutex<Vec<Kept>> = Mutex::new(Vec::new());

/// The flags or'ed back are those of the element's last layout that drew
/// input icons: measured 07/12 `0xffffff5f`, the title's own "everything"
/// (`0x669e30`: `or dword [rcx+0x14c], 0xffffff7f`) less the bit `0x20` the
/// element's update had cleared; with them the start screen lays its prompt
/// out again in both directions (frames 2534 and 2602). Any bit makes
/// `0x530d7a0` call the layout; the fewest the text needs was not bisected.
/// `LARP_PROMPT_RELAYOUT_FLAGS=0x..` (measurement) or's those flags instead.
static FLAGS_OVERRIDE: LazyLock<Option<u32>> = LazyLock::new(|| {
    std::env::var("LARP_PROMPT_RELAYOUT_FLAGS").ok().and_then(|v| parse_flags(&v))
});

/// `0x..` or decimal; 0 and junk are none.
fn parse_flags(text: &str) -> Option<u32> {
    let t = text.trim();
    let v = match t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
        Some(hex) => u32::from_str_radix(hex, 16).ok()?,
        None => t.parse().ok()?,
    };
    (v != 0).then_some(v)
}

/// The flags or'ed back for a kept element.
fn flags_to_set(kept: u32, override_flags: Option<u32>) -> u32 {
    override_flags.unwrap_or(kept)
}

/// The fix is in (the hook placed).
pub(crate) fn active() -> bool {
    READY.load(Ordering::Acquire)
}

/// The flags to keep for an element whose layout made icon objects (`drew`)
/// with these dirty flags; none for a layout without icons or flags.
fn flags_to_keep(drew: bool, flags: u32) -> Option<u32> {
    (drew && flags != 0).then_some(flags)
}

/// Adds `kept` to `list` or replaces its entry (the flags of its last layout
/// that drew icons), the oldest dropped past `max`.
fn keep_in(list: &mut Vec<Kept>, kept: Kept, max: usize) -> bool {
    if let Some(k) = list.iter_mut().find(|k| k.element == kept.element) {
        *k = kept;
        return false;
    }
    if list.len() >= max {
        list.remove(0);
    }
    list.push(kept);
    true
}

/// An element is still the one kept: its vtable read now is the one kept.
fn still_kept(read_now: Option<usize>, kept: &Kept) -> bool {
    read_now == Some(kept.vtable)
}

/// The owner of the detour of `0x2a52d80` (this module's [`icon_draw_hook`]
/// or `crate::keymapscreen`'s): icon objects are being made
/// (inside a layout of this thread, if one runs).
pub(crate) fn note_icon_draw() {
    if active() && LAYING_OUT.with(Cell::get) != 0 {
        DREW.with(|d| d.set(true));
    }
}

/// The input icons' draw (one caller, `0x1be3da0`), detoured here only
/// when no other module did ([`install_icon_draws`]).
const ICON_DRAW: usize = 0x02a5_2d80;
/// `push r15; push r14; push r13`.
const ICON_DRAW_PROLOGUE: [u8; 6] = [0x41, 0x57, 0x41, 0x56, 0x41, 0x55];
const ICON_DRAW_CODE: [u8; 0x13] = [
    0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53, 0x48, 0x81, 0xec, 0xe8,
    0x00, 0x00, 0x00,
];
static ORIGINAL_ICON_DRAW: AtomicUsize = AtomicUsize::new(0);

type IconDrawFn = unsafe extern "C" fn(usize, usize, usize, usize, u8, u8, u8, u8, u8, usize, usize) -> u64;

/// In place of `0x2a52d80` (ours only without another owner): the note,
/// then the title's draw with the same arguments.
#[allow(clippy::too_many_arguments)]
unsafe extern "C" fn icon_draw_hook(
    a: usize,
    list: usize,
    c: usize,
    d: usize,
    e: u8,
    f: u8,
    g: u8,
    h: u8,
    i: u8,
    j: usize,
    k: usize,
) -> u64 {
    note_icon_draw();
    // SAFETY: the detour stored the copy before the hook could be reached; the title's arguments.
    unsafe { std::mem::transmute::<usize, IconDrawFn>(ORIGINAL_ICON_DRAW.load(Ordering::Acquire))(a, list, c, d, e, f, g, h, i, j, k) }
}

type LayoutFn = unsafe extern "C" fn(usize, usize, usize, usize) -> u64;

/// In place of `0x5913a0`: the title's layout, noting the element when it
/// made icon objects.
unsafe extern "C" fn layout_hook(element: usize, mask: usize, r8: usize, r9: usize) -> u64 {
    // SAFETY: the title's element of this call, alive for it, read through
    // `crate::memcheck`'s guarded copies.
    let (vtable, flags) = unsafe {
        (
            crate::memcheck::read::<usize>(element).unwrap_or(0),
            crate::memcheck::read::<u32>(element + ELEMENT_FLAGS).unwrap_or(0),
        )
    };
    let outer = LAYING_OUT.with(|l| l.replace(element));
    let drew_outer = DREW.with(|d| d.replace(false));
    // SAFETY: the detour stored the copy before the hook could be reached; the title's arguments.
    let given = unsafe { std::mem::transmute::<usize, LayoutFn>(ORIGINAL_LAYOUT.load(Ordering::Acquire))(element, mask, r8, r9) };
    let drew = DREW.with(|d| d.replace(drew_outer));
    LAYING_OUT.with(|l| l.set(outer));
    LAYOUTS.fetch_add(1, Ordering::Relaxed);
    LAST_FLAGS.store(flags, Ordering::Relaxed);
    if let Some(flags) = flags_to_keep(drew, flags)
        && vtable != 0
    {
        let added = keep_in(&mut KEPT.lock().unwrap_or_else(|e| e.into_inner()), Kept { element, vtable, flags }, KEPT_MAX);
        if added && KEEP_LINES.fetch_add(1, Ordering::Relaxed) < 24 {
            tracing::info!(
                element = format_args!("{element:#x}"),
                vtable = format_args!("{:#x}", vtable.wrapping_sub(BASE.load(Ordering::Relaxed)).wrapping_add(PREFERRED)),
                flags = format_args!("{flags:#x}"),
                frame = larp_gpu::frame::current(),
                "prompt relayout: a text element drew input icons (0x5913a0): kept, to lay it out again when the device in use changes"
            );
        }
    }
    given
}

/// After a change of the device in use (`crate::prompticons`' hook of
/// `0x85ea30`, once per change): every kept element gets its flags back.
pub(crate) fn after_device_change(device: u8) {
    if !active() {
        return;
    }
    AGAIN_AT.store(larp_gpu::frame::current() + AGAIN_AFTER_FRAMES + 1, Ordering::Relaxed);
    relayout(device, "the change");
}

/// Each pass of `0x85ea30` (every frame): the second pass when it is due.
pub(crate) fn tick(device: u8) {
    let due = AGAIN_AT.load(Ordering::Relaxed);
    if second_pass_due(due, larp_gpu::frame::current()) && AGAIN_AT.swap(0, Ordering::Relaxed) == due {
        relayout(device, "a few frames after the change (the lists filled)");
    }
}

/// `due` = the frame + 1 of the second pass (0: none).
fn second_pass_due(due: u64, frame: u64) -> bool {
    due != 0 && frame + 1 >= due
}

fn relayout(device: u8, when: &'static str) {
    if !active() {
        return;
    }
    let mut list = KEPT.lock().unwrap_or_else(|e| e.into_inner());
    let (mut told, mut dropped) = (0u32, 0u32);
    list.retain(|kept| {
        // SAFETY: a guarded read of an address the title gave us before.
        let now = unsafe { crate::memcheck::read::<usize>(kept.element) };
        if !still_kept(now, kept) {
            dropped += 1;
            return false;
        }
        // SAFETY: the element's own `u32` of dirty flags (its vtable checked
        // just now, aligned as the title's `mov [rbx+0x14c], eax`); a locked
        // or, as the title's update reads and stores it on its own thread.
        unsafe { (*((kept.element + ELEMENT_FLAGS) as *const AtomicU32)).fetch_or(flags_to_set(kept.flags, *FLAGS_OVERRIDE), Ordering::AcqRel) };
        told += 1;
        true
    });
    if RELAYOUT_LINES.fetch_add(1, Ordering::Relaxed) < 64 {
        tracing::info!(
            device,
            told,
            dropped,
            layouts_so_far = LAYOUTS.load(Ordering::Relaxed),
            when,
            flags_override = format_args!("{:#x}", FLAGS_OVERRIDE.unwrap_or(0)),
            frame = larp_gpu::frame::current(),
            "prompt relayout: the text elements that drew input icons lay out again (their dirty flags at +0x14c or'ed back)"
        );
    }
}

fn image_size(base: usize) -> usize {
    // SAFETY: a mapped image keeps its headers.
    unsafe {
        let nt = base + ((base + 0x3c) as *const u32).read_unaligned() as usize;
        ((nt + 0x50) as *const u32).read_unaligned() as usize
    }
}

fn bytes_match(base: usize, rva: usize, expected: &[u8]) -> bool {
    if rva.saturating_add(expected.len()) > image_size(base) {
        return false;
    }
    // SAFETY: inside the mapped image, whose headers gave its size.
    unsafe { std::slice::from_raw_parts((base + rva) as *const u8, expected.len()) == expected }
}

/// Places the hook when `LARP_PROMPT_RELAYOUT` is on and the code is build
/// 1.0.2.1's (`0x5913a0` and `0x530d7a0`'s use of the flags compared).
///
/// # Safety
/// `base` is the mapped title image and no title thread runs yet.
pub unsafe fn install(base: usize) {
    if !*ON {
        return;
    }
    let checks: [(&str, usize, &[u8]); 2] = [
        ("5913a0 (a text element's layout)", LAYOUT, &LAYOUT_CODE),
        ("530d7c8 (an element's update: its dirty flags)", ELEMENT_UPDATE, &ELEMENT_UPDATE_CODE),
    ];
    if let Some(&(what, rva, _)) = checks.iter().find(|&&(_, rva, code)| !bytes_match(base, rva, code)) {
        tracing::warn!(
            at = format_args!("{:#x}", PREFERRED + rva),
            function = what,
            "prompt relayout: not build 1.0.2.1's code: the icons of a screen built once stay"
        );
        return;
    }
    // SAFETY: the caller's promise; whole instructions (pushes) without
    // branches or RIP-relative operands, at the function's entry.
    if let Err(e) = unsafe { larp_loader::detour(base + LAYOUT, &LAYOUT_PROLOGUE, &[], layout_hook as *const () as usize, &ORIGINAL_LAYOUT) } {
        tracing::warn!(error = %e, "prompt relayout: hook not placed");
        return;
    }
    BASE.store(base, Ordering::Relaxed);
    READY.store(true, Ordering::Release);
    tracing::info!(
        at = format_args!("{:#x}", PREFERRED + LAYOUT),
        "prompt relayout: hook placed (LARP_PROMPT_RELAYOUT): a text element that drew input icons lays out again when the device in use changes"
    );
}

/// The draws of the input icons for [`note_icon_draw`]: detoured here when
/// `0x2a52d80` is still build 1.0.2.1's code, i.e. no module before this
/// call placed a detour there (`crate::keymapscreen` hands its own draws
/// over). Called after every module that may detour it.
///
/// # Safety
/// `base` is the mapped title image and no title thread runs yet.
pub unsafe fn install_icon_draws(base: usize) {
    if !active() {
        return;
    }
    if !bytes_match(base, ICON_DRAW, &ICON_DRAW_CODE) {
        tracing::info!(
            at = format_args!("{:#x}", PREFERRED + ICON_DRAW),
            "prompt relayout: the input icons' draw is another module's detour (or not build 1.0.2.1's): its draws come from there"
        );
        return;
    }
    // SAFETY: the caller's promise; whole instructions (pushes) without
    // branches or RIP-relative operands, at the function's entry.
    if let Err(e) = unsafe { larp_loader::detour(base + ICON_DRAW, &ICON_DRAW_PROLOGUE, &[], icon_draw_hook as *const () as usize, &ORIGINAL_ICON_DRAW) } {
        tracing::warn!(error = %e, "prompt relayout: the input icons' draw not hooked: no element is kept");
        return;
    }
    tracing::info!(
        at = format_args!("{:#x}", PREFERRED + ICON_DRAW),
        "prompt relayout: the input icons' draw hooked here (no other module owns its detour)"
    );
}

#[cfg(test)]
mod tests {
    use super::{Kept, flags_to_keep, flags_to_set, keep_in, parse_flags, second_pass_due, still_kept};

    #[test]
    fn the_flags_override_is_hex_or_decimal_and_never_zero() {
        assert_eq!(parse_flags("0x4"), Some(4));
        assert_eq!(parse_flags(" 0X10 "), Some(0x10));
        assert_eq!(parse_flags("8"), Some(8));
        assert_eq!(parse_flags("0"), None);
        assert_eq!(parse_flags("x"), None);
        assert_eq!(flags_to_set(0xffffff5f, None), 0xffffff5f);
        assert_eq!(flags_to_set(0xffffff5f, Some(4)), 4);
    }

    #[test]
    fn the_second_pass_comes_once_its_frame_is_reached() {
        assert!(!second_pass_due(0, 100));
        assert!(!second_pass_due(105, 103));
        assert!(second_pass_due(105, 104));
        assert!(second_pass_due(105, 200));
    }

    #[test]
    fn only_layouts_that_drew_icons_with_flags_are_kept() {
        assert_eq!(flags_to_keep(true, 0x21), Some(0x21));
        assert_eq!(flags_to_keep(false, 0x21), None);
        assert_eq!(flags_to_keep(true, 0), None);
    }

    #[test]
    fn an_element_is_kept_once_with_its_last_flags_and_the_oldest_goes() {
        let mut list = Vec::new();
        assert!(keep_in(&mut list, Kept { element: 1, vtable: 10, flags: 1 }, 2));
        assert!(!keep_in(&mut list, Kept { element: 1, vtable: 10, flags: 0x20 }, 2));
        assert_eq!(list[0].flags, 0x20);
        // Same place, another object: replaced.
        assert!(!keep_in(&mut list, Kept { element: 1, vtable: 11, flags: 4 }, 2));
        assert_eq!(list[0], Kept { element: 1, vtable: 11, flags: 4 });
        assert!(keep_in(&mut list, Kept { element: 2, vtable: 10, flags: 1 }, 2));
        assert!(keep_in(&mut list, Kept { element: 3, vtable: 10, flags: 1 }, 2));
        assert_eq!(list.iter().map(|k| k.element).collect::<Vec<_>>(), [2, 3]);
    }

    #[test]
    fn an_element_whose_vtable_changed_is_dropped() {
        let kept = Kept { element: 1, vtable: 10, flags: 1 };
        assert!(still_kept(Some(10), &kept));
        assert!(!still_kept(Some(11), &kept));
        assert!(!still_kept(None, &kept));
    }
}
