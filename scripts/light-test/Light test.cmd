@echo off
if not exist "%~dp0light-test.ps1" (
  echo Please unzip the whole folder first, and then start this file from there.
  pause
  exit /b 1
)
powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0light-test.ps1"
