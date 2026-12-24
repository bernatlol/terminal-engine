@echo off
chcp 65001 >nul
rem Runs the noise demo for 20 seconds at 60 fps. Press q to stop early.
rem Saves the numbers to out\noise-summary.txt.
cd /d "%~dp0.."
echo Preparing the noise demo...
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
"%CARGO%" build --release -q --manifest-path engine\Cargo.toml -p te-examples --example noise
if errorlevel 1 (
    echo The demo could not be built. Run scripts\check.ps1 to see why.
    pause
    exit /b 1
)
"engine\target\release\examples\noise.exe" --seconds 20
echo.
pause
