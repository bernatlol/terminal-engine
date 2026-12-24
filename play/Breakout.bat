@echo off
chcp 65001 >nul
rem Breakout written in Tern. Arrows, A and D or the mouse move the paddle, space or a click
rem launches, P pauses, Q quits. The script is examples\tern\breakout\main.tern.
cd /d "%~dp0.."
echo Preparing the game...
set "CARGO=%USERPROFILE%\.cargo\bin\cargo.exe"
if not exist "%CARGO%" set "CARGO=cargo"
"%CARGO%" build --release -q --manifest-path engine\Cargo.toml -p tern-cli
if errorlevel 1 (
    echo The engine could not be built. Run scripts\check.ps1 to see why.
    pause
    exit /b 1
)
"engine\target\release\tern.exe" run examples\tern\breakout
echo.
pause
