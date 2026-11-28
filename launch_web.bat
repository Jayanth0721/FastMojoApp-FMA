@echo off
title FastMojoApp Web Server
cd /d "%~dp0"

echo ========================================================
echo   FastMojoApp Web Server
echo ========================================================
echo.

if not exist ".venv\Scripts\python.exe" (
    echo [ERROR] Virtual environment not found at .venv\Scripts\python.exe
    pause
    exit /b 1
)

echo Starting uvicorn on http://127.0.0.1:8000 ...
start "" /b ".venv\Scripts\python.exe" -m uvicorn app:app --host 127.0.0.1 --port 8000
timeout /t 2 /nobreak >nul
start http://127.0.0.1:8000
echo FastMojoApp is running on http://127.0.0.1:8000
echo Press Ctrl+C or close this window to stop the server.
cmd /k
