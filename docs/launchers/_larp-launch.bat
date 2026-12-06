@echo off
rem ====================================================================
rem  Shared launcher used by the 3-/4-/5-Play-*.bat files.
rem  Usage: _larp-launch.bat <series-s|series-x> <kbm|xbox|ps>
rem
rem  Exit codes:
rem    0   game exited normally (larp.exe's own code is passed through)
rem    2   bad arguments (the wrapper .bat is broken)
rem    10  game-dir.txt missing or empty   -> run 1-Select-Game-Folder.bat
rem    11  game_scarlett_master.exe not found in the saved folder
rem    12  bin\larp.exe not found
rem    13  could not create cache/data/logs/mods folders
rem  (14 is used by the wrappers when this file itself is missing.)
rem
rem  Paths are echoed inside quotes so an & or ^ in them is not executed.
rem  No parenthesised blocks surround paths on purpose: a path such as
rem  "C:\Program Files (x86)\..." would close the block early.
rem ====================================================================
setlocal DisableDelayedExpansion
set "LARP_PAUSE=pause"
if defined LARP_NOPAUSE set "LARP_PAUSE=rem"
set "LARP_ROOT=%~dp0"
if "%LARP_ROOT:~-1%"=="\" set "LARP_ROOT=%LARP_ROOT:~0,-1%"

set "LARP_CONSOLE_ARG=%~1"
set "LARP_MODE_ARG=%~2"

if /i "%LARP_CONSOLE_ARG%"=="series-s" goto :console_s
if /i "%LARP_CONSOLE_ARG%"=="series-x" goto :console_x
echo ERROR: unknown console "%LARP_CONSOLE_ARG%" - expected series-s or series-x.
exit /b 2
:console_s
set "LARP_CONSOLE_LABEL=Series S"
set "LARP_CONSOLE_TAG=seriess"
goto :mode
:console_x
set "LARP_CONSOLE_LABEL=Series X"
set "LARP_CONSOLE_TAG=seriesx"

:mode
if /i "%LARP_MODE_ARG%"=="kbm" goto :mode_kbm
if /i "%LARP_MODE_ARG%"=="xbox" goto :mode_xbox
if /i "%LARP_MODE_ARG%"=="ps" goto :mode_ps
echo ERROR: unknown mode "%LARP_MODE_ARG%" - expected kbm, xbox or ps.
exit /b 2

:mode_kbm
set "LARP_MODE_LABEL=Keyboard + Mouse"
set "LARP_MODE_DESC=Keyboard + Mouse (PC key prompts, direct 1:1 mouse, keyboard driving)"
set "LARP_MODE_TAG=kbm"
set "LARP_CONTROLS=mnk"
set "LARP_PROMPTS=keys"
set "LARP_MOUSE_CAMERA=direct"
set "LARP_KEYBOARD_DRIVING=1"
set "LARP_VEHICLE_AUTO_CENTER=0"
goto :checks
:mode_xbox
set "LARP_MODE_LABEL=Xbox Gamepad"
set "LARP_MODE_DESC=Xbox Gamepad (A/B/X/Y prompts, mouse cursor free)"
set "LARP_MODE_TAG=xbox"
set "LARP_CONTROLS=pad"
set "LARP_PROMPTS=xbox"
set "LARP_KEYBOARD_DRIVING=0"
goto :checks
:mode_ps
set "LARP_MODE_LABEL=PlayStation DualSense/DS4"
set "LARP_MODE_DESC=PlayStation Gamepad (Cross/Circle/Square/Triangle + DualSense triggers)"
set "LARP_MODE_TAG=ps"
set "LARP_CONTROLS=pad"
set "LARP_PROMPTS=playstation"
set "LARP_DS_TRIGGERS=1"
set "LARP_KEYBOARD_DRIVING=0"

:checks
title Larp - %LARP_CONSOLE_LABEL% (%LARP_MODE_LABEL%)

if not exist "%LARP_ROOT%\game-dir.txt" goto :fail10a
set "LARP_GAME_DIR="
rem game-dir.txt is UTF-8 (written by 1-Select-Game-Folder.bat): read it with code page
rem 65001 so non-ASCII folders survive (#1388), then restore the console's code page.
set "LARP_OLD_CP="
for /f "tokens=2 delims=:." %%c in ('chcp') do set /a "LARP_OLD_CP=%%c"
chcp 65001 >nul
set /p "LARP_GAME_DIR="<"%LARP_ROOT%\game-dir.txt"
if defined LARP_OLD_CP chcp %LARP_OLD_CP% >nul
if not defined LARP_GAME_DIR goto :fail10b
set "LARP_GAME_DIR=%LARP_GAME_DIR:"=%"
if "%LARP_GAME_DIR:~-1%"=="\" set "LARP_GAME_DIR=%LARP_GAME_DIR:~0,-1%"
set "LARP_GAME_EXE=%LARP_GAME_DIR%\game_scarlett_master.exe"

if not exist "%LARP_GAME_EXE%" goto :fail11
if not exist "%LARP_ROOT%\bin\larp.exe" goto :fail12

for %%D in (cache data logs mods) do call :mk "%%D"
if defined LARP_MK_FAILED goto :fail13

set "LARP_CACHE_DIR=%LARP_ROOT%\cache"
set "LARP_DATA_DIR=%LARP_ROOT%\data"
set "LARP_DLSS_PATH=%LARP_ROOT%\bin\dlss"
set "LARP_FSR_PATH=%LARP_ROOT%\bin\fsr"
set "LARP_SHADER_REPLACE=%LARP_ROOT%\bin\shader-replace"
set "LARP_CONTROLS_INI=%LARP_ROOT%\controls.ini"
set "LARP_DISPLAY_MODE=borderless"
set "LARP_PRELOAD_THREADS=high"
set "LARP_LOG_PREFIX=larp-%LARP_CONSOLE_TAG%-%LARP_MODE_TAG%"

echo Starting Larp (%LARP_CONSOLE_LABEL%, %LARP_MODE_LABEL%)...
echo Game:     "%LARP_GAME_DIR%"
echo Mode:     %LARP_MODE_DESC%
echo Data:     "%LARP_DATA_DIR%"
echo Cache:    "%LARP_CACHE_DIR%"
echo In-game:  F10 = Settings, F9 = Overlay, F7 = 1st-Person, Alt+Enter = Fullscreen
echo.

rem Runs logged; keeps the newest 30 logs of this console+mode.
pushd "%LARP_ROOT%"
powershell.exe -NoProfile -ExecutionPolicy Bypass -Command "$dir = Join-Path $env:LARP_ROOT 'logs'; Get-ChildItem -LiteralPath $dir -Filter ($env:LARP_LOG_PREFIX + '-*.log') -ErrorAction SilentlyContinue | Sort-Object LastWriteTime -Descending | Select-Object -Skip 30 | Remove-Item -Force -ErrorAction SilentlyContinue; $log = Join-Path $dir ($env:LARP_LOG_PREFIX + ('-{0:yyyyMMdd-HHmmss}.log' -f (Get-Date))); Write-Host ('Log: ' + $log); & (Join-Path $env:LARP_ROOT 'bin\larp.exe') run $env:LARP_GAME_EXE --console $env:LARP_CONSOLE_ARG --execute 2>&1 | Tee-Object -LiteralPath $log; exit $LASTEXITCODE"
set "RC=%ERRORLEVEL%"
popd

if "%RC%"=="0" exit /b 0
echo.
echo larp.exe exited with code %RC%.
echo See docs\troubleshooting-and-crashes.md and the newest file in "%LARP_ROOT%\logs".
%LARP_PAUSE%
exit /b %RC%

:fail10a
echo ERROR: game-dir.txt not found!
echo Please run 1-Select-Game-Folder.bat first to choose your game folder.
%LARP_PAUSE%
exit /b 10
:fail10b
echo ERROR: game-dir.txt is empty.
echo Please re-run 1-Select-Game-Folder.bat.
%LARP_PAUSE%
exit /b 10
:fail11
echo ERROR: game_scarlett_master.exe not found at:
echo   "%LARP_GAME_EXE%"
echo Please re-run 1-Select-Game-Folder.bat and pick the correct folder.
%LARP_PAUSE%
exit /b 11
:fail12
echo ERROR: bin\larp.exe not found next to this launcher:
echo   %LARP_ROOT%\bin\larp.exe
echo Copy ALL the .bat files into the root of the Larp folder, next to bin\.
%LARP_PAUSE%
exit /b 12
:fail13
echo ERROR: could not create a working folder under "%LARP_ROOT%". Is it read-only?
%LARP_PAUSE%
exit /b 13

:mk
if not exist "%LARP_ROOT%\%~1\" mkdir "%LARP_ROOT%\%~1" 2>nul
if not exist "%LARP_ROOT%\%~1\" set "LARP_MK_FAILED=1"
exit /b 0
