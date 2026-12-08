@echo off
setlocal
title Larp - NVIDIA Shader Heap Setup

set "LARP_ROOT=%~dp0"
if "%LARP_ROOT:~-1%"=="\" set "LARP_ROOT=%LARP_ROOT:~0,-1%"
set "NVPROFILE_EXE=%LARP_ROOT%\bin\larp.exe"

if not exist "%NVPROFILE_EXE%" (
    echo ====================================================================
    echo  ERROR: bin\larp.exe was not found.
    echo         Copy this launcher into the root of the extracted Larp folder.
    echo ====================================================================
    echo.
    pause
    exit /b 2
)

echo ====================================================================
echo  NVIDIA DRIVER PROFILE - CURRENT VALUE
echo ====================================================================
echo This read-only check does not require Administrator permission.
echo.
"%NVPROFILE_EXE%" nv-profile
set "STATUS_EXIT=%ERRORLEVEL%"
if not "%STATUS_EXIT%"=="0" (
    echo.
    echo ERROR: Could not read the NVIDIA profile. No changes were made.
    pause
    exit /b %STATUS_EXIT%
)

set "CURRENT_IS_OURS="
set "CURRENT_IS_NONE="
"%NVPROFILE_EXE%" nv-profile | findstr /c:"Larp (shader heap)" >nul
if not errorlevel 1 set "CURRENT_IS_OURS=1"
"%NVPROFILE_EXE%" nv-profile | findstr /c:"in no profile" >nul
if not errorlevel 1 set "CURRENT_IS_NONE=1"

if not defined CURRENT_IS_OURS if not defined CURRENT_IS_NONE (
    echo.
    echo ERROR: larp.exe is assigned to a different NVIDIA profile.
    echo This helper will not modify another profile or its shared settings.
    echo No changes were made.
    pause
    exit /b 3
)

echo.
echo Choose the shader heap for larp.exe:
echo   [1] 2048 MiB - GPUs with 12 GB or more VRAM
echo   [2] 1024 MiB - GPUs with 8-10 GB VRAM
echo   [3] Restore the NVIDIA driver default by removing the Larp profile
echo.
choice /c 123 /n /m "Press 1, 2 or 3: "
if errorlevel 3 goto reset_profile
if errorlevel 2 goto set_1024

set "HEAP_MB=2048"
goto selected_profile

:set_1024
set "HEAP_MB=1024"
goto selected_profile

:selected_profile
if defined CURRENT_IS_OURS (
    "%NVPROFILE_EXE%" nv-profile | findstr /c:"shader heap %HEAP_MB% MiB" >nul
    if not errorlevel 1 (
        echo.
        echo The Larp profile already uses %HEAP_MB% MiB. Nothing to change.
        pause
        exit /b 0
    )
)
set "NVPROFILE_ARGS=nv-profile --mb %HEAP_MB%"
set "ACTION=set"
goto write_profile

:reset_profile
if defined CURRENT_IS_NONE (
    echo.
    echo larp.exe is already in no profile. The NVIDIA driver default is active.
    pause
    exit /b 0
)
echo.
echo This deletes the dedicated "Larp (shader heap)" profile.
echo Any extra executables previously added to that profile with --exe are removed too.
choice /c YN /n /m "Continue with reset? [Y/N]: "
if errorlevel 2 goto cancelled
set "NVPROFILE_ARGS=nv-profile --remove"
set "ACTION=remove"
goto write_profile

:cancelled
echo Reset cancelled. No changes were made.
pause
exit /b 0

:write_profile
echo.
echo Requesting Administrator permission for this profile change only.
echo The game itself will not be launched as Administrator.

powershell.exe -NoProfile -ExecutionPolicy Bypass -Command "try { $p = Start-Process -FilePath $env:NVPROFILE_EXE -ArgumentList $env:NVPROFILE_ARGS -Verb RunAs -Wait -PassThru -ErrorAction Stop; exit $p.ExitCode } catch { Write-Host ('ERROR: ' + $_.Exception.Message); exit 1 }"
set "WRITE_EXIT=%ERRORLEVEL%"
echo NVIDIA profile command exit code: %WRITE_EXIT%
if not "%WRITE_EXIT%"=="0" (
    echo.
    echo ERROR: The NVIDIA profile change failed or was cancelled.
    pause
    exit /b %WRITE_EXIT%
)

echo.
echo Verifying the profile again without Administrator permission:
"%NVPROFILE_EXE%" nv-profile
set "VERIFY_EXIT=%ERRORLEVEL%"
echo Verification command exit code: %VERIFY_EXIT%
if not "%VERIFY_EXIT%"=="0" (
    echo.
    echo ERROR: The profile change ran, but its result could not be read.
    pause
    exit /b %VERIFY_EXIT%
)

if "%ACTION%"=="remove" (
    "%NVPROFILE_EXE%" nv-profile | findstr /c:"in no profile" >nul
    if errorlevel 1 (
        echo.
        echo ERROR: The Larp profile is still assigned to larp.exe.
        pause
        exit /b 1
    )
    echo.
    echo The Larp shader heap profile was removed. The NVIDIA driver default is active.
) else (
    "%NVPROFILE_EXE%" nv-profile | findstr /c:"Larp (shader heap)" >nul
    if errorlevel 1 (
        echo.
        echo ERROR: larp.exe is not assigned to the Larp shader heap profile.
        pause
        exit /b 1
    )
    "%NVPROFILE_EXE%" nv-profile | findstr /c:"shader heap %HEAP_MB% MiB" >nul
    if errorlevel 1 (
        echo.
        echo ERROR: The shader heap read-back does not match %HEAP_MB% MiB.
        pause
        exit /b 1
    )
    echo.
    echo The Larp shader heap profile is set to %HEAP_MB% MiB.
    echo Start the game again for the change to take effect.
)

echo.
pause
exit /b 0
