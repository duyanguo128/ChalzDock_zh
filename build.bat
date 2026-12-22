@echo off
setlocal
cd /d "%~dp0"

where cargo >nul 2>nul
if errorlevel 1 (
  echo [ChalzDock] Rust/cargo not found in PATH. Please install Rust MSVC toolchain first: https://rustup.rs
  exit /b 1
)

if exist "C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools\VC\Auxiliary\Build\vcvars64.bat" (
  call "C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools\VC\Auxiliary\Build\vcvars64.bat" >nul
)

cargo build --release
echo ===EXITCODE=%ERRORLEVEL%===
if "%ERRORLEVEL%"=="0" echo [ChalzDock] Output: %~dp0target\release\ChalzDock.exe
endlocal
