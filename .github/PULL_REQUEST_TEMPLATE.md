## Purpose & Benefit
<!-- What problem does this solve for larp, who encounters it, and what improves? Link related issues. -->

## Reproduction Steps / Use Case
<!-- Bug fix: give the affected build, relevant settings or inputs, exact steps, actual and expected behavior, and root cause (what exact code path, D3D12/Vulkan spec rule, or driver behavior caused the bug?). For other changes, describe the concrete scenario that needs this today. -->

## Scope & Build Impact
<!-- Why is this the smallest practical change? Justify added code or dependencies, build time, and maintenance cost. If there is no build impact, explain why. -->

## Shader / Pipeline Cache Impact
<!-- Check ONE — required for release milestone batching -->
- [ ] **NONE** — does not modify `crates/larp-shader/`, `shaders/`, or blob keys (eligible for a `Cache: NONE` milestone / `cache:none` label)
- [ ] **PARTIAL** — changes specific shaders or replacement shaders only
- [ ] **FULL** — changes shader translation or cache layout globally (batched into a `Cache: FULL` milestone / `cache:shader-change` label)

## Before / After Evidence (Required for `perf`, `shader`, or `gpu` PRs)
<!-- Unmeasured perf claims or speculative shader/RT rewrites will be held until evidence is attached -->
- **Measured impact:** *(e.g., `larp translate --jobs 8` wall time before vs after, DXIL byte delta, FPS / frame-time p99, or VRAM/RAM delta)*
- **Shader / GPU spec check:** *(for `larp-shader/` or `larp-gpu/`: confirm wave32 NVIDIA + wave64 AMD impact, D3D12 Debug Layer / Vulkan validation / DRED status)*

## Target Track & Risk Scope
- [ ] Safe for **Windows NVIDIA [Stable]** (`main`)
- [ ] AMD-specific (vendor-gated or targets `amd-test`)
- [ ] Linux / Proton-specific (gated behind `on_wine()` or `linux/` scripts)

## Testing & Verification
<!-- Be honest about what you actually ran — do not check boxes you deferred to CI. Give commands and results. For a bug fix, rerun the same steps and report the outcome and related regression checks. Identify any checks or hardware coverage still outstanding. -->
- [ ] New regression / unit test added covering the fixed edge case or invariant
- [ ] `cargo test --workspace` passes (`0` failed)
- [ ] `cargo check --workspace --features diagnostics` passes
- [ ] `cargo build --release -p larp` succeeds
- [ ] Tested in-game on hardware: *(list GPU, driver, OS, profile — or explicitly state "unit-tested only")*

## PR Quality & Hygiene Checklist
- [ ] Focused on **one** clear fix or feature (no unrelated refactors, mega-PR bundles, or unreviewed AI dumps)
- [ ] Every changed line reviewed by the author; no duplicate dependencies or broken `locales/*.json`
- [ ] No binary files (`.exe`, `.dll`, `.pdb`), copyrighted game assets, dumps, or third-party repack links
- [ ] Any `linux/*.sh` / `linux/*.env` edits use pure **LF** line endings
- [ ] Preserves native Windows PSO blob scoping in `crates/larp-gpu/src/pipeline/blobs.rs` (PR #376)
