# Contributing to larp

Thank you for helping improve `larp`! Because this project moves fast across Windows NVIDIA, Windows AMD, and Linux/Proton, please follow these guidelines so maintainers can review and merge your work quickly and safely.

## Pull Request Rules
1. **Solve one concrete problem per PR.** Target a reproducible bug or regression, a measured performance or build bottleneck, or an improvement with an active use case. Keep the diff to what that problem requires. Leave out speculative abstractions, redundant helpers, and unrelated cleanup. Split independently useful changes so reviewers can evaluate and bisect each one.
2. **Never break Windows NVIDIA Stable (`main`).** Any AMD-only or Linux/Wine-only workaround must be cleanly vendor-gated (`is_amd()`, `on_wine()`) or target `amd-test` / `linux-test`.
3. **State cache impact honestly.** Any change to `crates/larp-shader/` or `shaders/` invalidates users' compiled shader/pipeline caches — note `NONE`, `PARTIAL`, or `FULL` in the PR template.
4. **Add tests and report real hardware honestly.** Always run:
   ```pwsh
   cargo test --workspace
   cargo check --workspace --features diagnostics
   cargo build --release -p larp
   ```
   Clearly state whether a change was tested in-game (and on which GPU/driver/OS) or unit-tested only.
5. **Respect `blobs.rs` scoping (PR #376).** Native Windows PSO blobs must stay scoped by adapter, driver version, and PIX mode (`legacy_windows_blobs_are_ignored_and_incomplete_identity_reuses_only_memory` must pass).
6. **Pure LF on Linux scripts.** All files under `linux/` must use LF line endings and pass `bash -n`.
7. **Zero copyrighted or binary files.** Never commit `.exe`, `.dll`, `.pdb`, game files, dumps, keys, or piracy/repack links. All contributions are licensed under **GPL-3.0-or-later**.

## Required PR summary

Every PR description must cover all four items. Even when all checks pass, the benefit must justify the added code, build time, and ongoing maintenance.

1. **Purpose & Benefit.** What problem does this solve for `larp`, who encounters it, and what improves for them?
2. **Reproduction Steps / Use Case.** For a bug fix, give the affected build, relevant settings or inputs, and exact steps another contributor can follow. State what actually happened and what you expected. For other changes, describe a concrete scenario that needs the improvement today.
3. **Scope & Build Impact.** Explain why the diff is the smallest practical change for that scenario. Account for added code or dependencies, their effect on build time, and what maintainers will need to support. If there is no build impact, say why.
4. **Verification.** List the build and test commands you ran and their results. For a bug fix, rerun the same steps with the fix, confirm the expected result, and report the regression test and checks for affected behavior. Identify any checks or hardware coverage still outstanding.

## Becoming a Triage or Subsystem Maintainer
Active contributors with a track record of clean, well-tested PRs or accurate log triage may be invited to:
1. **Triage role:** label issues, request missing `zip-logs`, close verified duplicates.
2. **Subsystem Reviewer / Maintainer:** review PRs in your area of expertise (GPU/D3D12, Shaders, AMD, Linux/Proton, Audio, Input). All merges to `main`, `amd-test`, and `linux-test` require green CI and PR review; release tags (`v*`) remain repository-admin only.

### Maintainer Triage Queues
- **New issues to triage:** `is:issue is:open label:triage`
- **Safe zero-recompile PRs to review first:** `is:pr is:open label:cache:none -label:size:XL`
- **Verified & ready for final merge:** `is:pr is:open label:reviewed-ready`
