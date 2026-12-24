@echo off
chcp 65001 >nul
rem A spinning textured cube written in Tern. Arrows or a mouse drag turn it, W and S zoom,
rem space stops it, F wires, 1 to 7 change the drawing mode, Q quits.
rem The script is examples\tern\cube\main.tern.
cd /d "%~dp0.."
echo Preparing the cube...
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
"engine\target\release\tern.exe" run examples\tern\cube
echo.
pause
