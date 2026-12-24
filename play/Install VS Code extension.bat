@echo off
chcp 65001 >nul
rem Installs the Tern extension for VS Code: colors, live errors, completion and help for te,
rem go to definition and formatting. Close VS Code first. Nothing is downloaded by this file
rem except the Rust libraries that building tern needs.
setlocal
cd /d "%~dp0.."
echo Preparing tern...
set "CARGO=%USERPROFILE%\.cargo\bin\cargo.exe"
if not exist "%CARGO%" set "CARGO=cargo"
"%CARGO%" --version >nul 2>&1
if errorlevel 1 (
    echo Rust was not found, and it is needed to build the engine. Install it from
    echo https://rustup.rs with the Visual Studio 2022 Build Tools and their C++ tools, then
    echo double-click this file again.
    goto :end
)
"%CARGO%" build --release -q --manifest-path engine\Cargo.toml -p tern-cli
if errorlevel 1 (
    echo tern could not be built. Run scripts\check.ps1 to see why.
    goto :end
)

set "STAGE=%TEMP%\tern-vscode"
set "FOLDER=%STAGE%\extension"
if exist "%STAGE%" rmdir /s /q "%STAGE%"
xcopy /e /i /q /y "tools\vscode-tern" "%FOLDER%" >nul
if errorlevel 1 goto :failed
rmdir /s /q "%FOLDER%\vsix"
mkdir "%FOLDER%\bin"
copy /y "engine\target\release\tern.exe" "%FOLDER%\bin\tern.exe" >nul
if errorlevel 1 goto :failed
copy /y "tools\vscode-tern\vsix\extension.vsixmanifest" "%STAGE%\extension.vsixmanifest" >nul
copy /y "tools\vscode-tern\vsix\[Content_Types].xml" "%STAGE%\[Content_Types].xml" >nul

set "DEST=%USERPROFILE%\.vscode\extensions\terminal-engine.tern-0.2.0"
set "CODE="
for /f "delims=" %%I in ('where code.cmd 2^>nul') do if not defined CODE set "CODE=%%I"
if not defined CODE if exist "%LOCALAPPDATA%\Programs\Microsoft VS Code\bin\code.cmd" set "CODE=%LOCALAPPDATA%\Programs\Microsoft VS Code\bin\code.cmd"
if not defined CODE goto :copy

rem The VS Code command registers the extension, which a plain copy may not.
"%SystemRoot%\System32\tar.exe" -a -cf "%STAGE%\tern.zip" -C "%STAGE%" extension.vsixmanifest "[Content_Types].xml" extension
if errorlevel 1 goto :copy
ren "%STAGE%\tern.zip" tern.vsix
call "%CODE%" --install-extension "%STAGE%\tern.vsix" --force
if errorlevel 1 goto :copy
goto :done

:copy
rem The copy that an older version of this file made.
if exist "%USERPROFILE%\.vscode\extensions\terminal-engine.tern-0.1.0" rmdir /s /q "%USERPROFILE%\.vscode\extensions\terminal-engine.tern-0.1.0"
if exist "%DEST%" rmdir /s /q "%DEST%"
if exist "%DEST%" goto :failed
xcopy /e /i /q /y "%FOLDER%" "%DEST%" >nul
if errorlevel 1 goto :failed
echo Copied to %DEST%
echo If VS Code does not list "Tern" among its extensions, press Ctrl+Shift+P there, run
echo "Developer: Install Extension from Location..." and choose that folder.

:done
rmdir /s /q "%STAGE%"
echo.
echo Done. Open VS Code and then a .tern file.
goto :end

:failed
echo It could not be installed. Close VS Code and run this again.

:end
echo.
pause
