@echo off
chcp 65001 >nul
rem A light web browser in the terminal: text, links, tables, forms, tabs and pictures, no JavaScript.
rem Double-click it for the start page, or drag an HTML file onto it. o writes an address or words to
rem search, f numbers the links, ? lists every key and Q quits.
set "PAGE="
if not "%~1"=="" set "PAGE=%~1"
if not "%~1"=="" if exist "%~f1" set "PAGE=%~f1"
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
rem No block around these: an address may hold parentheses or ampersands.
if defined PAGE goto page
"engine\target\release\tern.exe" web
goto done
:page
"engine\target\release\tern.exe" web "%PAGE%"
:done
if errorlevel 1 pause
