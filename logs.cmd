@echo off
chcp 65001 >nul
rem Відкрити лог і конфіг.
start "" notepad "%LOCALAPPDATA%\tessel\tessel.log"
start "" notepad "%APPDATA%\tessel\config.toml"
