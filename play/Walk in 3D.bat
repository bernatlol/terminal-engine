@echo off
chcp 65001 >nul
rem Walk through a small 3D level: WASD to move, mouse or side arrows to look,
rem 1 to 8 change the drawing mode (8: real pixels), Q quits.
cd /d "%~dp0.."
echo Preparing the level...
set "CARGO=%USERPROFILE%\.cargo\bin\cargo.exe"
if not exist "%CARGO%" set "CARGO=cargo"
"%CARGO%" build --release -q --manifest-path engine\Cargo.toml -p te-examples --example walk
if errorlevel 1 (
    echo It could not be built. Run scripts\check.ps1 to see why.
    pause
    exit /b 1
)
"engine\target\release\examples\walk.exe"
echo.
pause
