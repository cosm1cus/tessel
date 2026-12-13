@echo off
rem Build the new version and install it into Program Files\Tessel (one UAC prompt), then start it.
cd /d "%~dp0"
cargo build --release || (echo Build failed. & pause & exit /b 1)
powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0tools\install.ps1"
