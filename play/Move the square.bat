@echo off
chcp 65001 >nul
rem Small game to try keyboard and mouse: move with WASD or the arrows, click to walk there,
rem F3 shows frame times, Q quits.
cd /d "%~dp0.."
echo Preparing the game...
set "CARGO=%USERPROFILE%\.cargo\bin\cargo.exe"
if not exist "%CARGO%" set "CARGO=cargo"
"%CARGO%" build --release -q --manifest-path engine\Cargo.toml -p te-examples --example square
if errorlevel 1 (
    echo It could not be built. Run scripts\check.ps1 to see why.
    pause
    exit /b 1
)
"engine\target\release\examples\square.exe"
echo.
pause
