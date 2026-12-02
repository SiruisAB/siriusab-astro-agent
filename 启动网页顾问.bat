@echo off
setlocal
chcp 65001 >nul
cd /d "%~dp0"

rem 本项目统一使用 PowerShell 7（pwsh），不使用 Windows PowerShell 5.1：
rem 5.1 在无 BOM 时按 ANSI 解码 .ps1，中文注释会破坏脚本解析。
set "PWSH="
for %%P in (pwsh.exe) do set "PWSH=%%~$PATH:P"
if not defined PWSH if exist "%ProgramFiles%\PowerShell\7\pwsh.exe" set "PWSH=%ProgramFiles%\PowerShell\7\pwsh.exe"
if not defined PWSH if exist "%ProgramFiles%\PowerShell\7-preview\pwsh.exe" set "PWSH=%ProgramFiles%\PowerShell\7-preview\pwsh.exe"

if not defined PWSH (
    echo [错误] 未找到 PowerShell 7 ^(pwsh^)。本项目统一使用 PowerShell 7，不回落 5.1。
    echo   安装：winget install --id Microsoft.PowerShell
    pause
    exit /b 1
)

"%PWSH%" -NoProfile -File "%~dp0scripts\start_web_advisor.ps1"
if errorlevel 1 pause