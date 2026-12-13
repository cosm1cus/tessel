@echo off
rem Start Tessel with admin rights (a UAC prompt appears). Apps started from the launcher run without admin rights.
powershell -NoProfile -Command "Start-Process -Verb RunAs -FilePath '%~dp0target\release\tessel.exe'"
