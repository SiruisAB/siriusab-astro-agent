@echo off
setlocal
chcp 65001 >nul
cd /d "%~dp0"
set "RUSTUP_HOME=%~dp0.workbench\native-rustup"
set "CARGO_HOME=%~dp0.workbench\native-cargo"
set "CARGO_TARGET_DIR=%~dp0.workbench\native-target"
set "ASTRO_NATIVE_BUILD=%CARGO_TARGET_DIR%\release\astro-agent-workbench.exe"
set "ASTRO_NATIVE_SOURCE=%~dp0native"
set "ASTRO_NATIVE_RUNTIME=%~dp0.workbench\native-runtime"
set "ASTRO_NATIVE_ROOT=%~dp0"

rem Normal launches reuse a release binary when no Rust input has changed.
rem Explicit check/test/build/verify commands always keep their original behavior.
if "%~1"=="" (
    if exist "%ASTRO_NATIVE_BUILD%" (
        pwsh.exe -NoProfile -NonInteractive -Command "$exe = Get-Item -LiteralPath $env:ASTRO_NATIVE_BUILD; $built = $exe.LastWriteTimeUtc; $changed = Get-ChildItem -LiteralPath $env:ASTRO_NATIVE_SOURCE -File -Recurse -ErrorAction Stop | Where-Object { $_.LastWriteTimeUtc -gt $built } | Select-Object -First 1; if ($null -eq $changed) { exit 0 } else { exit 1 }" >nul 2>&1
        if not errorlevel 1 goto launch
    )
)

if not exist "%CARGO_HOME%\bin\cargo.exe" (
    echo [错误] 未找到原生工作台 Rust 工具链。
    pause
    exit /b 1
)
pushd "%ProgramFiles(x86)%\Microsoft Visual Studio\Installer" >nul 2>&1
if errorlevel 1 (
    echo [错误] 未找到 Visual Studio C++ 工具链定位程序。
    pause
    exit /b 1
)
set "VSROOT="
for /f "tokens=*" %%I in ('vswhere.exe -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath') do set "VSROOT=%%I"
popd >nul
if not defined VSROOT (
    echo [错误] 未找到 Visual Studio 2022 C++ x64/x86 Build Tools。
    pause
    exit /b 1
)
call "%VSROOT%\Common7\Tools\VsDevCmd.bat" -arch=amd64 -host_arch=amd64 >nul
if errorlevel 1 (
    echo [错误] 无法初始化 Visual Studio C++ 编译环境。
    pause
    exit /b 1
)
if /i "%~1"=="--check" (
    echo [OK] Rust、Cargo 与 Visual Studio C++ 环境已就绪。
    exit /b 0
)
if /i "%~1"=="--test" (
    "%CARGO_HOME%\bin\cargo.exe" test --locked --offline --manifest-path "%~dp0native\Cargo.toml"
    if errorlevel 1 exit /b 1
    exit /b 0
)
if /i "%~1"=="--build-only" (
    "%CARGO_HOME%\bin\cargo.exe" build --release --locked --offline --manifest-path "%~dp0native\Cargo.toml"
    if errorlevel 1 exit /b 1
    exit /b 0
)
if /i "%~1"=="--verify" (
    "%CARGO_HOME%\bin\cargo.exe" build --release --locked --offline --manifest-path "%~dp0native\Cargo.toml" --target-dir "%~dp0.workbench\native-target-verify"
    if errorlevel 1 exit /b 1
    echo [OK] Release 已构建到隔离验证目录，没有替换正在运行的窗口。
    exit /b 0
)
"%CARGO_HOME%\bin\cargo.exe" build --release --locked --manifest-path "%~dp0native\Cargo.toml"
set "RC=%errorlevel%"
if not "%RC%"=="0" (
    pause
    exit /b %RC%
)
:launch
pwsh.exe -NoProfile -NonInteractive -Command "$ErrorActionPreference = 'Stop'; $digest = (Get-FileHash -LiteralPath $env:ASTRO_NATIVE_BUILD -Algorithm SHA256).Hash.Substring(0,16); $bundle = Join-Path $env:ASTRO_NATIVE_RUNTIME $digest; [System.IO.Directory]::CreateDirectory($bundle) | Out-Null; $exe = Join-Path $bundle 'astro-agent-workbench.exe'; if (!(Test-Path -LiteralPath $exe)) { Copy-Item -LiteralPath $env:ASTRO_NATIVE_BUILD -Destination $exe }; Start-Process -FilePath $exe -WorkingDirectory $env:ASTRO_NATIVE_ROOT"
if errorlevel 1 (
    echo [错误] 原生工作台窗口启动失败。
    pause
    exit /b 1
)
exit /b %RC%
