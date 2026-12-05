@echo off
setlocal EnableExtensions
rem Moves platomon.scr, platomon-config.exe and platomond.exe (from this
rem script's folder) into %SystemRoot%\System32 so platomon shows up in Screen Saver Settings,
rem then adds Windows Defender exclusions for the three.

set "SRC=%~dp0"
set "DEST=%SystemRoot%\System32"
rem A 32-bit cmd sees System32 redirected to SysWOW64; Sysnative is the real one.
if exist "%SystemRoot%\Sysnative\" set "DEST=%SystemRoot%\Sysnative"

rem Writing to System32 needs administrator rights: relaunch elevated if needed.
fltmc >nul 2>&1
if errorlevel 1 (
    echo Requesting administrator rights...
    set "SELF=%~f0"
    powershell -NoProfile -Command "Start-Process -FilePath $env:SELF -Verb RunAs" || pause
    exit /b
)

rem A running screensaver (the small preview in Screen Saver Settings is one) or
rem daemon holds its file. Both can be stopped safely; the daemon is started again
rem when needed. The settings utility isn't stopped: it may have unsaved changes.
taskkill /F /IM platomon.scr >nul 2>&1
taskkill /F /IM platomond.exe >nul 2>&1

set "FAIL=0"
for %%F in (platomond.exe platomon.scr platomon-config.exe) do call :install %%F

rem Exclude the installed files from Windows Defender scans. Defender sees the
rem real System32 path; a 64-bit PowerShell is used so Test-Path sees it too.
set "PS=powershell"
if exist "%SystemRoot%\Sysnative\WindowsPowerShell\v1.0\powershell.exe" set "PS=%SystemRoot%\Sysnative\WindowsPowerShell\v1.0\powershell.exe"
echo.
"%PS%" -NoProfile -ExecutionPolicy Bypass -Command "$f = @('%SystemRoot%\System32\platomon.scr', '%SystemRoot%\System32\platomon-config.exe', '%SystemRoot%\System32\platomond.exe') | Where-Object { Test-Path -LiteralPath $_ }; if (-not $f) { 'No installed files to exclude from Windows Defender.'; exit 1 }; try { Add-MpPreference -ExclusionPath $f -ErrorAction Stop; $f | ForEach-Object { 'Windows Defender exclusion added: ' + $_ } } catch { 'Could not add Windows Defender exclusions: ' + $_.Exception.Message; exit 1 }"
if errorlevel 1 set "FAIL=1"

echo.
if "%FAIL%"=="0" (
    echo Done. Pick "platomon" in Settings ^> Personalization ^> Lock screen ^> Screen saver.
) else (
    echo Finished with errors.
)
pause
exit /b %FAIL%

:install
if not exist "%SRC%%1" goto missing
move /Y "%SRC%%1" "%DEST%\" >nul 2>&1 && goto moved
rem A program just stopped can hold its file a moment longer.
ping -n 3 127.0.0.1 >nul
move /Y "%SRC%%1" "%DEST%\" >nul 2>&1 && goto moved
echo Failed to move %1 (close the platomon screensaver and settings, then run this again)
set "FAIL=1"
goto :eof
:moved
echo Moved %1 to %SystemRoot%\System32
rem A moved file keeps its owner and the permissions of the folder it came from, so
rem any program of yours could change it: give it Administrators and System32's.
icacls "%DEST%\%1" /setowner *S-1-5-32-544 /Q >nul 2>&1 && icacls "%DEST%\%1" /reset /Q >nul 2>&1 && goto :eof
echo Could not set the permissions of %1
set "FAIL=1"
goto :eof
:missing
if exist "%DEST%\%1" (
    echo %1 is not beside this script: the installed one stays
) else (
    echo Not found: %1 ^(put it beside this script^)
    set "FAIL=1"
)
goto :eof
