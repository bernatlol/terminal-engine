@echo off
chcp 65001 >nul
rem A 3D maze written in Tern: find three crystals and the door before the ghost finds you.
rem Up and down or W and S walk, left and right or the mouse turn, M map, N new maze,
rem Q quits. The script is examples\tern\maze\main.tern.
cd /d "%~dp0.."
echo Preparing the maze...
set "CARGO=%USERPROFILE%\.cargo\bin\cargo.exe"
if not exist "%CARGO%" set "CARGO=cargo"
"%CARGO%" build --release -q --manifest-path engine\Cargo.toml -p tern-cli
if errorlevel 1 (
    echo The engine could not be built. Run scripts\check.ps1 to see why.
    pause
    exit /b 1
)
"engine\target\release\tern.exe" run examples\tern\maze
echo.
pause
