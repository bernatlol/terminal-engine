@echo off
chcp 65001 >nul
rem A small game with an options menu made with the widgets of the engine. Catch the coins with the
rem arrows or WASD; Esc opens the menu. Tab, arrows, Enter, Space and the mouse work in it.
rem To quit: Esc opens the menu, then press its Quit button, or press Ctrl+C.
cd /d "%~dp0.."
echo Preparing the game...
set "CARGO=%USERPROFILE%\.cargo\bin\cargo.exe"
if not exist "%CARGO%" set "CARGO=cargo"
"%CARGO%" build --release -q --manifest-path engine\Cargo.toml -p te-examples --example menu
if errorlevel 1 (
    echo It could not be built. Run scripts\check.ps1 to see why.
    pause
    exit /b 1
)
"engine\target\release\examples\menu.exe"
echo.
pause
