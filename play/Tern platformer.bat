@echo off
chcp 65001 >nul
rem A 2D platformer written in Tern. A and D or the side arrows walk, space, W or up jumps
rem (hold to jump higher), jump on the slimes, avoid the spikes, reach the green flag.
rem R starts again, Q or Esc quits.
rem The script is examples\tern\platformer\main.tern.
cd /d "%~dp0.."
echo Preparing the game...
set "CARGO=%USERPROFILE%\.cargo\bin\cargo.exe"
if not exist "%CARGO%" set "CARGO=cargo"
"%CARGO%" --version >nul 2>&1
if errorlevel 1 (
    echo Rust was not found, and it is needed to build the engine. Install it from
    echo https://rustup.rs with the Visual Studio 2022 Build Tools and their C++ tools, then
    echo double-click this file again.
    pause
    exit /b 1
)
"%CARGO%" build --release -q --manifest-path engine\Cargo.toml -p tern-cli
if errorlevel 1 (
    echo The engine could not be built. Run scripts\check.ps1 to see why.
    pause
    exit /b 1
)
"engine\target\release\tern.exe" run examples\tern\platformer
echo.
pause
