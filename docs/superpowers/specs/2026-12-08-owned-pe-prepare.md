# Owned PE image preparation

## Intent

Reduce peak host-memory use while the loader maps title-shipped DLL dependencies.

## Current behavior

`prepare(&[u8])` parses the original PE image and clones the complete byte slice into `PreparedImage.bytes`. In `windows::map_dll`, the original `Vec<u8>` and the patched copy both remain live while `map_imports` recursively maps dependencies. A dependency chain can therefore retain two full file buffers per active recursion frame.

## Goals

- Add a consuming preparation API that patches an owned `Vec<u8>` in place.
- Preserve the original borrowed API and its parse/hash-before-copy behavior for existing callers.
- Use the consuming API for title DLLs.
- Release each patched buffer immediately after the Windows loader maps that DLL, before recursively mapping its imports.
- Preserve byte-for-byte output, parsed metadata, and the hash of the unmodified image.

## Non-goals

- Do not change the main executable path in `apps/larp/src/run.rs`; active PRs #3006 and #3023 modify that path.
- Do not change PE patch semantics, DLL mapping semantics, runtime allocations, GPU residency, or memory budgets.
- Do not add dependencies or environment variables.

## Approaches

1. Change `prepare` to consume `Vec<u8>`: rejected because it breaks the public borrowed API.
2. Add `prepare_owned(Vec<u8>)` and keep `prepare(&[u8])` as a compatibility wrapper: selected because it is additive and lets the DLL loader avoid the clone.
3. Make `prepare` generic over `Cow<[u8]>`: rejected because it adds API complexity without improving the owned call path over the explicit function.

## Validation

- Compare owned and borrowed preparation results using a generated minimal PE image.
- Assert the owned result keeps the input allocation, rather than allocating a second full image buffer.
- Run a small A/B benchmark on a synthetic 114.7 MB PE image, reporting elapsed time and peak additional live allocations.
- Run `cargo test -p larp-loader`, formatting, and diff checks.
