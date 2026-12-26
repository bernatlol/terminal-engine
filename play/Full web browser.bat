@echo off
chcp 65001 >nul
rem Edge or Chrome inside the terminal, for sites that need JavaScript and for videos. It starts with
rem an empty profile and keeps nothing. Double-click it, or drag an HTML file onto it. Ctrl+L writes an
rem address or words to search, F1 lists every key and Ctrl+Q quits.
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
rem No block around these: an address may hold parentheses or ampersands.
if defined PAGE goto page
"engine\target\release\tern.exe" web --full
goto done
:page
"engine\target\release\tern.exe" web --full "%PAGE%"
:done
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
