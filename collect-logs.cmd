@echo off
setlocal
set "SCRIPT=%~dp0collect-logs.ps1"

if not exist "%SCRIPT%" (
    echo [ERROR] collect-logs.ps1 is missing.
    echo Keep both collection files in the Larp folder, next to the bin folder.
    goto :failed
)

where powershell.exe >nul 2>nul
if errorlevel 1 (
    echo [ERROR] Windows PowerShell was not found.
    goto :failed
)

powershell.exe -NoLogo -NoProfile -ExecutionPolicy Bypass -File "%SCRIPT%"
if errorlevel 1 goto :failed

echo.
echo Collection finished. Review the ZIP before attaching it to your issue.
pause
exit /b 0

:failed
echo.
echo Collection failed. Check the error message above and ensure both helper files and bin\larp.exe are present.
pause
exit /b 1
