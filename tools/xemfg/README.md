# Native AMD XeSS frame generation

Experimental native Windows AMD integration, selectable in F10 → Picture →
Frame generator → Intel XeSS. It uses Intel's XeFG proxy swap chain directly.
The optional helper enables the ported MFG model at 2×, 3× and 4×, and restores
the SDK's software pacing for the additional generated outputs.

The Rust integration supplies each frame's depth, motion vectors, camera and
HUD-less color on the presentation command list. When HUD-less capture has no
match, it tags the primary color instead; generation still receives the color
resource required by `BACKBUFFER_HUDLESS`. UI elements embedded in that fallback
color can therefore be interpolated.

XeLL sleeps before the real simulation reads input. The same frame ID follows
the existing build, post, submit and present hand-offs. Loading/repeated frames
have separate IDs. Sleep does not hold the timeline or presentation lock. There
is no additional frame-rate cap or custom pre-input delay. A small motion-vector
pass restores endpoints from the title's limited-rotation history to the actual
previous camera, retaining object motion.

## Installation and build

This directory contains source and metadata only. Obtain the SDK headers and
runtime from [Intel XeSS SDK 3.0.2](https://github.com/intel/xess/releases/tag/v3.0.2)
and the external payload from
[MFG-Unlocker v1.7.3](https://github.com/dashdogy/MFG-Unlocker/releases/tag/v1.7.3).
Their licenses still apply. No downloads occur automatically.

From an **x64 Visual Studio Native Tools command prompt**, with Python 3 on PATH:

```bat
tools\xemfg\build.cmd "<XeFG header directory>" "<XeLL header directory>" "<path to MFGUnlocker.dll>"
cargo build --release -p larp
```

The two header directories must contain `xefg_swapchain_d3d12.h` and
`xell_d3d12.h`, respectively, along with their SDK includes. `prepare_payload.py`
checks the payload and generates resource IDs, sizes and hashes under `generated/`;
it does not extract or embed shader binaries in the helper. `build/` and
`generated/` are ignored by Git.

Place these files together in a directory you choose:

| File | Source / SHA-256 required for MFG |
| --- | --- |
| `libxess_fg.dll` | Intel SDK: `ec5e0c65e075570c6ede72618bb666d0be0c2e10b2ea9762c0fe8cb8e375ab27` |
| `libxell.dll` | Intel SDK: `d2030dcd694fda8f2ec7e044b13e6db8f0b56d4ba9113a5efad334e3f3ded8c7` |
| `MFGUnlocker.payload.dll` | Rename the supplied `MFGUnlocker.dll`: `ae31d1d40ad47c017e7a61c94b40ee828475ebc544bf4a84711c70b7fa46db7c` |
| `larp_xess_mfg.dll` | Build output from this directory |

Set `LARP_XESS_PATH` to that directory and select XeSS in F10. A restart is
required when changing to or from XeSS. Off/2×/3×/4× changes apply live through
the existing frame-generation setting. Requests above 4× are capped at 4×.
With just the two Intel DLLs, select 2× to use stock native XeFG.

`LARP_XESS_PATH` is the only new environment variable in this draft. Before
leaving draft, replace the required override with the project's shared runtime
discovery/install convention. There are no extra pacing, latency, sampling or
experimental-delay toggles: pacing and real XeLL markers are part of selecting
this backend. Use a layer-provided upscaler to supply depth and motion vectors.

## Scope and lifecycle

- The backend and helper are gated to **native Windows AMD**. NVIDIA and
  Wine/Proton validation is outside this draft. RX 9070 XT is the tested card;
  this is not a claim that every AMD GPU works.
- Runtime/model modifications are process-local and limited to the pinned
  runtime hashes. Layout discovery checks SHA-256 function witnesses, branch
  targets and ownership before applying changes. SDK files are not rewritten.
  This uses private SDK layouts and must be revalidated for other SDK builds.
- The payload is opened with `LOAD_LIBRARY_AS_DATAFILE`. Its DLL entry point,
  standalone host and third-party presentation hooks do not execute. The local
  helper owns its narrow SDK pacing hook; it does not hook DXGI exports or the
  upscaler API. No pixel readbacks or tensor dumps run in normal use.
- Input copies, motion textures and descriptors stay owned by the submitted
  host lists. The initialization queue is fenced before resize or retirement;
  a timeout retains the owners for a retry. Latency calls hold a session lease.
  Retirement stops new calls, waits for leases, releases the proxy and destroys
  XeFG before XeLL. The SDK owns its internal presentation queue and teardown.
- The runtime modules and helper patches stay loaded for the process lifetime.
  A refused destruction retains the context instead of releasing live owners.
  Device removal and repeated window replacement still need gameplay testing.
- Shader-cache impact is **NONE**: the private motion pass is compiled directly
  and does not change translated game shaders, pipeline blob keys or disk caches.

## Validation

See [validation.md](validation.md) for hardware, measurements and limits.

```bat
python tools\xemfg\test_hash_layout.py
cargo test --workspace
cargo check --workspace --features diagnostics
cargo build --release -p larp
```

The standalone GPU check needs `gpu_probe.exe`, the four runtime/helper files
above and the release's `D3D12/` Agility SDK directory beside the probe:

```bat
gpu_probe.exe "<runtime directory>" mfg latency
```

It uses a hidden test window and synthetic resources, checks actual generation
counts and two-thread XeLL submission overlap, and never launches the game.
The Rust SDK checks also run individually in separate processes:

```bat
cargo test -p larp-gpu real_xell_accepts_game_hooks_on_separate_threads -- --ignored --nocapture --test-threads=1
cargo test -p larp-gpu real_proxy_resizes_and_retires_before_context_recreation -- --ignored --nocapture --test-threads=1
```

`hash_layout.py` reproducibly converts the external MFG-Unlocker v1.7.3
`runtime_layout.generated.h` into the committed hash-only witness metadata.
Only declared relative displacements are masked; dummy zero-count edges are
ignored. Do not commit the original SDK function-byte arrays.

## Attribution

- Native integration donor: [iceboerg00/larp-amd](https://github.com/iceboerg00/larp-amd),
  `v2026.12.06-amd-4.5.1` (`e1a7de8` / `d4dbf22`), originally
  [MrEikka/jaxe](https://github.com/MrEikka/jaxe), GPL-3.0.
- Model port, shader substitution, layout discovery and count patches:
  [dashdogy/MFG-Unlocker](https://github.com/dashdogy/MFG-Unlocker), v1.7.3, MIT.
  Extra-output pacing adapts its `sdk_pacing.cpp` plain-owner path.
  See [license](upstream/LICENSE-MFG-Unlocker.txt) and
  [Intel program-data notice](upstream/NOTICE-MFG-Unlocker.md).
  This copy trims unused host paths and replaces function bodies with hashes.
- [MinHook 1.3.4](https://github.com/TsudaKageyu/minhook/releases/tag/v1.3.4),
  retained under its [license](third_party/minhook-1.3.4/LICENSE.txt).
