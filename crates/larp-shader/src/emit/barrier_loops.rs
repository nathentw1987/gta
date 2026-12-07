//! Group barriers inside loops that the two host waves of a console wave leave at different
//! rounds (`LARP_SHADER_BARRIER_LOOPS=1`, VIctory 12-08; off by default, keyed).
//!
//! A console wave64 compute program on a host of 32-lane waves runs each console wave as two
//! host waves, each with its own control flow. A loop whose exit each lane decides for itself
//! goes round on the console while any of the wave's 64 lanes is left in it. On the host each
//! half goes round only while one of its own 32 lanes is left, so where the loop holds a group
//! barrier (the title's `s_barrier`, or a meeting the translation adds), a half whose lanes all
//! leave sooner runs fewer of them, and its next barriers meet the other waves' barriers of
//! earlier rounds (DropItLikeItsHot #92: the title's `CS_SortRayTiles` lost fog and cloud tiles).
//!
//! [`find`] is checked on every form whose host waves each carry half a console wave
//! (`super::emit_program`). Once it finds the fault, such forms of the program are refused and
//! the exact lane-pairs form is tried (`super::emit`: one host wave carries a whole console
//! wave and goes round as the console's does); a program it does not take keeps the form it
//! had before ([`unchecked`]).
//!
//! From RicerBoy/DropItLikeItsHot 07203181 (DILIH_BARRIER_LOOPS, GPL-3.0), whose rule is
//! Tidewalk's (`safe_single_wave_widen` in tidewalk-shader, GPL-3.0-or-later); [`find`] as
//! there, the routing rewritten for this tree's forms (no folded form here).

#![allow(dead_code)] // (Found's fields and Why::text: for the log line and tests)

use std::cell::Cell;

use crate::ir;
use crate::structure::{Atom, LaneExit, Structured};

/// Why a program has the fault's form.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    /// A loop around a barrier that a lane leaves, or goes round again in, on its own.
    LaneExit,
    /// A loop around a barrier entered other than at its head.
    SecondWayIn,
}

impl Why {
    pub fn text(self) -> &'static str {
        match self {
            Why::LaneExit => "a barrier in a loop whose lanes leave at different rounds",
            Why::SecondWayIn => "a barrier in a loop with a second way in",
        }
    }
}

/// What [`find`] found: why, the barrier's block, the loop's head, and the block that decides.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Found {
    pub why: Why,
    pub barrier: usize,
    pub header: usize,
    pub at: usize,
}

/// The first loop around a group barrier in `p` that the halves of a console wave may leave
/// at different rounds ([`Why`]), if any. `met` are the IR blocks whose lowering made a group
/// barrier that waits (the title's `s_barrier` or one the translation adds); `st` is the lanes'
/// view of `p` that lowering used. A branch `st` has the whole wave take
/// ([`Structured::wide`]) is the wave's, as one on scalar values is; with `local` (each host
/// wave lowered as a wave of its own) a scalar a lane-mask operation sets is the half's.
pub fn find(p: &ir::Program, st: &Structured, met: &[usize], local: bool) -> Option<Found> {
    let n = p.blocks.len();
    let barriers: Vec<usize> = met.iter().copied().filter(|&b| b < n).collect();
    if barriers.is_empty() {
        return None;
    }
    let order = ir::reverse_postorder(&p.blocks);
    let mut rpo = vec![usize::MAX; n];
    for (i, &b) in order.iter().enumerate() {
        rpo[b] = i;
    }
    let succ = |b: usize| -> Vec<usize> {
        match p.blocks[b].exit {
            ir::Exit::Jump(t) => vec![t],
            ir::Exit::Branch { taken, not_taken } => vec![taken, not_taken],
            ir::Exit::End | ir::Exit::Indirect => Vec::new(),
        }
    };
    let mut pred = vec![Vec::new(); n];
    let mut back = Vec::new();
    for &b in &order {
        for t in succ(b) {
            pred[t].push(b);
            if rpo[t] <= rpo[b] {
                back.push((b, t));
            }
        }
    }
    // the wave's: a jump, or a branch on scalar values only that is not a test of a lane mask
    let the_waves = |b: usize| match st.exits.get(b) {
        Some(LaneExit::Jump(_)) => true,
        Some(&LaneExit::Branch { when, .. }) => {
            st.wide.contains(&b)
                || st.wave_any.get(b).copied().flatten().is_none()
                    && st.bools.support(when).iter().all(|a| match a {
                        Atom::Uniform(v) => !(local && st.scc_some.contains_key(v)),
                        _ => false,
                    })
        }
        _ => false,
    };
    let mut inside = vec![false; n];
    for &(latch, header) in &back {
        // the natural loop: the head and what reaches the latch without passing it
        inside.fill(false);
        inside[header] = true;
        let mut stack = Vec::new();
        if !inside[latch] {
            inside[latch] = true;
            stack.push(latch);
        }
        while let Some(v) = stack.pop() {
            for &u in &pred[v] {
                if !inside[u] {
                    inside[u] = true;
                    stack.push(u);
                }
            }
        }
        let Some(&barrier) = barriers.iter().find(|&&b| inside[b]) else { continue };
        let found = |why, at| Some(Found { why, barrier, header, at });
        for u in (0..n).filter(|&u| inside[u] && rpo[u] != usize::MAX) {
            if u != header && pred[u].iter().any(|&v| !inside[v]) {
                return found(Why::SecondWayIn, u);
            }
            let leaves_or_turns = succ(u).into_iter().any(|t| !inside[t] || rpo[t] <= rpo[u]);
            if leaves_or_turns && !the_waves(u) {
                return found(Why::LaneExit, u);
            }
        }
    }
    None
}

thread_local! {
    /// What the check of a form found in the program being translated on this thread.
    static FOUND: Cell<Option<Found>> = const { Cell::new(None) };
    /// The check is skipped ([`unchecked`]).
    static SKIP: Cell<bool> = const { Cell::new(false) };
    /// The exact lane-pairs form is being tried for a program the check found ([`exact`]).
    static EXACT: Cell<bool> = const { Cell::new(false) };
}

/// The refusal of a form [`check`] finds the fault in.
pub(super) const REFUSED: &str = "a group barrier in a loop the halves of a console wave may leave at different rounds";

/// Whether programs of the fault's form are routed (`LARP_SHADER_BARRIER_LOOPS=1`).
pub(super) fn on() -> bool {
    crate::barrier_loops()
}

/// Starts the translation of a program: nothing found yet. Gives what an outer translation on
/// this thread had found, for [`end`].
pub(super) fn begin() -> Option<Found> {
    FOUND.replace(None)
}

/// Ends what [`begin`] started.
pub(super) fn end(outer: Option<Found>) {
    FOUND.set(outer);
}

/// What the checks found since [`begin`].
pub(super) fn found() -> Option<Found> {
    FOUND.get()
}

/// Runs `f` with the check off (a program the exact form does not take keeps its old form).
pub(super) fn unchecked<R>(f: impl FnOnce() -> R) -> R {
    let was = SKIP.replace(true);
    let r = f();
    SKIP.set(was);
    r
}

/// Runs `f` as the exact form's try for a program the check found: the lane-pairs form then
/// takes programs with group memory ([`exact_now`]).
pub(super) fn exact<R>(f: impl FnOnce() -> R) -> R {
    let was = EXACT.replace(true);
    let r = f();
    EXACT.set(was);
    r
}

/// Whether [`exact`] runs on this thread.
pub(super) fn exact_now() -> bool {
    EXACT.get()
}

/// Whether the check applies to a form lowered with `split` (a console wave64 compute program
/// on a 32-lane host, in a form whose host waves each carry half a console wave).
pub(super) fn applies(split: bool) -> bool {
    split && !SKIP.get() && on()
}

/// The check of a form that lowered (`met`, `local` as [`find`] takes them): `Err` when the
/// fault is found in it, or was found in another form of the program since [`begin`].
pub(super) fn check(p: &ir::Program, st: &Structured, met: &[usize], local: bool) -> Result<(), Found> {
    if let Some(found) = FOUND.get() {
        return Err(found);
    }
    match find(p, st, met, local) {
        Some(found) => {
            FOUND.set(Some(found));
            Err(found)
        }
        None => Ok(()),
    }
}
