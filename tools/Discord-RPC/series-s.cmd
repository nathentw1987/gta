@echo off
setlocal
set "RPC_STOP=%TEMP%\larp-rpc-stop-%RANDOM%-%RANDOM%.flag"
if exist "%RPC_STOP%" del /f /q "%RPC_STOP%" >nul 2>&1

for /f "usebackq delims=" %%i in (`powershell -NoProfile -Command "$pyExe = $null; if (Get-Command python -ErrorAction SilentlyContinue) { $pyExe = (Get-Command python).Source } elseif (Get-Command py -ErrorAction SilentlyContinue) { $pyExe = (& py -3 -c 'import sys; print(sys.executable)' 2>$null) }; if ($pyExe -and (Test-Path $pyExe)) { $p = Start-Process -FilePath $pyExe -ArgumentList @('%~dp0Discord_RPC.py', '--profile', 'Series S Profile', '--stop-file', '%RPC_STOP%', '--watch-process', 'larp.exe') -WindowStyle Hidden -PassThru -ErrorAction SilentlyContinue; if ($p) { $p.Id } }"`) do set "RPC_PID=%%i"

powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0bin\launch.ps1" -SeriesS %*

if defined RPC_PID (
    type nul > "%RPC_STOP%" 2>nul
    powershell -NoProfile -Command "$p = Get-Process -Id %RPC_PID% -ErrorAction SilentlyContinue; if ($p -and -not $p.WaitForExit(3000)) { Stop-Process -Id %RPC_PID% -Force -ErrorAction SilentlyContinue }"
)
if exist "%RPC_STOP%" del /f /q "%RPC_STOP%" >nul 2>&1
pause
