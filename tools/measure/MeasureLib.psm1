# The parts of Measure-Scene.ps1 and Invoke-AB.ps1 that decide something without the title running: whether a
# run counts, and the cache reset between runs. Kept here so tests\Test-MeasureLib.ps1 can check them on any machine.

Set-StrictMode -Version 2

# The pipeline lists larp keeps in <CacheDir>\pipelines; a reset puts them back as they were at the start.
$script:CacheLists = 'created-pipelines.bin', 'created-shaders.bin', 'quad-pipelines.txt'

<#
.SYNOPSIS
  Why a run does not count, or '' when it does. The checks run in order and the first that fails is the reason.
  $PresentMonExit is $null when PresentMon had to be killed. A capture must cover at least 95 % of $ExpectedSeconds,
  so a PresentMon that stopped early cannot pass a partial capture off as the whole measurement.
#>
function Get-RunVerdict {
    param(
        [bool]$ExitedEarly,
        [bool]$HasCapture,
        [AllowNull()]$PresentMonExit,
        [int]$FrameCount,
        [double]$Seconds,
        [Parameter(Mandatory)][double]$ExpectedSeconds,
        [int]$Samples,
        [int]$WithPicture
    )
    if ($ExitedEarly) { return 'larp.exe exited during the measurement' }
    if (-not $HasCapture) { return 'no PresentMon capture' }
    if ($null -eq $PresentMonExit) { return 'PresentMon did not finish and was killed' }
    if ($PresentMonExit -ne 0) { return "PresentMon exited with code $PresentMonExit" }
    if ($FrameCount -le 0 -or $Seconds -le 0) { return 'no usable frames in the PresentMon capture' }
    if ($Seconds -lt 0.95 * $ExpectedSeconds) {
        return [string]::Format([cultureinfo]::InvariantCulture, 'the capture covers {0:0.0} of {1} s', $Seconds, $ExpectedSeconds)
    }
    if ($Samples -eq 0 -or $WithPicture * 2 -le $Samples) {
        return "a picture in $WithPicture of $Samples samples (black, flat, menu or loading)"
    }
    return ''
}

<#
.SYNOPSIS
  Copies the pipeline lists to $Snapshot and records which lists it copied and every cache file that exists now,
  for Reset-LarpCache. A list left in $Snapshot by an earlier batch is not part of this baseline.
#>
function Save-CacheBaseline {
    param([Parameter(Mandatory)][string]$CacheDir, [Parameter(Mandatory)][string]$Snapshot)
    New-Item -ItemType Directory -Force -Path $Snapshot | Out-Null
    $lists = @{}
    foreach ($f in $script:CacheLists) {
        $p = Join-Path $CacheDir "pipelines\$f"
        if (Test-Path -LiteralPath $p) {
            Copy-Item -LiteralPath $p $Snapshot -Force -ErrorAction Stop
            $lists[$f] = $true
        }
    }
    $files = @{}
    foreach ($item in @(Get-CacheFiles $CacheDir)) { $files[$item.FullName] = $true }
    [pscustomobject]@{ Lists = $lists; Files = $files; Since = Get-Date }
}

<#
.SYNOPSIS
  Puts larp's cache back to the baseline: the lists restored (or removed if there were none), every file created
  since the baseline deleted. Files that existed at the baseline are left even if a run rewrote them. The GPU
  driver's own shader cache is not touched. Throws if a file cannot be restored or removed, so a run never starts
  on a half-reset cache.
#>
function Reset-LarpCache {
    param(
        [Parameter(Mandatory)][string]$CacheDir,
        [Parameter(Mandatory)][string]$Snapshot,
        [Parameter(Mandatory)]$Baseline
    )
    try {
        foreach ($f in $script:CacheLists) {
            $saved = Join-Path $Snapshot $f
            $cur = Join-Path $CacheDir "pipelines\$f"
            if ($Baseline.Lists.ContainsKey($f)) { Copy-Item -LiteralPath $saved $cur -Force -ErrorAction Stop }
            elseif (Test-Path -LiteralPath $cur) { Remove-Item -LiteralPath $cur -Force -ErrorAction Stop }
        }
        $all = @(Get-CacheFiles $CacheDir | Where-Object { $script:CacheLists -notcontains $_.Name })
        $newer = @($all | Where-Object { -not $Baseline.Files.ContainsKey($_.FullName) })
        foreach ($item in $newer) { Remove-Item -LiteralPath $item.FullName -Force -ErrorAction Stop }
    }
    catch {
        throw "cache reset failed, so the next run would not start from the baseline: $($_.Exception.Message)"
    }
    $changed = @($all | Where-Object { $Baseline.Files.ContainsKey($_.FullName) -and $_.LastWriteTime -gt $Baseline.Since })
    "cache: lists restored, $($newer.Count) new files removed, $($changed.Count) baseline files changed (left in place)"
}

function Get-CacheFiles([string]$CacheDir) {
    foreach ($sub in 'pipelines', 'shaders') {
        $dir = Join-Path $CacheDir $sub
        if (Test-Path -LiteralPath $dir) { Get-ChildItem -LiteralPath $dir -Recurse -File }
    }
}

Export-ModuleMember -Function Get-RunVerdict, Save-CacheBaseline, Reset-LarpCache
