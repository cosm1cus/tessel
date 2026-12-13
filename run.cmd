@echo off
rem Start Tessel without admin rights (hotkeys will not work over elevated windows, no drive index).
start "" "%~dp0target\release\tessel.exe" --no-elevate
