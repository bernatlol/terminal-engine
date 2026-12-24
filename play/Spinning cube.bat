@echo off
chcp 65001 >nul
rem A textured cube that spins. Drag with the mouse to turn it, wheel zooms,
rem 1 to 8 change the drawing mode (8: real pixels), Q quits.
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
"%CARGO%" build --release -q --manifest-path engine\Cargo.toml -p te-examples --example cube
if errorlevel 1 (
    echo It could not be built. Run scripts\check.ps1 to see why.
    pause
    exit /b 1
)
"engine\target\release\examples\cube.exe"
echo.
pause
