@echo off
chcp 65001 >nul
rem Shows a picture in the terminal. Drag a picture file onto this file, or double-click it to see
rem the Windows wallpaper. Windows Terminal shows the real picture; the classic console draws it
rem with blocks. Keys: 1-7 drawing mode, 8 real picture, D dithering, C colors, Q quit.
set "PICTURE="
if not "%~1"=="" set "PICTURE=%~f1"
if not defined PICTURE set "PICTURE=%SystemRoot%\Web\Wallpaper\Windows\img0.jpg"
cd /d "%~dp0.."
echo Preparing Terminal Engine...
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
"engine\target\release\tern.exe" view "%PICTURE%"
if errorlevel 1 pause
