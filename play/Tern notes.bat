@echo off
chcp 65001 >nul
rem Notes written in Tern: a list, an editor, and everything is saved by itself. Tab and the
rem mouse move around, Ctrl+N new, Ctrl+D delete, Esc goes back to the list and then quits.
rem The notes are kept in the .tern\saves folder of your user folder, in a folder named after
rem where this project is: if you move or rename the project folder, the list starts empty
rem until you copy the files of the old notes folder into the new one.
rem The script is examples\tern\notes\main.tern.
cd /d "%~dp0.."
echo Preparing the notes...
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
"engine\target\release\tern.exe" run examples\tern\notes
echo.
echo The notes are kept in %USERPROFILE%\.tern\saves
pause
