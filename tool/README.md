# 网易云 SMTC 高清封面注入器（傻瓜式 GUI 工具）

一个一键注入/卸载小软件，解决网易云音乐系统媒体控制（SMTC）封面只有 ~135–162px、在壁纸软件/锁屏放大后模糊的问题。

> 仅适用于**自带 SMTC 的新版网易云 Windows 客户端**（3.x CEF 架构）。旧版本没有自带 SMTC，装上无效；本工具也不是给其它 SMTC 插件（如 BetterNCM 的 SMTC 插件）打补丁的。

## 使用

> 首次运行会弹一次免责声明，点「确定」继续（之后不再打扰；删掉 `%LOCALAPPDATA%\ncm-smtc-terms.txt` 可让它重新出现）。

1. 双击 `ncm-smtc-tool.exe`（单文件，无需安装）；
2. 工具会**自动定位**网易云安装目录（注册表 → 运行中的进程 → 常见路径），也可点「浏览」手动选择 `cloudmusic.exe`；
3. 在「封面分辨率」下拉里选一个档位（默认 **1080**；2000 / 原图更清晰，但快速连切时更容易撞上壁纸的旧图）；
4. 点 **「一键注入」** → 写入补丁并自动重启网易云 → 系统封面变为所选分辨率的高清大图；
5. 想恢复就点 **「一键卸载」**（自动还原并重启），无残留；也可点 **「重启网易云」** 单独重启；
6. 右下角 **「项目主页」** 打开仓库（源码、文档、新版发布）。

工具同一时间只允许开一个窗口：重复双击只会把已经打开的那个提到前面，不会岔出第二个。

> 若网易云装在 `C:\Program Files` 等受保护目录，请右键「以管理员身份运行」。

## 编译

```bash
cargo build --release -p ncm-smtc-tool
# 写入图标与版本信息（无 windres/rc.exe 时由脚本直接写 PE 资源节）
python ../scripts/embed_resources.py target/x86_64-pc-windows-gnu/release/ncm-smtc-tool.exe assets/icon.ico 1.0.9
# 产物：target/x86_64-pc-windows-gnu/release/ncm-smtc-tool.exe
```

编译前需先把最新的 `msimg32.dll`（来自 `hijack/`）放到 `tool/assets/msimg32.dll`，工具会通过 `include_bytes!` 内嵌它。

`assets/icon.ico` 是程序图标（`icon.png` 为 1024 源图），九档尺寸一起写进 exe；不跑打包脚本的话 exe 只有系统默认图标。界面按 Per-Monitor V2 处理 DPI，坐标以 96 DPI 为基准、运行时按 `GetDpiForSystem` 缩放。

## 原理

工具本身只做「把补丁 DLL 复制进网易云目录 / 删除它，并自动重启网易云」几件事。真正的封面高清化由内嵌的 `msimg32.dll` 完成：

- **DLL 劫持**：网易云 `cloudmusic.dll` 静态导入 `MSIMG32.dll`，且它不在 KnownDLLs 白名单、安装目录无自带，故放入同名 DLL 即被优先加载（这是网易云插件常见的注入手法）；
- **IAT Hook libcurl**：拦截 `curl_easy_setopt`，改写 SMTC 封面 URL 的 `thumbnail` 参数——去参取原图，或改成指定尺寸（如 1600×1600），让网易云自己按需下载高清大图推给系统；
- **只动 SMTC 的小图**：命中条件是 `type=jpg`、缩略图边长 ≤ 256 且不带 `enlarge=1`。播放界面用的 512 / 720 中等图一律放行，避免把本该中等尺寸的封面换成原图后反而更糊。

## 版本校验

工具会把安装目录里的补丁和自身内嵌的这一版逐字节比对：

- 标题栏显示版本号（如 `v1.0.9`），exe 与补丁 DLL 都写了文件版本，右键属性可查；
- 目录里的补丁与内嵌版本不一致时，状态栏提示需重新注入；
- 写入后若内容校验不一致（被杀软隔离/替换），会弹窗提示。

这一点是为排查「明明点了注入却没效果」准备的：目录里的补丁和工具内嵌的不是同一版时，界面和日志都能直接看出来。

详见父目录 `TECHNICAL-DETAILED.md`。
