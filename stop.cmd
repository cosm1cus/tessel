@echo off
chcp 65001 >nul
rem Штатна зупинка: Tessel поверне всі вікна і таскбар. Те саме робить Alt+Shift+E.
taskkill /im tessel.exe
timeout /t 2 >nul
tasklist /fi "imagename eq tessel.exe" | find /i "tessel.exe" >nul && echo Tessel ще працює — спробуй Alt+Shift+E або zz-restore.cmd || echo Tessel зупинено.
pause
