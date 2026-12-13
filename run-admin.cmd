@echo off
rem Запуск Tessel з правами адміністратора (буде запит UAC). Програми з лаунчера стартуватимуть без прав.
powershell -NoProfile -Command "Start-Process -Verb RunAs -FilePath '%~dp0target\release\tessel.exe'"
