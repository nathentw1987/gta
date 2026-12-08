<#
.SYNOPSIS
  Hardware-free checks of MeasureLib.psm1: which runs count (black screen, menu, crash, no capture) and the cache
  reset between A/B runs, failures included. No title, GPU or PresentMon needed.

.EXAMPLE
  powershell -NoProfile -ExecutionPolicy Bypass -File tools\measure\tests\Test-MeasureLib.ps1
#>
$ErrorActionPreference = 'Stop'
Import-Module (Join-Path (Split-Path -Parent $PSScriptRoot) 'MeasureLib.psm1') -Force

$script:failed = 0
$script:passed = 0
function Check([string]$Name, [scriptblock]$Body) {
    try { & $Body; $script:passed++; "ok    $Name" }
    catch { $script:failed++; "FAIL  $Name : $($_.Exception.Message)" }
}
function Expect($Actual, $Wanted) {
    if ($Actual -ne $Wanted) { throw "got '$Actual', wanted '$Wanted'" }
}

# Which runs count.
$good = @{ ExitedEarly = $false; HasCapture = $true; PresentMonExit = 0; FrameCount = 1800; Seconds = 59.9; ExpectedSeconds = 60
           Samples = 4; WithPicture = 4 }
function Verdict([hashtable]$Change = @{}) {
    $run = @{} + $good
    foreach ($k in $Change.Keys) { $run[$k] = $Change[$k] }
    Get-RunVerdict @run
}
Check 'a run with a picture in every sample counts' { Expect (Verdict) '' }
Check 'a black screen does not count' {
    $r = Verdict @{ WithPicture = 0 }
    Expect $r 'a picture in 0 of 4 samples (black, flat, menu or loading)'
}
Check 'a picture in only half the samples does not count' {
    Expect (Verdict @{ WithPicture = 2 }) 'a picture in 2 of 4 samples (black, flat, menu or loading)'
}
Check 'a picture in most samples counts' { Expect (Verdict @{ WithPicture = 3 }) '' }
Check 'no samples at all does not count' {
    Expect (Verdict @{ Samples = 0; WithPicture = 0 }) 'a picture in 0 of 0 samples (black, flat, menu or loading)'
}
Check 'the title exiting during the measurement wins over everything' {
    Expect (Verdict @{ ExitedEarly = $true; HasCapture = $false; WithPicture = 0 }) 'larp.exe exited during the measurement'
}
Check 'no PresentMon capture does not count' { Expect (Verdict @{ HasCapture = $false }) 'no PresentMon capture' }
Check 'a PresentMon that exited with an error does not count' {
    Expect (Verdict @{ PresentMonExit = 1 }) 'PresentMon exited with code 1'
}
Check 'a PresentMon that had to be killed does not count' {
    Expect (Verdict @{ PresentMonExit = $null }) 'PresentMon did not finish and was killed'
}
Check 'a truncated capture does not count' {
    Expect (Verdict @{ Seconds = 41.3 }) 'the capture covers 41.3 of 60 s'
}
Check 'a capture just short of the full time counts' { Expect (Verdict @{ Seconds = 57.5 }) '' }
Check 'a capture without frames does not count' {
    Expect (Verdict @{ FrameCount = 0; Seconds = 0 }) 'no usable frames in the PresentMon capture'
}

# The cache reset.
function New-Cache {
    $root = Join-Path ([IO.Path]::GetTempPath()) ("larp-measure-test-" + [guid]::NewGuid())
    $cache = Join-Path $root 'cache'
    New-Item -ItemType Directory -Force (Join-Path $cache 'pipelines'), (Join-Path $cache 'shaders') | Out-Null
    Set-Content (Join-Path $cache 'pipelines\created-pipelines.bin') 'baseline list'
    Set-Content (Join-Path $cache 'pipelines\blobs-old.bin') 'old blob'
    Set-Content (Join-Path $cache 'shaders\old.dxil') 'old shader'
    [pscustomobject]@{ Root = $root; Cache = $cache; Snapshot = Join-Path $root 'snapshot' }
}

Check 'a reset restores the lists and removes only what a run created' {
    $t = New-Cache
    try {
        $base = Save-CacheBaseline -CacheDir $t.Cache -Snapshot $t.Snapshot
        Set-Content (Join-Path $t.Cache 'pipelines\created-pipelines.bin') 'grown by a run'
        Set-Content (Join-Path $t.Cache 'pipelines\created-shaders.bin') 'made by a run'
        Set-Content (Join-Path $t.Cache 'pipelines\blobs-new.bin') 'new blob'
        New-Item -ItemType Directory (Join-Path $t.Cache 'shaders\sub') | Out-Null
        Set-Content (Join-Path $t.Cache 'shaders\sub\new.dxil') 'new shader'
        $out = Reset-LarpCache -CacheDir $t.Cache -Snapshot $t.Snapshot -Baseline $base
        Expect (Get-Content (Join-Path $t.Cache 'pipelines\created-pipelines.bin')) 'baseline list'
        Expect (Test-Path (Join-Path $t.Cache 'pipelines\created-shaders.bin')) $false
        Expect (Test-Path (Join-Path $t.Cache 'pipelines\blobs-new.bin')) $false
        Expect (Test-Path (Join-Path $t.Cache 'shaders\sub\new.dxil')) $false
        Expect (Test-Path (Join-Path $t.Cache 'pipelines\blobs-old.bin')) $true
        Expect (Test-Path (Join-Path $t.Cache 'shaders\old.dxil')) $true
        Expect $out 'cache: lists restored, 2 new files removed, 0 baseline files changed (left in place)'
    }
    finally { Remove-Item -LiteralPath $t.Root -Recurse -Force -ErrorAction SilentlyContinue }
}

Check 'a reset reports baseline files a run rewrote and leaves them' {
    $t = New-Cache
    try {
        $base = Save-CacheBaseline -CacheDir $t.Cache -Snapshot $t.Snapshot
        (Get-Item (Join-Path $t.Cache 'shaders\old.dxil')).LastWriteTime = $base.Since.AddMinutes(1)
        $out = Reset-LarpCache -CacheDir $t.Cache -Snapshot $t.Snapshot -Baseline $base
        Expect (Test-Path (Join-Path $t.Cache 'shaders\old.dxil')) $true
        Expect $out 'cache: lists restored, 0 new files removed, 1 baseline files changed (left in place)'
    }
    finally { Remove-Item -LiteralPath $t.Root -Recurse -Force -ErrorAction SilentlyContinue }
}

Check 'a reset works on an empty cache folder' {
    $root = Join-Path ([IO.Path]::GetTempPath()) ("larp-measure-test-" + [guid]::NewGuid())
    try {
        New-Item -ItemType Directory -Force (Join-Path $root 'cache') | Out-Null
        $base = Save-CacheBaseline -CacheDir (Join-Path $root 'cache') -Snapshot (Join-Path $root 'snapshot')
        Expect (Reset-LarpCache -CacheDir (Join-Path $root 'cache') -Snapshot (Join-Path $root 'snapshot') -Baseline $base) `
            'cache: lists restored, 0 new files removed, 0 baseline files changed (left in place)'
    }
    finally { Remove-Item -LiteralPath $root -Recurse -Force -ErrorAction SilentlyContinue }
}

Check 'a list left in a reused snapshot folder by an earlier batch is not restored' {
    $t = New-Cache
    try {
        Save-CacheBaseline -CacheDir $t.Cache -Snapshot $t.Snapshot | Out-Null
        Remove-Item -LiteralPath (Join-Path $t.Cache 'pipelines\created-pipelines.bin')
        $base = Save-CacheBaseline -CacheDir $t.Cache -Snapshot $t.Snapshot
        Set-Content (Join-Path $t.Cache 'pipelines\created-pipelines.bin') 'made by a run'
        Reset-LarpCache -CacheDir $t.Cache -Snapshot $t.Snapshot -Baseline $base | Out-Null
        Expect (Test-Path (Join-Path $t.Cache 'pipelines\created-pipelines.bin')) $false
    }
    finally { Remove-Item -LiteralPath $t.Root -Recurse -Force -ErrorAction SilentlyContinue }
}

Check 'a reset that cannot remove a new file fails instead of starting the next run' {
    $t = New-Cache
    $lock = $null
    try {
        $base = Save-CacheBaseline -CacheDir $t.Cache -Snapshot $t.Snapshot
        $locked = Join-Path $t.Cache 'pipelines\blobs-locked.bin'
        Set-Content $locked 'held open'
        $lock = [IO.File]::Open($locked, 'Open', 'Read', 'None')
        $threw = $null
        try { Reset-LarpCache -CacheDir $t.Cache -Snapshot $t.Snapshot -Baseline $base | Out-Null }
        catch { $threw = $_.Exception.Message }
        if (-not $threw) { throw 'the reset did not fail' }
        if ($threw -notlike 'cache reset failed*') { throw "unexpected error: $threw" }
    }
    finally {
        if ($lock) { $lock.Dispose() }
        Remove-Item -LiteralPath $t.Root -Recurse -Force -ErrorAction SilentlyContinue
    }
}

Check 'a reset that cannot restore a list fails' {
    $t = New-Cache
    $lock = $null
    try {
        $base = Save-CacheBaseline -CacheDir $t.Cache -Snapshot $t.Snapshot
        $lock = [IO.File]::Open((Join-Path $t.Cache 'pipelines\created-pipelines.bin'), 'Open', 'Read', 'None')
        $threw = $null
        try { Reset-LarpCache -CacheDir $t.Cache -Snapshot $t.Snapshot -Baseline $base | Out-Null }
        catch { $threw = $_.Exception.Message }
        if ($threw -notlike 'cache reset failed*') { throw "got '$threw'" }
    }
    finally {
        if ($lock) { $lock.Dispose() }
        Remove-Item -LiteralPath $t.Root -Recurse -Force -ErrorAction SilentlyContinue
    }
}

"$script:passed passed, $script:failed failed"
if ($script:failed) { exit 1 }
