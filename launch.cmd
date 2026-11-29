@echo off
if exist "%LOCALAPPDATA%\Programs\Daymark\Daymark.exe" (
  start "" "%LOCALAPPDATA%\Programs\Daymark\Daymark.exe"
) else (
  echo Run install.ps1 first to build and install Daymark.
  pause
)
