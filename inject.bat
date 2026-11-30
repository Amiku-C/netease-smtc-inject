@echo off
chcp 65001 >nul
setlocal
cd /d "%~dp0"

set "DIR=%~dp0target\x86_64-pc-windows-gnu\release"
set "INJECTOR=%DIR%\injector.exe"
set "LOG=%LOCALAPPDATA%\ncm-smtc-inject.log"

echo ============================================
echo   网易云 SMTC 高清封面注入器
echo ============================================
echo.

rem 检查网易云是否在运行
tasklist /FI "IMAGENAME eq cloudmusic.exe" 2>nul | find /I "cloudmusic.exe" >nul
if errorlevel 1 (
    echo [错误] 未检测到网易云音乐进程。
    echo 请先启动网易云音乐，再运行本脚本。
    echo.
    pause
    exit /b 1
)

if not exist "%INJECTOR%" (
    echo [错误] 找不到 injector.exe
    echo 路径: %INJECTOR%
    echo.
    pause
    exit /b 1
)

echo [1/2] 正在注入 payload 到网易云主进程...
"%INJECTOR%"
set "RC=%ERRORLEVEL%"

echo.
if "%RC%"=="0" (
    echo [2/2] 注入成功！
    echo.
    echo 日志文件: %LOG%
    if exist "%LOG%" (
        echo ---------- 当前状态 ----------
        type "%LOG%"
        echo ------------------------------
    )
) else (
    echo [失败] 注入失败（退出码 %RC%），请检查网易云是否正常运行。
)
echo.
pause
