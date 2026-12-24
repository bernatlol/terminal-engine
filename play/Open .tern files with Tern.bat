@echo off
chcp 65001 >nul
rem Makes a double click on a .tern file run it. It asks before changing anything.
rem
rem What it changes, for your Windows user only (not the whole computer, no administrator rights):
rem   HKCU\Software\Classes\.tern                  says that .tern files are of the type below
rem   HKCU\Software\Classes\TerminalEngine.Tern    the type: how to run a file and how to edit it
rem   HKCU\Software\TerminalEngine                 what .tern said before, to put it back
rem   %LOCALAPPDATA%\TerminalEngine                a copy of tern.exe and of open-tern.bat
rem "Stop opening .tern files with Tern.bat" undoes it. Run this file again after updating the
rem engine, to copy the new tern.exe.
setlocal
cd /d "%~dp0.."
echo This makes a double click on a .tern file run the program in it, for your user.
echo A script can do with your files whatever you can, as a .bat or a .py file can:
echo only double-click scripts from people you trust.
echo.
choice /c YN /n /m "Type Y to go on or N to stop: "
if errorlevel 2 goto :nothing

echo Preparing tern...
set "CARGO=%USERPROFILE%\.cargo\bin\cargo.exe"
if not exist "%CARGO%" set "CARGO=cargo"
"%CARGO%" --version >nul 2>&1
if errorlevel 1 goto :norust
"%CARGO%" build --release -q --manifest-path engine\Cargo.toml -p tern-cli
if errorlevel 1 goto :nobuild

set "DIR=%LOCALAPPDATA%\TerminalEngine"
if not exist "%DIR%" mkdir "%DIR%"
copy /y "engine\target\release\tern.exe" "%DIR%\tern.exe" >nul
if errorlevel 1 goto :nocopy
copy /y "tools\windows\open-tern.bat" "%DIR%\open-tern.bat" >nul
if errorlevel 1 goto :nocopy

set "EXT=HKCU\Software\Classes\.tern"
set "TYPE=HKCU\Software\Classes\TerminalEngine.Tern"
set "OURS=HKCU\Software\TerminalEngine"

rem What .tern says now is kept, unless it already says ours.
reg query "%EXT%" /ve 2>nul | findstr /c:"TerminalEngine.Tern" >nul
if not errorlevel 1 goto :register
reg delete "%OURS%" /f >nul 2>&1
reg query "%EXT%" >nul 2>&1
if errorlevel 1 goto :register
reg copy "%EXT%" "%OURS%\previous-tern" /f >nul
if errorlevel 1 goto :failed

:register
reg add "%TYPE%" /ve /d "Tern script" /f >nul
if errorlevel 1 goto :failed
reg add "%TYPE%\shell\open" /v FriendlyAppName /d "Tern" /f >nul
if errorlevel 1 goto :failed
reg add "%TYPE%\shell\open\command" /ve /d "\"%ComSpec%\" /c \"\"%DIR%\open-tern.bat\" \"%%1\"\"" /f >nul
if errorlevel 1 goto :failed
reg add "%TYPE%\shell\edit\command" /ve /d "notepad.exe \"%%1\"" /f >nul
if errorlevel 1 goto :failed
reg add "%EXT%\OpenWithProgids" /v TerminalEngine.Tern /d "" /f >nul
if errorlevel 1 goto :failed
reg add "%EXT%" /ve /d TerminalEngine.Tern /f >nul
if errorlevel 1 goto :failed

echo.
echo Done: a double click on a .tern file now runs it. Right-click and Edit opens it in Notepad.
echo If a double click opens another program, you chose that program for .tern before:
echo right-click a .tern file, then Open with, Choose another app, Tern, Always.
goto :end

:nothing
echo Nothing was changed.
goto :end

:norust
echo Rust was not found, and it is needed to build the engine. Install it from
echo https://rustup.rs with the Visual Studio 2022 Build Tools and their C++ tools, then
echo double-click this file again.
goto :end

:nobuild
echo tern could not be built. Run scripts\check.ps1 to see why. Nothing was changed.
goto :end

:nocopy
echo The files could not be copied to "%DIR%". If a script opened by a double click is
echo still running, close its window and double-click this file again. The registry was not changed.
goto :end

:failed
echo It did not work. "Stop opening .tern files with Tern.bat" undoes what was done.

:end
echo.
pause
