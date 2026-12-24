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
    exit /b 1
)
"%CARGO%" build --release -q --manifest-path engine\Cargo.toml -p tern-cli
if errorlevel 1 (
    echo The engine could not be built. Run scripts\check.ps1 to see why.
    pause
    exit /b 1
)
"engine\target\release\tern.exe" run %ALLOW% examples\tern\music %SONGS%
if errorlevel 1 pause
