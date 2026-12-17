@echo off
cd /d "%~dp0"
powershell.exe -NoProfile -File "%~dp0build.ps1" -Installer
exit /b %errorlevel%
