@echo off
rem Installs Tether, or updates the installed copy. To remove it, use the list of apps in
rem Windows' settings.
if not exist "%~dp0tether.exe" (
  echo Extract the whole folder first, then start Install again.
  pause
  exit /b 1
)
start "" "%~dp0tether.exe" install
