@echo off
chcp 65001 >nul
rem A notes app made with the widgets of the engine: a list, an editor and saving. Tab, arrows and
rem mouse. Ctrl+S saves, Ctrl+N makes a new note, Ctrl+Q quits. The notes are text files in out\notes.
cd /d "%~dp0.."
echo Preparing the notes...
set "CARGO=%USERPROFILE%\.cargo\bin\cargo.exe"
if not exist "%CARGO%" set "CARGO=cargo"
"%CARGO%" build --release -q --manifest-path engine\Cargo.toml -p te-examples --example notes
if errorlevel 1 (
    echo It could not be built. Run scripts\check.ps1 to see why.
    pause
    exit /b 1
)
"engine\target\release\examples\notes.exe"
echo.
pause
