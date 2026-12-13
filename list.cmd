@echo off
chcp 65001 >nul
rem Лише показує, якими вікнами Tessel керуватиме. Нічого не змінює.
"%~dp0target\release\tessel.exe" --list
pause
