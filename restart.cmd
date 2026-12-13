@echo off
chcp 65001 >nul
rem Перезапуск після оновлення: штатно зупинити Tessel, зібрати нову версію, запустити з правами адміністратора.
cd /d "%~dp0"
taskkill /im tessel.exe >nul 2>&1
timeout /t 3 >nul
cargo build --release || (echo Збірка не вдалася. & pause & exit /b 1)
powershell -NoProfile -Command "Start-Process -Verb RunAs -FilePath '%~dp0target\release\tessel.exe'"
echo Tessel перезапущено.
timeout /t 3 >nul
