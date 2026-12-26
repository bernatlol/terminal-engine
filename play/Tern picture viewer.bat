@echo off
chcp 65001 >nul
rem A picture viewer written in Tern. Double-click it to see the sample pictures, or drag your
rem own pictures or a folder of them onto this file. Arrows change the picture, + and - zoom,
rem W A S D move, 1 to 8 change the drawing mode, Q quits.
rem The script is examples\tern\viewer\main.tern.
set "ALLOW="
set "PICTURES="
set "OVER="
:next
if "%~1"=="" goto build
set "ITEM=%~f1"
rem A backslash before a closing quote counts as part of the name, so a drive such as D:\ takes two.
if "%ITEM:~-1%"=="\" set "ITEM=%ITEM%\"
rem cmd takes no line of more than 8191 characters: what would not fit is left out.
set BOTH=%ALLOW% %PICTURES% --allow "files=%ITEM%" "%ITEM%"
set "OVER=%BOTH:~7500,1%"
if defined OVER goto full
set ALLOW=%ALLOW% --allow "files=%ITEM%"
set PICTURES=%PICTURES% "%ITEM%"
rem A plain "shift" would also lose the name of this file, which says where the project is.
shift /1
goto next
:full
echo Too many files at once: only the first ones are shown.
echo To see all of them, drag the folder they are in instead.
pause
:build
cd /d "%~dp0.."
echo Preparing the viewer...
set "CARGO=%USERPROFILE%\.cargo\bin\cargo.exe"
if not exist "%CARGO%" set "CARGO=cargo"
"%CARGO%" --version >nul 2>&1
if errorlevel 1 (
    echo Rust was not found, and it is needed to build the engine. Install it from
    echo https://rustup.rs with the Visual Studio 2022 Build Tools and their C++ tools, then
    echo double-click this file again.
    pause
    set "CODE=1"
    goto end
)
"%CARGO%" build --release -q --manifest-path engine\Cargo.toml -p tern-cli
if errorlevel 1 (
    echo The engine could not be built. Run scripts\check.ps1 to see why.
    pause
    set "CODE=1"
    goto end
)
"engine\target\release\tern.exe" run %ALLOW% examples\tern\viewer %PICTURES%
set "CODE=%errorlevel%"
rem Not "if errorlevel 1": a crash gives a negative code.
if not "%CODE%"=="0" pause
:end
rem A dropped name with "&" and no space in it arrives without quotes, and cmd would run what
rem follows the "&" as a command once this file ends. A cmd that was started for this file alone, as by a
rem double click or a drop, is therefore ended here.
setlocal enabledelayedexpansion
set "STARTED=!cmdcmdline!"
if not defined STARTED goto leave
rem The quotes are dropped so that they cannot upset the comparisons below.
set "STARTED=!STARTED:"=!"
if "!STARTED:%~nx0=!"=="!STARTED!" goto leave
if not "!STARTED:/c =!"=="!STARTED!" exit %CODE%
:leave
exit /b %CODE%
