@echo off
chcp 65001 >nul
rem Runs the Tern script that was double-clicked, and keeps the window so that what it said can be
rem read. "play\Open .tern files with Tern.bat" copies this file next to a copy of tern.exe.
pushd "%~dp1"
"%~dp0tern.exe" run "%~f1"
popd
echo.
pause
