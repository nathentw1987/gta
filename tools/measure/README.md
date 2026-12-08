# Measuring a change (`tools/measure`)

Scripts that run the title under larp the same way every time, measure it, and compare builds or settings
side by side. They are for answering "did this change make it faster, smoother or lighter, and by how much?"
with numbers from runs that can be repeated, instead of one look at the overlay.

Windows only. Nothing from the title is in this folder: you supply the game, a save, and the scene.

| Script | What it does |
|---|---|
| `Measure-Scene.ps1` | One run: starts larp, waits for the world, drives it with keys, captures presents with [PresentMon](https://github.com/GameTechDev/PresentMon), samples the picture, VRAM, RAM and CPU, closes the title, writes a summary. |
| `Invoke-AB.ps1` | Several builds or settings ("arms"), interleaved over rounds, with a cache reset before each run; then `Compare-Runs.ps1`. |
| `Compare-Runs.ps1` | Per-run table, per-arm means, and each arm's difference from the first, with differences under 5 % marked as noise. |
| `RestrictedToken.cs` | Used by `-Restricted`: starts larp at medium integrity (no admin rights) from an elevated shell: with the same user's unelevated desktop-shell token, or a restricted copy of the caller's token where there is none. |
| `MeasureLib.psm1` | What the scripts decide without the title running: whether a run counts, and the cache reset between runs. Checked by `tests\Test-MeasureLib.ps1`. |

## What you need

- Windows PowerShell 5.1 (`powershell.exe`, part of Windows). The scripts read the window's pixels with
  `System.Drawing`, which PowerShell 7 does not load by default.
- [PresentMon](https://github.com/GameTechDev/PresentMon) (`winget install Intel.PresentMon.Console`, or pass
  `-PresentMon <path>`). Tested with PresentMon 2.6.1; the 1.x build that ships with NVIDIA FrameView does not take
  the 2.x arguments, so make sure it is not the first `presentmon` on `PATH`. PresentMon needs ETW access: run it from an elevated shell or add your user to the
  **Performance Log Users** group. Without that it fails with "failed to start trace session: access denied".
- `nvidia-smi` on the path for the whole card's VRAM (installed with the NVIDIA driver). Without it that column
  is empty; the title's own VRAM comes from Windows' `GPU Process Memory` counter on any GPU.
- A save that loads into the scene you want, in its own `LARP_DATA_DIR` (`<DataDir>\<title id>\saves` and
  `storage`, as in [docs/setup-and-quickstart.md](../../docs/setup-and-quickstart.md)), so the runs do not touch
  your own saves.
- Don't run the title as administrator. From an elevated shell pass `-Restricted`: it uses the same user's
  unelevated desktop-shell (`explorer.exe`) token, so larp runs at medium integrity with Administrators
  deny-only, and the run stops if the child is not medium. Where there is no unelevated token (UAC off,
  built-in Administrator) or no desktop shell it starts larp with a restricted copy of the caller's own token
  instead (Administrators deny-only, privileges dropped, medium integrity). The parent shell may stay elevated for PresentMon.

## One run

Run this from an interactive **Windows PowerShell 5.1** window (not `powershell -File`, which cannot pass the
`-Env` hashtable):

```powershell
& tools\measure\Measure-Scene.ps1 -Tag main-1 `
  -Larp target\release\larp.exe -Game D:\game\<title>.exe `
  -DataDir D:\larp-measure\data -CacheDir D:\larp-measure\cache `
  -Env @{ LARP_SHADER_REPLACE = "$PWD\target\shader-replace"; LARP_UPSCALER = 'dlss'; LARP_DLSS_PATH = 'D:\dlss' } `
  -HoldKey A -SettleSec 20 -MeasureSec 300
```

1. Starts `larp.exe run "<game>" --execute --console series-s` (`-Console`, `-ExtraArgs`) with `-Env` set.
   The script defaults to Series S; pass `-Console series-x` for the normal Series X profile.
2. Once the log says the title takes input, presses `-MenuKey` (Enter) every 5 s until the title draws
   `-SceneDraws` (1000) or more per frame: the world, not a menu.
3. Runs `-Steps` (`"tap Esc; wait 3; hold W"`: `tap`, `hold`, `release`, `wait`), holds `-HoldKey`, waits
   `-SettleSec`.
4. Captures `-MeasureSec` seconds with PresentMon and samples every `-SampleSec` (15) seconds.
5. Closes the title and writes `measure-out\<tag>.*`.

The summary (`<tag>.summary.json`) has average fps, median / p95 / p99 / longest frame time, frames over
250 / 500 / 1000 ms (hitches), and min / median / max of the card's VRAM, the title's own VRAM, its working set
and its busy threads (process CPU time over wall time). A run is `valid` only if most samples show a picture
(luma standard deviation of the window >= `-MinLumaSd`) while the title draws the world. A black screen, a menu
or a load does not count: that is the check that catches a run measuring the wrong thing. Nor does a run where
PresentMon exited with an error or had to be killed, or whose capture covers less than 95 % of `-MeasureSec`.

Whatever happens once the title has started, the script stops it, PresentMon and the `PresentMon` ETW session
before it returns, and throws if the title is still running. `Invoke-AB.ps1` stops the whole batch, rather than
resetting the cache, if a `larp` or PresentMon process is still running before a run.

The summary also records the resolved `larp` path, the effective `Env`, `measure_sec`, the PresentMon
version/exit code and the title exit code. Those paths and variables can name your user and folders: check them
before pasting a summary into an issue.

## Comparing builds or settings

```powershell
powershell -ExecutionPolicy Bypass -File tools\measure\Invoke-AB.ps1 -Config my-ab.psd1 -Restricted
```

```powershell
# my-ab.psd1
@{
    Rounds = 3
    Common = @{ Game = 'D:\game\<title>.exe'; DataDir = 'D:\larp-measure\data'; CacheDir = 'D:\larp-measure\cache'
                Env = @{ LARP_UPSCALER = 'dlss'; LARP_DLSS_PATH = 'D:\dlss'; LARP_SHADER_REPLACE = 'D:\larp\target\shader-replace' }
                HoldKey = 'A'; SettleSec = 20; MeasureSec = 300 }
    Order = @('main', 'pr')
    Arms = @{
        main = @{ Larp = 'D:\builds\main\larp.exe' }
        pr   = @{ Larp = 'D:\builds\pr\larp.exe' }
    }
    ResetCache = $true
}
```

- **Interleaved:** round 1 runs `main, pr`, round 2 `pr, main`, and so on, so a slow first run, a warm-up or
  a thermal drift does not land on one arm.
- **Cache reset** (`ResetCache`): the three pipeline lists are restored and files created since the batch began
  are removed before each run. Files that existed at the start are left in place even if a run rewrote them, so
  use a dedicated `CacheDir` you can recreate; the driver's own shader cache and saves under `DataDir` are not
  reset.
- An arm can be the same build with other settings: give it the same `Larp` and its own `Env`.

`Compare-Runs.ps1 -OutDir measure-out` can be run again at any time over the summaries.

## Reading the numbers

- One machine, one scene: say both when you post numbers, and the settings (`Env`, console, resolution).
- A difference under ~5 % in a mean over a few runs of this scripted scene is marked as noise. That is not a
  universal threshold: separate runs of an unscripted scene can differ by 30 % or more (see #931); the scripted
  scene and the interleaving are what make the 5 % useful here.
- Hitch counts (frames over 500 ms) are small numbers that vary from run to run: compare them run by run.
- A warm cache hides first-time costs and a cold one exaggerates them; `ResetCache` keeps every run closer to the
  same point, but a baseline file that larp rewrites stays changed.
- **The driver's shader cache is not reset.** `ResetCache` only puts back larp's own cache. The GPU driver keeps
  its own compiled-shader cache (NVIDIA, AMD and Windows D3D12 caches), which these scripts do not clear, so a run
  can still be faster or slower because of what an earlier run left there. Interleaving and several rounds spread
  that out, but do not call a run "cold" unless you also cleared the driver cache yourself.
- **No game assets in the scripts.** The scripts hold no title files or data: the game, `DataDir` and `CacheDir` are
  always paths you pass in.
- `LARP_STALL_S=1` in `Env` makes larp log what its threads wait for in any stall of a second or more, which
  tells a pipeline compile (`PipelineWait` / `PipelineMake`) from something else.

## Tests

The checks that do not need the title, a GPU or PresentMon (which runs count, including black-screen, menu, crash
and no-capture runs, and the cache reset, including a file it cannot remove or restore):

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File tools\measure\tests\Test-MeasureLib.ps1
```
