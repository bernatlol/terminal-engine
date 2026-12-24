@echo off
chcp 65001 >nul
rem Catch stars and dodge rocks: a small game written in Tern with an options menu (volume,
rem difficulty, drawing mode, full screen). Arrows, W A S D or the mouse fly, Esc opens the
rem menu, Q quits. In the menu, up and down choose a row and left and right change it.
rem The script is examples\tern\options\main.tern.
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
"engine\target\release\tern.exe" run examples\tern\options
echo.
pause
