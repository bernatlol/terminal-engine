@echo off
chcp 65001 >nul
rem Terminal Engine launcher. Opens Tern Home, a desktop in the terminal: the example games and apps,
rem your files and projects, and an editor. The terminal diagnostic (tern doctor) is in its Apps
rem section, as "Terminal check". Drag a folder onto this file to start in that folder.
set "FOLDER="
if "%~1"=="" goto build
set "FOLDER=%~f1"
rem A backslash before a closing quote counts as part of the name, so a drive such as D:\ takes two.
if "%FOLDER:~-1%"=="\" set "FOLDER=%FOLDER%\"
:build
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
if not defined FOLDER goto plain
"engine\target\release\tern.exe" home "%FOLDER%"
goto done
:plain
"engine\target\release\tern.exe" home
:done
if errorlevel 1 pause
