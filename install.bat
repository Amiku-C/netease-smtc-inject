@echo off
chcp 65001 >nul
title 网易云 SMTC 高清封面 - 安装（常态注入）
echo ============================================
echo   网易云 SMTC 高清封面 - 安装（常态注入）
echo   原理：DLL 劫持，网易云启动即自动加载
echo ============================================
echo.

set "SRC=%~dp0target\x86_64-pc-windows-gnu\release\msimg32.dll"

if not exist "%SRC%" (
    echo [错误] 找不到 msimg32.dll，请先编译：
    echo   cd /d "%~dp0" ^&^& cargo build --release -p hijack
    pause
    exit /b 1
)

set "NCM_DIR="
if exist "D:\CloudMusic\cloudmusic.exe" set "NCM_DIR=D:\CloudMusic"
if exist "C:\Program Files (x86)\NetEase\CloudMusic\cloudmusic.exe" set "NCM_DIR=C:\Program Files (x86)\NetEase\CloudMusic"
if exist "C:\Program Files\NetEase\CloudMusic\cloudmusic.exe" set "NCM_DIR=C:\Program Files\NetEase\CloudMusic"

if not defined NCM_DIR (
    echo [错误] 未自动找到网易云安装目录。
    echo   请手动将下面文件复制到网易云安装目录：
    echo   %SRC%
    pause
    exit /b 1
)

echo 网易云安装目录: %NCM_DIR%
echo.

if exist "%NCM_DIR%\msimg32.dll" (
    echo [提示] 检测到已存在 msimg32.dll，先备份为 msimg32.dll.orig
    copy /Y "%NCM_DIR%\msimg32.dll" "%NCM_DIR%\msimg32.dll.orig" >nul
)

copy /Y "%SRC%" "%NCM_DIR%\msimg32.dll" >nul
if errorlevel 1 (
    echo [错误] 复制失败，可能需要管理员权限，请右键以管理员身份运行。
    pause
    exit /b 1
)

echo [成功] 已部署 msimg32.dll。
echo.
echo 下次启动网易云即自动生效（无需任何手动注入）。
echo 若网易云正在运行，请先退出再重启。
echo.
pause
