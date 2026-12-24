@echo off
chcp 65001 >nul
rem A picture viewer written in Tern. Double-click it to see the sample pictures, or drag your
rem own pictures or a folder of them onto this file. Arrows change the picture, + and - zoom,
rem W A S D move, 1 to 8 change the drawing mode, Q quits.
rem The script is examples\tern\viewer\main.tern.
set "ALLOW="
set "PICTURES="
:next
if "%~1"=="" goto build
set ALLOW=%ALLOW% --allow "files=%~f1"
set PICTURES=%PICTURES% "%~f1"
shift
goto next
:build
cd /d "%~dp0.."
echo Preparing the viewer...
set "CARGO=%USERPROFILE%\.cargo\bin\cargo.exe"
if not exist "%CARGO%" set "CARGO=cargo"
"%CARGO%" build --release -q --manifest-path engine\Cargo.toml -p tern-cli
if errorlevel 1 (
    echo The engine could not be built. Run scripts\check.ps1 to see why.
    pause
    exit /b 1
)
"engine\target\release\tern.exe" run %ALLOW% examples\tern\viewer %PICTURES%
if errorlevel 1 pause
