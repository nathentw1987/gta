//! The title's prompts show the key of the ACTION while the keyboard and
//! mouse are in use, and the pad's button while the pad is
//! (build 1.0.2.1, RVAs from the preferred base `0x140000000`).
//! Off by default: `LARP_PROMPT_ICONS=1`, which also gives the icon
//! movie an icon of its own for every key and mouse source
//! (`larp_game::prompts::native_requested`, `prompts/native.rs`).
//!
//! Read from the 1.0.2.1 binary for this module:
//! - A prompt keeps actions (`{u16 id, u8 user}` pairs), not buttons. Its icons come from `0x1b4e3d0(id cx, user dl, list r8,
//!   flag r9d)` (callers `0x1d87150`, `0x2260630`, `0x2271cb0`,
//!   `0x22d9920`): the action's compiled sources are looked up in the action
//!   manager `0xab778d0` (`0x50c420`) and `0x1b4e450` → `0x1b4e4a0(sources
//!   rcx, list rdx, flag r8b)` walks them. `0x1b4e4a0` is also reached from
//!   `0x22d97d0`/`0x22d98a0` (by action index) and `0x22d9ce0`.
//! - The sources: count `u32` at `+4`, items at `[+8]`, 12 bytes each:
//!   `{u32 param, u32 param2 (0xf000 = none), u8 flags (4 = no icon)}`. For
//!   each item `0x1b4e590` calls `0x1b4e7c0(param ecx, dl, r8b)` (and again
//!   for `param2` when the walk's flag is clear; with the flag set and a
//!   `param2`, `0x22d9860` gives a combined icon instead) and appends the
//!   icon to the list (`i32` icons at `+0`, count at `+0x18`: room for 6;
//!   no bound check).
//! - `0x1b4e7c0` (a leaf, 0x67 bytes, no stack) gives an icon only to
//!   `PAD_*` (`0x3000..0x3013`, tables `0x619d170`/`0x619d150`); `KEY_*`
//!   (the virtual key) and `MOUSE_*` (`0x1000 + n`) get -1: the console
//!   build has no key icon.
//! - The device in use: `[0xab7b114]` = `{param << 8 | device}` of the last
//!   input (copied from `[0x9ab14c0]` each frame by `0x2232ff0`; `0x85ea30`
//!   follows its device byte for the title's own icon set). Its source type
//!   (`param & 0xf000`) says keyboard/mouse (0, 0x1000, 0x2000) or pad
//!   (0x3000).
//!
//! - Which binding the walk gets: an action has one binding per mapping
//!   (`{sequence, source}` of the resolver; pointers in the action record's
//!   list, `record + 4` count, `+ 8` pointers; binding `+0x10` = its compiled
//!   source, `+0x41 == 1` = live, as `0x20b6080` reads them). `0x50c420`
//!   (manager `0xab778d0`) has `0x3d3f80` copy them all, under the mapper
//!   lock, into a vector of `{counter, binding}` and keeps ONLY entry [0]
//!   (`0x50c48b`). The data's pad mapping comes first and the `KEY_*`
//!   mappings of `crate::menumappings` are added after the title's compile,
//!   so every icon lookup (`0x1b4e3d0`, `0x22d97d0`, `0x22d98a0`,
//!   `0x22d9920`, `0x22d9dd0`) walked the pad binding only: measured
//!   `sources=PAD_RRIGHT` for `INPUT_FRONTEND_CANCEL` with `KEY_ESCAPE`
//!   injected (`missing=0`). The contexts (`OnFoot`) and the device slot do
//!   not enter that lookup: it is by `{id, user}` only.
//!
//! What it does (detours, the code bytes of 1.0.2.1 compared first;
//! another build gets no hook and a warning):
//! - `0x50c420` (naked entry: the return address picks the title's icon
//!   lookups, `ICON_LOOKUPS`) and `0x3d3f80`: with the keyboard and mouse in
//!   use, after the title filled the vector, the live binding with a key
//!   the icon movie has (the key table's first slot first) is swapped into
//!   entry [0], so the title keeps that one: the action's key: the mapping of the device in
//!   use. With the pad, untouched.
//!   With `LARP_FIRST_BINDING_KEYS` (on unless set off) the same for the
//!   title's gameplay readers of `0x50c420` listed by their call's return
//!   address (a held press, a press, a double press, a fired action), with
//!   the binding pressed now (state 4..=7 or fired) first, else the live
//!   key/mouse one; any other caller is left alone (named once in the log).
//! - `0x1b4e3d0`: notes the action (`id`, `user`) for the thread.
//! - `0x1b4e4a0`: decides the device in use; with the keyboard and mouse it
//!   picks the action's key source: the item whose `param` is a
//!   `KEY_*`/`MOUSE_*` the icon movie has an icon for, the key table's first
//!   slot first (`crate::keymap`), else the list's first. After the title's walk
//!   it logs, once per (action, device, icons): action → source → icon.
//! - `0x1b4e7c0`: with the keyboard and mouse, the picked key source gets its
//!   icon (`0x100 + VK`, `0x200 + mouse`), and the action's `PAD_*` icons
//!   are dropped (-1). An action without a key source keeps its pad source:
//!   while the keyboard's stand-in pad still binds keys (not once
//!   `crate::keymap::pad_keys_off`), the key it binds to that button shows,
//!   else the pad's button. With the pad in use the title's own icon is
//!   returned, untouched.
//! - `0x85ea30` (the title's "controller" event; `0x85e800` runs it each
//!   frame right after `0x2232ff0`, under the same lock): when the device
//!   byte of `[0xab7b114]` changes it sends `0xcebcfd68` through
//!   `0x140d8f300(0xcebcfd68, 0, &kind, 0)` (`kind` = `0x85ece0` of the
//!   device `0x74a830` gives) and keeps the device it announced at
//!   `[0x68becc4]`; the screens build their prompts again on that event. It
//!   returns first while `0x3884a0()` is false (no user engaged yet: the
//!   start screen), so there a prompt kept the device it was built with
//!   (measured: no icon lookup after a change). In place of it: the
//!   title's, then, on a change of the device in use, one line with
//!   `0x3884a0()` and who sent the event; when the title did not and no
//!   user is engaged, or the source of the device in use is a `KEY_*` or
//!   `MOUSE_*` (which `0x85ea30` never announces: `0x85ea6d` `test param,
//!   0xe000`; its interval `[0x76cf4f8]` is 0 in 1.0.2.1, read in the running
//!   title), the layer sends the same event, once per change, with the same
//!   arguments and on the same thread, and keeps the device as announced at
//!   `[0x68becc4]` as `0x85ea30` does after its send (`device_event_step`).
//!
//! The device: the title's device in use (a `PAD_*` last input counts as
//! the keyboard when the host has no pad, since only the keyboard's
//! stand-in pad can send it).
//!
//! What is written of the title's: the announced device `[0x68becc4]` after
//! the layer's own send of the "controller" event (as `0x85ea30` writes it);
//! the order of two entries of the
//! temporary vector `0x50c420` keeps on its own stack (through
//! `crate::memcheck`'s guarded writes, the action key compared, on the thread
//! that owns it; same entries, same references), and the icon numbers the
//! icon function returns (never more than the list's room). The bindings,
//! their sources, the list's count and the action record are only read,
//! through `crate::memcheck`'s guarded copies. Of the "controller" event,
//! the device list is only read and the announced device is written only
//! after the layer's own send (above); the event the layer sends goes
//! through the title's own functions.
//!
//! Hook patterns as `crate::menumappings`, whose mouse handling is ported
//! from Darner (GPL-3.0, TrustNo1, git.gtahub.st/trustno1/Darner, release
//! v2026.12.04.01); this module is under the same licence.

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{LazyLock, Mutex, OnceLock};
use std::time::Instant;

use larp_game::prompts::{native_combo, native_icon, native_icon_text, use_native_combos, virtual_pad_icon};

use crate::actionnames::action_by_hash;
use crate::inputnames::param_label;

const PREFERRED: usize = 0x1_4000_0000;

/// An action's icons (`cx` = id, `dl` = user, `r8` = list, `r9d` = flag), detoured.
const PAIR_ICONS: usize = 0x01b4_e3d0;
/// `push r14; push rsi; push rdi; push rbx`.
const PAIR_ICONS_PROLOGUE: [u8; 5] = [0x41, 0x56, 0x56, 0x57, 0x53];
const PAIR_ICONS_CODE: [u8; 0x20] = [
    0x41, 0x56, 0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x48, 0x4c, 0x89, 0xc6, 0x4c, 0x8d, 0x44, 0x24,
    0x34, 0x48, 0x8d, 0x7c, 0x24, 0x38, 0x44, 0x89, 0xcb, 0x66, 0x41, 0x89, 0x08, 0x41, 0x88, 0x50,
];
/// The walk of an action's sources (`rcx` = sources, `rdx` = list, `r8b` = flag), detoured.
const SOURCES: usize = 0x01b4_e4a0;
/// `push r15; push r14; push r13`.
const SOURCES_PROLOGUE: [u8; 6] = [0x41, 0x57, 0x41, 0x56, 0x41, 0x55];
/// Up to the first read of `gs:[0x58]` (which the loader rewrites), not included.
const SOURCES_CODE: [u8; 0x4f] = [
    0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xec, 0x38,
    0x44, 0x8b, 0x72, 0x18, 0x44, 0x88, 0x44, 0x24, 0x27, 0x48, 0x85, 0xc9, 0x0f, 0x84, 0xab, 0x00,
    0x00, 0x00, 0x44, 0x89, 0xf5, 0x43, 0x8d, 0x04, 0x36, 0x48, 0x89, 0xcf, 0x81, 0xe5, 0xfe, 0xff,
    0xff, 0x7f, 0x41, 0x83, 0xfe, 0x02, 0x0f, 0x4c, 0xe8, 0x83, 0x79, 0x04, 0x00, 0x0f, 0x84, 0x8a,
    0x00, 0x00, 0x00, 0x48, 0x89, 0xd6, 0x41, 0xbc, 0x08, 0x00, 0x00, 0x00, 0x45, 0x31, 0xed,
];
/// A source parameter's icon (`ecx` = param, `dl`, `r8b`), detoured.
const ICON: usize = 0x01b4_e7c0;
/// `mov r9d, ecx; mov eax, -1`.
const ICON_PROLOGUE: [u8; 8] = [0x41, 0x89, 0xc9, 0xb8, 0xff, 0xff, 0xff, 0xff];
/// The whole leaf.
const ICON_CODE: [u8; 0x67] = [
    0x41, 0x89, 0xc9, 0xb8, 0xff, 0xff, 0xff, 0xff, 0x41, 0x81, 0xe1, 0x00, 0xf0, 0x00, 0x00, 0x41,
    0x81, 0xf9, 0x00, 0x30, 0x00, 0x00, 0x75, 0x3b, 0x41, 0x89, 0xc9, 0x41, 0x81, 0xe1, 0xfc, 0x3f,
    0xff, 0xff, 0x41, 0x81, 0xf9, 0x10, 0x30, 0x00, 0x00, 0x41, 0x0f, 0x95, 0xc1, 0x41, 0x08, 0xd0,
    0x41, 0x80, 0xf0, 0x01, 0x45, 0x08, 0xc8, 0x74, 0x1b, 0x81, 0xc1, 0x00, 0xd0, 0xff, 0xff, 0x83,
    0xf9, 0x13, 0x77, 0x0f, 0x89, 0xc8, 0x48, 0x8d, 0x0d, 0x63, 0xe9, 0x64, 0x04, 0x48, 0x8d, 0x04,
    0x81, 0x8b, 0x00, 0xc3, 0x0f, 0xb6, 0xc2, 0x8d, 0x84, 0x48, 0xe0, 0x9f, 0xff, 0xff, 0x48, 0x8d,
    0x0d, 0x2b, 0xe9, 0x64, 0x04, 0xeb, 0xe6,
];
/// An item's two parameters -> a combined icon (`ecx`, `edx`), detoured.
const COMBINED: usize = 0x022d_9860;
/// `push rsi; push rdi; sub rsp, 0x28`.
const COMBINED_PROLOGUE: [u8; 6] = [0x56, 0x57, 0x48, 0x83, 0xec, 0x28];
/// The whole function.
const COMBINED_CODE: [u8; 0x3f] = [
    0x56, 0x57, 0x48, 0x83, 0xec, 0x28, 0x89, 0xd7, 0xe8, 0x93, 0xd6, 0xff, 0xff, 0x89, 0xc6, 0x81,
    0xff, 0x00, 0xf0, 0x00, 0x00, 0x74, 0x09, 0x89, 0xf9, 0xe8, 0x82, 0xd6, 0xff, 0xff, 0x09, 0xc6,
    0x31, 0xc9, 0x83, 0xfe, 0x09, 0xb8, 0x0b, 0x00, 0x00, 0x00, 0x0f, 0x95, 0xc1, 0xf7, 0xd9, 0x83,
    0xc9, 0x0a, 0x83, 0xfe, 0x06, 0x0f, 0x45, 0xc1, 0x48, 0x83, 0xc4, 0x28, 0x5f, 0x5e, 0xc3,
];
/// An action's FIRST binding (`rcx` = manager `0xab778d0`, `rdx` = out
/// `{counter, binding}`, `r8` = `{u16 id, u8 user}`), detoured: it locks
/// `manager + 0x268`, has `BINDINGS` fill a vector with every binding of the
/// action and keeps only entry [0] (`0x50c48b..0x50c49a`).
const FIRST_BINDING: usize = 0x0050_c420;
/// `push r15; push r14; push rsi`.
const FIRST_BINDING_PROLOGUE: [u8; 5] = [0x41, 0x57, 0x41, 0x56, 0x56];
/// Up to and including the take of entry [0] (`0x50c420..0x50c4a3`).
const FIRST_BINDING_CODE: [u8; 0x83] = [
    0x41, 0x57, 0x41, 0x56, 0x56, 0x57, 0x53, 0x48, 0x81, 0xec, 0xc0, 0x00, 0x00, 0x00, 0x48, 0x8d,
    0xb1, 0x68, 0x02, 0x00, 0x00, 0x49, 0x89, 0xce, 0x4c, 0x89, 0xc3, 0x48, 0x89, 0xd7, 0x48, 0x89,
    0xf1, 0xe8, 0xfa, 0x86, 0xaf, 0xff, 0x4c, 0x8d, 0x7c, 0x24, 0x40, 0x48, 0x8d, 0x54, 0x24, 0x2c,
    0x49, 0x81, 0xc6, 0xc0, 0x02, 0x00, 0x00, 0x4d, 0x89, 0x7f, 0xf8, 0x49, 0xc7, 0x47, 0xf0, 0x08,
    0x00, 0x00, 0x00, 0x4c, 0x89, 0xf1, 0x0f, 0xb7, 0x03, 0x66, 0x89, 0x02, 0x8a, 0x43, 0x02, 0x48,
    0x8d, 0x5c, 0x24, 0x30, 0x49, 0x89, 0xd8, 0x88, 0x42, 0x02, 0xc6, 0x42, 0x03, 0x00, 0xe8, 0xfd,
    0x7a, 0xec, 0xff, 0x8b, 0x43, 0x04, 0x48, 0x85, 0xc0, 0x74, 0x78, 0x48, 0x8b, 0x4c, 0x24, 0x38,
    0x48, 0x8b, 0x11, 0x48, 0x89, 0x17, 0x4c, 0x8b, 0x41, 0x08, 0x4c, 0x89, 0x47, 0x08, 0x4d, 0x85,
    0xc0, 0x74, 0x11,
];
/// Every binding of an action (`rcx` = mapper `0xab77b90`, `rdx` = `{u16
/// id, u8 user}`, `r8` = vector `{u32 room, u32 count, entries}` of 16-byte
/// `{counter, binding}`), detoured: under the mapper lock it appends one
/// entry per pointer of the action record's list (`record + 4` count,
/// `record + 8` pointers; `0x501bdd0` gives the record).
const BINDINGS: usize = 0x003d_3f80;
/// `push r15; push r14; push r13; push r12`.
const BINDINGS_PROLOGUE: [u8; 8] = [0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54];
/// Up to and including its call of `0x501bdd0` (`0x3d3f80..0x3d3fc2`).
const BINDINGS_CODE: [u8; 0x42] = [
    0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xec, 0x48,
    0xc5, 0xf8, 0x29, 0x74, 0x24, 0x30, 0x48, 0x8d, 0x79, 0x08, 0x48, 0x89, 0xcb, 0x4c, 0x89, 0xc6,
    0x49, 0x89, 0xd6, 0x48, 0x89, 0xf9, 0xe8, 0x95, 0x0b, 0xc3, 0xff, 0x45, 0x0f, 0xb7, 0x06, 0x45,
    0x8a, 0x4e, 0x02, 0x48, 0x8b, 0x4b, 0x48, 0x8a, 0x93, 0x85, 0x27, 0x00, 0x00, 0xe8, 0x0e, 0x7e,
    0xc4, 0x04,
];
/// A binding: the walk needs `+8` non-null (`0x1b4e450`), its compiled
/// source is at `+0x10` (count `u32` at `+4`, 12-byte items at `+8`), and
/// `+0x41 == 1` says it is live (`0x20b6080`, `0x41cc4b0` skip the others).
const BINDING_WALKED: usize = 0x08;
const BINDING_SOURCES: usize = 0x10;
const BINDING_LIVE: usize = 0x41;
/// Its sequence state `u32` and its "fired" byte (logged with the lookup).
const BINDING_STATE: usize = 0x1c;
const BINDING_FIRED: usize = 0x40;
/// Entries of a binding vector read at most.
const MOST_BINDINGS: u32 = 16;
/// The title's icon lookups of an action's first binding: the return
/// address of each `call 0x50c420` (checked at install to be one) and the
/// function it is in. Every one passes the binding it gets to the icon walk
/// (`0x1b4e450` / `0x22d9ce0` -> `0x1b4e4a0`) or to the combined icon of
/// several actions (`0x22d9b00`, `-1` unless the sources are `PAD_*`).
const ICON_LOOKUPS: [(usize, &str); 6] = [
    (0x01b4_e405, "0x1b4e3d0 (an action's icons)"),
    (0x022d_9812, "0x22d97d0 (an action's icons by handle index)"),
    (0x022d_98d8, "0x22d98a0 (an action's icons by action index)"),
    (0x022d_9997, "0x22d9920 (several actions' icons)"),
    (0x022d_9e49, "0x22d9dd0 (several actions' icons)"),
    (0x022d_9ee2, "0x22d9dd0 (one action's icons)"),
];
/// The last input, `{param << 8 | device}` (the device in use).
const LAST_INPUT_FRAME: usize = 0x0ab7_b114;
/// The action records (`[+0] + id * 0x160`, hash at `+0x128`) and the current user byte.
const ACTION_RECORDS: usize = 0x0ab7_7bd8;
const ACTION_RECORD_SIZE: usize = 0x160;
const ACTION_RECORD_HASH: usize = 0x128;
const CURRENT_USER: usize = 0x0ab7_a315;

/// The title's "controller" event (`0x85e800` runs it each frame right
/// after `0x2232ff0`), detoured. Compared up to the event's send and the
/// device it keeps.
const DEVICE_EVENT: usize = 0x0085_ea30;
/// `push r14; push rsi; push rdi; push rbx`.
const DEVICE_EVENT_PROLOGUE: [u8; 5] = [0x41, 0x56, 0x56, 0x57, 0x53];
const DEVICE_EVENT_CODE: [u8; 0x14e] = [
    0x41, 0x56, 0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x38, 0xe8, 0x52, 0x9a, 0xb2, 0xff, 0x84, 0xc0,
    0x0f, 0x84, 0xef, 0x00, 0x00, 0x00, 0xe8, 0x35, 0xd0, 0x5e, 0x04, 0x69, 0x0d, 0xa3, 0x0a, 0xe7,
    0x06, 0xe8, 0x03, 0x00, 0x00, 0x89, 0xc6, 0x2b, 0x05, 0x6b, 0x02, 0x06, 0x06, 0x39, 0xc8, 0x0f,
    0x82, 0xd0, 0x00, 0x00, 0x00, 0x8b, 0x3d, 0xa9, 0xc6, 0x31, 0x0a, 0x89, 0xf8, 0xc1, 0xe8, 0x08,
    0xa9, 0x00, 0xe0, 0x00, 0x00, 0x0f, 0x84, 0xba, 0x00, 0x00, 0x00, 0x40, 0x80, 0xff, 0x1f, 0x0f,
    0x87, 0xfb, 0x00, 0x00, 0x00, 0x89, 0xf8, 0x48, 0x8d, 0x0d, 0x3a, 0x2a, 0x25, 0x09, 0x83, 0xe0,
    0x1f, 0x48, 0x83, 0x3c, 0xc1, 0x00, 0x0f, 0x84, 0xe4, 0x00, 0x00, 0x00, 0x89, 0xf9, 0xe8, 0x8d,
    0xbd, 0xee, 0xff, 0x48, 0x89, 0xc3, 0x4c, 0x8d, 0x74, 0x24, 0x34, 0x48, 0x89, 0xda, 0x4c, 0x89,
    0xf1, 0xe8, 0x2a, 0x02, 0x00, 0x00, 0x41, 0x8b, 0x06, 0x89, 0xf1, 0x2b, 0x0d, 0x0b, 0x02, 0x06,
    0x06, 0x48, 0x89, 0x44, 0x24, 0x28, 0x3b, 0x0d, 0x64, 0x0a, 0xe7, 0x06, 0x76, 0x0d, 0x80, 0x3d,
    0xf0, 0x01, 0x06, 0x06, 0x00, 0x0f, 0x84, 0xac, 0x00, 0x00, 0x00, 0x40, 0x80, 0xff, 0xff, 0x74,
    0x33, 0x48, 0x85, 0xdb, 0x74, 0x2e, 0x48, 0x89, 0xd9, 0xe8, 0x32, 0x01, 0x00, 0x00, 0x48, 0x85,
    0xc0, 0x74, 0x10, 0x48, 0x89, 0xc1, 0xe8, 0x55, 0x02, 0x00, 0x00, 0x84, 0xc0, 0x0f, 0x85, 0xe4,
    0x00, 0x00, 0x00, 0x48, 0x89, 0xd9, 0xe8, 0x85, 0x01, 0x00, 0x00, 0x48, 0x85, 0xc0, 0x0f, 0x85,
    0x98, 0x00, 0x00, 0x00, 0x8a, 0x05, 0xaa, 0x01, 0x06, 0x06, 0x40, 0x80, 0xff, 0xff, 0x0f, 0x94,
    0xc1, 0x40, 0x38, 0xf8, 0x0f, 0x94, 0xc2, 0x08, 0xca, 0x80, 0xfa, 0x01, 0x75, 0x11, 0x40, 0x88,
    0x3d, 0x8f, 0x01, 0x06, 0x06, 0x48, 0x83, 0xc4, 0x38, 0x5b, 0x5f, 0x5e, 0x41, 0x5e, 0xc3, 0x83,
    0x3d, 0x82, 0x01, 0x06, 0x06, 0x00, 0x75, 0x10, 0xb9, 0x03, 0x40, 0xaa, 0x84, 0xe8, 0xce, 0x02,
    0x00, 0x00, 0x8a, 0x05, 0x6c, 0x01, 0x06, 0x06, 0x40, 0x38, 0xf8, 0x74, 0x14, 0x4c, 0x8d, 0x44,
    0x24, 0x28, 0xb9, 0x68, 0xfd, 0xbc, 0xce, 0x31, 0xd2, 0x45, 0x31, 0xc9, 0xe8, 0x8f, 0x07, 0x53,
    0x00, 0x40, 0x88, 0x3d, 0x4c, 0x01, 0x06, 0x06, 0x89, 0x35, 0x4a, 0x01, 0x06, 0x06,
];
const ENGAGED_JUMP_CODE: [u8; 5] = [0xe9, 0x0b, 0x00, 0x00, 0x00];
const ENGAGED_CODE: [u8; 0x22] = [
    0x48, 0x83, 0xec, 0x28, 0xe8, 0x67, 0x01, 0xee, 0x04, 0xa8, 0xfc, 0x75, 0x0e, 0x83, 0xe0, 0x03,
    0x89, 0xc1, 0x48, 0x83, 0xc4, 0x28, 0xe9, 0x55, 0x11, 0xea, 0x04, 0x31, 0xc0, 0x48, 0x83, 0xc4,
    0x28, 0xc3,
];
const DEVICE_OBJECT_CODE: [u8; 0x41] = [
    0x56, 0x53, 0x48, 0x83, 0xec, 0x28, 0x89, 0xcb, 0x48, 0x8d, 0x0d, 0x89, 0x6d, 0x36, 0x09, 0xe8,
    0xfc, 0xa2, 0x8b, 0xff, 0x80, 0xfb, 0x1f, 0x77, 0x10, 0x0f, 0xb6, 0xc3, 0x48, 0x8d, 0x0d, 0x75,
    0x6c, 0x36, 0x09, 0x48, 0x8b, 0x34, 0xc1, 0xeb, 0x02, 0x31, 0xf6, 0x48, 0x8d, 0x0d, 0x66, 0x6d,
    0x36, 0x09, 0xe8, 0x49, 0x32, 0x65, 0x04, 0x48, 0x89, 0xf0, 0x48, 0x83, 0xc4, 0x28, 0x5b, 0x5e,
    0xc3,
];
const DEVICE_KIND_CODE: [u8; 0x6c] = [
    0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x20, 0x48, 0x89, 0xce, 0x48, 0x85, 0xd2, 0x74, 0x3c, 0x48,
    0x89, 0xd1, 0x48, 0x89, 0xd3, 0xe8, 0x26, 0xff, 0xff, 0xff, 0x48, 0x89, 0xd9, 0x48, 0x89, 0xc7,
    0xe8, 0x8b, 0xff, 0xff, 0xff, 0x48, 0x85, 0xff, 0x74, 0x28, 0x48, 0x8b, 0x07, 0x48, 0x89, 0xf9,
    0xff, 0x50, 0x68, 0xb9, 0x3b, 0xbc, 0xa2, 0x49, 0x83, 0xf8, 0x06, 0x73, 0x25, 0x89, 0xc0, 0x48,
    0x8d, 0x0d, 0x5a, 0x64, 0x9a, 0x05, 0x8b, 0x0c, 0x81, 0xeb, 0x17, 0xb9, 0xeb, 0xfc, 0x8f, 0x2e,
    0xeb, 0x10, 0x48, 0x85, 0xc0, 0xb8, 0xeb, 0xfc, 0x8f, 0x2e, 0xb9, 0x69, 0xba, 0x73, 0x35, 0x0f,
    0x44, 0xc8, 0x89, 0x0e, 0x48, 0x83, 0xc4, 0x20, 0x5b, 0x5f, 0x5e, 0xc3,
];
/// `0x388490` (what `0x85ea30` calls first) jumps to `0x3884a0`: a user is
/// engaged.
const ENGAGED_JUMP: usize = 0x0038_8490;
const ENGAGED: usize = 0x0038_84a0;
/// A device's object by its byte (`ecx`), under the devices' lock.
const DEVICE_OBJECT: usize = 0x0074_a830;
/// A device's kind, the event's argument (`rcx` = out `u32`, `rdx` = device).
const DEVICE_KIND: usize = 0x0085_ece0;
/// The title's event send (`ecx` = event, `rdx`, `r8` = argument, `r9`), as
/// `0x85ea30` calls it (the call is in its compared code).
const SEND_EVENT: usize = 0x00d8_f300;
/// The "controller" event.
const CONTROLLER_EVENT: u32 = 0xcebc_fd68;
/// The device `0x85ea30` announced last (a byte).
const ANNOUNCED_DEVICE: usize = 0x068b_ecc4;
/// The title's device list (32 pointers), as `0x85ea30` checks a device.
const DEVICE_LIST: usize = 0x09ab_14c8;
/// No device.
const NO_DEVICE: u8 = 0xff;

/// The list's room (6 icons) and where its count is.
const LIST_ROOM: i32 = 6;
const LIST_COUNT: usize = 0x18;
/// Items read of a source list at most.
const MOST_ITEMS: u32 = 32;
const NO_SOURCE: u32 = 0xf000;
const HIDDEN_ITEM: u8 = 4;
/// Distinct (action, device, icons) lines at most, and the summary's period.
const MOST_LINES: usize = 600;
const SUMMARY_EVERY_US: u64 = 5_000_000;

static BASE: AtomicUsize = AtomicUsize::new(0);
static IMAGE_SIZE: AtomicUsize = AtomicUsize::new(0);
static ORIGINAL_PAIR_ICONS: AtomicUsize = AtomicUsize::new(0);
static ORIGINAL_SOURCES: AtomicUsize = AtomicUsize::new(0);
static ORIGINAL_ICON: AtomicUsize = AtomicUsize::new(0);
static ORIGINAL_COMBINED: AtomicUsize = AtomicUsize::new(0);
static ORIGINAL_FIRST_BINDING: AtomicUsize = AtomicUsize::new(0);
static ORIGINAL_BINDINGS: AtomicUsize = AtomicUsize::new(0);
static ACTIVE: AtomicBool = AtomicBool::new(false);

// ---------------------------------------------------------------------------
// The stick minigames' HUD: the
// panels of the singleton `[0x9e24dd8]` (`0x2271e70`, `0x2272000`,
// `0x22722a0`) set their stick icon with `0x2271c80(hud, dl = slot, r8d =
// icon)`, `icon = 0x11 + 9 * b`: 17 the left stick, 26 the right stick, a
// number fixed in the code that goes through no action nor source, so the
// prompts' hooks above never see it. With the keyboard and mouse in use and
// a stick minigame whose right-stick axes take the mouse on
// (`crate::contextprobe::mouse_axis_context_listed`), 26 becomes the movie's
// own mouse picture (`Main_Button_0x20a`, `MOUSE_X`'s), and 17 the combined
// icon of the keys the key table gives the left stick's actions in the
// context on (WASD by default), when the movie has it.
// ---------------------------------------------------------------------------

/// `0x2271c80`: `movzx eax, dl; lea rax, [rax + rax*2]; shl eax, 4; mov
/// [rcx + rax + 0x1a8], r8d; mov dword [rcx + rax + 0x1d4], 0; jmp
/// 0x5727160` (a leaf; the tail call reads only `rcx`).
const STICK_HUD_ICON: usize = 0x0227_1c80;
/// The first four instructions (18 bytes, no branch nor RIP-relative operand).
const STICK_HUD_ICON_PROLOGUE: [u8; 18] = [
    0x0f, 0xb6, 0xc2, 0x48, 0x8d, 0x04, 0x40, 0xc1, 0xe0, 0x04, 0x44, 0x89, 0x84, 0x01, 0xa8, 0x01, 0x00, 0x00,
];
/// The whole function, the tail jump included.
const STICK_HUD_ICON_CODE: [u8; 0x22] = [
    0x0f, 0xb6, 0xc2, 0x48, 0x8d, 0x04, 0x40, 0xc1, 0xe0, 0x04, 0x44, 0x89, 0x84, 0x01, 0xa8, 0x01, 0x00, 0x00,
    0xc7, 0x84, 0x01, 0xd4, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xe9, 0xbe, 0x54, 0x4b, 0x03,
];
/// The left and the right stick's icon numbers (`0x11 + 9 * b`).
const LEFT_STICK_ICON: u32 = 17;
const RIGHT_STICK_ICON: u32 = 26;
/// `MOUSE_X`, whose native picture is the mouse moving.
const MOUSE_X_SOURCE: u32 = 0x100a;
static ORIGINAL_STICK_HUD: AtomicUsize = AtomicUsize::new(0);
static STICK_HUD_SWAPS: AtomicU64 = AtomicU64::new(0);
/// Calls of the setter so far, and how many are logged one by one.
static STICK_HUD_CALLS: AtomicU64 = AtomicU64::new(0);
const STICK_HUD_CALL_LINES: u64 = 64;
/// A mouse-axes context asked for this recently counts for the HUD.
const STICK_HUD_ASKED_US: u64 = 250_000;

type StickHudFn = unsafe extern "C" fn(usize, u32, u32, usize) -> u64;

/// In place of `0x2271c80`: the right stick's icon becomes the mouse's while
/// the mouse drives the minigame's stick, then the title's function.
unsafe extern "C" fn stick_hud_icon_hook(hud: usize, slot: u32, icon: u32, r9: usize) -> u64 {
    let mut given = icon;
    // A mouse-axes minigame is on (slot top at the tick or the title's
    // list), or was just asked for: the HUD may be set up in the frame of the
    // request, before the next tick (measured: no swap with "listed" only).
    let listed = crate::contextprobe::mouse_axis_context_listed() == Some(true);
    let asked = crate::contextprobe::mouse_axis_context_asked(STICK_HUD_ASKED_US);
    let kbm = keyboard_in_use();
    let mouse = larp_game::prompts::native_number(MOUSE_X_SOURCE);
    if icon == RIGHT_STICK_ICON
        && (listed || asked != 0)
        && kbm
        && let Some(mouse) = mouse
    {
        given = mouse;
        STICK_HUD_SWAPS.fetch_add(1, Ordering::Relaxed);
    }
    // The left stick (`0x2272000` slot 0 of the two-stick lockpick
    // `D8F9E406`, the `E6D44067` minigame's panel): the combined icon of the
    // keys the key table gives the left stick's actions of the context on
    // (measured: WASD = `0x303` by default,
    // a remapped stick its own combined icon). No mouse context needed.
    let mut stick_context = 0u32;
    if icon == LEFT_STICK_ICON && kbm {
        let bindings = crate::keymap::bindings();
        for context in crate::contextprobe::contexts_now(STICK_HUD_ASKED_US) {
            if let Some(keys) = stick_keys(&bindings, context, true)
                && let Some((number, combo)) = native_combo(&keys)
                && combo.len() == 4
            {
                given = number;
                stick_context = context;
                STICK_HUD_SWAPS.fetch_add(1, Ordering::Relaxed);
                break;
            }
        }
    }
    // The first calls, always (what the title asks for and why we did or did
    // not swap): the swap's conditions are measured, not assumed. Icon 17
    // (the left stick) is logged only: its picture is not proven.
    if STICK_HUD_CALLS.fetch_add(1, Ordering::Relaxed) < STICK_HUD_CALL_LINES {
        tracing::info!(
            slot = slot & 0xff,
            icon,
            given = format_args!("{given:#x}"),
            swapped = given != icon,
            mouse_axis_listed = listed,
            mouse_axis_asked = %crate::contextprobe::context_label(asked),
            keyboard_in_use = kbm,
            native_mouse_icon = ?mouse,
            left_stick_context = %crate::contextprobe::context_label(stick_context),
            shows = %native_icon_text(given),
            position_context = %crate::contextprobe::context_label(crate::contextprobe::position_axis_context()),
            swaps = STICK_HUD_SWAPS.load(Ordering::Relaxed),
            frame = larp_gpu::frame::current(),
            "prompt icons: stick minigame HUD setter 0x2271c80 called (17 = left stick -> the combined icon of its keys in the context on; 26 = right stick -> 0x20a the mouse while a mouse-axes minigame is on or asked in the last 250 ms; keyboard in use)"
        );
    }
    let original = ORIGINAL_STICK_HUD.load(Ordering::Acquire);
    // SAFETY: the detour stored the copy before the hook could be reached;
    // the title's own arguments, only the icon number changed.
    unsafe { std::mem::transmute::<usize, StickHudFn>(original)(hud, slot, given, r9) }
}

/// Places the stick HUD's hook (after the prompts' hooks).
///
/// # Safety
/// `base` is the mapped title image and no title thread runs yet.
unsafe fn install_stick_hud(base: usize) {
    if !bytes_match(base, STICK_HUD_ICON, &STICK_HUD_ICON_CODE) {
        tracing::warn!(
            at = format_args!("{:#x}", PREFERRED + STICK_HUD_ICON),
            "prompt icons: not build 1.0.2.1's 0x2271c80: the stick minigames keep the pad's stick icons"
        );
        return;
    }
    // SAFETY: the caller's promise; whole instructions without branches or
    // RIP-relative operands at the function's entry; nothing jumps inside.
    match unsafe {
        larp_loader::detour(
            base + STICK_HUD_ICON,
            &STICK_HUD_ICON_PROLOGUE,
            &[],
            stick_hud_icon_hook as *const () as usize,
            &ORIGINAL_STICK_HUD,
        )
    } {
        Ok(()) => tracing::info!(
            at = format_args!("{:#x}", PREFERRED + STICK_HUD_ICON),
            "prompt icons: stick minigame HUD hook placed: icon 26 (right stick) -> 0x20a (the mouse) while a mouse-axes minigame is on and the keyboard is in use"
        ),
        Err(e) => tracing::warn!(error = %e, "prompt icons: the stick minigame HUD hook was not placed"),
    }
}
/// The host had a pad (XInput or PlayStation) when the hook was placed.
static HOST_PAD: AtomicBool = AtomicBool::new(false);

/// The keys each action shows first, by the action's hash (the joaat the
/// action records hold): the slots of the per-action key table
/// (`crate::keymap`), read once at install (no lock of that table is
/// taken from the title's threads). Esc on the pause actions is also the key
/// it reaches the mapper as there (`keymap::KEY_ESC_GAME`).
static KEY_ORDER: OnceLock<HashMap<u32, Vec<u32>>> = OnceLock::new();

/// The action's keys in the key table's order, but with its route by prompt
/// active (its prompt on screen now) the routed key's alias first: the icon
/// shows the key that does it now ("Arrombar": F, not the R of the blow).
fn key_order_now(hash: u32, order: &[u32]) -> std::borrow::Cow<'_, [u32]> {
    match crate::keymap::prompt_alias_on_screen(hash) {
        Some(alias) => {
            let mut keys = vec![alias];
            keys.extend(order.iter().copied().filter(|&k| k != alias));
            std::borrow::Cow::Owned(keys)
        }
        None => std::borrow::Cow::Borrowed(order),
    }
}

fn key_order_of_table() -> HashMap<u32, Vec<u32>> {
    let mut order: HashMap<u32, Vec<u32>> = HashMap::new();
    for binding in crate::keymap::bindings() {
        if binding.dir != crate::keymap::Dir::Button {
            continue;
        }
        let keys = order.entry(binding.action_hash).or_default();
        for key in binding.keys.into_iter().flatten() {
            keys.push(key);
            if key == crate::keymap::KEY_ESCAPE {
                keys.push(crate::keymap::KEY_ESC_GAME);
            }
            // A key routed by context reaches the mapper as its alias (drawn as the key).
            if let Some(alias) = crate::keymap::routed_param(&binding, key) {
                keys.push(alias);
            }
        }
    }
    order
}

/// The key sets of the key table's axis bindings (per action, the slot's
/// keys in the order up, left, down, right), for the combined icons.
/// The keys of one stick's actions own to `context` (`PAD_LX`/`PAD_LY` for
/// the left, `PAD_RX`/`PAD_RY` for the right), in the order up, left, down,
/// right (a combined icon's); `None` unless all four have a key.
fn stick_keys(bindings: &[crate::keymap::Binding], context: u32, left: bool) -> Option<Vec<u32>> {
    use crate::keymap::Dir;
    let axes: [&str; 2] = if left { ["PAD_LX", "PAD_LY"] } else { ["PAD_RX", "PAD_RY"] };
    let mut keys = [None; 4];
    for b in bindings {
        if !b.own_contexts.contains(&context) || !axes.contains(&b.pad.split('/').next().unwrap_or("")) {
            continue;
        }
        let at = match b.dir {
            Dir::Up => 0,
            Dir::Left => 1,
            Dir::Down => 2,
            Dir::Right => 3,
            Dir::Button => continue,
        };
        if keys[at].is_none() {
            keys[at] = b.keys.iter().flatten().next().copied();
        }
    }
    keys.iter().copied().collect()
}

fn axis_key_sets() -> Vec<Vec<u32>> {
    use crate::keymap::Dir;
    let mut by_action: HashMap<u32, [[Option<u32>; 4]; 2]> = HashMap::new();
    for binding in crate::keymap::bindings() {
        let at = match binding.dir {
            Dir::Up => 0,
            Dir::Left => 1,
            Dir::Down => 2,
            Dir::Right => 3,
            Dir::Button => continue,
        };
        let slots = by_action.entry(binding.action_hash).or_default();
        for (slot, key) in binding.keys.iter().enumerate() {
            slots[slot][at] = *key;
        }
    }
    let mut sets: Vec<Vec<u32>> = Vec::new();
    // Each context's whole sticks (its two axis actions together, as the
    // stick minigames' HUD shows them): a remapped stick gets its icon too.
    let bindings = crate::keymap::bindings();
    let mut contexts: Vec<u32> =
        bindings.iter().filter(|b| b.dir != Dir::Button).flat_map(|b| b.own_contexts.iter().copied()).collect();
    contexts.sort_unstable();
    contexts.dedup();
    for context in contexts {
        for left in [true, false] {
            if let Some(keys) = stick_keys(&bindings, context, left)
                && !sets.contains(&keys)
            {
                sets.push(keys);
            }
        }
    }
    for slots in by_action.values() {
        for slot in slots {
            let keys: Vec<u32> = slot.iter().flatten().copied().collect();
            if keys.len() >= 2 && !sets.contains(&keys) {
                sets.push(keys);
            }
        }
    }
    sets.sort();
    sets
}

/// An action without a key source shows the stand-in pad's key while the
/// stand-in pad still binds keys (`crate::keymap::pad_keys_off`).
fn fallback_virtual() -> bool {
    !crate::keymap::pad_keys_off()
}

/// The hook is in.
pub fn active() -> bool {
    ACTIVE.load(Ordering::Relaxed)
}

fn base() -> usize {
    BASE.load(Ordering::Acquire)
}

fn read_u32(rva: usize) -> u32 {
    // SAFETY: an RVA inside the mapped image (checked against its size at install).
    unsafe { ((base() + rva) as *const u32).read_volatile() }
}

fn now_us() -> u64 {
    static START: LazyLock<Instant> = LazyLock::new(Instant::now);
    START.elapsed().as_micros() as u64
}

fn is_key_or_mouse(param: u32) -> bool {
    param <= 0xff || (0x1000..0x100c).contains(&param)
}

// ---------------------------------------------------------------------------
// The device in use.
// ---------------------------------------------------------------------------

/// 0 = not decided yet, 1 = keyboard and mouse, 2 = pad.
static LAST_DEVICE: AtomicU8 = AtomicU8::new(0);

/// Whether the keyboard and mouse are in use, as the title says:
/// a key, the mouse or the cursor last -> keyboard; a pad input last -> the
/// pad, but from the keyboard only for a real pad's press (a host pad active
/// in the last 0.3 s, `gameinput::host_pad_recent`) while the stand-in pad
/// can echo the keyboard (`crate::lastinput::stand_in_echoes`); from the pad it stays the
/// pad while the last input is the pad.
fn keyboard_in_use() -> bool {
    let (kbm, last, why) = {
    let last = read_u32(LAST_INPUT_FRAME);
    let host_pad = HOST_PAD.load(Ordering::Relaxed);
    match (last >> 8) & 0xf000 {
        _ if last == 0 => (!host_pad, last, "no input yet: the host's pads at start"),
        0x0000 | 0x1000 | 0x2000 => (true, last, "the title's last input is a key, the mouse or the cursor"),
        0x3000 if crate::lastinput::active() => {
            (false, last, "the title's last input is the pad (crate::lastinput keeps it to real input: the stand-in pad's echo left out)")
        }
        0x3000 if !crate::lastinput::stand_in_echoes() => {
            (false, last, "the title's last input is the pad (the stand-in pad sends nothing for the keyboard and mouse)")
        }
        0x3000 if crate::modules::gameinput::host_pad_recent() => {
            (false, last, "the title's last input is the pad, and a host pad pressed something in the last 0.3 s")
        }
        0x3000 if LAST_DEVICE.load(Ordering::Relaxed) == 2 => (false, last, "the title's last input is the pad: as before"),
        0x3000 => (
            true,
            last,
            "the title's last input is the pad, but no host pad pressed anything: the stand-in pad's echo of the keyboard/mouse",
        ),
        _ => match LAST_DEVICE.load(Ordering::Relaxed) {
            2 => (false, last, "another source: as before"),
            _ => (true, last, "another source: as before"),
        },
    }
    };
    let now = if kbm { 1 } else { 2 };
    if LAST_DEVICE.swap(now, Ordering::Relaxed) != now {
        tracing::info!(
            device = if kbm { "keyboard+mouse" } else { "pad" },
            why,
            last_input = format_args!("{last:#010x}"),
            source = %param_label(last >> 8),
            frame = larp_gpu::frame::current(),
            "prompt icons: the device the prompts follow changed ([0xab7b114], the title's device in use)"
        );
    }
    kbm
}

// ---------------------------------------------------------------------------
// The walk of one action's sources, per thread.
// ---------------------------------------------------------------------------

/// Why the icon function gave what it gave.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Why {
    /// The title's own answer.
    #[default]
    Title,
    /// The action's key source, its native icon.
    NativeKey,
    /// A pad source of an action that has a key source: no icon.
    PadHidden,
    /// A pad source of an action without a key source: the stand-in pad's key.
    VirtualKey,
}

#[derive(Clone, Copy, Default)]
struct Walk {
    on: bool,
    keyboard: bool,
    list: usize,
    /// The action's key source picked: its item's `param` and `param2`.
    chosen: Option<(u32, u32)>,
    /// Or the combined icon of the action's keys (an axis: `W` over `A S
    /// D`), with its keys.
    combo: Option<(u32, &'static [u32])>,
    /// What the icon function gave: `(param, icon, why)`.
    gave: [(u32, i32, Why); 8],
    given: u8,
    /// The action's first sources (`param`), and how many it has.
    sources: [u32; 6],
    source_count: u8,
}

thread_local! {
    /// The action `0x1b4e3d0` looks up now, on this thread.
    static ACTION: Cell<Option<(u16, u8)>> = const { Cell::new(None) };
    /// The walk `0x1b4e4a0` does now, on this thread.
    static WALK: Cell<Walk> = Cell::new(Walk::default());
    /// A `0x50c420` runs now on this thread with the keyboard in use; the
    /// `0x3d3f80` inside it takes it.
    static ARMED: Cell<Option<Armed>> = const { Cell::new(None) };
}

/// The icon lookup `0x50c420` does now: the action and the caller's return
/// address (RVA).
#[derive(Clone, Copy)]
struct Armed {
    id: u16,
    user: u8,
    caller: usize,
    /// One of [`ICON_LOOKUPS`] (else another caller, with
    /// [`FIRST_BINDING_KEYS`]).
    icon: bool,
}

/// `LARP_FIRST_BINDING_KEYS` (`larp_core::switch`; on unless set off): with
/// the keyboard and mouse in use, the title's gameplay readers of `0x50c420`
/// ([`GAMEPLAY_READERS`]: a held press, a press, a double press, a fired
/// action) get the action's active binding, else its live key/mouse
/// binding, in entry [0] ([`gameplay_pick`]), so they follow the key that
/// drives it. Any other caller is left alone.
static FIRST_BINDING_KEYS: LazyLock<bool> =
    LazyLock::new(|| larp_core::switch::tri("LARP_FIRST_BINDING_KEYS").unwrap_or(true));

/// The title's gameplay readers of an action's binding: the return
/// addresses (RVAs, build 1.0.2.1) of their `0x50c420` calls on the binding
/// manager `[0xab778d0]`, each of which reads the binding it gets (its
/// sequence state `+0x1c`, its fired bytes `+0x40`/`+0x41`) and lets it go.
/// Read in the binary and seen in the logs; the other callers (the icon
/// lookups, [`ICON_LOOKUPS`]; `0x12e18ed`/`0x199bece`, on another manager,
/// and the menus' `0x22d692f`/`0x22d69e3`/`0x22dd3eb`) are not readers of a
/// press.
const GAMEPLAY_READERS: [(usize, &str); 7] = [
    (0x0050_c3eb, "0x50c3c0 (the action not pressed: state 0..=3, not fired)"),
    (0x0089_f812, "0x89f7a0 (a held press: state 5 or 6)"),
    (0x0173_6fb2, "0x1736ef0 (a press: state 4..)"),
    (0x018a_8018, "0x18a7fc0 (a double press / fired, first action)"),
    (0x018a_8053, "0x18a7fc0 (a double press / fired, second action)"),
    (0x018a_8088, "0x18a7fc0 (a double press / fired, third action)"),
    (0x056c_5ccf, "0x56c5bb0 (a fired action: state 7 or fired)"),
];

/// The gameplay reader at `rva` ([`GAMEPLAY_READERS`]).
fn gameplay_reader(rva: usize) -> Option<&'static str> {
    GAMEPLAY_READERS.iter().find(|&&(at, _)| at == rva).map(|&(_, what)| what)
}

/// The callers of `0x50c420` neither an icon lookup nor a gameplay reader,
/// each named once in the log (left alone).
static UNKNOWN_CALLERS: LazyLock<Mutex<HashSet<usize>>> = LazyLock::new(Default::default);

/// What a gameplay reader gets in entry [0] of the action's bindings
/// (`seen`, the title's order; `order`, the action's keys in the key
/// table's order): the binding pressed now (with a key or mouse input
/// first), else the live binding with a key or mouse input (the table's
/// first slot first). `None`: leave the title's order. The flag: picked
/// because pressed.
fn gameplay_pick(seen: &[Option<BindingSeen>], order: Option<&[u32]>) -> (Option<usize>, bool) {
    let first = |fits: &dyn Fn(&BindingSeen) -> bool| seen.iter().position(|b| b.as_ref().is_some_and(fits));
    if let Some(at) = first(&|b| b.active() && !b.inputs.is_empty()).or_else(|| first(&|b| b.active())) {
        return (Some(at), true);
    }
    let by_order = order.and_then(|wanted| {
        wanted.iter().find_map(|&k| seen.iter().position(|b| b.as_ref().is_some_and(|b| b.live && b.inputs.contains(&k))))
    });
    (by_order.or_else(|| first(&|b| b.live && !b.inputs.is_empty())), false)
}

/// A binding's sequence states that mean it is being pressed now
/// (`+0x1c`, with the "fired" byte): the active binding of [`FIRST_BINDING_KEYS`].
const ACTIVE_STATES: std::ops::RangeInclusive<u32> = 4..=7;

/// A value of the title's memory, through `crate::memcheck`'s guarded copy
/// (`None` when the copy faults).
///
/// # Safety
/// As `crate::memcheck::read`: `at..at + size_of::<T>()` is title memory that
/// no Rust value owns or borrows during the call, of an object alive for it.
unsafe fn title_read<T: crate::memcheck::Plain>(at: usize) -> Option<T> {
    // SAFETY: the caller's promise.
    unsafe { crate::memcheck::read(at) }
}

/// [`title_read`] of `buf.len()` bytes.
///
/// # Safety
/// As `crate::memcheck::read_bytes`: `at..at + buf.len()` is title memory as
/// for [`title_read`], and does not overlap `buf`.
unsafe fn title_read_bytes(at: usize, buf: &mut [u8]) -> bool {
    // SAFETY: the caller's promise.
    unsafe { crate::memcheck::read_bytes(at, buf) }
}

/// The `{u16 id, u8 user}` pair at `key`, read through `crate::memcheck`
/// (committed, readable, no guard page; the copy survives a page gone).
///
/// # Safety
/// `key` points to the title's `{u16 id, u8 user}` action pair that a hooked title call was
/// given (title memory, alive for that call; no Rust value owns or borrows it).
unsafe fn read_pair(key: usize) -> Option<(u16, u8)> {
    // SAFETY: every address here is `key`, the caller's promise.
    unsafe {
        if key < 0x1_0000 {
            return None;
        }
        let b: [u8; 3] = title_read(key)?;
        Some((u16::from_le_bytes([b[0], b[1]]), b[2]))
    }
}

/// The hashes read per `{id, user}` (an action's record does not move to
/// another action), so each record is checked and read once.
static ACTION_HASHES: LazyLock<Mutex<HashMap<(u16, u8), Option<u32>>>> = LazyLock::new(|| Mutex::new(HashMap::new()));
const MOST_ACTION_HASHES: usize = 4096;

/// The hash the action record of `{id, user}` holds (as `0xbb77e0` reads it),
/// read only after the record's memory is checked.
fn action_hash(id: u16, user: u8) -> Option<u32> {
    // SAFETY: every address here is read out of the title's action manager: its records' table at
    // the image global `0xab77bd8`, which lives for the title's run (title memory no Rust value
    // owns or borrows).
    unsafe {
        if let Some(&known) = ACTION_HASHES.lock().unwrap_or_else(|e| e.into_inner()).get(&(id, user)) {
            return known;
        }
        let base = base();
        // SAFETY: bytes of the image (checked at install).
        let (records, current) = (
                ((base + ACTION_RECORDS) as *const usize).read_volatile(),
                ((base + CURRENT_USER) as *const u8).read_volatile(),
            );
        if id == 0 || user == 0 || user != current || records < 0x1_0000 {
            return None;
        }
        let at = records + usize::from(id) * ACTION_RECORD_SIZE + ACTION_RECORD_HASH;
        // The record the title's `0x501bdd0` gives for this pair (read by the
        // title for the same pairs, `0xbb77e0`), checked and read through
        // `crate::memcheck`; read only.
        let hash = title_read::<u32>(at).filter(|&h| h != 0);
        let mut known = ACTION_HASHES.lock().unwrap_or_else(|e| e.into_inner());
        if known.len() < MOST_ACTION_HASHES {
            known.insert((id, user), hash);
        }
        hash
    }
}

fn action_text(action: Option<(u16, u8)>) -> (String, u32) {
    let Some((id, user)) = action else {
        return ("? (not through 0x1b4e3d0)".to_owned(), 0);
    };
    let hash = action_hash(id, user).unwrap_or(0);
    // The id is the action record's id, not the enum index (INPUT_GAME_MENU_ACCEPT
    // is enum 425 and record id 597): the name comes from the hash only.
    let name = match action_by_hash(hash) {
        Some(name) => name.to_owned(),
        None => format!("id {id} ({hash:#010x})"),
    };
    (name, hash)
}

/// The key source of an action's sources to show, with the keyboard.
///
/// # Safety
/// `sources` is the title's source list `0x1b4e4a0` is about to walk.
unsafe fn pick(sources: usize, walk: &mut Walk) {
    // SAFETY: every address here is `sources` (the caller's promise: the compiled sources the
    // hooked `0x1b4e4a0` call walks) and the items read out of it; the UI or game thread running
    // that title call is inside this hook.
    unsafe {
        if sources == 0 {
            return;
        }
        // SAFETY: the fields `0x1b4e4a0` reads, by contract.
        let (count, items) = (
                ((sources + 4) as *const u32).read_unaligned().min(MOST_ITEMS),
                ((sources + 8) as *const usize).read_unaligned(),
            );
        if count == 0 || items < 0x1_0000 {
            return;
        }
        let mut candidates: Vec<(u32, u32)> = Vec::new();
        let mut keys: Vec<u32> = Vec::new();
        for i in 0..count as usize {
            let item = items + i * 12;
            // SAFETY: the items `0x1b4e4a0` walks (`count` of 12 bytes).
            let (param, param2, flags) = (
                    (item as *const u32).read_unaligned(),
                    ((item + 4) as *const u32).read_unaligned(),
                    ((item + 8) as *const u8).read(),
                );
            if usize::from(walk.source_count) < walk.sources.len() {
                walk.sources[usize::from(walk.source_count)] = param;
            }
            walk.source_count = walk.source_count.saturating_add(1);
            // An item with a second parameter gets the title's combined icon
            // (`0x22d9860`) only for the D-pad (`0x22d6f00` classes `PAD_LUP` ..
            // `PAD_LLEFT` alone); keys fall back to the icon function, for both.
            if flags & HIDDEN_ITEM != 0 {
                continue;
            }
            if is_key_or_mouse(param) && native_icon(param).is_some() {
                candidates.push((param, param2));
                keys.push(param);
            }
            if is_key_or_mouse(param2) && native_icon(param2).is_some() {
                keys.push(param2);
            }
        }
        // Two or more keys of an axis: their combined icon, as the pad's D-pad pair.
        if keys.len() >= 2
            && let Some(combo) = native_combo(&keys)
        {
            walk.combo = Some(combo);
            return;
        }
        let preferred = ACTION
            .with(Cell::get)
            .and_then(|(id, user)| action_hash(id, user))
            .zip(KEY_ORDER.get())
            .and_then(|(hash, order)| {
                key_order_now(hash, order.get(&hash)?)
                    .iter()
                    .find_map(|&wanted| candidates.iter().copied().find(|&(param, _)| param == wanted))
            });
        walk.chosen = preferred.or_else(|| candidates.first().copied());
    }
}

// ---------------------------------------------------------------------------
// The detours.
// ---------------------------------------------------------------------------

/// The hooks that stand in for the title's lookups (`0x1b4e3d0`,
/// `0x1b4e4a0`, `0x22d9860`, `0x50c420`, `0x3d3f80`): their entries, and the
/// calls of the title's own function they make. Each entry calls it exactly
/// once, so the ~5 s line shows both counts equal.
static LOOKUP_ENTRIES: AtomicU64 = AtomicU64::new(0);
static LOOKUP_ORIGINAL_CALLS: AtomicU64 = AtomicU64::new(0);

/// A hook of [`LOOKUP_ENTRIES`] entered.
fn lookup_entered() {
    LOOKUP_ENTRIES.fetch_add(1, Ordering::Relaxed);
}

/// The title's own function called by a hook of [`LOOKUP_ENTRIES`].
fn original_called() {
    LOOKUP_ORIGINAL_CALLS.fetch_add(1, Ordering::Relaxed);
}

type PairIconsFn = unsafe extern "C" fn(u32, u32, usize, u32) -> u32;
type SourcesFn = unsafe extern "C" fn(usize, usize, u32) -> u32;
type IconFn = unsafe extern "C" fn(u32, u32, u32) -> i32;
type CombinedFn = unsafe extern "C" fn(u32, u32) -> i32;

/// In place of `0x22d9860` (an item's two parameters -> the D-pad pair icons
/// 10/11, else -1; only caller `0x1b4e590`, which then asks the icon function
/// for each parameter): with the keyboard, when the action shows a key (or
/// the stand-in pad's keys stand in), -1, so the pad pair goes through
/// [`icon_hook`] (dropped, or the stand-in pad's key of each).
unsafe extern "C" fn combined_hook(param: u32, param2: u32) -> i32 {
    lookup_entered();
    original_called();
    // SAFETY: the copy of the function's first instructions, with the title's arguments.
    let title = unsafe { std::mem::transmute::<usize, CombinedFn>(ORIGINAL_COMBINED.load(Ordering::Acquire))(param, param2) };
    let walk = WALK.with(Cell::get);
    if title >= 0 && walk.on && walk.keyboard && (walk.chosen.is_some() || walk.combo.is_some() || fallback_virtual()) {
        return -1;
    }
    title
}

/// In place of `0x1b4e3d0`: notes the action for the thread, then the title's.
unsafe extern "C" fn pair_icons_hook(id: u32, user: u32, list: usize, flag: u32) -> u32 {
    lookup_entered();
    let before = ACTION.with(|a| a.replace(Some(((id & 0xffff) as u16, (user & 0xff) as u8))));
    // SAFETY: the detour stored the copy before the hook could be reached;
    // the title's arguments.
    original_called();
    let given = unsafe { std::mem::transmute::<usize, PairIconsFn>(ORIGINAL_PAIR_ICONS.load(Ordering::Acquire))(id, user, list, flag) };
    ACTION.with(|a| a.set(before));
    given
}

type FirstBindingFn = unsafe extern "C" fn(usize, usize, usize) -> usize;
type BindingsFn = unsafe extern "C" fn(usize, usize, usize) -> usize;

/// In place of `0x50c420`: the title's return address is on the stack only
/// here, before any frame of ours (`r9` is not an argument of `0x50c420`).
#[unsafe(naked)]
unsafe extern "C" fn first_binding_entry() {
    core::arch::naked_asm!("mov r9, [rsp]", "jmp {from}", from = sym first_binding_from)
}

/// `0x50c420` called from `caller`: with the keyboard and mouse in use, for
/// the title's icon lookups and (`LARP_FIRST_BINDING_KEYS`) every other caller,
/// the `0x3d3f80` it runs reorders the action's
/// bindings ([`bindings_hook`]); then the title's own function. No caller
/// keeps the binding past its call (read 1.0.2.1: each releases the
/// counter before it returns; `0x22dd3c0` hands it to `0x6fa320`, which
/// does the same).
unsafe extern "C" fn first_binding_from(manager: usize, out: usize, key: usize, caller: usize) -> usize {
    lookup_entered();
    // SAFETY: every address here is an argument of this hooked `0x50c420` call (the action key)
    // and what is read out of it, title memory alive for the call; the UI or game thread running
    // that title call is inside this hook.
    unsafe {
        let original = ORIGINAL_FIRST_BINDING.load(Ordering::Acquire);
        let armed = {
            let _timed = crate::memcheck::timed(crate::memcheck::Hook::PromptIcons);
            let rva = caller.wrapping_sub(base());
            let icon = ICON_LOOKUPS.iter().any(|&(at, _)| at == rva);
            let reader = !icon && *FIRST_BINDING_KEYS && gameplay_reader(rva).is_some();
            if !icon && !reader && *FIRST_BINDING_KEYS && keyboard_in_use()
                && UNKNOWN_CALLERS.lock().unwrap_or_else(|e| e.into_inner()).insert(rva)
            {
                tracing::info!(
                    caller = format_args!("{:#x}", PREFERRED + rva),
                    "prompt icons: a caller of 0x50c420 that is neither an icon lookup nor a gameplay reader of the list: left alone (LARP_FIRST_BINDING_KEYS)"
                );
            }
            // The title's `{u16 id, u8 user}`, read as `0x50c420` reads it
            // (through `crate::memcheck`); read only.
            let pair = if (icon || reader) && key >= 0x1_0000 && keyboard_in_use() { read_pair(key) } else { None };
            if let Some((id, user)) = pair {
                ARMED.with(|a| a.set(Some(Armed { id, user, caller: rva, icon })));
            }
            pair.is_some()
        };
        original_called();
        // SAFETY: the copy of the function's first instructions, with the title's arguments.
        let given = std::mem::transmute::<usize, FirstBindingFn>(original)(manager, out, key);
        if armed {
            ARMED.with(|a| a.set(None));
        }
        given
    }
}

/// In place of `0x3d3f80`: the title's collection of every binding of the
/// action; inside an armed icon lookup, then [`put_key_binding_first`].
unsafe extern "C" fn bindings_hook(mapper: usize, key: usize, vector: usize) -> usize {
    lookup_entered();
    original_called();
    // SAFETY: the copy of the function's first instructions, with the title's arguments.
    let given = unsafe { std::mem::transmute::<usize, BindingsFn>(ORIGINAL_BINDINGS.load(Ordering::Acquire))(mapper, key, vector) };
    if let Some(armed) = ARMED.with(Cell::take) {
        let _timed = crate::memcheck::timed(crate::memcheck::Hook::PromptIcons);
        // SAFETY: the vector the title's `0x50c420` gave `0x3d3f80`, on its own thread.
        unsafe { put_key_binding_first(armed, key, vector) };
    }
    given
}

/// One binding of an action, as read for the choice and the log.
struct BindingSeen {
    live: bool,
    /// Its sequence state (`+0x1c`) and "fired" byte (`+0x40`).
    state: u32,
    fired: bool,
    params: Vec<u32>,
    /// Its `KEY_*`/`MOUSE_*` parameters the icon movie has an icon for.
    keys: Vec<u32>,
    /// Its `KEY_*`/`MOUSE_*` parameters, icon or not.
    inputs: Vec<u32>,
}

impl BindingSeen {
    /// Pressed now: fired, or in one of [`ACTIVE_STATES`].
    fn active(&self) -> bool {
        self.fired || ACTIVE_STATES.contains(&self.state)
    }
}

/// The binding at `binding`: its bytes, its compiled source and the
/// source's items each read in one go through `crate::memcheck`
/// (committed, readable, no guard page; kept answers, three reads at most).
///
/// # Safety
/// `binding` is one of the title's binding objects, read out of the binding vector of a hooked
/// `0x50c420` call, alive for that call (title memory no Rust value owns or borrows).
unsafe fn binding_seen(binding: usize) -> Option<BindingSeen> {
    // SAFETY: every address here is `binding` (the caller's promise) and the compiled source and
    // items read out of it, which the binding keeps for as long as it lives.
    unsafe {
        const LEN: usize = BINDING_LIVE + 1;
        if binding < 0x1_0000 {
            return None;
        }
        let bytes: [u8; LEN] = title_read(binding)?;
        let usize_at = |o: usize| usize::from_le_bytes(bytes[o..o + 8].try_into().expect("eight bytes"));
        let (walked, sources, live, state, fired) = (
            usize_at(BINDING_WALKED),
            usize_at(BINDING_SOURCES),
            bytes[BINDING_LIVE] == 1,
            u32::from_le_bytes(bytes[BINDING_STATE..BINDING_STATE + 4].try_into().expect("four bytes")),
            bytes[BINDING_FIRED] != 0,
        );
        let mut seen = BindingSeen {
            live: live && walked != 0,
            state,
            fired,
            params: Vec::new(),
            keys: Vec::new(),
            inputs: Vec::new(),
        };
        // The compiled source's count and items pointer.
        let head = if sources < 0x1_0000 { None } else { title_read::<[u8; 0x10]>(sources) };
        let Some(head) = head else {
            seen.live = false;
            return Some(seen);
        };
        let count = u32::from_le_bytes(head[4..8].try_into().expect("four bytes")).min(MOST_ITEMS) as usize;
        let items = usize::from_le_bytes(head[8..16].try_into().expect("eight bytes"));
        let mut item_bytes = [0u8; MOST_ITEMS as usize * 12];
        if count == 0 || items < 0x1_0000 || !title_read_bytes(items, &mut item_bytes[..count * 12]) {
            seen.live = false;
            return Some(seen);
        }
        for i in 0..count {
            // The 12-byte items `0x1b4e4a0` walks.
            let item = &item_bytes[i * 12..i * 12 + 12];
            let (param, param2, flags) = (
                u32::from_le_bytes(item[0..4].try_into().expect("four bytes")),
                u32::from_le_bytes(item[4..8].try_into().expect("four bytes")),
                item[8],
            );
            for p in [param, param2] {
                if p == NO_SOURCE {
                    continue;
                }
                seen.params.push(p);
                if flags & HIDDEN_ITEM == 0 && is_key_or_mouse(p) && native_icon(p).is_some() && !seen.keys.contains(&p) {
                    seen.keys.push(p);
                }
                if is_key_or_mouse(p) && !seen.inputs.contains(&p) {
                    seen.inputs.push(p);
                }
            }
        }
        Some(seen)
    }
}

/// The keyboard and mouse are in use and the title asks `0x50c420` for an
/// action's binding: of the action's bindings (in the title's vector,
/// `0x3d3f80`'s output), one goes to entry [0], the one `0x50c420` keeps.
/// - Icon lookups: the live binding with a key the icon movie has, the key
///   table's first slot first (`crate::keymap`), else the first such one;
///   with no live key binding and a [0] that is not live either (a hint
///   text naming an action outside its context), the key binding of that
///   same action, liveness aside.
///
/// Only the order of the title's own temporary vector changes (two 16-byte
/// entries swapped, same counter, same references), on the thread that
/// owns it.
///
/// # Safety
/// `key` and `vector` are what `0x50c420` gave `0x3d3f80`, which just returned.
unsafe fn put_key_binding_first(armed: Armed, key: usize, vector: usize) {
    // SAFETY: every address here is `key` or `vector` of the hooked `0x50c420` call (the caller's
    // promise: the vector the title keeps on its own stack for that call) and the entries and
    // bindings read out of them; the UI or game thread running that title call is inside this
    // hook.
    unsafe {
        let Armed { id, user, .. } = armed;
        let Some(asked) = read_pair(key) else {
            return;
        };
        if asked != (id, user) || vector < 0x1_0000 {
            return;
        }
        // The vector `{u32 room, u32 count, entries}`, read through the guarded copy.
        let (Some([room, count]), Some(entries)) =
            (title_read::<[u32; 2]>(vector), title_read::<usize>(vector + 8))
        else {
            return;
        };
        if count == 0 || count > room || entries < 0x1_0000 {
            tally_lookup(armed, &[], None, false);
            return;
        }
        let count = count.min(MOST_BINDINGS) as usize;
        let seen: Vec<Option<BindingSeen>> = (0..count)
            .map(|i| title_read::<usize>(entries + i * 16 + 8).and_then(|b| binding_seen(b)))
            .collect();
        let order = action_hash(id, user)
            .zip(KEY_ORDER.get())
            .and_then(|(hash, order)| Some(key_order_now(hash, order.get(&hash)?)));
        // The first binding that holds one of the action's keys, in the key
        // table's order, among those `fits` accepts.
        let by_order = |fits: &dyn Fn(&BindingSeen, u32) -> bool| {
            order.as_deref().and_then(|wanted| {
                wanted.iter().find_map(|&k| seen.iter().position(|b| b.as_ref().is_some_and(|b| fits(b, k))))
            })
        };
        let first = |fits: &dyn Fn(&BindingSeen) -> bool| seen.iter().position(|b| b.as_ref().is_some_and(fits));
        let (picked, active) = if armed.icon {
            let live_pick =
                by_order(&|b, k| b.live && b.keys.contains(&k)).or_else(|| first(&|b| b.live && !b.keys.is_empty()));
            // No live key binding and the title's own [0] is not live either (a
            // hint text naming an action outside its context, e.g. "use Focus"
            // with INPUT_SPECIAL_ABILITY): the title shows [0] anyway, so with the
            // keyboard in use the key binding of that same action stands in its
            // place, the key table's first slot first (same rule, liveness aside).
            let first_live = seen.first().and_then(Option::as_ref).is_some_and(|b| b.live);
            let picked = live_pick.or_else(|| {
                if first_live {
                    return None;
                }
                by_order(&|b, k| b.keys.contains(&k)).or_else(|| first(&|b| !b.keys.is_empty()))
            });
            (picked, false)
        } else {
            // A gameplay reader ([`GAMEPLAY_READERS`]).
            gameplay_pick(&seen, order.as_deref())
        };
        if let Some(at) = picked
            && at > 0
            && let (Some(first), Some(other)) =
                (title_read::<[u64; 2]>(entries), title_read::<[u64; 2]>(entries + at * 16))
        {
            // Two entries of the title's vector swapped through the guarded
            // writes. If the second write fails the first is put back: the
            // vector keeps each entry once, as the title's release of its
            // counters needs.
            // SAFETY: title memory no Rust value owns or borrows: the temporary
            // vector of `{counter, binding}` entries that the hooked `0x50c420`
            // keeps on its own stack, alive until that call (on this thread)
            // returns, which is after this hook; each value written is an entry
            // the title itself wrote there, moved unchanged.
            if crate::memcheck::write(entries + at * 16, first) && !crate::memcheck::write(entries, other) {
                    crate::memcheck::write(entries + at * 16, other);
                }
        }
        tally_lookup(armed, &seen, picked, active);
    }
}

/// Counts a lookup and logs it once per (action, caller, binding shown).
fn tally_lookup(armed: Armed, seen: &[Option<BindingSeen>], picked: Option<usize>, active: bool) {
    let Armed { id, user, caller, icon } = armed;
    let picked_binding = picked.and_then(|at| seen.get(at)).and_then(Option::as_ref);
    let shown_key = picked_binding
        .and_then(|b| if icon { b.keys.first() } else { b.inputs.first().or(b.params.first()) })
        .copied()
        .unwrap_or(NO_SOURCE);
    let new = {
        let mut log = LOG.lock().unwrap_or_else(|e| e.into_inner());
        if icon {
            log.lookups += 1;
            match picked {
                Some(0) => log.key_first_already += 1,
                Some(_) => log.key_moved_first += 1,
                None => log.no_key_binding += 1,
            }
        } else {
            log.gameplay_lookups += 1;
            if picked.is_some_and(|at| at > 0) {
                log.moved_first += 1;
                log.active_moved += u64::from(active);
            }
        }
        log.lookups_seen.len() < MOST_LINES && log.lookups_seen.insert((id, caller, shown_key, active))
    };
    if new {
        let (name, hash) = action_text(Some((id, user)));
        let bindings = seen
            .iter()
            .enumerate()
            .map(|(i, b)| match b {
                None => format!("[{i}] unreadable"),
                Some(b) => format!(
                    "[{i}] {} state={}{}{}",
                    if b.params.is_empty() { "none".to_owned() } else { b.params.iter().map(|&p| param_label(p)).collect::<Vec<_>>().join("+") },
                    b.state,
                    if b.fired { " fired" } else { "" },
                    if b.live { "" } else { " (not live)" }
                ),
            })
            .collect::<Vec<_>>()
            .join("; ");
        let what = if active { "active" } else if icon { "key" } else { "key/mouse" };
        let shown = match picked {
            Some(0) => format!("[0] already: {} ({what})", param_label(shown_key)),
            Some(at) => format!("[{at}] {} moved to [0] ({what})", param_label(shown_key)),
            None if icon => "the title's [0]: no live binding with a key the icon movie has (the pad's icon stays)".to_owned(),
            None => "the title's [0]: no active binding and no live key/mouse binding".to_owned(),
        };
        let lookup = ICON_LOOKUPS.iter().find(|&&(at, _)| at == caller).map_or("gameplay", |&(_, what)| what);
        let bindings = if bindings.is_empty() { "none".to_owned() } else { bindings };
        if icon {
            tracing::info!(
                action = %name,
                hash = format_args!("{hash:#010x}"),
                id,
                user,
                lookup,
                caller = format_args!("{:#x}", PREFERRED + caller),
                bindings = %bindings,
                shown = %shown,
                frame = larp_gpu::frame::current(),
                "prompt icons: the action's bindings (0x3d3f80, the record's list) -> the one 0x50c420 keeps for the icon (keyboard+mouse in use)"
            );
        } else {
            tracing::info!(
                action = %name,
                hash = format_args!("{hash:#010x}"),
                id,
                user,
                lookup,
                caller = format_args!("{:#x}", PREFERRED + caller),
                bindings = %bindings,
                shown = %shown,
                frame = larp_gpu::frame::current(),
                "first binding: the action's bindings (0x3d3f80) -> the one 0x50c420 keeps for this caller (keyboard+mouse in use, LARP_FIRST_BINDING_KEYS)"
            );
        }
    }
    summary_if_due();
}

/// In place of `0x1b4e4a0`: picks the key source, the title's walk, the line.
unsafe extern "C" fn sources_hook(sources: usize, list: usize, flag: u32) -> u32 {
    lookup_entered();
    let original = ORIGINAL_SOURCES.load(Ordering::Acquire);
    crate::lastinput::start_on_keyboard();
    let keyboard = keyboard_in_use();
    let mut walk = Walk {
        on: true,
        keyboard,
        list,
        ..Walk::default()
    };
    {
        let _timed = crate::memcheck::timed(crate::memcheck::Hook::PromptIcons);
        // SAFETY: the title's arguments.
        unsafe { pick(sources, &mut walk) };
    }
    let before = WALK.with(|w| w.replace(walk));
    original_called();
    // SAFETY: as above.
    let count = unsafe { std::mem::transmute::<usize, SourcesFn>(original)(sources, list, flag) };
    let done = WALK.with(|w| w.replace(before));
    {
        let _timed = crate::memcheck::timed(crate::memcheck::Hook::PromptIcons);
        report(&done);
    }
    count
}

/// The list's count now (`0` when there is no list).
fn list_count(list: usize) -> i32 {
    if list < 0x1_0000 {
        return LIST_ROOM;
    }
    // SAFETY: the list `0x1b4e4a0` fills (count at `+0x18`).
    unsafe { ((list + LIST_COUNT) as *const i32).read_unaligned() }
}

/// In place of `0x1b4e7c0`.
unsafe extern "C" fn icon_hook(param: u32, a2: u32, a3: u32) -> i32 {
    // SAFETY: the copy of the leaf's first instructions, with the title's arguments.
    let title = || unsafe { std::mem::transmute::<usize, IconFn>(ORIGINAL_ICON.load(Ordering::Acquire))(param, a2, a3) };
    let mut walk = WALK.with(Cell::get);
    if !walk.on {
        return title();
    }
    let kind = param & 0xf000;
    let (icon, why) = if !walk.keyboard {
        (title(), Why::Title)
    } else if is_key_or_mouse(param)
        && let Some((icon, keys)) = walk.combo
    {
        if keys.contains(&param) { (icon as i32, Why::NativeKey) } else { (title(), Why::Title) }
    } else if is_key_or_mouse(param) {
        match (walk.chosen, native_icon(param)) {
            (Some((p, p2)), Some(icon)) if param == p || param == p2 => (icon as i32, Why::NativeKey),
            _ => (title(), Why::Title),
        }
    } else if kind == 0x3000 && (walk.chosen.is_some() || walk.combo.is_some()) {
        (-1, Why::PadHidden)
    } else if kind == 0x3000 && fallback_virtual() {
        match virtual_pad_icon(param) {
            Some((icon, _)) => (icon as i32, Why::VirtualKey),
            None => (title(), Why::Title),
        }
    } else {
        (title(), Why::Title)
    };
    // Never more icons than the list has room for, nor one icon twice.
    let given = &walk.gave[..usize::from(walk.given).min(walk.gave.len())];
    let icon = if why != Why::Title
        && icon >= 0
        && (list_count(walk.list) >= LIST_ROOM || given.iter().any(|&(_, shown, _)| shown == icon))
    {
        -1
    } else {
        icon
    };
    if usize::from(walk.given) < walk.gave.len() {
        walk.gave[usize::from(walk.given)] = (param, icon, why);
        walk.given += 1;
        WALK.with(|w| w.set(walk));
    }
    icon
}

// ---------------------------------------------------------------------------
// The log.
// ---------------------------------------------------------------------------

#[derive(Default)]
struct Log {
    seen: HashSet<(u16, bool, u32, [i32; 4])>,
    walks: u64,
    native: u64,
    hidden: u64,
    virtual_keys: u64,
    keyboard_walks: u64,
    by_action: HashMap<u16, u64>,
    /// The icon lookups of an action's binding with the keyboard in use
    /// ([`put_key_binding_first`]): the key binding was [0] already, was
    /// moved to [0], or the action has none.
    lookups: u64,
    key_first_already: u64,
    key_moved_first: u64,
    no_key_binding: u64,
    /// The other callers' lookups ([`FIRST_BINDING_KEYS`]), those that moved
    /// a binding to [0], and of those the active ones.
    gameplay_lookups: u64,
    moved_first: u64,
    active_moved: u64,
    lookups_seen: HashSet<(u16, usize, u32, bool)>,
}

static LOG: LazyLock<Mutex<Log>> = LazyLock::new(|| Mutex::new(Log::default()));
static NEXT_SUMMARY_US: AtomicU64 = AtomicU64::new(0);

fn icon_text(icon: i32, why: Why) -> String {
    match why {
        Why::NativeKey | Why::VirtualKey => {
            let kind = if icon >= larp_game::prompts::COMBO_ICONS as i32 { "combined key cap" } else { "key cap" };
            format!("{icon:#x} ({kind} {}, class Main_Button_{icon})", native_icon_text(icon as u32))
        }
        Why::PadHidden => "none (pad icon dropped)".to_owned(),
        Why::Title if icon < 0 => "none".to_owned(),
        Why::Title => format!("{icon} (title's pad icon)"),
    }
}

/// The title's return addresses above our hook, as RVAs (at most 3).
fn title_callers() -> String {
    use windows_sys::Win32::System::Diagnostics::Debug::RtlCaptureStackBackTrace;
    let (base, size) = (base(), IMAGE_SIZE.load(Ordering::Relaxed));
    let mut frames = [std::ptr::null_mut(); 10];
    // SAFETY: fills at most `frames.len()` return addresses.
    let n = unsafe { RtlCaptureStackBackTrace(0, frames.len() as u32, frames.as_mut_ptr(), std::ptr::null_mut()) };
    frames[..usize::from(n)]
        .iter()
        .map(|&f| f as usize)
        .filter(|&a| a > base && a < base + size)
        .take(3)
        .map(|a| format!("{:#x}", PREFERRED + a - base))
        .collect::<Vec<_>>()
        .join(",")
}

fn report(walk: &Walk) {
    let action = ACTION.with(Cell::get);
    let given = &walk.gave[..usize::from(walk.given).min(walk.gave.len())];
    let shown: Vec<&(u32, i32, Why)> = given.iter().filter(|&&(_, icon, why)| icon >= 0 || why == Why::PadHidden).collect();
    let mut icons = [-1i32; 4];
    for (slot, &&(_, icon, _)) in icons.iter_mut().zip(shown.iter().filter(|g| g.1 >= 0)) {
        *slot = icon;
    }
    let chosen = walk.chosen.map_or(NO_SOURCE, |(p, _)| p);
    let key = (action.map_or(0xffff, |(id, _)| id), walk.keyboard, chosen, icons);
    let new = {
        let mut log = LOG.lock().unwrap_or_else(|e| e.into_inner());
        log.walks += 1;
        log.keyboard_walks += u64::from(walk.keyboard);
        for &(_, _, why) in given {
            match why {
                Why::NativeKey => log.native += 1,
                Why::PadHidden => log.hidden += 1,
                Why::VirtualKey => log.virtual_keys += 1,
                Why::Title => {}
            }
        }
        *log.by_action.entry(key.0).or_default() += 1;
        log.seen.len() < MOST_LINES && log.seen.insert(key)
    };
    if new {
        let (name, hash) = action_text(action);
        let sources = walk.sources[..usize::from(walk.source_count).min(walk.sources.len())]
            .iter()
            .map(|&p| param_label(p))
            .collect::<Vec<_>>()
            .join(",");
        let source = match (walk.chosen, given.iter().find(|g| g.2 == Why::VirtualKey)) {
            _ if walk.combo.is_some() => format!(
                "{} (the action's key sources, one combined icon)",
                walk.combo.map_or(&[][..], |(_, keys)| keys).iter().map(|&k| param_label(k)).collect::<Vec<_>>().join(" + ")
            ),
            (Some((p, p2)), _) if p2 != NO_SOURCE => format!("{} + {} (the action's key source)", param_label(p), param_label(p2)),
            (Some((p, _)), _) => format!("{} (the action's key source)", param_label(p)),
            (None, Some(&(pad, _, _))) => format!(
                "{} (no key source: the stand-in pad's key {})",
                param_label(pad),
                virtual_pad_icon(pad).map_or_else(|| "?".to_owned(), |(_, key)| param_label(key))
            ),
            (None, None) => given
                .iter()
                .find(|g| g.1 >= 0)
                .map_or_else(|| "none".to_owned(), |g| format!("{} (the title's)", param_label(g.0))),
        };
        let drawn = shown
            .iter()
            .map(|&&(param, icon, why)| format!("{} -> {}", param_label(param), icon_text(icon, why)))
            .collect::<Vec<_>>()
            .join("; ");
        tracing::info!(
            action = %name,
            hash = format_args!("{hash:#010x}"),
            id = action.map_or(0, |(id, _)| id),
            device = if walk.keyboard { "keyboard+mouse" } else { "pad" },
            source = %source,
            drawn = %if drawn.is_empty() { "none".to_owned() } else { drawn },
            sources = %sources,
            callers = %title_callers(),
            on_screen = if shown.iter().any(|g| matches!(g.2, Why::NativeKey | Why::VirtualKey)) {
                "the key cap must show; an empty space there = Scaleform did not make the class Main_Button_<n> (only the run tells)"
            } else {
                "the title's own icon"
            },
            frame = larp_gpu::frame::current(),
            "prompt icons: action -> source -> icon drawn"
        );
    }
    summary_if_due();
}

fn summary_if_due() {
    let now = now_us();
    let next = NEXT_SUMMARY_US.load(Ordering::Relaxed);
    if next == 0 {
        NEXT_SUMMARY_US.store(now + SUMMARY_EVERY_US, Ordering::Relaxed);
        return;
    }
    if now < next || NEXT_SUMMARY_US.compare_exchange(next, now + SUMMARY_EVERY_US, Ordering::Relaxed, Ordering::Relaxed).is_err() {
        return;
    }
    let mut log = LOG.lock().unwrap_or_else(|e| e.into_inner());
    if log.walks == 0 && log.lookups == 0 && log.gameplay_lookups == 0 {
        return;
    }
    let lines = log.seen.len();
    let actions = log.by_action.len();
    let (walks, keyboard_walks, native, hidden, virtual_keys) = (
        std::mem::take(&mut log.walks),
        std::mem::take(&mut log.keyboard_walks),
        std::mem::take(&mut log.native),
        std::mem::take(&mut log.hidden),
        std::mem::take(&mut log.virtual_keys),
    );
    let (lookups, key_first_already, key_moved_first, no_key_binding) = (
        std::mem::take(&mut log.lookups),
        std::mem::take(&mut log.key_first_already),
        std::mem::take(&mut log.key_moved_first),
        std::mem::take(&mut log.no_key_binding),
    );
    let (gameplay_lookups, moved_first, active_moved) = (
        std::mem::take(&mut log.gameplay_lookups),
        std::mem::take(&mut log.moved_first),
        std::mem::take(&mut log.active_moved),
    );
    log.by_action.clear();
    drop(log);
    tracing::info!(
        walks,
        keyboard_walks,
        native_key_icons = native,
        pad_icons_dropped = hidden,
        stand_in_pad_keys = virtual_keys,
        stand_in_pad_keys_possible = fallback_virtual(),
        binding_lookups = lookups,
        key_binding_first_already = key_first_already,
        key_binding_moved_first = key_moved_first,
        no_key_binding,
        first_binding_keys = *FIRST_BINDING_KEYS,
        gameplay_lookups,
        moved_first,
        active_moved,
        lookup_hook_entries = LOOKUP_ENTRIES.swap(0, Ordering::Relaxed),
        lookup_original_calls = LOOKUP_ORIGINAL_CALLS.swap(0, Ordering::Relaxed),
        actions,
        lines_in_run = lines,
        device = match LAST_DEVICE.load(Ordering::Relaxed) {
            1 => "keyboard+mouse",
            2 => "pad",
            _ => "not decided",
        },
        frame = larp_gpu::frame::current(),
        "prompt icons: the last ~5 s"
    );
}

// ---------------------------------------------------------------------------
// The title's "controller" event (the start screen's prompts).
// ---------------------------------------------------------------------------

type DeviceEventFn = unsafe extern "C" fn();
type EngagedFn = unsafe extern "C" fn() -> u8;
type DeviceObjectFn = unsafe extern "C" fn(u32) -> usize;
type DeviceKindFn = unsafe extern "C" fn(*mut u32, usize);
type SendEventFn = unsafe extern "C" fn(u32, usize, *const u64, usize);

static ORIGINAL_DEVICE_EVENT: AtomicUsize = AtomicUsize::new(0);
/// The device byte of `[0xab7b114]` the hook saw last (`u32::MAX`: none yet).
static DEVICE_SEEN: AtomicU32 = AtomicU32::new(u32::MAX);

fn read_u8(rva: usize) -> u8 {
    // SAFETY: an RVA inside the mapped image (checked against its size at install).
    unsafe { ((base() + rva) as *const u8).read_volatile() }
}

/// The device `0x85ea30` keeps as announced (`[0x68becc4]`, in `.data`;
/// the title writes it the same way after its own send).
fn write_u8(rva: usize, value: u8) {
    // SAFETY: an RVA inside the mapped image (checked at install), a byte
    // the title itself writes on this thread under the same lock.
    unsafe { ((base() + rva) as *mut u8).write_volatile(value) };
}

/// The title's device list holds an entry at `device` (as `0x85ea30` checks it).
fn device_listed(device: u8) -> bool {
    // SAFETY: one of the list's 32 pointers, inside the image (checked at install).
    device < 0x20 && unsafe { ((base() + DEVICE_LIST + usize::from(device) * 8) as *const usize).read_volatile() } != 0
}

/// The title announced a device in this pass of `0x85ea30`: the device it
/// keeps at `[0x68becc4]` became another device (it writes one there only
/// with the event; `0xff` it writes without).
fn title_announced(before: u8, after: u8) -> bool {
    before != after && after != NO_DEVICE
}

/// What one pass of `0x85ea30` does about the "controller" event.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DeviceEventStep {
    /// No change of the device in use (or the first one seen) and no event of the title's.
    Nothing,
    /// The title sent the event.
    TitleSent,
    /// The device in use changed and the title did not send the event; why the layer does not either.
    NotSent(&'static str),
    /// The device in use changed, the title did not send the event and no user is engaged: the layer sends it.
    Send,
}

/// The decision for one pass: `seen` = the device byte of the pass before,
/// `now` = this pass's, `title_sent` = [`title_announced`], `listed` = the
/// title's list holds `now`, `engaged` = `0x3884a0()`, `key_or_mouse` = the
/// source of the device in use is a `KEY_*` or `MOUSE_*` (`param & 0xe000 ==
/// 0`), which `0x85ea30` never announces (`0x85ea6d`: `test param, 0xe000`;
/// the interval `[0x76cf4f8]` is 0 in 1.0.2.1, read in the running title).
fn device_event_step(seen: Option<u8>, now: u8, title_sent: bool, listed: bool, engaged: bool, key_or_mouse: bool) -> DeviceEventStep {
    if title_sent {
        return DeviceEventStep::TitleSent;
    }
    if seen.is_none_or(|seen| seen == now) {
        return DeviceEventStep::Nothing;
    }
    if now == NO_DEVICE || !listed {
        return DeviceEventStep::NotSent("not a device of the title's list");
    }
    if engaged && !key_or_mouse {
        return DeviceEventStep::NotSent("a user is engaged and the source is the cursor or a pad: the title announces those itself (the device it keeps was this one already)");
    }
    DeviceEventStep::Send
}

/// The source of `{param << 8 | device}` is one `0x85ea30` leaves out.
fn key_or_mouse_source(last: u32) -> bool {
    (last >> 8) & 0xe000 == 0
}

/// Sends the title's "controller" event for `device` as `0x85ea30` does,
/// `0x140d8f300(0xcebcfd68, 0, &kind, 0)` with `kind` = `0x85ece0` of
/// `0x74a830(device)`, and gives `kind`.
///
/// # Safety
/// Build 1.0.2.1's functions (compared at install), called from the hook of
/// `0x85ea30`: the title's own thread and lock for that event.
unsafe fn send_controller_event(device: u8) -> u32 {
    let base = base();
    let mut kind = 0u32;
    // SAFETY: the caller's promise; the same calls, arguments and order as
    // `0x85ea30`'s own send.
    unsafe {
        let object = std::mem::transmute::<usize, DeviceObjectFn>(base + DEVICE_OBJECT)(u32::from(device));
        std::mem::transmute::<usize, DeviceKindFn>(base + DEVICE_KIND)(&mut kind, object);
        let argument = u64::from(kind);
        std::mem::transmute::<usize, SendEventFn>(base + SEND_EVENT)(CONTROLLER_EVENT, 0, &argument, 0);
    }
    kind
}

/// In place of `0x85ea30`: the title's, then [`device_event_step`].
unsafe extern "C" fn device_event_hook() {
    let _timed = crate::memcheck::timed(crate::memcheck::Hook::PromptIcons);
    let before = read_u8(ANNOUNCED_DEVICE);
    // SAFETY: the detour stored the copy before the hook could be reached.
    unsafe { std::mem::transmute::<usize, DeviceEventFn>(ORIGINAL_DEVICE_EVENT.load(Ordering::Acquire))() };
    let after = read_u8(ANNOUNCED_DEVICE);
    let title_sent = title_announced(before, after);
    let now = (read_u32(LAST_INPUT_FRAME) & 0xff) as u8;
    let seen = match DEVICE_SEEN.swap(u32::from(now), Ordering::Relaxed) {
        u32::MAX => None,
        seen => Some(seen as u8),
    };
    let source_ok = PROMPT_SOURCE_OK.load(Ordering::Relaxed) && prompt_source_made();
    if bump_prompt_source(seen, now, source_ok) {
        bump_prompt_source_now(now);
    }
    // The text elements built once (the start screen) lay out again
    // (`crate::promptrelayout`, `LARP_PROMPT_RELAYOUT`).
    if seen.is_some_and(|seen| seen != now) && now != NO_DEVICE {
        crate::promptrelayout::after_device_change(now);
    }
    crate::promptrelayout::tick(now);
    if !title_sent && seen.is_none_or(|seen| seen == now) {
        return;
    }
    // SAFETY: build 1.0.2.1's query (compared at install), which `0x85ea30`
    // itself makes first on this thread.
    let engaged = unsafe { std::mem::transmute::<usize, EngagedFn>(base() + ENGAGED)() } != 0;
    let previous = seen.map_or(-1, i32::from);
    let last = read_u32(LAST_INPUT_FRAME);
    match device_event_step(seen, now, title_sent, device_listed(now), engaged, key_or_mouse_source(last)) {
        DeviceEventStep::Nothing => {}
        DeviceEventStep::TitleSent => tracing::info!(
            device = now,
            previous,
            announced_before = before,
            engaged,
            sent_by = "title",
            sent_by_us = false,
            frame = larp_gpu::frame::current(),
            "prompt icons: the title sent its \"controller\" event 0xcebcfd68 (0x85ea30; engaged = 0x3884a0())"
        ),
        DeviceEventStep::NotSent(why) => tracing::info!(
            device = now,
            previous,
            engaged,
            sent_by = "nobody",
            sent_by_us = false,
            why,
            frame = larp_gpu::frame::current(),
            "prompt icons: the device in use changed and the title did not send its \"controller\" event 0xcebcfd68 (0x85ea30; engaged = 0x3884a0())"
        ),
        DeviceEventStep::Send => {
            // SAFETY: inside the hook of `0x85ea30`, after the title's pass.
            let kind = unsafe { send_controller_event(now) };
            // As `0x85ea30` after its send (`0x85eb71`): the device it
            // announced, so a pad pressed next is a change the title itself
            // announces (it compares with this byte).
            write_u8(ANNOUNCED_DEVICE, now);
            tracing::info!(
                device = now,
                previous,
                engaged,
                source = %param_label(last >> 8),
                sent_by = "us",
                sent_by_us = true,
                kind = format_args!("{kind:#010x}"),
                why = if engaged { "a key or mouse source: 0x85ea30 does not announce it (test param, 0xe000)" } else { "no user engaged (0x3884a0() false)" },
                frame = larp_gpu::frame::current(),
                "prompt icons: the device in use changed and the title did not announce it: the title's \"controller\" event 0xcebcfd68 sent once, as 0x85ea30 sends it"
            );
        }
    }
}

/// The frontend prompts' data source (`0x74dbb28`, vtable `0x6195cd0`): its
/// fill (slot +8, `0x59d960`) runs again only when its versions `+0x9c` /
/// `+0xa0` go up. Its own update (`0xcaba10`) bumps them when the prompts'
/// actions change (a focus move on the Terms screen), never for a change of
/// the device in use, so a screen whose actions stay (the start screen) kept
/// the icons of the device it was built with (07/12, part 4 of the report
/// `RE/ui/pad-tela-inicial-analise-2.md`). `0x22603d0` (its slots +0x20 to
/// +0x38) is the title's own bump: `lock inc [rcx+0x9c]; lock inc
/// [rcx+0xa0]; ret`.
const PROMPT_SOURCE: usize = 0x074d_bb28;
const PROMPT_SOURCE_VTABLE: usize = 0x0619_5cd0;
const PROMPT_SOURCE_BUMP: usize = 0x0226_03d0;
const PROMPT_SOURCE_BUMP_CODE: [u8; 15] = [
    0xf0, 0xff, 0x81, 0x9c, 0x00, 0x00, 0x00, 0xf0, 0xff, 0x81, 0xa0, 0x00, 0x00, 0x00, 0xc3,
];
/// The versions' offsets in the source.
const PROMPT_SOURCE_VERSION: usize = 0x9c;
const PROMPT_SOURCE_VERSION_2: usize = 0xa0;
/// The bump's code and the vtable's slot +0x20 pointing at it were compared at install.
static PROMPT_SOURCE_OK: AtomicBool = AtomicBool::new(false);
static PROMPT_SOURCE_LINES: AtomicU64 = AtomicU64::new(0);

type BumpFn = unsafe extern "C" fn(usize);

/// The source object is made (its vtable is `0x6195cd0`).
fn prompt_source_made() -> bool {
    // SAFETY: a pointer-sized read inside the image (checked at install).
    unsafe { ((base() + PROMPT_SOURCE) as *const usize).read_volatile() == base() + PROMPT_SOURCE_VTABLE }
}

/// Once per change of the device in use (`seen` = the device byte of the
/// pass before, `now` = this pass's), with the source checked (`source_ok`):
/// tell the prompts' data source it changed, so the screens fill their
/// prompts again with the icons of the device in use.
fn bump_prompt_source(seen: Option<u8>, now: u8, source_ok: bool) -> bool {
    source_ok && now != NO_DEVICE && seen.is_some_and(|seen| seen != now)
}

/// Calls the title's `0x22603d0` on the source (inside the hook of
/// `0x85ea30`, on the title's thread; the increments are `lock`ed).
fn bump_prompt_source_now(device: u8) {
    let source = base() + PROMPT_SOURCE;
    let versions = || {
        // SAFETY: two `u32`s of the source object inside the image (checked at install).
        unsafe {
            (
                ((source + PROMPT_SOURCE_VERSION) as *const u32).read_volatile(),
                ((source + PROMPT_SOURCE_VERSION_2) as *const u32).read_volatile(),
            )
        }
    };
    let before = versions();
    // SAFETY: build 1.0.2.1's function (bytes compared at install) on its
    // own object (vtable checked just now).
    unsafe { std::mem::transmute::<usize, BumpFn>(base() + PROMPT_SOURCE_BUMP)(source) };
    let after = versions();
    if PROMPT_SOURCE_LINES.fetch_add(1, Ordering::Relaxed) < 64 {
        tracing::info!(
            device,
            versions = format_args!("{}/{} -> {}/{}", before.0, before.1, after.0, after.1),
            frame = larp_gpu::frame::current(),
            "prompt icons: the prompt bar's source told it changed (0x22603d0 on 0x74dbb28: versions +0x9c/+0xa0 a->b)"
        );
    }
}

/// Hooks `0x85ea30` when it and the functions the layer calls are build
/// 1.0.2.1's; otherwise nothing changes for that event.
///
/// # Safety
/// As [`install`], with the module's base stored.
unsafe fn install_device_event(base: usize, size: usize) {
    let checks: [(&str, usize, &[u8]); 5] = [
        ("85ea30 (the \"controller\" event)", DEVICE_EVENT, &DEVICE_EVENT_CODE),
        ("388490 (to 0x3884a0)", ENGAGED_JUMP, &ENGAGED_JUMP_CODE),
        ("3884a0 (a user is engaged)", ENGAGED, &ENGAGED_CODE),
        ("74a830 (a device's object)", DEVICE_OBJECT, &DEVICE_OBJECT_CODE),
        ("85ece0 (a device's kind)", DEVICE_KIND, &DEVICE_KIND_CODE),
    ];
    if let Some(&(what, rva, _)) = checks.iter().find(|&&(_, rva, code)| !bytes_match(base, rva, code)) {
        tracing::warn!(
            at = format_args!("{:#x}", PREFERRED + rva),
            function = what,
            "prompt icons: not build 1.0.2.1's code: the title's \"controller\" event is left alone"
        );
        return;
    }
    if [ANNOUNCED_DEVICE + 1, DEVICE_LIST + 0x20 * 8].iter().any(|&end| end > size) {
        tracing::warn!("prompt icons: the image is too small for build 1.0.2.1: the title's \"controller\" event is left alone");
        return;
    }
    // The prompts' data source's bump (optional: without it the rest stays).
    let slot = (PROMPT_SOURCE_VTABLE + 0x28 <= size)
        // SAFETY: inside the image (checked).
        .then(|| unsafe { ((base + PROMPT_SOURCE_VTABLE + 0x20) as *const usize).read_unaligned() });
    let source_ok = bytes_match(base, PROMPT_SOURCE_BUMP, &PROMPT_SOURCE_BUMP_CODE)
        && slot == Some(base + PROMPT_SOURCE_BUMP)
        && PROMPT_SOURCE + PROMPT_SOURCE_VERSION_2 + 4 <= size;
    PROMPT_SOURCE_OK.store(source_ok, Ordering::Relaxed);
    if !source_ok {
        tracing::warn!("prompt icons: the prompts' data source 0x74dbb28 / its bump 0x22603d0 are not build 1.0.2.1's: the screens are not told of a device change");
    }
    // SAFETY: the caller's promise; whole instructions without branches or
    // RIP-relative operands, at the function's entry.
    if let Err(e) = unsafe {
        larp_loader::detour(base + DEVICE_EVENT, &DEVICE_EVENT_PROLOGUE, &[], device_event_hook as *const () as usize, &ORIGINAL_DEVICE_EVENT)
    } {
        tracing::warn!(function = "85ea30", error = %e, "prompt icons: hook not placed: the title's \"controller\" event is left alone");
        return;
    }
    tracing::info!(
        at = format_args!("{:#x}", PREFERRED + DEVICE_EVENT),
        "prompt icons: 0x85ea30 hooked: each change of the device in use is logged with 0x3884a0() and who sent the \"controller\" event; with no user engaged the layer sends it once"
    );
}

// ---------------------------------------------------------------------------
// Install.
// ---------------------------------------------------------------------------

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

/// Places the hooks when `LARP_PROMPT_ICONS` is on and the code is build
/// 1.0.2.1's.
///
/// # Safety
/// `base` is the mapped title image and no title thread runs yet.
pub unsafe fn install(base: usize) {
    if !larp_game::prompts::native_requested() {
        return;
    }
    if crate::input_gates::pad_only() {
        tracing::info!("prompt icons: Input mode Gamepad (LARP_CONTROLS=pad): the prompts keep the title's icons");
        return;
    }
    let checks: [(&str, usize, &[u8]); 6] = [
        ("22d9860 (an item's combined icon)", COMBINED, &COMBINED_CODE),
        ("1b4e3d0 (an action's icons)", PAIR_ICONS, &PAIR_ICONS_CODE),
        ("1b4e4a0 (the walk of an action's sources)", SOURCES, &SOURCES_CODE),
        ("1b4e7c0 (a source's icon)", ICON, &ICON_CODE),
        ("50c420 (an action's first binding)", FIRST_BINDING, &FIRST_BINDING_CODE),
        ("3d3f80 (an action's bindings)", BINDINGS, &BINDINGS_CODE),
    ];
    if let Some(&(what, rva, _)) = checks.iter().find(|&&(_, rva, code)| !bytes_match(base, rva, code)) {
        tracing::warn!(
            at = format_args!("{:#x}", PREFERRED + rva),
            function = what,
            "prompt icons: not build 1.0.2.1's code: the prompts keep the title's icons (LARP_PROMPT_ICONS ignored)"
        );
        return;
    }
    // Each icon lookup's return address follows a `call 0x50c420`.
    let calls_first_binding = |ret: usize| {
        let rel = (FIRST_BINDING as i64 - ret as i64) as i32;
        let mut call = [0xe8u8; 5];
        call[1..].copy_from_slice(&rel.to_le_bytes());
        bytes_match(base, ret - 5, &call)
    };
    if let Some(&(ret, what)) = ICON_LOOKUPS.iter().find(|&&(ret, _)| !calls_first_binding(ret)) {
        tracing::warn!(
            at = format_args!("{:#x}", PREFERRED + ret - 5),
            function = what,
            "prompt icons: not build 1.0.2.1's code (no call of 0x50c420 there): the prompts keep the title's icons"
        );
        return;
    }
    let size = image_size(base);
    if [LAST_INPUT_FRAME + 4, ACTION_RECORDS + 8, CURRENT_USER + 1].iter().any(|&end| end > size) {
        tracing::warn!("prompt icons: the image is too small for build 1.0.2.1: no hooks");
        return;
    }
    BASE.store(base, Ordering::Release);
    IMAGE_SIZE.store(size, Ordering::Relaxed);
    let host_pad = crate::modules::gameinput::xinput_pad_present() || crate::modules::gameinput::playstation_pad_present();
    HOST_PAD.store(host_pad, Ordering::Relaxed);
    let order = KEY_ORDER.get_or_init(key_order_of_table);
    let axes = axis_key_sets();
    let axis_sets = axes.len();
    if !use_native_combos(axes) {
        tracing::warn!("prompt icons: the combined icons were set already: the key table's axes are not among them");
    }
    // The binding hooks go in first: `0x3d3f80` acts only when `0x50c420`
    // armed it, and `0x50c420` arms only for the lookups above.
    let hooks: [(&str, usize, &[u8], usize, &AtomicUsize); 6] = [
        ("3d3f80", BINDINGS, &BINDINGS_PROLOGUE, bindings_hook as *const () as usize, &ORIGINAL_BINDINGS),
        ("50c420", FIRST_BINDING, &FIRST_BINDING_PROLOGUE, first_binding_entry as *const () as usize, &ORIGINAL_FIRST_BINDING),
        ("22d9860", COMBINED, &COMBINED_PROLOGUE, combined_hook as *const () as usize, &ORIGINAL_COMBINED),
        ("1b4e3d0", PAIR_ICONS, &PAIR_ICONS_PROLOGUE, pair_icons_hook as *const () as usize, &ORIGINAL_PAIR_ICONS),
        ("1b4e4a0", SOURCES, &SOURCES_PROLOGUE, sources_hook as *const () as usize, &ORIGINAL_SOURCES),
        ("1b4e7c0", ICON, &ICON_PROLOGUE, icon_hook as *const () as usize, &ORIGINAL_ICON),
    ];
    for (what, rva, prologue, hook, original) in hooks {
        // SAFETY: the caller's promise; whole instructions without branches
        // or RIP-relative operands, at the function's entry. A hook placed
        // before a later one fails is harmless: each passes the title's
        // answer through until its own state says otherwise.
        if let Err(e) = unsafe { larp_loader::detour(base + rva, prologue, &[], hook, original) } {
            tracing::warn!(function = what, error = %e, "prompt icons: hook not placed: the prompts keep the title's icons");
            return;
        }
    }
    ACTIVE.store(true, Ordering::Release);
    // SAFETY: the caller's promise.
    unsafe { install_stick_hud(base) };
    tracing::info!(
        pair_icons = format_args!("{:#x}", PREFERRED + PAIR_ICONS),
        sources = format_args!("{:#x}", PREFERRED + SOURCES),
        icon = format_args!("{:#x}", PREFERRED + ICON),
        first_binding = format_args!("{:#x}", PREFERRED + FIRST_BINDING),
        bindings = format_args!("{:#x}", PREFERRED + BINDINGS),
        icon_lookups = ICON_LOOKUPS.len(),
        host_pad,
        actions_with_key_order = order.len(),
        axis_key_sets = axis_sets,
        "prompt icons: hooks placed (LARP_PROMPT_ICONS): with the keyboard and mouse in use, a prompt shows the key of its action"
    );
    // SAFETY: the caller's promise; the base is stored.
    unsafe { install_device_event(base, size) };
}

#[cfg(test)]
mod tests {
    use super::is_key_or_mouse;
    use super::{BindingSeen, gameplay_pick, gameplay_reader};

    fn seen(live: bool, state: u32, fired: bool, inputs: &[u32]) -> Option<BindingSeen> {
        Some(BindingSeen { live, state, fired, params: inputs.to_vec(), keys: inputs.to_vec(), inputs: inputs.to_vec() })
    }

    const PAD_A: u32 = 0x3000;
    const KEY_E: u32 = 0x145;
    const KEY_F: u32 = 0x146;

    #[test]
    fn a_pressed_or_fired_binding_goes_first() {
        // The pad's binding first in the title's order; the key's held (5).
        let held = [seen(true, 0, false, &[PAD_A]), seen(true, 5, false, &[KEY_E])];
        assert_eq!(gameplay_pick(&held, None), (Some(1), true));
        // Fired, whatever its state.
        let fired = [seen(true, 0, false, &[PAD_A]), seen(true, 0, true, &[KEY_E])];
        assert_eq!(gameplay_pick(&fired, None), (Some(1), true));
        // Pressed bindings with a key first, before one without.
        let both = [seen(true, 6, false, &[]), seen(true, 6, false, &[KEY_E])];
        assert_eq!(gameplay_pick(&both, None), (Some(1), true));
    }

    #[test]
    fn nothing_pressed_takes_the_live_key_binding() {
        let idle = [seen(true, 0, false, &[PAD_A]), seen(false, 0, false, &[KEY_E]), seen(true, 0, false, &[KEY_F, KEY_E])];
        // The key table's order: E first.
        assert_eq!(gameplay_pick(&idle, Some(&[KEY_E, KEY_F])), (Some(2), false));
        // No order known: the first live binding with an input.
        assert_eq!(gameplay_pick(&idle, None), (Some(0), false));
    }

    #[test]
    fn no_key_binding_leaves_the_titles_order() {
        let none = [seen(false, 0, false, &[KEY_E]), None, seen(true, 0, false, &[])];
        assert_eq!(gameplay_pick(&none, Some(&[KEY_E])), (None, false));
        assert_eq!(gameplay_pick(&[], None), (None, false));
    }

    #[test]
    fn only_the_listed_readers_are_gameplay_readers() {
        assert!(gameplay_reader(0x0050_c3eb).is_some());
        assert!(gameplay_reader(0x056c_5ccf).is_some());
        // Seen in the logs, not readers of a press: left alone.
        assert_eq!(gameplay_reader(0x0199_bece), None);
        assert_eq!(gameplay_reader(0x012e_18ed), None);
        // An icon lookup is not a gameplay reader.
        assert_eq!(gameplay_reader(0x01b4_e405), None);
    }

    /// The stick minigames' left stick is WASD in the default table (the
    /// two-stick lockpick and the `E6D44067` minigame), the order of a
    /// combined icon; a context without four keys gives none.
    #[test]
    fn the_minigames_left_stick_keys_are_wasd() {
        let bindings = crate::keymap::bindings();
        let wasd = Some(vec![0x57, 0x41, 0x53, 0x44]);
        for context in [0xd8f9_e406, 0xe6d4_4067, 0xa123_9f2b] {
            assert_eq!(super::stick_keys(&bindings, context, true), wasd, "{context:#x}");
        }
        assert_eq!(super::stick_keys(&bindings, 0xf4fd_c93b, true), None);
    }

    #[test]
    fn keys_and_mouse_sources_are_told_from_the_pad_and_the_cursor() {
        assert!(is_key_or_mouse(0x1b));
        assert!(is_key_or_mouse(0x1000));
        assert!(is_key_or_mouse(0x100b));
        assert!(!is_key_or_mouse(0x100c));
        assert!(!is_key_or_mouse(0x2000));
        assert!(!is_key_or_mouse(0x3005));
        assert!(!is_key_or_mouse(0xf000));
    }
}

#[cfg(test)]
mod device_event_tests {
    use super::{DeviceEventStep, NO_DEVICE, bump_prompt_source, device_event_step, key_or_mouse_source, title_announced};

    /// The source is told once per change of the device in use, never for
    /// the first device seen, the same device again, "none", or unchecked code.
    #[test]
    fn the_prompt_source_is_bumped_once_per_device_change() {
        assert!(bump_prompt_source(Some(0), 1, true));
        assert!(bump_prompt_source(Some(1), 0, true));
        assert!(!bump_prompt_source(Some(1), 1, true));
        assert!(!bump_prompt_source(None, 1, true));
        assert!(!bump_prompt_source(Some(1), NO_DEVICE, true));
        assert!(!bump_prompt_source(Some(0), 1, false));
    }

    #[test]
    fn the_title_announces_when_its_kept_device_becomes_another_device() {
        assert!(title_announced(1, 0));
        assert!(title_announced(NO_DEVICE, 2));
        assert!(!title_announced(1, 1));
        assert!(!title_announced(1, NO_DEVICE));
    }

    #[test]
    fn a_change_without_a_user_and_without_the_titles_event_is_sent_once() {
        assert_eq!(device_event_step(Some(1), 0, false, true, false, false), DeviceEventStep::Send);
        // The next pass sees the same device: nothing more.
        assert_eq!(device_event_step(Some(0), 0, false, true, false, false), DeviceEventStep::Nothing);
        // And back: once again.
        assert_eq!(device_event_step(Some(0), 1, false, true, false, false), DeviceEventStep::Send);
    }

    #[test]
    fn the_first_device_seen_is_only_noted() {
        assert_eq!(device_event_step(None, 1, false, true, false, false), DeviceEventStep::Nothing);
    }

    #[test]
    fn the_titles_own_event_is_never_doubled() {
        assert_eq!(device_event_step(Some(1), 0, true, true, true, false), DeviceEventStep::TitleSent);
        assert_eq!(device_event_step(Some(1), 0, true, true, false, false), DeviceEventStep::TitleSent);
        assert_eq!(device_event_step(Some(0), 0, true, true, true, false), DeviceEventStep::TitleSent);
    }

    #[test]
    fn with_a_user_engaged_the_title_decides_the_cursor_and_the_pad() {
        assert!(matches!(device_event_step(Some(1), 0, false, true, true, false), DeviceEventStep::NotSent(_)));
    }

    /// 07/12: back to the keyboard by a key or the mouse (`MOUSE_X/Y`,
    /// `KEY_*`), the title sent nothing (`sent_by="nobody"`, frames 11778,
    /// 11980, 12159): the layer sends it, once per change.
    #[test]
    fn a_key_or_mouse_change_with_a_user_engaged_is_sent_once() {
        assert_eq!(device_event_step(Some(1), 0, false, true, true, true), DeviceEventStep::Send);
        assert_eq!(device_event_step(Some(0), 0, false, true, true, true), DeviceEventStep::Nothing);
        assert!(matches!(device_event_step(Some(1), 5, false, false, true, true), DeviceEventStep::NotSent(_)));
    }

    #[test]
    fn keys_and_the_mouse_are_the_sources_the_title_leaves_out() {
        assert!(key_or_mouse_source(0x0000_0d00));
        assert!(key_or_mouse_source(0x0010_0a00));
        assert!(key_or_mouse_source(0x0000_e800));
        assert!(!key_or_mouse_source(0x0020_0000));
        assert!(!key_or_mouse_source(0x0030_0201));
    }

    #[test]
    fn no_device_or_one_off_the_list_is_not_sent() {
        assert!(matches!(device_event_step(Some(1), NO_DEVICE, false, false, false, false), DeviceEventStep::NotSent(_)));
        assert!(matches!(device_event_step(Some(1), 5, false, false, false, false), DeviceEventStep::NotSent(_)));
    }
}
