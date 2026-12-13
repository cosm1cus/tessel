@echo off
rem Запуск Tessel без прав адміністратора (гарячі клавіші не працюватимуть над вікнами адміністратора).
start "" "%~dp0target\release\tessel.exe"
