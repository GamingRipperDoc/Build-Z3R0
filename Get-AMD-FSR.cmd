@echo off
rem Downloads the two AMD files that FSR upscaling needs (about 55 MB) from AMD's own GitHub and puts
rem them where the launcher looks for them (amd-sdk\ in this folder). Run it once, then start the game
rem with -Fsr quality. They are AMD's files under AMD's licence, which is saved beside them; this
rem repository does not contain them. Without them the game still runs, with its own upscaling.
powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0scripts\get-amd-fsr.ps1" %*
echo.
pause
