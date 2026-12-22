@echo off
setlocal
chcp 65001 >nul
title ChalzDock Installer

set "ROOT=%~dp0.."
set "EXE="
for /f "delims=" %%F in ('dir /b /o-n "%ROOT%\bin\ChalzDock-v*.exe" 2^>nul') do if not defined EXE set "EXE=%ROOT%\bin\%%F"
if not defined EXE if exist "%ROOT%\bin\ChalzDock.exe" set "EXE=%ROOT%\bin\ChalzDock.exe"
if not defined EXE (
  echo [ERROR] No ChalzDock executable found in "%ROOT%\bin".
  exit /b 1
)

if not "%INSTALL_DIR%"=="" (
  set "DEST=%INSTALL_DIR%"
) else (
  set "DEST=%ProgramFiles%\ChalzDock"
)

if not exist "%DEST%" mkdir "%DEST%" 2>nul
copy /Y "%EXE%" "%DEST%\ChalzDock.exe" >nul 2>&1
if errorlevel 1 (
  echo [ERROR] Cannot write to "%DEST%".
  echo         Run this script as Administrator, or set INSTALL_DIR to a writable folder:
  echo         set INSTALL_DIR=%%LOCALAPPDATA%%\Programs\ChalzDock
  exit /b 1
)

if exist "%ROOT%\bin\Everything3_x64.dll" (
  copy /Y "%ROOT%\bin\Everything3_x64.dll" "%DEST%\Everything3_x64.dll" >nul 2>&1
)

reg add "HKCU\Software\Microsoft\Windows\CurrentVersion\Run" /v ChalzDock /t REG_SZ /d "\"%DEST%\ChalzDock.exe\"" /f >nul

powershell -NoProfile -Command "$s=(New-Object -ComObject WScript.Shell).CreateShortcut([Environment]::GetFolderPath('Desktop')+'\ChalzDock.lnk'); $s.TargetPath='%DEST%\ChalzDock.exe'; $s.WorkingDirectory='%DEST%'; $s.Description='ChalzDock Dynamic Island and Dock'; $s.Save()" >nul 2>&1

echo [OK] ChalzDock installed to: %DEST%
echo [OK] Startup entry added (HKCU Run) and desktop shortcut created.
echo      User settings and API keys are stored in %%LOCALAPPDATA%%\ChalzDock\
echo      To uninstall, run installer\uninstall.bat
endlocal
