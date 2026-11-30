@echo off
chcp 65001 >nul
setlocal
set "ROOT=%~dp0"

set "BRIDGE_DIR=%ROOT%..\netease-optimizer"
set "INJECTOR=%ROOT%target\x86_64-pc-windows-gnu\release\injector.exe"
set "LOG=%LOCALAPPDATA%\ncm-smtc-inject.log"

echo ============================================
echo   网易云 SMTC 高清封面 · 完整方案启动
echo ============================================
echo.

rem 1. 检查网易云是否在运行
tasklist /FI "IMAGENAME eq cloudmusic.exe" 2>nul | find /I "cloudmusic.exe" >nul
if errorlevel 1 (
    echo [提示] 未检测到网易云音乐进程。
    echo        请先启动网易云音乐，再重新运行本脚本。
    echo.
    pause
    exit /b 1
)

rem 2. 启动桥接器（负责按歌名+歌手拉取高清封面）
echo [1/2] 启动高清封面桥接器（拉取网易云专辑原图）...
if exist "%BRIDGE_DIR%\start_bridge.bat" (
    call "%BRIDGE_DIR%\start_bridge.bat"
    echo        桥接器已启动（后台运行）
) else (
    echo        [警告] 未找到 %BRIDGE_DIR%\start_bridge.bat
)
echo.

rem 3. 注入 payload（复用网易云 SMTC 会话，替换系统缩略图为高清）
echo [2/2] 注入 payload 到网易云主进程...
if not exist "%INJECTOR%" (
    echo [错误] 找不到 injector.exe
    pause
    exit /b 1
)
"%INJECTOR%"
echo.

echo ============================================
echo   完成！
echo   桥接器: 后台拉取高清封面，写入 %LOCALAPPDATA%\ncm-smtc-cover.jpg
echo   payload: 持续监视该文件，切歌时自动替换系统 SMTC 缩略图
echo   日志:   %LOG%
echo ============================================
echo.
pause
