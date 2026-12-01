# 网易云音乐 SMTC 高清封面改造 · 技术文档

> 解决网易云音乐 SMTC（系统媒体控制）封面约 162px 低清、在壁纸软件 / 锁屏 / 通知中心放大后模糊的问题。
> 方法：**DLL 劫持（msimg32.dll）+ IAT Hook libcurl**，改写封面下载 URL 的尺寸参数。
> 适用版本：网易云音乐 PC 端 **3.1.43.205627**（CEF / Chromium 架构，自带 SMTC）。旧版客户端无自带 SMTC，不存在本文所述的下载路径，不适用。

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

**根因**：网易云 3.x 的 SMTC 不是 Chromium 自带的，而是自己实现的；模糊的原因是网易云给 SMTC 推的封面本身就是缩小过的缩略图（日志中为 162×162，部分场景 135×135），而非高清原图。详见下一章。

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

```text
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

```text
[SMTCWrapper] SMTC thumbnail=
[SMTCWrapper] Failed to set thumbnail ret=
```

### 2.4 内存扫描：高清原图在进程内存里

写了一个跨进程内存扫描器（`scanner/`，Rust），枚举 `cloudmusic.exe` 进程的已提交内存页，用 `ReadProcessMemory` 抓取所有 `music.126.net` URL。结论：

1. **高清原图 URL（无参数）在内存里**，下载实测 **1600×1600、1970×1970、2500×2500**（后续抽查发现尺寸逐首不同，见 5.2）。
2. 同一封面在内存里有多种尺寸变体，其中 **`?imageView=&thumbnail=162y162&type=jpg`** 对应 SMTC 专用缩略图。

### 2.5 尺寸参数规律

对同一封面 hash 分别下载带参数与不带参数的 URL：

| URL | 字节 | 尺寸 | 用途 |
|---|---|---|---|
| `...jpg?imageView=&thumbnail=162y162&type=jpg&rotate=0&tostatic=0` | 10 815 | **162×162** | SMTC 缩略图（模糊根因） |
| `...jpg`（无参数） | 1 091 318 | **2500×2500** | 高清原图 |

> 字节数随封面内容变化：同一 162 档，另一首实测 6 210 字节（见 5.2）。比较尺寸时应以像素为准。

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

```text
AlphaBlend / DllInitialize / GradientFill / TransparentBlt / vSetDdrawflag
```

转发用 `LoadLibraryW("C:\\Windows\\System32\\msimg32.dll")`（完整路径避免递归加载自己）+ `GetProcAddress`。

### 3.2 IAT Hook `curl_easy_setopt`

**为何用 IAT Hook 而非 inline hook**：网易云 149 处 `curl_easy_setopt` 调用都走 `cloudmusic.dll` 导入表的**同一个 IAT 槽**，改这一个槽即可全局拦截，比 patch 函数头简单。

**槽位怎么找（v1.0.10 起改为运行时解析）**：早期版本把这个槽的 RVA 写死成 `0x19f29d8`，那是 3.1.43.205627 的值。3.1.44 的 `.text` 增长了 `0xC000`，槽位后移到 `0x19e69d8`，写死的偏移就落到了 `.rdata` 的一个数据指针上——hook 没挂上，还把那块只读数据改坏了，日志却照样打印「已 hook」。

现在改为启动时解析 `cloudmusic.dll` 的内存 PE 头：DOS → `e_lfanew` → 可选头 → 数据目录项 1（导入表）→ 逐个 `IMAGE_IMPORT_DESCRIPTOR` 比对 DLL 名（`libcurl.dll`），再遍历 `OriginalFirstThunk` / `FirstThunk` 找 `curl_easy_setopt`，槽地址 = `模块基址 + FirstThunk + 序号 × 8`。装好后再用 `GetProcAddress(libcurl.dll, "curl_easy_setopt")` 和槽里的值比对一次，把结果写进日志：

```
[curl] hook 已安装并校验: 槽 RVA 0x19e69d8，原函数 libcurl.dll+0xeb65 (0x7ffa…eb65) -> hook 0x7ffa…1bc0
```

定位不到（该版本不再静态导入 curl）时会明确写 `未找到 curl_easy_setopt 导入 —— 该版本不走 libcurl，补丁对它无效`，不再假装成功。

**hook 签名对齐**：`curl_easy_setopt` 虽是 C 变参函数，但恒为 3 个参数 `(curl, option, value)`；x64 调用约定下 `value` 固定在 `r8` 寄存器，所以 hook 函数签名可精确对齐：

```rust
const CURLOPT_URL: i32 = 10002;              // CURLOPT_URL 选项值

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

安装流程：等 `cloudmusic.dll` 加载 → 解析导入表定位槽 → `VirtualProtect` 改可写 → 写入 hook 地址 → 恢复保护 → 用 `GetProcAddress` 校验并记日志。

### 3.3 尺寸改写：只处理 SMTC 的小缩略图

```rust
/// SMTC 缩略图的最大边长。网易云 SMTC 用 135/162，界面用 512/720。
const SMTC_MAX_THUMB_EDGE: u32 = 256;

fn rewrite_cover_url(url: &str, target: u32) -> Option<String> {
    if !url.contains("music.126.net") { return None; }
    let qpos = url.find('?')?;
    let base = &url[..qpos];
    let query = &url[qpos + 1..];
    if !query.contains("type=jpg") { return None; }        // webp 是界面用图，放行
    if query.contains("enlarge=1") { return None; }        // 界面中等图，放行
    let edge = parse_thumbnail_edge(query)?;               // 解析 thumbnail=WxH 的长边
    if edge > SMTC_MAX_THUMB_EDGE { return None; }         // 512/720 等中等图，放行
    if target == 0 {
        return Some(base.to_string());                     // 原图模式：去掉全部参数
    }
    // 指定尺寸模式：只替换 thumbnail 的值，保留其余参数
    let mut out = String::with_capacity(url.len());
    for part in query.split('&') {
        if part.starts_with("thumbnail=") {
            out.push_str(&format!("thumbnail={target}y{target}"));
        } else {
            out.push_str(part);
        }
        out.push('&');
    }
    out.pop();
    Some(format!("{base}?{out}"))
}
```

**命中条件（三条同时满足）**：

| 条件 | 作用 |
|---|---|
| 域名含 `music.126.net` | 只处理网易云 CDN |
| 查询串含 `type=jpg` | SMTC 用 jpg；界面用 webp（见下） |
| `thumbnail` 长边 ≤ 256 且不含 `enlarge=1` | 区分 SMTC 小图与界面中图（见下） |

**为什么要卡尺寸**：同一首歌，网易云会按用途请求多种尺寸。

| 场景 | URL 特征 | 尺寸 |
|---|---|---|
| SMTC（锁屏 / 通知中心 / 壁纸软件） | `?imageView=&thumbnail=162y162&type=jpg&rotate=0&tostatic=0` | 135 / 162 |
| 播放界面、列表页 | `?xnos=1&imageView&enlarge=1&type=jpg&quality=95&thumbnail=512y512` | 512 / 720 |

界面请求的是 512 / 720 的中等图。这类图换成原图后，CEF 要把它从 3000 降到 500 左右，边缘出现锯齿、色块发脏，反而比原来的缩略图更糊。因此缩略图长边超过 256 的请求一律放行，日志里记为「界面封面放行」：

```text
[curl] 界面封面放行（未改写）: ...?xnos=1&imageView&enlarge=1&type=jpg&quality=95&thumbnail=512y512
```

**两种模式**：
- `target == 0`（原图）：去掉 `?` 后全部参数，拿到封面原始尺寸（逐首不同，随歌曲而定，见 5.2 的两组抽样）。
- `target > 0`（指定边长）：把 `thumbnail=WxH` 的值替换为 `thumbnail=target x target`（如 `1600y1600`）。用于锁屏/音量条等小画幅场景，把缩放交给 CDN，避免本地对大图缩放产生锯齿（这一点属推断，未做像素级对比）。档位不会超过原图尺寸，超过时 CDN 返回原图，见 5.2。

**分辨率档位**：由 GUI 工具写入配置文件 `%LOCALAPPDATA%\ncm-smtc-config.txt`（内容为边长数字，`0` 表示原图）。档位为 `0`（原图）/ `2000` / `1600` / `1080` / `800`。DLL 启动时读取；文件不存在或解析失败时回退到 `0`（原图）。

**为何区分 jpg / webp**：
- 前端 UI 显示封面用 **`type=webp`** 缩略图；
- SMTC 用 **`type=jpg`** 缩略图（`thumbnail=162y162&type=jpg`）。

初版把所有封面 URL 都去参，导致 UI 的 webp 请求被改成 jpg 原图 → 前端封面渲染异常 → 网易云**静默退出**。修复后只改写 `type=jpg`，UI 无可见变化。

### 3.4 缩略图比歌名晚到

补丁只改 URL，不碰 SMTC 会话。用 `GlobalSystemMediaTransportControlsSessionManager` 每 100ms 采样，实测切歌时缩略图总是晚于歌名：

| 档位 | 缩略图 | 歌名 → 封面 |
|---|---|---|
| 原生 162px | ~5 KB | 中位 157 ms（41–864） |
| 1080 | ~148 KB | 中位 485 ms（52–906） |
| 2000 | ~280 KB | 中位 630 ms（213–1048） |

原因是网易云在切歌瞬间会先把缩略图清空，下载与解码完成后再写入新图。只读一次缩略图的消费端可能落在这段窗口里，表现为封面停留在上一首，直到重新装载壁纸。

这段窗口在原生状态（162px）下同样存在，最长一次采样到 864 ms，所以该现象并非注入引入；补丁只是把缩略图换成了更大的图，窗口随之变长。

对应的两个处理：

1. 默认档取 1080（约 100–150 KB），把窗口压到 400 ms 级；
2. 改写封面 URL 后约 2.5 秒，读出当前缩略图字节、包成新的流，`SetThumbnail` + `Update()` 再提交一次。原样 `Update()` 不产生变化事件，必须换新流。日志对应 `[nudge] 已带上当前封面（N 字节）重新提交`。

---

## 4. 编译与部署

### 4.1 编译工具链

本机无 MSVC / Windows SDK，改用 Rust **`x86_64-pc-windows-gnu`** target（自带 MinGW 链接器）：

```bash
rustup toolchain install stable-x86_64-pc-windows-gnu
cargo build --release -p hijack
# 产物：target/x86_64-pc-windows-gnu/release/msimg32.dll
```

### 4.2 打包（图标与版本资源）

本机没有 `windres`，也没有 Windows SDK 的 `rc.exe`，`winres` / `embed-resource` 这类 build script 都跑不起来。图标和版本信息改用 `scripts/embed_resources.py` 直接按 PE 规范追加一个 `.rsrc` 节：

```bash
# 补丁 DLL：只写版本信息
python scripts/embed_resources.py target/x86_64-pc-windows-gnu/release/msimg32.dll - 1.0.9
cp target/x86_64-pc-windows-gnu/release/msimg32.dll tool/assets/

# 工具 exe：写图标（多尺寸 ICO）+ 版本信息
cargo build --release -p ncm-smtc-tool
python scripts/embed_resources.py target/x86_64-pc-windows-gnu/release/ncm-smtc-tool.exe tool/assets/icon.ico 1.0.9
```

写入的资源：

| 类型 | 内容 |
|---|---|
| `RT_ICON` / `RT_GROUP_ICON`（ID 1） | 16 / 20 / 24 / 32 / 40 / 48 / 64 / 128 / 256 九档图标，窗口通过 `LoadIconW(hInstance, MAKEINTRESOURCE(1))` 取用 |
| `RT_VERSION` | 文件版本、产品名称、原始文件名、MIT 许可 |

注意脚本只接受还没有 `.rsrc` 节的 exe，每次都要先重新编译再跑，重复执行会直接报错退出。

### 4.3 部署

以本机安装路径 `D:\CloudMusic` 为例：

```bash
# 备份旧 DLL（如有）
cp /d/CloudMusic/msimg32.dll /d/CloudMusic/msimg32.dll.bak
# 部署新 DLL
cp target/x86_64-pc-windows-gnu/release/msimg32.dll /d/CloudMusic/msimg32.dll
# 重启网易云即可生效
```

**卸载**：删除 `D:\CloudMusic\msimg32.dll` 即可，网易云恢复原状。

### 4.4 验证

日志文件 `%LOCALAPPDATA%\ncm-smtc-inject.log`（追加写，每次封面请求留一行）。启动时第一行带构建标记（当前为 `v1.0.9-repush`），用来确认进程里跑的到底是哪一版补丁：

```text
[curl] 已 hook curl_easy_setopt: 0x7ff8... -> 0x7ff8...
hijack worker 已启动（构建 v1.0.9-repush，curl 改 URL 方案，封面尺寸 = 原图）
[curl] 封面 URL 改写(target=0): .../xxx.jpg?imageView=&thumbnail=162y162&type=jpg&rotate=0&tostatic=0 -> .../xxx.jpg
[curl] 界面封面放行（未改写）: .../xxx.jpg?xnos=1&imageView&enlarge=1&type=jpg&quality=95&thumbnail=512y512
```

原图档：SMTC 的 162 被改成无参请求；界面那几条 512 只留"放行"记录，URL 不变。

指定档位（如 1600）：

```text
hijack worker 已启动（构建 v1.0.9-repush，curl 改 URL 方案，封面尺寸 = 1600x1600）
[curl] 封面 URL 改写(target=1600): ...thumbnail=162y162&type=jpg... -> ...thumbnail=1600y1600&type=jpg...
```

> 构建标记的意义：日志里没有这一行，说明进程加载的不是当前这版补丁，先重新注入，再做截图对比。

图形工具同样做了版本校验：标题栏带版本号；目录里的补丁与本版内嵌的不一致时，状态栏提示需重新注入。

exe 与 DLL 都写入了 `RT_VERSION` 资源，右键属性里的「文件版本」「产品名称」与构建标记一致；DLL 可以直接在网易云目录里右键看属性，不必打开工具。

---

## 5. 效果

### 5.1 改造前后

| 指标 | 改造前 | 改造后 |
|---|---|---|
| 系统拿到的封面尺寸 | 135×135 / 162×162（两种缩略图参数） | 原图，或按所选档位（800 / 1080 / 1600 / 2000） |
| 封面来源 | 带 `thumbnail` 参数向 CDN 请求，由 CDN 缩放 | 去掉参数取 CDN 原图；指定档位时仍由 CDN 缩放 |
| 附加依赖 | — | 无（进程内改写） |
| 生效方式 | — | DLL 劫持，随网易云启动自动加载 |

### 5.2 实测数据

两张封面，2026-11-30 直接请求 CDN，用 Pillow 读 JPEG 头：

| 封面原图 | 请求参数 | 返回尺寸 | 字节 |
|---|---|---|---|
| 1080×1080 | `thumbnail=135y135&type=jpg` | 135×135 | 4 540 |
| 1080×1080 | `thumbnail=162y162&type=jpg` | 162×162 | 6 210 |
| 1080×1080 | `thumbnail=800y800&type=jpg` | 800×800 | 117 588 |
| 1080×1080 | `thumbnail=1080y1080&type=jpg` | 1080×1080 | 236 564 |
| 1080×1080 | `thumbnail=1600y1600&type=jpg` | 1080×1080 | 236 564 |
| 1080×1080 | `thumbnail=2000y2000&type=jpg` | 1080×1080 | 236 564 |
| 1080×1080 | 无参数 | 1080×1080 | 1 967 174 |
| 3000×3000 | `thumbnail=800y800&type=jpg` | 800×800 | 57 819 |
| 3000×3000 | `thumbnail=1600y1600&type=jpg` | 1600×1600 | 220 631 |
| 3000×3000 | `thumbnail=2000y2000&type=jpg` | 2000×2000 | 323 025 |
| 3000×3000 | 无参数 | 3000×3000 | 596 260 |

样本 A：`p3.music.126.net/ByN49gGapbPrQB1Q1LRfuA==/109951168881569884.jpg`
样本 B：`p3.music.126.net/zXBtA60nRQkUyvqYBJocRg==/109951164431882529.jpg`

三点结论：

1. **档位生效，但只降不升**。原图 3000 时，800 / 1600 / 2000 各自按请求返回；原图小于档位时直接返回原图（1080 请求 1600 / 2000 仍是 1080；另测一张 1400 请求 1600 仍是 1400），不会放大。
2. **参数档会被 CDN 重新压缩**。同为 1080×1080，原图 1.9 MB，参数档 236 KB。画质差异未用 SSIM / PSNR 量化，只能确认编码不同。
3. **尺寸稳定、字节不稳**。162 档在两首封面上测到 6 210 与 10 815 字节；原图尺寸逐首不同，视歌曲而定。

### 5.3 验证方式

1. **日志**：`%LOCALAPPDATA%\ncm-smtc-inject.log` 每次改写留一行，可确认改写覆盖 135 / 162 两种缩略图参数；
2. **直接下载**：把改写前后的 URL 各拉一遍，读 JPEG 尺寸与字节数（即 5.2 表）；
3. **目视对比**：Wallpaper Engine 壁纸「麻匪 音频识别 悬浮窗 Media Player」（3840×2160）下放大观看；
4. **系统侧**：`Win + A` 快速设置里的播放卡片，确认 SMTC 正常、封面清晰。

### 5.4 未验证的部分

- 系统与壁纸软件可能再对封面缩放一次，最终显示尺寸取决于读取方，本文只保证网易云交出的图片；
- 档位只在部分封面上抽样验证；原图尺寸逐首不同，档位高于原图时一律封顶；
- 以上结论仅对 3.1.43.205627 成立。

---

## 6. 局限与后续方向

1. **版本适配**：IAT 槽位不再写死，启动时按 `libcurl!curl_easy_setopt` 的名字在导入表里定位，客户端小版本更新（如 3.1.44）自动适配；只有当某版本彻底不再静态导入 curl 时才需要另找作用点（日志会写明「未找到 curl_easy_setopt」）。
2. **更精确的拦截点**：当前实现只拦截 `music.126.net` 上 `type=jpg`、缩略图长边 ≤ 256 且不带 `enlarge=1` 的封面请求（即 SMTC 那一路）；如需彻底摆脱 URL 特征判断，可进一步 hook `SMTCWrapper` 设置封面的具体调用点（位于 `0x1b9820` 附近）。
3. **兜底逻辑**：SMTC 会话复用 + 文件监视（`maintain_cover`）仍在代码中，作为 hook 失效时的降级路径，但只在 `%LOCALAPPDATA%\ncm-smtc-cover.jpg` 是 5 分钟内新写入时才启用。判断条件是文件在 5 分钟内被写过；否则宁可不动，也不用上一次留下的旧封面覆盖当前歌曲（那会表现为锁屏显示上一首的图）。日常使用中该路径实际上是关闭的。

---

## 7. 附录：关键偏移速查表

> 均基于网易云音乐 **3.1.43.205627** 的 `cloudmusic.dll`（ImageBase 固定加载时）；IAT 槽一行额外标注了 3.1.44.205670 的值，仅供核对——代码里是按名字解析的，不写死。

| 目标 | 偏移 / RVA | 说明 |
|---|---|---|
| `WinRTUtilsSMTCCreate` 字符串 | 文件偏移 `0x1db1568` | cloudmusic.dll 动态加载 winrt_utils |
| `curl_easy_setopt` IAT 槽 | 3.1.43：`0x19f29d8` / 3.1.44：`0x19e69d8`（运行时解析） | hook 写入点 |
| `CURLOPT_URL` | `10002` (0x2712) | 拦截的选项值 |
| `SMTCWrapper` 设置封面方法区 | RVA `0x1b9820`（约） | 含 `SMTC thumbnail=` 日志引用 |
| SMTC 缩略图 URL 特征 | `?thumbnail=162y162&type=jpg`（3.1.44 实测下发 `108y108`） | 尺寸改写目标 |
| UI 缩略图 URL 特征 | `?imageView=&thumbnail=...&type=webp` | 必须放行 |
| `winrt_utils.dll` 导出 | `WinRTUtilsSMTCCreate @0x4880` / `Destroy @0x4910` | SMTC 桥 |

---

*文档生成时间：2026-11-30 · 项目目录 `netease-smtc-inject/`*
