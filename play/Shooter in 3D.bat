@echo off
chcp 65001 >nul
rem A small first-person shooter: WASD to move, mouse or side arrows to look, space jumps,
rem F, Enter or a click shoots. Beat the three enemies and find the way out. Q quits.
cd /d "%~dp0.."
echo Preparing the game...
set "CARGO=%USERPROFILE%\.cargo\bin\cargo.exe"
if not exist "%CARGO%" set "CARGO=cargo"
"%CARGO%" build --release -q --manifest-path engine\Cargo.toml -p te-examples --example arena
if errorlevel 1 (
    echo It could not be built. Run scripts\check.ps1 to see why.
    pause
    exit /b 1
)
"engine\target\release\examples\arena.exe"
echo.
pause
