@echo off
title SubLocalizer - Dev
cd /d "%~dp0"

echo ===================================================
echo   Iniciando SubLocalizer em Modo de Desenvolvimento
echo ===================================================
echo.

call npm run tauri dev

if %ERRORLEVEL% neq 0 (
    echo.
    echo [ERRO] O processo foi encerrado com codigo de erro %ERRORLEVEL%.
    pause
)
