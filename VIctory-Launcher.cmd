@echo off
rem Opens the launcher window: it looks at your PC, finds what a start needs (your copy of the title, the
rem built program, AMD's or NVIDIA's files, the shader cache), and has buttons to fetch or build what is
rem missing, to preload the shaders and to play. Double-click it. README, "The launcher window".
rem   VIctory-Launcher.cmd check    only prints what it found (for a bug report; no paths in it)
rem install-busy.txt is there while the installer changes this install, and after a run of it that was cut short: then
rem nothing is started. The notice is this file again, in a window of its own (the shortcuts start this one minimized),
rem outside the install, so that one left open does not keep an uninstall from removing the folder.
if exist "%~dp0install-busy.txt" goto busy
if /i "%~1"=="check" (
  powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0scripts\launcher.ps1" -Check
  echo.
  pause
  exit /b 0
)
start "" powershell -NoProfile -ExecutionPolicy Bypass -WindowStyle Hidden -File "%~dp0scripts\launcher.ps1"
exit /b
:busy
rem (The @ keeps cmd /c from taking the path's quotes off, which a folder with & or a parenthesis in its name needs.)
if /i not "%~1"=="check" start "Build Z3R0 launcher" /d "%SystemRoot%" "%ComSpec%" /c @"%~f0" check& exit /b 1
echo An installer run is still going or did not finish. When none is open, run Install-BuildZ3R0.cmd again to repair this install.
echo.
setlocal
cd /d "%SystemRoot%"
pause & exit /b 1
