@echo off
chcp 65001 >nul
rem Shows a 3D model in the terminal. Drag an .obj file onto this file, or double-click it to see the
rem sample house. Drag with the mouse: turn. Wheel: zoom. Keys: 1-8 drawing mode, D dithering,
rem C colors, W wires, Space spin, R first view, Q quit.
set "MODEL="
if not "%~1"=="" set "MODEL=%~f1"
cd /d "%~dp0.."
if not defined MODEL set "MODEL=examples\assets\house.obj"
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
"engine\target\release\tern.exe" view "%MODEL%"
if errorlevel 1 pause
