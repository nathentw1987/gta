<#
.SYNOPSIS
    Builds and packages LarpCity (larp.exe, LarpLauncher.exe, and replacement shaders) for Windows.

.DESCRIPTION
    Assembles a Windows Larp package directory from a release build of `larp` and `larp-launcher`.
    Optionally copies an existing base Larp package (`configure.cmd`, `series-x.cmd`, `series-s.cmd`,
    `options.ini`, `bin\launch.ps1`, `bin\dlss\`, `bin\fsr\`, `bin\D3D12\`, etc.) while keeping
    `series-x.cmd` and `series-s.cmd` completely untouched as fallback launchers.

    Staged layout inside -OutDir:
      <OutDir>\LarpLauncher.exe        (alongside series-x.cmd and series-s.cmd)
      <OutDir>\bin\larp.exe
      <OutDir>\bin\shader-replace\*

.PARAMETER OutDir
    Destination directory for the packaged Windows Larp folder. Created if it does not exist.

.PARAMETER BasePackageDir
    Optional existing Larp package directory to copy into -OutDir before staging fresh binaries
    and replacement shaders. `series-x.cmd` and `series-s.cmd` are preserved untouched.

.PARAMETER ZipPath
    Optional output .zip file path. When provided, the contents of -OutDir are archived with
    Compress-Archive.

.PARAMETER SkipBuild
    Skip running `cargo build --release -p larp -p larp-launcher` and package existing build outputs.

.EXAMPLE
    .\tools\package-windows.ps1 -OutDir .\dist\Larp -BasePackageDir C:\Games\Larp -ZipPath .\dist\larp-windows.zip

.EXAMPLE
    .\tools\package-windows.ps1 -OutDir .\dist\Larp-update -SkipBuild
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)]
    [ValidateNotNullOrEmpty()]
    [string]$OutDir,

    [Parameter()]
    [string]$BasePackageDir,

    [Parameter()]
    [string]$ZipPath,

    [Parameter()]
    [switch]$SkipBuild
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

function Resolve-FullPath {
    param(
        [Parameter(Mandatory = $true)]
        [string]$Path
    )

    if ([System.IO.Path]::IsPathRooted($Path)) {
        return [System.IO.Path]::GetFullPath($Path)
    }

    return [System.IO.Path]::GetFullPath((Join-Path (Get-Location).ProviderPath $Path))
}

function Normalize-DirForCompare {
    param(
        [Parameter(Mandatory = $true)]
        [string]$Path
    )

    $trimmed = $Path.TrimEnd('\', '/')
    if ($trimmed.Length -eq 2 -and $trimmed[1] -eq ':') {
        return "$trimmed\"
    }
    return $trimmed
}

$repoRoot = Split-Path -Parent $PSScriptRoot
$cargoToml = Join-Path $repoRoot 'Cargo.toml'
if (-not (Test-Path -LiteralPath $cargoToml -PathType Leaf)) {
    throw "Could not locate workspace Cargo.toml at '$cargoToml'."
}

if ($env:CARGO_TARGET_DIR) {
    if ([System.IO.Path]::IsPathRooted($env:CARGO_TARGET_DIR)) {
        $targetDir = [System.IO.Path]::GetFullPath($env:CARGO_TARGET_DIR)
    } else {
        $targetDir = [System.IO.Path]::GetFullPath((Join-Path $repoRoot $env:CARGO_TARGET_DIR))
    }
} else {
    $targetDir = Join-Path $repoRoot 'target'
}

if (-not $SkipBuild) {
    Write-Host 'Building release binaries: cargo build --release -p larp -p larp-launcher'
    Push-Location -LiteralPath $repoRoot
    try {
        & cargo build --release -p larp -p larp-launcher
        if ($LASTEXITCODE -ne 0) {
            throw "cargo build failed with exit code $LASTEXITCODE."
        }
    } finally {
        Pop-Location
    }
}

$larpExeSrc = Join-Path $targetDir 'release\larp.exe'
$launcherExeSrc = Join-Path $targetDir 'release\LarpLauncher.exe'
$shaderReplaceSrc = Join-Path $targetDir 'shader-replace'

if (-not (Test-Path -LiteralPath $larpExeSrc -PathType Leaf)) {
    throw "Missing built binary '$larpExeSrc'. Run without -SkipBuild or build 'larp' in release mode first."
}
if (-not (Test-Path -LiteralPath $launcherExeSrc -PathType Leaf)) {
    throw "Missing built binary '$launcherExeSrc'. Run without -SkipBuild or build 'larp-launcher' in release mode first."
}
if (-not (Test-Path -LiteralPath $shaderReplaceSrc -PathType Container)) {
    throw "Missing replacement shaders directory '$shaderReplaceSrc'. Run without -SkipBuild to compile shaders."
}

$shaderReplaceItems = @(Get-ChildItem -LiteralPath $shaderReplaceSrc -Force)
if ($shaderReplaceItems.Count -eq 0) {
    throw "Replacement shaders directory '$shaderReplaceSrc' is empty."
}

$resolvedOut = Resolve-FullPath -Path $OutDir
$outCompare = Normalize-DirForCompare -Path $resolvedOut

$resolvedBase = $null
if (-not [string]::IsNullOrWhiteSpace($BasePackageDir)) {
    $resolvedBase = Resolve-FullPath -Path $BasePackageDir
    if (-not (Test-Path -LiteralPath $resolvedBase -PathType Container)) {
        throw "BasePackageDir does not exist or is not a directory: '$resolvedBase'."
    }

    $baseCompare = Normalize-DirForCompare -Path $resolvedBase
    $basePrefix = if ($baseCompare.EndsWith('\')) { $baseCompare } else { "$baseCompare\" }
    if ($outCompare.StartsWith($basePrefix, [System.StringComparison]::OrdinalIgnoreCase)) {
        throw "OutDir ('$resolvedOut') cannot be inside BasePackageDir ('$resolvedBase')."
    }
}

if (-not (Test-Path -LiteralPath $resolvedOut -PathType Container)) {
    New-Item -ItemType Directory -Path $resolvedOut -Force | Out-Null
}

if ($null -ne $resolvedBase) {
    $baseCompare = Normalize-DirForCompare -Path $resolvedBase
    if ($outCompare -ieq $baseCompare) {
        Write-Host "Updating existing package directory in place: '$resolvedOut' (keeping series-x.cmd and series-s.cmd untouched)."
    } else {
        Write-Host "Copying base package from '$resolvedBase' to '$resolvedOut' (keeping series-x.cmd and series-s.cmd untouched)..."
        $baseItems = @(Get-ChildItem -LiteralPath $resolvedBase -Force)
        foreach ($item in $baseItems) {
            Copy-Item -LiteralPath $item.FullName -Destination $resolvedOut -Recurse -Force
        }
    }

    foreach ($fallbackScript in @('series-x.cmd', 'series-s.cmd')) {
        $fallbackPath = Join-Path $resolvedOut $fallbackScript
        if (-not (Test-Path -LiteralPath $fallbackPath -PathType Leaf)) {
            Write-Warning "Fallback launcher '$fallbackScript' was not found in BasePackageDir '$resolvedBase'."
        }
    }
}

$outBinDir = Join-Path $resolvedOut 'bin'
if (-not (Test-Path -LiteralPath $outBinDir -PathType Container)) {
    New-Item -ItemType Directory -Path $outBinDir -Force | Out-Null
}

$larpExeDst = Join-Path $outBinDir 'larp.exe'
$launcherExeDst = Join-Path $resolvedOut 'LarpLauncher.exe'
$shaderReplaceDst = Join-Path $outBinDir 'shader-replace'

Write-Host "Staging bin\larp.exe -> '$larpExeDst'"
Copy-Item -LiteralPath $larpExeSrc -Destination $larpExeDst -Force

Write-Host "Staging LarpLauncher.exe -> '$launcherExeDst'"
Copy-Item -LiteralPath $launcherExeSrc -Destination $launcherExeDst -Force

Write-Host "Staging bin\shader-replace\* -> '$shaderReplaceDst'"
if (Test-Path -LiteralPath $shaderReplaceDst -PathType Container) {
    Remove-Item -LiteralPath $shaderReplaceDst -Recurse -Force
}
New-Item -ItemType Directory -Path $shaderReplaceDst -Force | Out-Null
foreach ($item in $shaderReplaceItems) {
    Copy-Item -LiteralPath $item.FullName -Destination $shaderReplaceDst -Recurse -Force
}

$resolvedZip = $null
if (-not [string]::IsNullOrWhiteSpace($ZipPath)) {
    $resolvedZip = Resolve-FullPath -Path $ZipPath
    $outPrefix = if ($outCompare.EndsWith('\')) { $outCompare } else { "$outCompare\" }
    if ($resolvedZip.StartsWith($outPrefix, [System.StringComparison]::OrdinalIgnoreCase)) {
        throw "ZipPath ('$resolvedZip') cannot be inside OutDir ('$resolvedOut')."
    }

    $zipParent = Split-Path -Parent $resolvedZip
    if ($zipParent -and -not (Test-Path -LiteralPath $zipParent -PathType Container)) {
        New-Item -ItemType Directory -Path $zipParent -Force | Out-Null
    }

    if (Test-Path -LiteralPath $resolvedZip -PathType Leaf) {
        Remove-Item -LiteralPath $resolvedZip -Force
    }

    $zipItems = @(Get-ChildItem -LiteralPath $resolvedOut -Force | ForEach-Object { $_.FullName })
    if ($zipItems.Count -eq 0) {
        throw "OutDir '$resolvedOut' is empty; nothing to archive."
    }

    Write-Host "Creating archive '$resolvedZip'..."
    $prevProgress = $global:ProgressPreference
    $global:ProgressPreference = 'SilentlyContinue'
    try {
        Compress-Archive -LiteralPath $zipItems -DestinationPath $resolvedZip -Force
    } finally {
        $global:ProgressPreference = $prevProgress
    }
}

Write-Host ''
Write-Host 'Windows package staged successfully:'
Write-Host "  OutDir         : $resolvedOut"
Write-Host "  LarpLauncher   : $launcherExeDst"
Write-Host "  larp.exe       : $larpExeDst"
Write-Host "  shader-replace : $shaderReplaceDst ($($shaderReplaceItems.Count) top-level item(s))"
if ($null -ne $resolvedZip) {
    Write-Host "  Archive        : $resolvedZip"
}
