@echo off
if not exist "%~dp0light-test.ps1" (
  echo Please unzip the whole folder first, and then start this file from there.
  pause
  exit /b 1
)
"%SystemRoot%\System32\WindowsPowerShell\v1.0\powershell.exe" -NoProfile -ExecutionPolicy Bypass -File "%~dp0light-test.ps1"
