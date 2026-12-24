@echo off
chcp 65001 >nul
rem Undoes "Open .tern files with Tern.bat", for your Windows user. It removes what that file added:
rem the type TerminalEngine.Tern, the key HKCU\Software\TerminalEngine and the two files it copied
rem to %LOCALAPPDATA%\TerminalEngine. If .tern files had a type before, it is put back. If another
rem program has taken .tern since, that is left as it is. The key HKCU\Software\Classes\.tern itself
rem stays, perhaps empty, because other programs may keep things of theirs in it.
setlocal
set "EXT=HKCU\Software\Classes\.tern"
set "TYPE=HKCU\Software\Classes\TerminalEngine.Tern"
set "OURS=HKCU\Software\TerminalEngine"

reg delete "%EXT%\OpenWithProgids" /v TerminalEngine.Tern /f >nul 2>&1

reg query "%EXT%" /ve 2>nul | findstr /c:"TerminalEngine.Tern" >nul
if errorlevel 1 goto :type
rem What .tern said before is put back first: if that fails, all is still here to try again.
reg query "%OURS%\previous-tern" >nul 2>&1
if errorlevel 1 goto :unset
reg copy "%OURS%\previous-tern" "%EXT%" /f >nul
if errorlevel 1 goto :failed
reg query "%EXT%" /ve 2>nul | findstr /c:"TerminalEngine.Tern" >nul
if errorlevel 1 goto :type

:unset
rem It had no type before.
reg delete "%EXT%" /ve /f >nul
if errorlevel 1 goto :failed

:type
reg delete "%TYPE%" /f >nul 2>&1
reg delete "%OURS%" /f >nul 2>&1

set "DIR=%LOCALAPPDATA%\TerminalEngine"
del /q "%DIR%\open-tern.bat" "%DIR%\tern.exe" >nul 2>&1
rmdir "%DIR%" >nul 2>&1
if exist "%DIR%\tern.exe" goto :running
echo Done: .tern files are no longer opened with Tern.
goto :end

:running
echo The double click is undone, but the copy of tern.exe could not be removed because it is
echo running. Close it and run this file again.
goto :end

:failed
echo It could not be undone. Close other programs that change the registry and try again.

:end
echo.
pause
