@echo off
chcp 65001 >nul
rem A music player written in Tern. Double-click it to hear the sample songs, or drag your own
rem songs or a folder of them onto this file. Enter plays or pauses, N and B change the song,
rem R starts it again, + and - set the volume, Q quits. WAV, OGG, MP3 and FLAC play as they are;
rem other kinds need ffmpeg (winget install ffmpeg). The script is examples\tern\music\main.tern.
rem Windows cuts a dropped name that has ^& = , or ; and no spaces into pieces before this file sees
rem it: rename such a song or folder, or drag the folder it is in.
set "ALLOW="
set "SONGS="
set "OVER="
set "CUT="
:next
if "%~1"=="" goto build
if not exist "%~f1" set "CUT=1"
set "ITEM=%~f1"
rem A backslash before a closing quote counts as part of the name, so a drive such as D:\ takes two.
if "%ITEM:~-1%"=="\" set "ITEM=%ITEM%\"
rem cmd takes no line of more than 8191 characters: what would not fit is left out.
set BOTH=%ALLOW% %SONGS% --allow "files=%ITEM%" "%ITEM%"
set "OVER=%BOTH:~7500,1%"
if defined OVER goto full
set ALLOW=%ALLOW% --allow "files=%ITEM%"
set SONGS=%SONGS% "%ITEM%"
rem A plain "shift" would also lose the name of this file, which says where the project is.
shift /1
goto next
:full
echo Too many files at once: only the first ones are shown.
echo To see all of them, drag the folder they are in instead.
pause
:build
if not defined CUT goto ready
echo Some of what was dragged here was not found. Windows cuts a name with ^& = , or ; and no spaces
echo into pieces: rename it, or drag the folder it is in.
pause
:ready
cd /d "%~dp0.."
echo Preparing the music player...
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
"engine\target\release\tern.exe" run %ALLOW% examples\tern\music %SONGS%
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
