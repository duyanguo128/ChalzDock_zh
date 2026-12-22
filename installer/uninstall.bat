@echo off
setlocal
chcp 65001 >nul
title ChalzDock Uninstaller

if not "%INSTALL_DIR%"=="" (
  set "DEST=%INSTALL_DIR%"
) else (
  set "DEST=%ProgramFiles%\ChalzDock"
)

taskkill /IM ChalzDock.exe /F >nul 2>&1
reg delete "HKCU\Software\Microsoft\Windows\CurrentVersion\Run" /v ChalzDock /f >nul 2>&1
del /F /Q "%USERPROFILE%\Desktop\ChalzDock.lnk" >nul 2>&1
del /F /Q "%DEST%\ChalzDock.exe" >nul 2>&1
del /F /Q "%DEST%\Everything3_x64.dll" >nul 2>&1
rmdir "%DEST%" 2>nul

echo [OK] ChalzDock removed from: %DEST%
echo      User data in %%LOCALAPPDATA%%\ChalzDock\ was kept. Delete it manually if you want a full reset.
endlocal
