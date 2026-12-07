$ErrorActionPreference = 'Stop'
$source = Join-Path (Split-Path -Parent $PSScriptRoot) 'bin\launch.ps1'
$testRoot = Join-Path ([IO.Path]::GetTempPath()) "larp-dred-launch-test-$PID"
$launcherRoot = Join-Path $testRoot 'Larp'
$bin = Join-Path $launcherRoot 'bin'
$gameDir = Join-Path $testRoot 'Game'
$launcher = Join-Path $bin 'launch.ps1'
$fakeExe = Join-Path $bin 'larp.exe'
$hadDred = Test-Path Env:LARP_D3D12_DRED
$oldDred = $env:LARP_D3D12_DRED
$oldOutput = $env:DRED_TEST_OUTPUT

try {
    New-Item -ItemType Directory -Force -Path $bin, $gameDir | Out-Null
    Copy-Item -LiteralPath $source -Destination $launcher
    [IO.File]::WriteAllText((Join-Path $launcherRoot 'game-dir.txt'), $gameDir)
    [IO.File]::WriteAllText((Join-Path $gameDir 'game_scarlett_master.exe'), '')

    $probe = @'
using System;
using System.IO;
public static class DredLauncherProbe {
    public static int Main(string[] args) {
        var path = Environment.GetEnvironmentVariable("DRED_TEST_OUTPUT");
        var dred = Environment.GetEnvironmentVariable("LARP_D3D12_DRED") ?? "<unset>";
        File.WriteAllText(path, "DRED=" + dred + Environment.NewLine + "ARGS=" + String.Join("|", args));
        return 0;
    }
}
'@
    Add-Type -TypeDefinition $probe -OutputAssembly $fakeExe -OutputType ConsoleApplication

    $env:DRED_TEST_OUTPUT = Join-Path $testRoot 'result.txt'
    $env:LARP_D3D12_DRED = '0'
    $powershell = (Get-Command powershell.exe).Source

    & $powershell -NoProfile -ExecutionPolicy Bypass -File $launcher -Dred -SeriesS
    if ($LASTEXITCODE -ne 0) { throw "DRED Series S launcher exited with $LASTEXITCODE" }
    $result = Get-Content -LiteralPath $env:DRED_TEST_OUTPUT -Raw
    if (($result -split '\r?\n') -notcontains 'DRED=1') { throw "DRED launcher did not pass LARP_D3D12_DRED=1: $result" }
    if ($result -notmatch 'ARGS=.*--console\|series-s') { throw "Series S profile was not forwarded: $result" }

    & $powershell -NoProfile -ExecutionPolicy Bypass -File $launcher
    if ($LASTEXITCODE -ne 0) { throw "Normal Series X launcher exited with $LASTEXITCODE" }
    $result = Get-Content -LiteralPath $env:DRED_TEST_OUTPUT -Raw
    if (($result -split '\r?\n') -notcontains 'DRED=<unset>') { throw "Normal launcher did not clear inherited DRED: $result" }
    if ($result -match '--console\|series-s') { throw "Series X unexpectedly received Series S arguments: $result" }

    & $powershell -NoProfile -ExecutionPolicy Bypass -File $launcher -Dred
    if ($LASTEXITCODE -ne 0) { throw "DRED Series X launcher exited with $LASTEXITCODE" }
    $result = Get-Content -LiteralPath $env:DRED_TEST_OUTPUT -Raw
    if (($result -split '\r?\n') -notcontains 'DRED=1') { throw "DRED launcher did not pass LARP_D3D12_DRED=1: $result" }
    if ($result -match '--console\|series-s') { throw "Series X unexpectedly received Series S arguments: $result" }

    $seriesS = Get-Content (Join-Path (Split-Path -Parent $PSScriptRoot) 'series-s-dred.cmd') -Raw
    $seriesX = Get-Content (Join-Path (Split-Path -Parent $PSScriptRoot) 'series-x-dred.cmd') -Raw
    if ($seriesS.Contains('`r`n') -or $seriesX.Contains('`r`n')) { throw 'DRED wrappers contain literal escape text instead of line breaks' }
    if (-not $seriesS.Contains("`r`n") -or -not $seriesX.Contains("`r`n")) { throw 'DRED wrappers are not line-oriented command files' }
    if ($seriesS -notmatch '-Dred\s+-SeriesS') { throw 'Series S wrapper does not select DRED and Series S' }
    if ($seriesX -notmatch '-Dred') { throw 'Series X wrapper does not select DRED' }

    Write-Output 'PASS: DRED reaches the child process for Series S and X; normal launch clears inherited DRED.'
}
finally {
    if ($hadDred) { $env:LARP_D3D12_DRED = $oldDred } else { Remove-Item Env:LARP_D3D12_DRED -ErrorAction SilentlyContinue }
    if ($null -eq $oldOutput) { Remove-Item Env:DRED_TEST_OUTPUT -ErrorAction SilentlyContinue } else { $env:DRED_TEST_OUTPUT = $oldOutput }
    if (Test-Path $testRoot) { Remove-Item -LiteralPath $testRoot -Recurse -Force }
}
