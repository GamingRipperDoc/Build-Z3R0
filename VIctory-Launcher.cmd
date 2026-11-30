@echo off
rem Opens the launcher window: it looks at your PC, finds what a start needs (your copy of the title, the
rem built program, AMD's or NVIDIA's files, the shader cache), and has buttons to fetch or build what is
rem missing, to preload the shaders and to play. Double-click it. README, "The launcher window".
rem   VIctory-Launcher.cmd check    only prints what it found (for a bug report; no paths in it)
if /i "%~1"=="check" (
  powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0scripts\launcher.ps1" -Check
  echo.
  pause
  exit /b 0
)
start "" powershell -NoProfile -ExecutionPolicy Bypass -WindowStyle Hidden -File "%~dp0scripts\launcher.ps1"
