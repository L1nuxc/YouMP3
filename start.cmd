@echo off
cd /d "%~dp0"
where cargo >nul 2>nul
if errorlevel 1 (
 echo Install Rust and Cargo from https://rustup.rs
 pause
 exit /b 1
)
if not exist tools\yt-dlp.exe (
 echo Run setup.ps1 first: powershell -ExecutionPolicy Bypass -File setup.ps1
 pause
 exit /b 1
)
call npm run tauri:dev
pause
