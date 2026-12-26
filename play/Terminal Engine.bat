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
if not defined FOLDER goto plain
"engine\target\release\tern.exe" home "%FOLDER%"
goto done
:plain
"engine\target\release\tern.exe" home
:done
set "CODE=%errorlevel%"
rem Not "if errorlevel 1": a crash gives a negative code.
if not "%CODE%"=="0" pause
:end
rem A dropped folder with "&" and no space in its name arrives without quotes, and cmd would run what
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
