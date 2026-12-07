# Tests the path check of 2b-Optional-Defender-Exclusion-RunAsAdmin.bat (#2731) without
# touching Windows Defender and without Administrator: the launcher's own PowerShell line
# runs through cmd.exe, as the launcher runs it, with Add-MpPreference and
# Remove-MpPreference replaced by stand-in functions that only print the path they get.
$ErrorActionPreference = 'Stop'

$launcher = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..\2b-Optional-Defender-Exclusion-RunAsAdmin.bat'))
$lines = Get-Content -LiteralPath $launcher

$line = @($lines | Where-Object { $_.StartsWith('powershell ') -and $_.Contains('-MpPreference') })
if ($line.Count -ne 1) {
    throw "Expected one PowerShell line that calls Defender, found $($line.Count)."
}
$line = $line[0]
# The path must come from the environment only, never be pasted into PowerShell source.
if ($line.Contains('%')) {
    throw 'The PowerShell line expands a cmd variable into its source.'
}

$marker = '-Command "'
if (-not $line.Contains($marker)) {
    throw 'Could not find the PowerShell command.'
}
$stub = 'function Add-MpPreference { param($ExclusionPath, $ErrorAction) Write-Host (''STUB Add ['' + $ExclusionPath + '']'') }; ' +
    'function Remove-MpPreference { param($ExclusionPath, $ErrorAction) Write-Host (''STUB Remove ['' + $ExclusionPath + '']'') }; '
$testLine = $line.Replace($marker, $marker + $stub)

$tempRoot = Join-Path ([IO.Path]::GetTempPath()) ('larp-defender-launcher-test-' + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $tempRoot | Out-Null
$bat = Join-Path $tempRoot 'run-line.bat'
[IO.File]::WriteAllText($bat, "@echo off`r`n$testLine`r`nexit /b %ERRORLEVEL%`r`n", [Text.Encoding]::ASCII)

function Invoke-Line([string]$op, [string]$path) {
    $env:LARP_DEFENDER_OP = $op
    $env:LARP_DEFENDER_PATH = $path
    try {
        $out = & $env:ComSpec /d /c "`"$bat`"" 2>&1 | Out-String
        return @{ Code = $LASTEXITCODE; Out = $out }
    } finally {
        Remove-Item Env:LARP_DEFENDER_OP, Env:LARP_DEFENDER_PATH -ErrorAction SilentlyContinue
    }
}

$failures = @()
function Expect-Refused([string]$name, [string]$path) {
    $r = Invoke-Line 'Add' $path
    if ($r.Code -ne 3 -or $r.Out.Contains('STUB')) {
        $script:failures += "${name}: expected refusal (exit 3, Defender not called), got exit $($r.Code): $($r.Out.Trim())"
    }
}
function Expect-Applied([string]$name, [string]$op, [string]$path, [string]$expected) {
    $r = Invoke-Line $op $path
    $want = "STUB $op [$expected]"
    # A line of its own reading INJECTED would mean part of the path ran as PowerShell.
    $injected = @($r.Out -split "`r?`n" | Where-Object { $_.Trim() -eq 'INJECTED' }).Count -gt 0
    if ($r.Code -ne 0 -or -not $r.Out.Contains($want) -or $injected) {
        $script:failures += "${name}: expected exit 0 and '$want', got exit $($r.Code): $($r.Out.Trim())"
    }
}

try {
    Expect-Refused 'drive root' 'C:\'
    Expect-Refused 'drive root without separator' 'C:'
    Expect-Refused 'drive root reached through ..' 'C:\Larp\..'
    Expect-Refused 'drive-relative path' 'C:pipelines'
    Expect-Refused 'UNC share root' '\\server\share'
    Expect-Refused 'UNC share root with separator' '\\server\share\'
    Expect-Refused 'relative path' 'cache\pipelines'
    Expect-Refused 'blank path' ' '

    Expect-Applied 'path with an apostrophe' 'Add' "C:\Users\O'Brien\Larp & Co\cache\pipelines" "C:\Users\O'Brien\Larp & Co\cache\pipelines"
    Expect-Applied 'path that ends a quoted string' 'Add' "C:\Games\Larp'; Write-Host INJECTED; '\cache\pipelines" "C:\Games\Larp'; Write-Host INJECTED; '\cache\pipelines"
    Expect-Applied 'path made canonical' 'Remove' 'C:\Larp\bin\..\cache\pipelines\' 'C:\Larp\cache\pipelines'
    Expect-Applied 'folder on a UNC share' 'Add' '\\server\share\Larp\cache\pipelines' '\\server\share\Larp\cache\pipelines'
} finally {
    Remove-Item -LiteralPath $tempRoot -Recurse -Force -ErrorAction SilentlyContinue
}

if ($failures.Count) {
    $failures | ForEach-Object { Write-Host "FAIL $_" }
    throw "$($failures.Count) Defender exclusion launcher check(s) failed."
}
Write-Host 'Defender exclusion launcher: 12 checks passed.'
