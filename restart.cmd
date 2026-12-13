@echo off
rem Restart after an update: stop Tessel cleanly, build the new version, start it with admin rights.
cd /d "%~dp0"
taskkill /im tessel.exe >nul 2>&1
timeout /t 3 >nul
cargo build --release || (echo Build failed. & pause & exit /b 1)
powershell -NoProfile -Command "Start-Process -Verb RunAs -FilePath '%~dp0target\release\tessel.exe'"
echo Tessel restarted.
timeout /t 3 >nul
