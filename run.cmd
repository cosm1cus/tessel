@echo off
rem Start Tessel without admin rights (hotkeys will not work over elevated windows).
start "" "%~dp0target\release\tessel.exe"
