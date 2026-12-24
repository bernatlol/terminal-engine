@echo off
chcp 65001 >nul
rem Music, sound effects, beeps and a keyboard instrument, with a picture that changes while the
rem program runs. The music starts by itself. M music, 1 2 3 effects, B beep, N noise, A to K play notes, arrows change the
rem volume, Q quits. P writes a new picture on disk; or open out\jukebox\picture.png in Paint,
rem draw something and save.
cd /d "%~dp0.."
echo Preparing the sounds...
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
"%CARGO%" build --release -q --manifest-path engine\Cargo.toml -p te-examples --example jukebox
if errorlevel 1 (
    echo It could not be built. Run scripts\check.ps1 to see why.
    pause
    exit /b 1
)
"engine\target\release\examples\jukebox.exe"
echo.
pause
