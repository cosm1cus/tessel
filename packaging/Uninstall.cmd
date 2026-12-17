@echo off
rem Uninstall Tessel. Your config in %APPDATA%\tessel stays.
powershell.exe -NoProfile -ExecutionPolicy Bypass -File "%~dp0install.ps1" -Uninstall
