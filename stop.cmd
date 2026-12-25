@echo off
rem Clean shutdown: Tessel restores all windows and the taskbar. Alt+Ctrl+Backspace does the same.
taskkill /im tessel.exe
timeout /t 2 >nul
tasklist /fi "imagename eq tessel.exe" | find /i "tessel.exe" >nul && echo Tessel is still running: try its quit key, see Alt+/, or zz-restore.cmd || echo Tessel stopped.
pause
