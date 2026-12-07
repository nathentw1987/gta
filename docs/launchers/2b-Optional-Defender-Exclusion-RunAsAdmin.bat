@echo off
set "LARP_PAUSE=pause"
if defined LARP_NOPAUSE set "LARP_PAUSE=rem"
setlocal
title Larp - Optional: exclude the pipeline cache from Windows Defender (Run as Administrator)
set "LARP_ROOT=%~dp0"
if "%LARP_ROOT:~-1%"=="\" set "LARP_ROOT=%LARP_ROOT:~0,-1%"
set "PIPELINES=%LARP_ROOT%\cache\pipelines"
if defined LARP_PIPELINE_CACHE_DIR set "PIPELINES=%LARP_PIPELINE_CACHE_DIR%"

fltmc >nul 2>&1
if errorlevel 1 (
    echo ====================================================================
    echo  ERROR: Please right-click this file and choose:
    echo         "Run as administrator"
    echo ====================================================================
    echo.
    %LARP_PAUSE%
    exit /b 1
)

echo ====================================================================
echo  OPTIONAL: Windows Defender exclusion for the compiled pipeline cache
echo ====================================================================
echo.
echo  The first start writes about 75,000 small files (2.5 GB) to:
echo    "%PIPELINES%"
echo  Defender's real-time protection scans each one. Measured on a
echo  6-core PC it used about 4.5%% of all processor time during that
echo  first compilation, so expect a few percent at most.
echo.
echo  Only this one folder is excluded. It holds compiled shader data,
echo  no programs.
echo.
echo    [1] Add the exclusion
echo    [2] Remove the exclusion
echo    [3] Cancel
echo.
choice /c 123 /n /m "Press 1, 2 or 3: "
if errorlevel 3 exit /b 0
if errorlevel 2 goto :remove
set "LARP_DEFENDER_OP=Add"
goto :apply
:remove
set "LARP_DEFENDER_OP=Remove"
:apply
rem The path travels through the environment, never into PowerShell source (#2731).
rem Before Defender is asked, PowerShell refuses (exit code 3) a path that is not
rem fully qualified, or that is a drive or share root once made canonical.
rem tests\test-defender-exclusion-launcher.ps1 runs this line with stand-ins.
set "LARP_DEFENDER_PATH=%PIPELINES%"
powershell -NoProfile -Command "$p = $env:LARP_DEFENDER_PATH; if ([string]::IsNullOrWhiteSpace($p) -or $p -notmatch '^(?:[A-Za-z]:\\|\\\\[^\\]+\\[^\\]+)') { Write-Host ('Refused, not a full path: ' + $p); exit 3 }; try { $p = [IO.Path]::GetFullPath($p).TrimEnd('\') } catch { Write-Host ('Refused, not a valid path: ' + $p); exit 3 }; if ($p -ieq [IO.Path]::GetPathRoot($p).TrimEnd('\')) { Write-Host ('Refused, a drive or share root: ' + $p); exit 3 }; & ($env:LARP_DEFENDER_OP + '-MpPreference') -ExclusionPath $p -ErrorAction Stop"
set "RC=%ERRORLEVEL%"
if "%RC%"=="3" (
    echo.
    echo ERROR: Nothing was changed. The folder to exclude must be a full path such as
    echo D:\Larp\cache\pipelines, not a drive or share root. Check LARP_PIPELINE_CACHE_DIR.
    %LARP_PAUSE%
    exit /b 3
)
if not "%RC%"=="0" (
    echo.
    echo ERROR: Windows Defender refused the change ^(code %RC%^). Is another antivirus managing it?
    %LARP_PAUSE%
    exit /b %RC%
)
echo Done: %LARP_DEFENDER_OP% exclusion applied.
echo.
%LARP_PAUSE%