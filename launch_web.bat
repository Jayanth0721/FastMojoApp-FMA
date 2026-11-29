@echo off
title FastMojoApp Web Server
cd /d "%~dp0"

echo ========================================================
echo   FastMojoApp (FMA) Web Server
echo ========================================================
echo.

where uv >nul 2>nul
if %errorlevel%==0 (
    if not exist ".venv\Scripts\python.exe" (
        echo Syncing virtual environment with uv...
        call uv sync --quiet
    )
    echo Starting uvicorn on http://127.0.0.1:8000 ...
    start "" /b uv run --no-sync uvicorn app:app --host 127.0.0.1 --port 8000
    timeout /t 2 /nobreak >nul
    start http://127.0.0.1:8000
    echo FastMojoApp is running on http://127.0.0.1:8000
    echo Press Ctrl+C or close this window to stop the server.
    cmd /k
    exit /b 0
)

if not exist ".venv\Scripts\python.exe" (
    echo [ERROR] Neither uv nor .venv\Scripts\python.exe found.
    echo Install uv ^(https://docs.astral.sh/uv/^) and run: uv sync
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
