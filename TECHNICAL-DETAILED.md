# 网易云音乐 SMTC 高清封面改造 · 技术文档

> 解决网易云音乐 SMTC（系统媒体控制）封面约 162px 低清、在壁纸软件 / 锁屏 / 通知中心放大后模糊的问题。
> 方法：**DLL 劫持（msimg32.dll）+ IAT Hook libcurl**，改写封面下载 URL 的尺寸参数。
> 适用版本：网易云音乐 PC 端 **3.1.43.205627**（CEF / Chromium 架构）。

---

## 目录

1. [问题](#1-问题)
2. [为什么：逆向分析](#2-为什么逆向分析)
3. [怎么办](#3-怎么办)
4. [编译与部署](#4-编译与部署)
5. [效果](#5-效果)
6. [局限与后续方向](#6-局限与后续方向)
7. [附录：关键偏移速查表](#7-附录关键偏移速查表)

---

## 1. 问题

网易云音乐桌面版通过系统 SMTC（System Media Transport Controls）把"正在播放"的信息推送给 Windows，用于音量条、锁屏、通知中心、以及各类壁纸软件（如 Lively / Wallpaper Engine 的媒体插件）显示。

**现象**：封面在这些场景里被放大后明显模糊。

**根因**：网易云 3.x 的 SMTC 不是 Chromium 自带的，而是自己实现的；模糊的原因是网易云给 SMTC 推的封面本身就是缩小过的 162px 缩略图，而非高清原图。详见下一章。

---

## 2. 为什么：逆向分析

> 工具链：Python + `pefile`（PE 解析）+ `capstone`（反汇编），全程离线分析本地 DLL，无需运行网易云。

### 2.1 关键模块定位

| 模块 | 大小 | 角色 |
|---|---|---|
| `cloudmusic.exe` | — | 主程序 |
| `libcef.dll` | 155 MB | CEF/Chromium 内核 |
| `cloudmusic.dll` | 37 MB | **播放器核心**（SMTC 由它驱动） |
| `winrt_utils.dll` | 168 KB | **网易云自封装 WinRT 工具**（SMTC 桥） |
| `nim.dll` | — | 业务逻辑 |

### 2.2 `winrt_utils.dll` 导出了 SMTC 创建函数

`cloudmusic.dll` 的导出表只有 16 个符号（全是文件压缩/转换类），播放器核心符号被 strip 干净。但扫描所有模块的字符串特征时，发现 `winrt_utils.dll` 里有 8 处 `SystemMediaTransportControls`，且**导出了两个自封装函数**：

```
WinRTUtilsSMTCCreate  @ 0x4880
WinRTUtilsSMTCDestroy @ 0x4910
```

**结论**：网易云 SMTC **不是 Chromium 自带的**，而是自己封装了一层。`cloudmusic.dll` 通过 `LoadLibrary("winrt_utils.dll") + GetProcAddress("WinRTUtilsSMTCCreate")` 动态调用它（字符串定位在 `cloudmusic.dll` 偏移 `0x1db1568`）。

### 2.3 RTTI 与源码路径泄露

`cloudmusic.dll` 保留了 MSVC RTTI 修饰名，逆向出工程代号与命名空间：

- 工程代号：**orpheus**（源码路径 `D:\jenkins\...\orpheus\src\...`）
- SMTC 封装类：**`SMTCWrapper`**（源码 `src/player/smtc_wrapper/smtc_wrapper.cpp`）
- 封面相关类（`orpheus` 命名空间，共 96 个类）：
  - `AsyncPrepareCover` —— 异步准备封面
  - `ScaleImageReponse` —— 缩放图片响应（**低清封面的来源**）
  - `ImageSchemeHandler` / `ImageAsyncCache` —— 图片请求 / 缓存
  - `ThumbnailManager` —— 缩略图管理

**关键日志字符串**（`SMTCWrapper` 内）：

```
[SMTCWrapper] SMTC thumbnail=
[SMTCWrapper] Failed to set thumbnail ret=
```

### 2.4 内存扫描：高清原图在进程内存里

写了一个跨进程内存扫描器（`scanner/`，Rust），枚举 `cloudmusic.exe` 进程的已提交内存页，用 `ReadProcessMemory` 抓取所有 `music.126.net` URL。结论：

1. **高清原图 URL（无参数）在内存里**，下载实测 **1600×1600、1970×1970、2500×2500**。
2. 同一封面在内存里有多种尺寸变体，其中 **`?imageView=&thumbnail=162y162&type=jpg`** 对应 SMTC 专用缩略图。
3. **"频率最高 = 当前歌曲"不可靠**：切歌后内存堆积了几十个历史封面 URL，当前歌曲封面的总频率只排第 10 名（启发式被否决）。

### 2.5 尺寸参数规律

对同一封面 hash 分别下载带参数与不带参数的 URL：

| URL | 字节 | 尺寸 | 用途 |
|---|---|---|---|
| `...jpg?imageView=&thumbnail=162y162&type=jpg&rotate=0&tostatic=0` | 10 815 | **162×162** | SMTC 缩略图（模糊根因） |
| `...jpg`（无参数） | 1 091 318 | **2500×2500** | 高清原图 |

> 网易云 CDN 的尺寸参数是运行时动态拼接的——`cloudmusic.dll` 里 **没有** `162y162`、`thumbnail=`、`imageView=`、`type=jpg` 这些字符串常量（全部 0 处），说明低清尺寸是前端 JS 拼好完整 URL 后经 native bridge 传给 C++ 下载的。

### 2.6 网络库确认

`cloudmusic.dll` 同时导入了 `libcurl` 和 `winhttp` 两个 HTTP 库，但调用量天差地别：

| 函数 | 调用点数量 |
|---|---|
| `curl_easy_setopt` | **149 处** |
| `WinHttpOpenRequest` | **1 处** |

**结论**：封面下载走 **libcurl**，以此为 hook 点。

---

## 3. 怎么办

做法：**DLL 劫持（msimg32.dll）负责加载 + IAT Hook `curl_easy_setopt` 负责改写封面尺寸**。此前考虑过「独立进程反查公开 API」（有同名/翻唱匹配误差）、「注入复用 SMTC 会话」（缺高清图来源），均不采用。SMTC 会话复用保留作兜底。

### 3.1 DLL 劫持（msimg32.dll）

依据三个事实：

1. 网易云 `cloudmusic.dll` **静态导入** `MSIMG32.dll`；
2. `msimg32.dll` **不在** Windows KnownDLLs 白名单（可被劫持）；
3. 网易云安装目录**没有**自带 `msimg32.dll`（系统按「应用目录 → system32」顺序加载，优先取应用目录里的）。

所以在网易云安装目录放一个自编译的 `msimg32.dll`，启动即自动加载，免注入器、免管理员权限。

这个 DLL 必须**完整转发** msimg32 的 5 个导出到 `C:\Windows\System32\msimg32.dll`，否则网易云 UI 渐变/透明混合会异常：

```
AlphaBlend / DllInitialize / GradientFill / TransparentBlt / vSetDdrawflag
```

转发用 `LoadLibraryW("C:\\Windows\\System32\\msimg32.dll")`（完整路径避免递归加载自己）+ `GetProcAddress`。

### 3.2 IAT Hook `curl_easy_setopt`

**为何用 IAT Hook 而非 inline hook**：网易云 149 处 `curl_easy_setopt` 调用都走 `cloudmusic.dll` 导入表的**同一个 IAT 槽**（RVA `0x19f29d8`），改这一个槽即可全局拦截，比 patch 函数头简单。

**hook 签名对齐**：`curl_easy_setopt` 虽是 C 变参函数，但恒为 3 个参数 `(curl, option, value)`；x64 调用约定下 `value` 固定在 `r8` 寄存器，所以 hook 函数签名可精确对齐：

```rust
const CURLOPT_URL: i32 = 10002;              // CURLOPT_URL 选项值
const CURL_IAT_SLOT_RVA: usize = 0x19f29d8;  // curl_easy_setopt 的 IAT 槽 RVA

unsafe extern "C" fn curl_setopt_hook(curl: *mut c_void, option: i32, value: usize) -> i32 {
    let real: F = ...;                        // 原函数地址（安装 hook 前保存）
    if option == CURLOPT_URL && value != 0 {
        let url = read_cstr(value as *const u8);
        let target = COVER_SIZE.get().copied().unwrap_or(0);
        if let Some(rewritten) = rewrite_cover_url(&url, target) {
            // 用改写后的 URL 调用原函数
            return real(curl, option, rewritten_cstr.as_ptr() as usize);
        }
    }
    real(curl, option, value)
}
```

安装流程：等 `cloudmusic.dll` 加载 → 定位 IAT 槽 → `VirtualProtect` 改可写 → 写入 hook 地址 → 恢复保护。

### 3.3 尺寸改写：支持指定分辨率，只处理 SMTC 的 jpg

```rust
fn rewrite_cover_url(url: &str, target: u32) -> Option<String> {
    if !url.contains("music.126.net") { return None; }
    let qpos = url.find('?')?;
    let base = &url[..qpos];
    let query = &url[qpos + 1..];
    if !query.contains("type=jpg") { return None; }  // 关键：webp（UI）放行
    if target == 0 {
        // 原图模式：去掉所有参数，取封面原始最大尺寸
        if query.contains("thumbnail") || query.contains("param") {
            return Some(base.to_string());
        }
        return None;
    }
    // 指定尺寸模式：把 thumbnail=WxH 的值替换为 thumbnail=target x target
    if !query.contains("thumbnail=") { return None; }
    let mut out = String::with_capacity(url.len());
    for part in query.split('&') {
        if part.starts_with("thumbnail=") {
            out.push_str(&format!("thumbnail={target}y{target}"));
        } else {
            out.push_str(part);
        }
        out.push('&');
    }
    out.pop(); // 去掉末尾多余的 &
    Some(format!("{base}?{out}"))
}
```

**两种模式**：
- `target == 0`（默认，原图）：去掉 `?` 后全部参数，拿到封面原始最大尺寸（实测最高 2500×2500）。
- `target > 0`（指定边长）：把 `thumbnail=WxH` 的值替换为 `thumbnail=target x target`（如 `1600y1600`）。用于锁屏/音量条等小画幅场景——过大原图在低分辨率屏幕上缩放反而会产生锯齿/摩尔纹，选一个适中的边长显示更干净。

**分辨率档位**：由 GUI 工具写入配置文件 `%LOCALAPPDATA%\ncm-smtc-config.txt`（内容为边长数字，`0` 表示原图）。档位为 `0`（原图）/ `2000` / `1600` / `1080` / `800`。DLL 启动时读取；文件不存在或解析失败时回退到 `0`（原图）。

**为何区分 jpg / webp**：
- 前端 UI 显示封面用 **`type=webp`** 缩略图；
- SMTC 用 **`type=jpg`** 缩略图（`thumbnail=162y162&type=jpg`）。

初版把所有封面 URL 都去参，导致 UI 的 webp 请求被改成 jpg 原图 → 前端封面渲染异常 → 网易云**静默退出**。修复后只改写 `type=jpg`，UI 完全无感。

### 3.4 SMTC 会话复用兜底

Hook 是主方案，但保留了一套"复用 SMTC 会话 + 文件监视"的兜底逻辑：

1. 枚举顶层窗口，找类名以 **`MediaPlayer SMTC window`** 开头的窗口（网易云 SMTC 专用窗口）；
2. `ISystemMediaTransportControlsInterop::GetForWindow(hwnd)` 拿到网易云正在用的 SMTC 会话；
3. 每 2 秒监视封面文件，一旦更新就 `DisplayUpdater.SetThumbnail` 替换。

> 复用**同一会话**（而非另起），避免与网易云自带 SMTC 冲突。

---

## 4. 编译与部署

### 4.1 编译工具链

本机无 MSVC / Windows SDK，改用 Rust **`x86_64-pc-windows-gnu`** target（自带 MinGW 链接器）：

```bash
rustup toolchain install stable-x86_64-pc-windows-gnu
cargo build --release -p hijack
# 产物：target/x86_64-pc-windows-gnu/release/msimg32.dll
```

### 4.2 部署

```bash
# 备份旧 DLL（如有）
cp /d/CloudMusic/msimg32.dll /d/CloudMusic/msimg32.dll.bak
# 部署新 DLL
cp target/x86_64-pc-windows-gnu/release/msimg32.dll /d/CloudMusic/msimg32.dll
# 重启网易云即可生效
```

**卸载**：删除 `D:\CloudMusic\msimg32.dll` 即可，网易云恢复原状。

### 4.3 验证

日志文件 `%LOCALAPPDATA%\ncm-smtc-inject.log`（追加写），关键行：

```
[curl] 已 hook curl_easy_setopt: 0x... -> 0x...
hijack worker 已启动（curl 改 URL 方案，封面尺寸 = 1600x1600）
[curl] 封面 URL 改写(target=1600): ...thumbnail=162y162&type=jpg... -> ...thumbnail=1600y1600&type=jpg...
```

---

## 5. 效果

| 指标 | 改造前 | 改造后 |
|---|---|---|
| SMTC 封面尺寸 | 162×162（10 815 字节） | 可选：原图（最高 2500×2500）/ 2000 / 1600 / 1080 / 800 |
| 封面来源 | 网易云自己缩放的缩略图 | 网易云 CDN 高清原图 |
| 附加依赖 | — | 无 |
| 常态注入 | — | DLL 劫持，随网易云启动自动加载 |

封面取自网易云自身的下载请求，命中精确，无同名/翻唱匹配误差。

---

## 6. 局限与后续方向

1. **版本锁定**：IAT 槽 RVA（`0x19f29d8`）依赖 `cloudmusic.dll` 的导入表布局，网易云大版本更新后可能失效，需重新定位。
2. **更精确的拦截点**：当前实现拦截所有 `type=jpg` 的 `music.126.net` 封面 URL；如需更精准，可进一步 hook `SMTCWrapper` 设置封面的具体调用点（位于 `0x1b9820` 附近）。
3. **兜底逻辑**：SMTC 会话复用 + 文件监视（`maintain_cover`）仍在代码中，作为 hook 失效时的降级路径。

---

## 7. 附录：关键偏移速查表

> 均基于网易云音乐 **3.1.43.205627** 的 `cloudmusic.dll`（ImageBase 固定加载时）。

| 目标 | 偏移 / RVA | 说明 |
|---|---|---|
| `WinRTUtilsSMTCCreate` 字符串 | 文件偏移 `0x1db1568` | cloudmusic.dll 动态加载 winrt_utils |
| `curl_easy_setopt` IAT 槽 | RVA `0x19f29d8` | hook 写入点 |
| `CURLOPT_URL` | `10002` (0x2712) | 拦截的选项值 |
| `SMTCWrapper` 设置封面方法区 | RVA `0x1b9820`（约） | 含 `SMTC thumbnail=` 日志引用 |
| SMTC 缩略图 URL 特征 | `?imageView=&thumbnail=162y162&type=jpg` | 尺寸改写目标 |
| UI 缩略图 URL 特征 | `?imageView=&thumbnail=...&type=webp` | 必须放行 |
| `winrt_utils.dll` 导出 | `WinRTUtilsSMTCCreate @0x4880` / `Destroy @0x4910` | SMTC 桥 |

---

*文档生成时间：2026-11-30 · 项目目录 `netease-smtc-inject/`*
