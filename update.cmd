@echo off
rem Build the new version and install it into Program Files\Tessel (one UAC prompt), then start it.
cd /d "%~dp0"
cargo build --release || (echo Build failed. & pause & exit /b 1)
powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0tools\install.ps1"
if errorlevel 1 (echo Install did not finish ^(UAC declined or an error^): see %LOCALAPPDATA%\tessel\install.log & pause & exit /b 1)
echo Updated.
timeout /t 3 >nul
