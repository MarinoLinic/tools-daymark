@echo off
setlocal
set "APP=%LOCALAPPDATA%\Programs\Daymark\Daymark.exe"
if not exist "%APP%" (
    1>&2 echo Run install.ps1 to set up Daymark first.
    exit /b 1
)
start "" "%APP%" %*
