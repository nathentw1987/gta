$ErrorActionPreference = 'Stop'

$launcher = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..\2-Fix-NVIDIA-ShaderHeap-RunAsAdmin.bat'))
$source = [IO.File]::ReadAllText($launcher)
$lines = Get-Content -LiteralPath $launcher

$required = @(
    'if not exist "%NVPROFILE_EXE%" (',
    '"%NVPROFILE_EXE%" nv-profile',
    'if not errorlevel 1 set "CURRENT_IS_OURS=1"',
    'if not errorlevel 1 set "CURRENT_IS_NONE=1"',
    'if not defined CURRENT_IS_OURS if not defined CURRENT_IS_NONE (',
    'echo This helper will not modify another profile or its shared settings.',
    'choice /c 123 /n /m "Press 1, 2 or 3: "',
    'choice /c YN /n /m "Continue with reset? [Y/N]: "',
    'set "NVPROFILE_ARGS=nv-profile --mb %HEAP_MB%"',
    'set "NVPROFILE_ARGS=nv-profile --remove"',
    '-Verb RunAs -Wait -PassThru -ErrorAction Stop',
    'set "WRITE_EXIT=%ERRORLEVEL%"',
    'set "VERIFY_EXIT=%ERRORLEVEL%"',
    'echo NVIDIA profile command exit code: %WRITE_EXIT%',
    'echo Verification command exit code: %VERIFY_EXIT%'
)

foreach ($token in $required) {
    if (-not $source.Contains($token)) {
        throw "Launcher is missing required behavior: $token"
    }
}

$statusIndex = [Array]::IndexOf($lines, '"%NVPROFILE_EXE%" nv-profile')
$choiceIndex = [Array]::IndexOf($lines, 'choice /c 123 /n /m "Press 1, 2 or 3: "')
$resetChoiceIndex = [Array]::IndexOf($lines, 'choice /c YN /n /m "Continue with reset? [Y/N]: "')
$removeIndex = [Array]::IndexOf($lines, 'set "NVPROFILE_ARGS=nv-profile --remove"')
$elevationIndex = -1
for ($i = 0; $i -lt $lines.Count; $i++) {
    if ($lines[$i].StartsWith('powershell.exe ')) {
        $elevationIndex = $i
        break
    }
}
if ($statusIndex -lt 0 -or $choiceIndex -lt 0 -or $resetChoiceIndex -lt 0 -or $removeIndex -lt 0 -or $elevationIndex -lt 0 -or $statusIndex -ge $choiceIndex -or $choiceIndex -ge $elevationIndex -or $resetChoiceIndex -ge $removeIndex -or $removeIndex -ge $elevationIndex) {
    throw 'Read-only status, user confirmation and reset choice must happen before the UAC write.'
}

$marker = '-Command "'
$powerShellLine = $lines[$elevationIndex]
$commandStart = $powerShellLine.IndexOf($marker, [StringComparison]::Ordinal)
if ($commandStart -lt 0 -or -not $powerShellLine.EndsWith('"')) {
    throw 'Could not extract the PowerShell self-elevation command.'
}
$commandStart += $marker.Length
$powerShellCommand = $powerShellLine.Substring($commandStart, $powerShellLine.Length - $commandStart - 1)
[void][scriptblock]::Create($powerShellCommand)

$tempRoot = Join-Path ([IO.Path]::GetTempPath()) ('larp-nvprofile-launcher-test-' + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $tempRoot | Out-Null

try {
    # The launcher must fail before asking for elevation when it is outside a runtime folder.
    $testLauncher = Join-Path $tempRoot 'launcher with spaces.bat'
    Copy-Item -LiteralPath $launcher -Destination $testLauncher
    $missingRuntime = Start-Process -FilePath $env:ComSpec -ArgumentList @('/d', '/c', ('""' + $testLauncher + '""')) -Wait -PassThru -NoNewWindow
    if ($missingRuntime.ExitCode -ne 2) {
        throw "Missing-runtime guard returned $($missingRuntime.ExitCode), expected 2."
    }

    # Exercise the actual Start-Process argument and exit-code path without triggering UAC.
    $testCommand = $powerShellCommand.Replace(' -Verb RunAs', '').Replace('exit $p.ExitCode', 'return $p.ExitCode').Replace('exit 1', 'return 1')
    $env:NVPROFILE_EXE = $env:ComSpec
    $env:NVPROFILE_ARGS = '/d /c exit 7'
    $childExit = & ([scriptblock]::Create($testCommand))
    if ($childExit -ne 7) {
        throw "Elevated command exit code was not propagated (got $childExit, expected 7)."
    }
}
finally {
    Remove-Item Env:NVPROFILE_EXE -ErrorAction SilentlyContinue
    Remove-Item Env:NVPROFILE_ARGS -ErrorAction SilentlyContinue
    Remove-Item -LiteralPath $tempRoot -Recurse -Force -ErrorAction SilentlyContinue
}

Write-Host 'NVIDIA shader heap launcher tests passed.'
