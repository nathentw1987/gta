@echo off
setlocal
title Larp - Optional: exclude the pipeline cache from Windows Defender (Run as Administrator)
set "LARP_ROOT=%~dp0"
if "%LARP_ROOT:~-1%"=="\" set "LARP_ROOT=%LARP_ROOT:~0,-1%"
rem game-dir.txt is UTF-8 (written by 1-Select-Game-Folder.bat): read it with code page 65001, then restore.
set "LARP_OLD_CP="
for /f "tokens=2 delims=:." %%c in ('chcp') do set /a "LARP_OLD_CP=%%c"
chcp 65001 >nul
if not defined LARP_GAME_DIR if exist "%LARP_ROOT%\game-dir.txt" set /p "LARP_GAME_DIR="<"%LARP_ROOT%\game-dir.txt"
if defined LARP_OLD_CP chcp %LARP_OLD_CP% >nul
set "LARP_GAME_DIR=%LARP_GAME_DIR:"=%"
rem PIPELINES is shown with delayed expansion and read by PowerShell from its environment, never
rem pasted into a command line: a folder name with spaces, quotes or command characters stays one path.
rem Ask larp.exe to resolve the same cache path, including junctions and fallback.
set "CACHE="
for /f "delims=" %%A in ('"%LARP_ROOT%\bin\larp.exe" config --get cache_dir 2^>nul') do set "CACHE=%%A"
if not defined CACHE (
    echo ERROR: Could not resolve Larp's cache directory.
    echo Check that "%LARP_ROOT%\bin\larp.exe" exists and that the configured paths are valid.
    pause
    exit /b 1
)
if /i "%CACHE:~0,8%"=="\\?\UNC\" set "CACHE=\\%CACHE:~8%"
if /i "%CACHE:~0,4%"=="\\?\" set "CACHE=%CACHE:~4%"
set "PIPELINES=%CACHE%\pipelines"
if defined LARP_PIPELINE_CACHE_DIR set "PIPELINES=%LARP_PIPELINE_CACHE_DIR%"
if not exist "%PIPELINES%" (
    echo ERROR: Pipeline cache folder not found:
    setlocal EnableDelayedExpansion
    echo(  !PIPELINES!
    endlocal
    echo Launch Larp once normally before adding a Defender exclusion.
    pause
    exit /b 1
)

net session >nul 2>&1
if errorlevel 1 (
    echo ====================================================================
    echo  ERROR: Please right-click this file and choose:
    echo         "Run as administrator"
    echo ====================================================================
    echo.
    pause
    exit /b 1
)

echo ====================================================================
echo  OPTIONAL: Windows Defender exclusion for the compiled pipeline cache
echo ====================================================================
echo.
echo  The first start writes about 75,000 small files (2.5 GB) to:
setlocal EnableDelayedExpansion
echo(   !PIPELINES!
endlocal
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
if errorlevel 2 (
    powershell -NoProfile -Command "Remove-MpPreference -ExclusionPath $env:PIPELINES"
    echo Removed.
) else (
    powershell -NoProfile -Command "Add-MpPreference -ExclusionPath $env:PIPELINES"
    echo Added.
)
echo.
pause
