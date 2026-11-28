@echo off
setlocal
pwsh.exe -NoLogo -File "%~dpn0.ps1" %*
set "launch_status=%errorlevel%"
if not "%launch_status%"=="0" pause
exit /b %launch_status%
