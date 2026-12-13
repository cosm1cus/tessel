@echo off
chcp 65001 >nul
rem EMERGENCY: kill Tessel and restore all hidden windows and the taskbar from the journal.
taskkill /f /im tessel.exe >nul 2>&1
"%~dp0target\release\tessel-guard.exe" --restore
echo Done: hidden windows and the taskbar are restored (details in %%LOCALAPPDATA%%\tessel\tessel-guard.log).
pause
