@echo off
chcp 65001 >nul
rem Find the way out of a maze: WASD to move, mouse or side arrows to look,
rem P walks on its own, N makes a new maze, Q quits.
cd /d "%~dp0.."
echo Preparing the maze...
set "CARGO=%USERPROFILE%\.cargo\bin\cargo.exe"
if not exist "%CARGO%" set "CARGO=cargo"
"%CARGO%" build --release -q --manifest-path engine\Cargo.toml -p te-examples --example maze
if errorlevel 1 (
    echo It could not be built. Run scripts\check.ps1 to see why.
    pause
    exit /b 1
)
"engine\target\release\examples\maze.exe"
echo.
pause
