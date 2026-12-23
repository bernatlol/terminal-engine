@echo off
chcp 65001 >nul
rem Guides you through the checks that need your eyes and saves your answers to out\screen-check.txt.
cd /d "%~dp0.."
powershell -NoProfile -ExecutionPolicy Bypass -File "scripts\check-screen.ps1"
pause
