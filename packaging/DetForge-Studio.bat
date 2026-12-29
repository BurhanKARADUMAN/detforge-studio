@echo off
title DetForge Studio
cd /d "%~dp0"
set "SRV=bin\df-server.exe"
if not exist "%SRV%" set "SRV=df-server.exe"
if not exist "%SRV%" (
  echo df-server.exe was not found next to this file.
  echo Extract the whole ZIP to a folder first, then start this file again.
  pause
  exit /b 1
)
echo DetForge Studio runs on this computer only: http://127.0.0.1:8787
echo The browser opens by itself. Close this window to stop the program.
"%SRV%" --port 8787 --open
if errorlevel 1 pause
