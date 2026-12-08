@echo off
setlocal
if "%~3"=="" (
  echo Usage: build.cmd "XeFG include folder" "XeLL include folder" "MFGUnlocker.dll"
  echo Run from an x64 Visual Studio Native Tools command prompt.
  exit /b 2
)
where cl.exe >nul 2>nul
if errorlevel 1 exit /b 2
if not exist "%~1\xefg_swapchain_d3d12.h" exit /b 2
if not exist "%~2\xell_d3d12.h" exit /b 2
cd /d "%~dp0"
python prepare_payload.py "%~3"
if errorlevel 1 exit /b 1
if not exist build mkdir build
cl.exe /nologo /O2 /W3 /MT /c third_party\minhook-1.3.4\src\buffer.c third_party\minhook-1.3.4\src\hook.c third_party\minhook-1.3.4\src\trampoline.c third_party\minhook-1.3.4\src\hde\hde64.c /Fo:build\
if errorlevel 1 exit /b 1
lib.exe /nologo /OUT:build\minhook.lib build\buffer.obj build\hook.obj build\trampoline.obj build\hde64.obj
if errorlevel 1 exit /b 1
cl.exe /nologo /std:c++20 /O2 /W3 /MT /EHsc /utf-8 /DNOMINMAX /DWIN32_LEAN_AND_MEAN /DNATIVE_EXTRA_PACING /I"%~1" /I"%~2" /Iupstream\xess /Igenerated /LD native_mfg.cpp native_pacing.cpp runtime_payload.cpp upstream\xess\host_unlock.cpp /Fo:build\ /Fe:build\larp_xess_mfg.dll /link build\minhook.lib bcrypt.lib dxgi.lib /INCREMENTAL:NO
if errorlevel 1 exit /b 1
cl.exe /nologo /std:c++20 /O2 /W3 /MT /EHsc /utf-8 /DNOMINMAX /DWIN32_LEAN_AND_MEAN /I"%~1" /I"%~2" gpu_probe.cpp /Fo:build\ /Fe:build\gpu_probe.exe /link d3d12.lib dxgi.lib user32.lib /INCREMENTAL:NO
exit /b %errorlevel%
