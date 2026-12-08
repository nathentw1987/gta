# Shader replacement package audit

## Problem
Visual regressions are often compared across two LARP releases by manually counting files in bin/shader-replace and reading aggregate play.log summaries. Aggregate counts do not show which DXIL files or .interface sidecars changed, making A/B triage slow and error-prone.

## Goal
Provide a read-only, standard-library CLI that compares two extracted shader replacement directories and, optionally, the matching play.log files.

## Requirements
- Report added, removed, and content-changed files using deterministic relative paths, SHA-256 hashes, and byte sizes.
- Report DXIL/interface pairing counts and list DXIL files without sidecars and orphan sidecars. Missing sidecars are informational, not automatically treated as errors.
- Parse the latest shader replacements summary and the latest static samplers line from each optional log.
- Support human-readable and JSON output.
- Run on Python 3.9+ on Windows and Linux with no third-party dependencies.
- Never modify either input directory or log.

## Non-goals
- Do not compile or translate shaders. This is distinct from the translator A/B workflow in PR #2507.
- Do not infer that every DXIL shader requires an interface sidecar.
- Do not change runtime behavior or add environment variables.

## Acceptance criteria
- Unit tests cover additions/removals/changes, sidecar pairing, log parsing, and JSON CLI output.
- The CLI fails clearly for missing input directories and returns a non-zero status.
- Output ordering is stable across runs.