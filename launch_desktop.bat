@echo off
title FastMojoApp Desktop
cd /d "%~dp0"

echo ========================================================
echo   FastMojoApp - 3-in-1 Media, Converter ^& Knowledge Vault
echo ========================================================
echo.

if not exist ".venv\Scripts\python.exe" (
    echo [ERROR] Virtual environment not found at .venv\Scripts\python.exe
    echo Please create the virtual environment and install requirements:
    echo   python -m venv .venv
    echo   .venv\Scripts\pip.exe install -r requirements.txt
    echo.
    pause
    exit /b 1
)

echo Starting FastMojoApp native desktop window...
start "" ".venv\Scripts\python.exe" desktop.py
exit /b 0
