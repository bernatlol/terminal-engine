@echo off
chcp 65001 >nul
rem A textured cube that spins. Drag with the mouse to turn it, wheel zooms,
rem 1 to 8 change the drawing mode (8: real pixels), Q quits.
cd /d "%~dp0.."
echo Preparing the cube...
set "CARGO=%USERPROFILE%\.cargo\bin\cargo.exe"
if not exist "%CARGO%" set "CARGO=cargo"
"%CARGO%" build --release -q --manifest-path engine\Cargo.toml -p te-examples --example cube
if errorlevel 1 (
    echo It could not be built. Run scripts\check.ps1 to see why.
    pause
    exit /b 1
)
"engine\target\release\examples\cube.exe"
echo.
pause
