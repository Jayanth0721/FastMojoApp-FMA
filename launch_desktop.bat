@echo off
title FastMojoApp Desktop
cd /d "%~dp0"

echo ========================================================
echo   FastMojoApp (FMA) - Media, PDF Studio ^& Vault
echo ========================================================
echo.

where uv >nul 2>nul
if %errorlevel%==0 (
    if not exist ".venv\Scripts\python.exe" (
        echo Syncing virtual environment with uv...
        call uv sync --quiet
    )
    if exist ".venv\Scripts\pythonw.exe" (
        start "" ".venv\Scripts\pythonw.exe" desktop.py %*
        exit /b 0
    )
    start "" uv run --no-sync python desktop.py %*
    exit /b 0
)

if not exist ".venv\Scripts\python.exe" (
    echo [ERROR] Neither uv nor .venv\Scripts\python.exe found.
    echo Install uv ^(https://docs.astral.sh/uv/^) and run: uv sync
    pause
    exit /b 1
)

if exist ".venv\Scripts\pythonw.exe" (
    start "" ".venv\Scripts\pythonw.exe" desktop.py %*
    exit /b 0
)

echo Starting FastMojoApp native desktop window...
start "" ".venv\Scripts\python.exe" desktop.py %*
exit /b 0
