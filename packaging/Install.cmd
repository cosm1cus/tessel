@echo off
rem Install Tessel into Program Files and start it at logon (asks for admin rights once).
powershell.exe -NoProfile -ExecutionPolicy Bypass -File "%~dp0install.ps1"
