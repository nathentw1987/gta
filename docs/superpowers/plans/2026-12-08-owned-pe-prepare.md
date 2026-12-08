# Owned PE Image Preparation Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Avoid one full-image clone per title DLL and release each patched DLL buffer before dependency recursion.

**Architecture:** Add `prepare_owned(Vec<u8>)` in the pure PE preparation module. Keep `prepare(&[u8])` as a compatibility wrapper. Switch `windows::map_dll` to the owned API and explicitly drop the prepared byte buffer immediately after mapping.

**Tech Stack:** Rust, existing `larp-pe` parser, BLAKE3, standard-library benchmark allocator.

**Spec:** `docs/superpowers/specs/2026-12-08-owned-pe-prepare.md`

## Global Constraints

- No new dependencies, environment variables, or unsafe production code.
- Do not edit another agent's worktree.
- Do not modify the main executable path in `apps/larp/src/run.rs`.
- Preserve the current PE patch bytes and the original-image BLAKE3 hash.
- Keep the borrowed `prepare(&[u8])` API source-compatible.

## Review Focus

- Malformed PE input must continue returning the same parse/patch errors without exposing partially patched bytes.
- The original hash must be computed before in-place header mutation.
- Parsed `ImageInfo` must own all data needed after the input Vec is moved.
- The owned result must reuse the exact input allocation.
- The prepared Vec must be dropped before recursive dependency mapping starts.

---

### Task 1: Prove owned preparation preserves the existing output

**Files:**
- Modify: `crates/larp-loader/src/prepare.rs`
- Test: `crates/larp-loader/src/prepare.rs` unit tests

**Interfaces:**
- New API under test: `prepare_owned(original: Vec<u8>) -> Result<PreparedImage, PrepareError>`
- Existing API: `prepare(original: &[u8]) -> Result<PreparedImage, PrepareError>`

- [x] **Step 1: Add a minimal valid PE32+ fixture builder and a failing owned-path test.**

Test name: `prepare_owned_reuses_input_allocation_and_matches_borrowed_output`.

Assertions:
- The owned result's `bytes.as_ptr()` equals the input Vec pointer captured before the move.
- Owned and borrowed outputs have identical patched bytes, `original_hash`, and relevant `ImageInfo` fields.

- [x] **Step 2: Run the targeted test and verify the expected missing-API failure.**

Run: `cargo test -p larp-loader prepare_owned_reuses_input_allocation_and_matches_borrowed_output`

Expected before implementation: compilation fails because `prepare_owned` is not exported/defined.

- [x] **Step 3: Implement `prepare_owned` and retain the borrowed wrapper.**

Add a private `prepare_parsed(Vec<u8>, ImageInfo, blake3::Hash)` containing the existing patch operations. `prepare_owned` parses and hashes its owned Vec, then passes that Vec to `prepare_parsed`. Keep `prepare` parsing and hashing the borrowed slice before cloning it into `prepare_parsed`, preserving its current invalid-input fast path.

- [x] **Step 4: Run the targeted test and full loader crate tests.**

Run: `cargo test -p larp-loader`

Expected: all loader tests pass; owned and borrowed results are byte-identical and the owned pointer is unchanged.

### Task 2: Use the owned path in recursive title-DLL mapping

**Files:**
- Modify: `crates/larp-loader/src/lib.rs`
- Modify: `crates/larp-loader/src/windows.rs`

**Interfaces:**
- Export `prepare_owned` from `larp-loader`.
- In `map_dll`, move the result of `std::fs::read` into `prepare_owned`.

- [x] **Step 1: Switch `map_dll` to `prepare_owned(original)`.**
- [x] **Step 2: Drop `PreparedImage` immediately after `load(&prepared, dirs.1)` succeeds, before `map_imports`.**
- [x] **Step 3: Run `cargo test -p larp-loader` and inspect the recursion scope to verify no full file buffer survives into dependency mapping.**

### Task 3: Add a reproducible synthetic A/B benchmark

**Files:**
- Create: `crates/larp-loader/examples/prepare_memory_ab.rs`

- [x] **Step 1: Build a valid synthetic PE32+ image with a 114,700,000-byte file size and no data directories.**
- [x] **Step 2: Measure borrowed `prepare(&bytes)` against `prepare_owned(bytes)` using the same generated input, a counting global allocator, and `Instant`.**
- [x] **Step 3: Print median elapsed time and peak additional live allocation for both paths; keep setup allocations outside each measurement window.**
- [x] **Step 4: Run `cargo run --release -p larp-loader --example prepare_memory_ab` and record the actual output in the PR description.**

  Release A/B (Windows, 5 iterations, 114,700,000-byte synthetic PE): borrowed median 93.64 ms / 114,700,053 peak additional live bytes; owned median 67.04 ms / 53 bytes. The owned path was 26.60 ms faster (28.4%) and used 114,700,000 fewer peak additional live bytes.

### Final verification

- [ ] Run `cargo fmt --all -- --check`.
- [x] Run `cargo test -p larp-loader` (20 passed).
- [x] Run `cargo run --release -p larp-loader --example prepare_memory_ab`.
- [x] Run `git diff --check` and inspect the complete diff and worktree status.
- [x] Confirm no overlapping open PR modifies `crates/larp-loader/src/prepare.rs`, `lib.rs`, or `windows.rs`.
- [ ] Commit, push, and open one focused functional PR against current `main`.
