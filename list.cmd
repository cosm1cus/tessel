@echo off
chcp 65001 >nul
rem Only shows which windows Tessel would manage. Changes nothing.
"%~dp0target\release\tessel.exe" --list
pause
