@echo off
set "LARP_PAUSE=pause"
if defined LARP_NOPAUSE set "LARP_PAUSE=rem"
rem Thin wrapper: all logic lives in _larp-launch.bat (copy it next to this file).
if not exist "%~dp0_larp-launch.bat" (
    echo ERROR: _larp-launch.bat is missing next to this file. Copy ALL the .bat files.
    %LARP_PAUSE%
    exit /b 14
)
call "%~dp0_larp-launch.bat" series-x xbox
exit /b %ERRORLEVEL%
