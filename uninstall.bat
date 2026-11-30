@echo off
chcp 65001 >nul
title 网易云 SMTC 高清封面 - 卸载
echo ============================================
echo   网易云 SMTC 高清封面 - 卸载
echo ============================================
echo.

set "NCM_DIR="
if exist "D:\CloudMusic\cloudmusic.exe" set "NCM_DIR=D:\CloudMusic"
if exist "C:\Program Files (x86)\NetEase\CloudMusic\cloudmusic.exe" set "NCM_DIR=C:\Program Files (x86)\NetEase\CloudMusic"
if exist "C:\Program Files\NetEase\CloudMusic\cloudmusic.exe" set "NCM_DIR=C:\Program Files\NetEase\CloudMusic"

if not defined NCM_DIR (
    echo [提示] 未自动找到网易云目录。
    echo   请手动删除网易云安装目录中的 msimg32.dll。
    pause
    exit /b 1
)

if exist "%NCM_DIR%\msimg32.dll" (
    del /Q "%NCM_DIR%\msimg32.dll"
    echo [成功] 已删除 %NCM_DIR%\msimg32.dll
) else (
    echo [提示] 未找到 msimg32.dll，可能已卸载。
)

echo.
echo 重启网易云后恢复原状（SMTC 封面回到低清）。
echo.
pause
