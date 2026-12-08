# Validation and measured limits

## Hardware

AMD Radeon RX 9070 XT, driver 32.0.32029.2010 (2026-11-18), Ryzen 7 9700X,
Windows 11 Pro 10.0.26300. Gameplay used the Series S profile, 3840×2160 output,
FSR Quality (2560×1440 render), XeSS 4×, direct mouse input and no content mods.
No additional frame-rate cap was introduced. Shader-cache provenance for the
earlier gameplay sessions was not recorded; no cold-cache claim is made.

## Earlier gameplay evidence (not the rebased PR head)

The user operated the game and judged the final implementation usable, more
responsive than the initial native integration, and much improved from the
initial multi-frame setup. Some pacing variation remained acceptable to them.
Fast left/right turns were the original flashing/fragmentation reproduction.
There is no captured visual A/B attached to this source-only contribution.

These short PresentMon captures were taken on 2026-12-08 from local AMD branches
before this PR was rebased onto main `6e1c82a249eb1ccbfc7827e426aa54cdb86d12d6`.
The final low-latency capture used the local implementation on AMD v1.2.3-amd.1
(`652b2482dc9320af81963141b55208b33d322265` plus the native changes), executable
SHA-256 `550b3774d22da3d64a65e022213cb0d121d7e324ca3c49ca08e1029be65f78ed`.
The feature was subsequently migrated locally to AMD v1.2.4 (`15c6efc`).
The new PR head has not been played in-game.

Display-change intervals (milliseconds; roughly 15-second captures):

| Metric | Initial native 4× | Extra-output pacing | Pacing + real XeLL stages |
| --- | ---: | ---: | ---: |
| Output presents | 1575 | 1538 | 1517 |
| Dropped | 0 | 0 | 0 |
| Mean interval | 9.487 | 9.737 | 9.865 |
| Median interval | 1.602 | 9.941 | 9.628 |
| p90 interval | 31.918 | 11.812 | 11.888 |
| p99 interval | 36.050 | 15.540 | 14.157 |
| Intervals below 2 ms | 790 / 1574 | 7 / 1538 | 0 / 1517 |
| Intervals above 20 ms | 393 / 1574 | 3 / 1538 | 4 / 1517 |
| Average output FPS | about 105 | 102.70 | 101.37 |

The initial output repeated approximately `5.1 / 0.2 / 0.3 / 31.5 ms` gaps.
Pacing the additional outputs removes that clustered pattern. The final
capture used Hardware Independent Flip throughout. These are separate sessions
with different scene/timing; they do not establish a controlled FPS comparison
or prove a universal performance improvement over stock main (which has no
native XeSS backend).

Five-second-window CPU-stage medians in the earlier paced implementation were
about 32–33 ms simulation→submit, 39 ms simulation→present and 71–73 ms
simulation→present return. With real XeLL stages they were about 11–13 ms,
28–35 ms and 46–52 ms respectively. These are **CPU frame ages, not physical
input-to-photon latency**. Neither a fixed end-to-end latency reduction nor
equivalence to another frame generator is claimed.

The stable final minute contained 1615 matched frames, zero fallback/refused/
abandoned markers, with mean pre-input XeLL sleep 28.337 ms. Loading transitions
earlier in the session did have unmatched/fallback frames and five refused
calls; the stable interval must not be read as a zero-error claim for the
whole session. An earlier threaded GPU probe during a concurrent release build
also once returned XeLL submit-end `-4`; sequential and threaded reruns passed
unchanged, and the cause was not established.

## Checks on this contribution

- Rust unit tests cover simulation/loading ID interleaving, bounded unmatched
  history, one sleep per frame, lock release around sleep, lease retirement,
  queue timeout/device-removal retry, motion endpoint correction for moving
  near/far objects, invalid history, and settings restart boundaries.
- The real XeLL check runs the exact Rust hook path in a separate process:
  32 simulation/render pairs on two threads plus loading/game ID interleaving;
  zero refused SDK calls and 32 complete timestamp reports.
- The exact Rust proxy integration completes three create→resize→retire cycles,
  destroying XeFG before XeLL and clearing pacing registrations each time.
- The rebuilt helper passes actual GPU generation at
  `2× → 4× → off → 3× → 2× → off → 4×`: 32/32 requested output counts per
  measured segment, zero generation errors, two-thread XeLL overlap, and extra
  pacing only at 3×/4×. This uses synthetic resources, not a gameplay scene.
- Two Python regressions check hash-only witness generation, including dummy
  zero-count edges. Locale JSON parsing and staged-file hygiene are checked.
- Workspace tests, the diagnostics check and the release build are reported
  with their exact final results in the PR body. The PSO adapter/driver/PIX
  scoping invariant is included in the workspace suite.

The D3D12 Debug Layer is unavailable on this machine. Resource states and
tagging-list ownership were inspected, and the actual GPU checks passed, but
**no Debug Layer, DRED, NVIDIA wave32 or other AMD-card validation is claimed**.
Full-game resize/window replacement, HDR, device loss, long sessions and
visual A/B remain prerequisites for promoting this draft. The SDK internal
layout dependency also requires maintainer agreement before landing.
