@echo off
title LiteCleaner Automated Check
cd /d "%~dp0"
echo Running LiteCleaner automated diagnostics...
echo Output will be saved to "%~dp0LiteCleaner-Check-Results.txt"
echo.
powershell.exe -NoProfile -ExecutionPolicy Bypass -File "%~dp0LiteCleaner-Check.ps1"
echo.
echo Done! Opening results file...
if exist "%~dp0LiteCleaner-Check-Results.txt" start "" notepad.exe "%~dp0LiteCleaner-Check-Results.txt"
pause
