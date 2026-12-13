@echo off
chcp 65001 >nul
rem АВАРІЙНО: вбити Tessel і повернути всі сховані вікна та таскбар із журналу.
taskkill /f /im tessel.exe >nul 2>&1
"%~dp0target\release\tessel-guard.exe" --restore
echo Готово: сховані вікна і таскбар повернуто (деталі в %%LOCALAPPDATA%%\tessel\tessel-guard.log).
pause
