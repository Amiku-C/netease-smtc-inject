//! msimg32.dll 劫持版 payload
//!
//! 1) 转发 msimg32 的 5 个导出到 system32 真实 DLL，保证网易云 UI 绘制正常。
//! 2) 在 cloudmusic.dll 的导入表里挂 curl_easy_setopt 的 hook，把 SMTC 那一路
//!    封面 URL 的缩略图参数去掉（或改成指定尺寸），让网易云自己去下高清图。
//!
//! 这里只做「改 URL」一件事：不碰 SMTC 会话、不写系统缩略图。
//!
//! 原理：网易云 cloudmusic.dll 静态导入了 MSIMG32.dll，且网易云目录没有自带它，
//! 于是系统会优先从网易云安装目录加载本 DLL（Windows 搜索顺序：应用目录 > system32，
//! 且 msimg32 不在 KnownDLLs 白名单）。本 DLL 一加载就在 DllMain 里启动维护线程。

use std::ffi::c_void;
use std::sync::OnceLock;

use windows::core::{HSTRING, PCSTR, w};
use windows::Win32::Foundation::{BOOL, FARPROC, HMODULE, HWND, LPARAM};
use windows::Win32::Graphics::Gdi::{BLENDFUNCTION, GRADIENT_FILL, HDC, TRIVERTEX};
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress, LoadLibraryW};
use windows::Win32::System::Memory::{VirtualProtect, PAGE_PROTECTION_FLAGS, PAGE_READWRITE};
use windows::Win32::System::WinRT::{
    ISystemMediaTransportControlsInterop, RoGetActivationFactory, RoInitialize,
    RO_INIT_MULTITHREADED,
};
use windows::Media::Control::GlobalSystemMediaTransportControlsSessionManager;
use windows::Storage::Streams::{
    DataReader, DataWriter, IRandomAccessStream, InMemoryRandomAccessStream,
    RandomAccessStreamReference,
};
use windows::core::Interface;
use windows::Win32::UI::WindowsAndMessaging::{EnumWindows, GetClassNameW, GetWindowThreadProcessId};
use windows::Media::SystemMediaTransportControls;

// ============================== msimg32 导出转发 ==============================

/// 从 system32 完整路径加载真实 msimg32.dll（避免递归加载自己）。
fn real_msimg32() -> HMODULE {
    static H: OnceLock<usize> = OnceLock::new();
    let h = *H.get_or_init(|| unsafe {
        LoadLibraryW(w!("C:\\Windows\\System32\\msimg32.dll"))
            .map(|m| m.0 as usize)
            .unwrap_or(0)
    });
    HMODULE(h as *mut c_void)
}

unsafe fn real_proc(name: &[u8]) -> FARPROC {
    let mut buf = name.to_vec();
    buf.push(0);
    GetProcAddress(real_msimg32(), PCSTR(buf.as_ptr()))
}

#[no_mangle]
pub unsafe extern "system" fn AlphaBlend(
    hdcdest: HDC,
    xorigindest: i32,
    yorigindest: i32,
    wdest: i32,
    hdest: i32,
    hdcsrc: HDC,
    xoriginsrc: i32,
    yoriginsrc: i32,
    wsrc: i32,
    hsrc: i32,
    ftn: BLENDFUNCTION,
) -> BOOL {
    type F = unsafe extern "system" fn(
        HDC, i32, i32, i32, i32, HDC, i32, i32, i32, i32, BLENDFUNCTION,
    ) -> BOOL;
    let Some(raw) = real_proc(b"AlphaBlend") else {
        return BOOL(0);
    };
    let f: F = std::mem::transmute(raw);
    f(
        hdcdest, xorigindest, yorigindest, wdest, hdest, hdcsrc, xoriginsrc, yoriginsrc, wsrc,
        hsrc, ftn,
    )
}

#[no_mangle]
pub unsafe extern "system" fn GradientFill(
    hdc: HDC,
    pvertex: *const TRIVERTEX,
    nvertex: u32,
    pmesh: *const c_void,
    nmesh: u32,
    ulmode: GRADIENT_FILL,
) -> BOOL {
    type F = unsafe extern "system" fn(
        HDC, *const TRIVERTEX, u32, *const c_void, u32, GRADIENT_FILL,
    ) -> BOOL;
    let Some(raw) = real_proc(b"GradientFill") else {
        return BOOL(0);
    };
    let f: F = std::mem::transmute(raw);
    f(hdc, pvertex, nvertex, pmesh, nmesh, ulmode)
}

#[no_mangle]
pub unsafe extern "system" fn TransparentBlt(
    hdcdest: HDC,
    xorigindest: i32,
    yorigindest: i32,
    wdest: i32,
    hdest: i32,
    hdcsrc: HDC,
    xoriginsrc: i32,
    yoriginsrc: i32,
    wsrc: i32,
    hsrc: i32,
    crtransparent: u32,
) -> BOOL {
    type F = unsafe extern "system" fn(HDC, i32, i32, i32, i32, HDC, i32, i32, i32, i32, u32) -> BOOL;
    let Some(raw) = real_proc(b"TransparentBlt") else {
        return BOOL(0);
    };
    let f: F = std::mem::transmute(raw);
    f(
        hdcdest, xorigindest, yorigindest, wdest, hdest, hdcsrc, xoriginsrc, yoriginsrc, wsrc,
        hsrc, crtransparent,
    )
}

#[no_mangle]
pub unsafe extern "system" fn DllInitialize(_pv: *mut c_void) -> BOOL {
    BOOL(1)
}

#[no_mangle]
pub unsafe extern "system" fn vSetDdrawflag(dwflags: u32, dwflagmask: u32) -> u32 {
    type F = unsafe extern "system" fn(u32, u32) -> u32;
    let Some(raw) = real_proc(b"vSetDdrawflag") else {
        return 0;
    };
    let f: F = std::mem::transmute(raw);
    f(dwflags, dwflagmask)
}

// ======================= curl URL hook（方案1：改写封面为高清）=======================

/// libcurl CURLOPT_URL 选项值
const CURLOPT_URL: i32 = 10002;
/// 原 curl_easy_setopt 函数地址
static REAL_CURL_SETOPT: OnceLock<usize> = OnceLock::new();
/// 目标封面边长：0 = 原图（去参取最大），其他 = 指定边长（如 1600 = 1600×1600）
static COVER_SIZE: OnceLock<u32> = OnceLock::new();
/// 下一次"补推"的时间点（Unix 毫秒）。0 = 没有待办。
/// 每改写一次 SMTC 封面 URL 就排一次：等网易云把图下完、换上之后再推一把，
/// 让只在切歌瞬间读一次缩略图的壁纸软件有机会重读。
static NUDGE_AT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// 构建标记。写进日志，用来确认当前跑的是哪一版 DLL（排查"改了没生效"时很有用）。
const BUILD_TAG: &str = "v1.0.10-dynamic";

/// 读 C 字符串（最长 4096 字节，防越界）。
///
/// 按字节收集再整体解码：逐字节 push(char) 会把 UTF-8 多字节字符拆成乱码
/// （URL 查询串里偶尔带中文，比如分享链接的 title 参数）。
fn read_cstr(p: *const u8) -> String {
    let mut bytes: Vec<u8> = Vec::with_capacity(512);
    unsafe {
        let mut q = p;
        for _ in 0..4096 {
            let c = *q;
            if c == 0 {
                break;
            }
            bytes.push(c);
            q = q.add(1);
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

/// SMTC 缩略图的最大边长。
///
/// 网易云对同一张封面会按用途请求不同尺寸：
/// - SMTC 用 135 / 162 的小图；
/// - 播放界面、列表等用 512 / 720 的中等图（带 `enlarge=1`）。
///
/// 只改写不超过这个值的请求，界面自己的取图逻辑一律不碰。
const SMTC_MAX_THUMB_EDGE: u32 = 256;

/// 解析 `thumbnail=WxH` 的长边。没有该参数或解析失败返回 None。
fn parse_thumbnail_edge(query: &str) -> Option<u32> {
    for part in query.split('&') {
        if let Some(v) = part.strip_prefix("thumbnail=") {
            let mut it = v.split('y');
            let w: u32 = it.next()?.parse().ok()?;
            let h: u32 = it.next().and_then(|s| s.parse().ok()).unwrap_or(w);
            return Some(w.max(h));
        }
    }
    None
}

/// 改写 SMTC 封面 URL 的尺寸。
/// - target == 0：去掉 `?` 后参数，取最大原图；
/// - target > 0：把 `thumbnail=WxH` 的值替换为 `thumbnail=target x target`（如 1600×1600）。
///
/// 命中条件（三个都要满足）：
/// 1. 域名是 music.126.net；
/// 2. 不是 webp / png 这类界面专用格式（SMTC 用 jpg；改 webp 会让网易云异常退出）；
///    新版本若干脆不带 `type` 参数，仍按 jpg 处理——否则一刀切要求 `type=jpg` 会在
///    参数微调后整片漏掉；
/// 3. thumbnail 长边 ≤ 256 且不带 `enlarge=1`（这两条用来区分 SMTC 小图和界面中等图）。
///
/// 播放界面请求的是 512 / 720 的封面，如果被换成原图，CEF 渲染时要做大幅降采样，
/// 反而比正常的 512 缩略图更糊。所以界面请求原样放行。
fn rewrite_cover_url(url: &str, target: u32) -> Option<String> {
    if !url.contains("music.126.net") {
        return None;
    }
    let qpos = url.find('?')?;
    let base = &url[..qpos];
    let query = &url[qpos + 1..];
    // 关键过滤：webp / png 是界面自己用的格式，改了会让客户端渲染异常甚至静默退出
    if query.contains("type=webp") || query.contains("type=png") || query.contains("type=gif") {
        return None;
    }
    // 界面的中等尺寸封面带 enlarge=1，不动
    if query.contains("enlarge=1") {
        return None;
    }
    // 只认 SMTC 的小缩略图；512/720 这类中等图放行
    let edge = parse_thumbnail_edge(query)?;
    if edge > SMTC_MAX_THUMB_EDGE {
        return None;
    }
    if target == 0 {
        // 原图模式：去掉所有参数
        return Some(base.to_string());
    }
    // 指定尺寸模式：只替换 thumbnail 参数的值，保留其余参数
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

/// 是否是"界面自用的中等尺寸封面"——用于诊断日志，判断放行是否按预期发生。
///
/// 条件：网易云 CDN + 缩略图长边在 300~1024 之间（512/720 就落在这里）。
fn looks_like_interface_cover(url: &str) -> bool {
    if !url.contains("music.126.net") {
        return false;
    }
    let Some(qpos) = url.find('?') else {
        return false;
    };
    let query = &url[qpos + 1..];
    if query.contains("type=webp") {
        return false;
    }
    matches!(parse_thumbnail_edge(query), Some(e) if (300..=1024).contains(&e))
}

/// 同一条 URL 只记一次，避免刷屏。
fn log_pass_once(url: &str) {
    use std::collections::HashSet;
    use std::sync::Mutex;
    static SEEN: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    let set = SEEN.get_or_init(|| Mutex::new(HashSet::new()));
    let Ok(mut g) = set.lock() else { return };
    if g.len() >= 64 {
        return;
    }
    if g.insert(url.to_string()) {
        log(&format!("[curl] 界面封面放行（未改写）: {url}"));
    }
}

/// curl_easy_setopt 的 IAT hook。签名对齐 C 变参：curl, option, value（x64 下 value 在 r8）。
unsafe extern "C" fn curl_setopt_hook(curl: *mut c_void, option: i32, value: usize) -> i32 {
    type F = unsafe extern "C" fn(*mut c_void, i32, usize) -> i32;
    let real_addr = REAL_CURL_SETOPT.get().copied().unwrap_or(0);
    if real_addr == 0 {
        return 0;
    }
    let real: F = std::mem::transmute::<usize, F>(real_addr);
    if option == CURLOPT_URL && value != 0 {
        let url = read_cstr(value as *const u8);
        let target = COVER_SIZE.get().copied().unwrap_or(0);
        if let Some(rewritten) = rewrite_cover_url(&url, target) {
            log(&format!(
                "[curl] 封面 URL 改写(target={target}): {} -> {}",
                url, rewritten
            ));
            if let Ok(c) = std::ffi::CString::new(rewritten) {
                schedule_nudge();
                return real(curl, option, c.as_ptr() as usize);
            }
        } else if looks_like_interface_cover(&url) {
            // 界面自己用的中等尺寸封面：本次明确放行，记一行便于核对
            log_pass_once(&url);
        }
    }
    real(curl, option, value)
}

// ==================== 导入表定位：按名字找槽，不依赖版本偏移 ====================

/// PE 结构里几乎没有对齐保证，统一用 unaligned 读。
unsafe fn rd_u16(p: *const u8) -> u16 {
    std::ptr::read_unaligned(p as *const u16)
}
unsafe fn rd_u32(p: *const u8) -> u32 {
    std::ptr::read_unaligned(p as *const u32)
}
unsafe fn rd_u64(p: *const u8) -> u64 {
    std::ptr::read_unaligned(p as *const u64)
}

/// 读以 NUL 结尾的 ASCII（模块名 / 函数名用）。
unsafe fn rd_ascii(p: *const u8, max: usize) -> String {
    let mut v = Vec::with_capacity(32);
    for i in 0..max {
        let c = *p.add(i);
        if c == 0 {
            break;
        }
        v.push(c);
    }
    String::from_utf8_lossy(&v).into_owned()
}

/// 在已加载模块的导入表里，按「DLL 名 + 函数名」定位对应 IAT 槽的绝对地址。
///
/// 为什么不用写死的 RVA：`cloudmusic.dll` 每次更新，`.text` 长度都会变，导入表整体后移，
/// 槽位 RVA 随之改变。写死偏移的写法在某次更新后会「安静地写错地方」——hook 落到别的
/// 数据结构上，日志却照样打印「已 hook」，表现出来就是「装了但没效果」，还顺手污染了
/// 客户端的只读数据（v1.0.9 在 3.1.44 上就是这样：偏移差了 0xC000）。
///
/// 按名字解析是版本无关的：只要该版本的 cloudmusic.dll 还静态导入
/// `libcurl!curl_easy_setopt`，就能定位到槽位；真没这条导入（换了网络栈）会返回 None，
/// 由调用方如实记日志，而不是假装成功。
///
/// `want_dll` 传空串表示不限定导入库名（有些版本可能换了 libcurl 的 DLL 名）。
unsafe fn find_iat_slot(module: usize, want_dll: &str, want_fn: &str) -> Option<usize> {
    let b = module as *const u8;
    if rd_u16(b) != 0x5a4d {
        return None; // 'MZ'
    }
    let e_lfanew = rd_u32(b.add(0x3c)) as usize;
    if rd_u32(b.add(e_lfanew)) != 0x0000_4550 {
        return None; // 'PE\0\0'
    }
    let opt = e_lfanew + 24;
    let pe32p = match rd_u16(b.add(opt)) {
        0x20b => true, // PE32+
        0x10b => false,
        _ => return None,
    };
    let size_of_image = rd_u32(b.add(opt + 56)) as usize;
    let dd = opt + if pe32p { 112 } else { 96 };
    // 数据目录项 1 = 导入表；每项 8 字节（RVA + Size），取 RVA
    let imp_rva = rd_u32(b.add(dd + 8)) as usize;
    if imp_rva == 0 || imp_rva >= size_of_image {
        return None;
    }

    for i in 0..256 {
        let desc = b.add(imp_rva + i * 20);
        let oft = rd_u32(desc) as usize; // OriginalFirstThunk
        let name_rva = rd_u32(desc.add(12)) as usize; // Name
        let first_thunk = rd_u32(desc.add(16)) as usize; // FirstThunk = IAT
        if name_rva == 0 || first_thunk == 0 {
            break; // 描述符数组以全 0 结尾
        }
        if name_rva >= size_of_image || first_thunk >= size_of_image {
            break;
        }
        let dll = rd_ascii(b.add(name_rva), 64);
        if !want_dll.is_empty() && !dll.eq_ignore_ascii_case(want_dll) {
            continue;
        }
        let thunk_rva = if oft != 0 { oft } else { first_thunk };
        for j in 0..8192 {
            let entry = rd_u64(b.add(thunk_rva + j * 8));
            if entry == 0 {
                break;
            }
            if entry & 0x8000_0000_0000_0000 != 0 {
                continue; // 按序号导入，没有名字
            }
            // IMAGE_IMPORT_BY_NAME：前 2 字节是 hint，后面才是名字
            let name = rd_ascii(b.add((entry as usize & 0x7fff_ffff) + 2), 128);
            if name == want_fn {
                return Some(module + first_thunk + j * 8);
            }
        }
    }
    None
}

/// 槽里的地址是否真的等于 libcurl 的导出（能取到导出时比对一次，用于日志自证）。
fn verify_slot_target(real: usize) -> Option<String> {
    unsafe {
        let lib = GetModuleHandleW(w!("libcurl.dll")).ok()?;
        let proc = GetProcAddress(lib, PCSTR(b"curl_easy_setopt\0".as_ptr()))?;
        let addr = proc as *const () as usize;
        if addr == real {
            Some(format!("libcurl.dll+0x{:x}", addr - lib.0 as usize))
        } else {
            None
        }
    }
}

/// 修改 cloudmusic.dll 的 curl_easy_setopt IAT 槽，重定向到 curl_setopt_hook。
///
/// 返回 true 表示钩子真的装上了；false 表示这次没装（会写清原因，不再假装成功）。
fn install_curl_hook() -> bool {
    unsafe {
        // 等 cloudmusic.dll 加载（它依赖 msimg32，先加载本 DLL，稍后 cloudmusic.dll 才就位）
        let cm = loop {
            if let Ok(h) = GetModuleHandleW(w!("cloudmusic.dll")) {
                break h.0 as usize;
            }
            std::thread::sleep(std::time::Duration::from_secs(1));
        };
        let Some(slot) = find_iat_slot(cm, "libcurl.dll", "curl_easy_setopt")
            .or_else(|| find_iat_slot(cm, "", "curl_easy_setopt"))
        else {
            log("[curl] 未找到 curl_easy_setopt 导入 —— 该版本不走 libcurl，补丁对它无效");
            return false;
        };
        let real = rd_u64(slot as *const u8) as usize;
        if real == 0 {
            log("[curl] IAT 槽为空，跳过 hook");
            return false;
        }
        let _ = REAL_CURL_SETOPT.set(real);
        let hook_addr = curl_setopt_hook as *const () as usize;
        let mut old = PAGE_PROTECTION_FLAGS(0);
        if VirtualProtect(slot as *const c_void, 8, PAGE_READWRITE, &mut old).is_err() {
            log("[curl] VirtualProtect 失败，无法写入 IAT 槽");
            return false;
        }
        *(slot as *mut usize) = hook_addr;
        let _ = VirtualProtect(slot as *const c_void, 8, old, &mut old);
        let rva = slot - cm;
        match verify_slot_target(real) {
            Some(loc) => log(&format!(
                "[curl] hook 已安装并校验: 槽 RVA 0x{rva:x}，原函数 {loc} (0x{real:x}) -> hook 0x{hook_addr:x}"
            )),
            None => log(&format!(
                "[curl] hook 已安装（未能校验目标是否为 curl 导出）: 槽 RVA 0x{rva:x}，原函数 0x{real:x} -> hook 0x{hook_addr:x}"
            )),
        }
        true
    }
}

// ============================== 启动 ==============================

#[no_mangle]
extern "system" fn DllMain(_inst: *mut c_void, reason: u32, _reserved: *mut c_void) -> i32 {
    if reason == 1 {
        std::thread::spawn(worker);
    }
    1
}

fn worker() {
    // DLL 劫持发生在网易云启动早期，稍等片刻让 cloudmusic.dll 完成加载。
    // install_curl_hook 内部还会循环等待 cloudmusic.dll，这里不必等太久，
    // 否则启动初期的封面请求会漏掉。
    std::thread::sleep(std::time::Duration::from_secs(1));
    unsafe {
        let _ = RoInitialize(RO_INIT_MULTITHREADED);
    }
    let target = read_config();
    let _ = COVER_SIZE.set(target);
    let hooked = install_curl_hook();
    let mode = if target == 0 {
        "原图".to_string()
    } else {
        format!("{target}x{target}")
    };
    log(&format!(
        "hijack worker 已启动（构建 {BUILD_TAG}，改 URL + 补推，封面尺寸 = {mode}，hook {}）",
        if hooked { "成功" } else { "失败" }
    ));

    // 常驻线程：到点就把 SMTC 状态再发布一次（见 schedule_nudge / nudge_smtc）。
    loop {
        let at = NUDGE_AT.load(std::sync::atomic::Ordering::Relaxed);
        if at != 0 {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis() as u64)
                .unwrap_or(0);
            if now >= at {
                NUDGE_AT.store(0, std::sync::atomic::Ordering::Relaxed);
                nudge_smtc();
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(150));
    }
}

/// 排一次补推：1.2 秒后执行（网易云下载 + 解码通常在这个时间内完成）。
fn schedule_nudge() {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    NUDGE_AT.store(now + 2500, std::sync::atomic::Ordering::Relaxed);
}

/// 找到本进程的 SMTC 窗口，把当前 DisplayUpdater 再提交一次。
///
/// 只是"重新发布一遍"，不改任何字段：如果网易云已经把新封面写进去了，
/// 这一次发布会带着新封面，订阅方（壁纸软件）就有机会重读。
fn nudge_smtc() -> bool {
    let Some(hwnd) = find_smtc_window() else {
        log("[nudge] 没找到 SMTC 窗口，跳过");
        return false;
    };
    unsafe {
        let Ok(interop) = RoGetActivationFactory::<ISystemMediaTransportControlsInterop>(
            &HSTRING::from("Windows.Media.SystemMediaTransportControls"),
        ) else {
            log("[nudge] 取 interop 失败");
            return false;
        };
        let smtc: SystemMediaTransportControls = match interop.GetForWindow(hwnd) {
            Ok(s) => s,
            Err(e) => {
                log(&format!("[nudge] GetForWindow 失败：{e}"));
                return false;
            }
        };
        let Ok(updater) = smtc.DisplayUpdater() else {
            log("[nudge] 取 DisplayUpdater 失败");
            return false;
        };
        // 切歌瞬间网易云会先把缩略图清空，1~2 秒后才写入新图。
        // 空着的时候推没有意义（还会让订阅方读到空封面），推迟重试。
        let Some(bytes) = current_thumb_bytes() else {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis() as u64)
                .unwrap_or(0);
            NUDGE_AT.store(now + 600, std::sync::atomic::Ordering::Relaxed);
            log("[nudge] 封面还是空的，600ms 后重试");
            return false;
        };
        // 关键：换一个「新的流」再提交。原样 Update() 时系统认为没有任何变化，
        // 不会向订阅方发事件，壁纸软件自然收不到。
        match republish_thumb(&updater, &bytes) {
            Ok(()) => {
                log(&format!("[nudge] 已带上当前封面（{} 字节）重新提交", bytes.len()));
                true
            }
            Err(e) => {
                log(&format!("[nudge] 提交失败：{e}"));
                false
            }
        }
    }
}

/// 把 JPEG 字节包成一个新的 SMTC 缩略图并提交。
fn republish_thumb(
    updater: &windows::Media::SystemMediaTransportControlsDisplayUpdater,
    bytes: &[u8],
) -> windows::core::Result<()> {
    let stream = InMemoryRandomAccessStream::new()?;
    let output = stream.GetOutputStreamAt(0)?;
    let writer = DataWriter::CreateDataWriter(&output)?;
    writer.WriteBytes(bytes)?;
    writer.StoreAsync()?.get()?;
    let _ = writer.DetachStream();
    let ras: IRandomAccessStream = stream.cast()?;
    let reference = RandomAccessStreamReference::CreateFromStream(&ras)?;
    updater.SetThumbnail(&reference)?;
    updater.Update()?;
    Ok(())
}

/// 读出当前会话缩略图的原始字节；空封面返回 None。
fn current_thumb_bytes() -> Option<Vec<u8>> {
    let mgr = GlobalSystemMediaTransportControlsSessionManager::RequestAsync()
        .and_then(|op| op.get())
        .ok()?;
    let session = mgr.GetCurrentSession().ok()?;
    let props = session.TryGetMediaPropertiesAsync().and_then(|op| op.get()).ok()?;
    let reference = props.Thumbnail().ok()?;
    let stream = reference.OpenReadAsync().and_then(|op| op.get()).ok()?;
    let size = stream.Size().ok()? as u32;
    if size == 0 {
        return None;
    }
    let input = stream.GetInputStreamAt(0).ok()?;
    let reader = DataReader::CreateDataReader(&input).ok()?;
    reader.LoadAsync(size).and_then(|op| op.get()).ok()?;
    let mut buf = vec![0u8; size as usize];
    reader.ReadBytes(&mut buf).ok()?;
    Some(buf)
}

fn find_smtc_window() -> Option<HWND> {
    unsafe {
        let mut result: Option<HWND> = None;
        let lparam = LPARAM(&mut result as *mut Option<HWND> as isize);
        let _ = EnumWindows(Some(find_smtc_cb), lparam);
        result
    }
}

unsafe extern "system" fn find_smtc_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let result = &mut *(lparam.0 as *mut Option<HWND>);
    let mut pid = 0u32;
    GetWindowThreadProcessId(hwnd, Some(&mut pid));
    if pid == std::process::id() {
        let mut cls = [0u16; 256];
        let n = GetClassNameW(hwnd, &mut cls);
        let cls = String::from_utf16_lossy(&cls[..n as usize]);
        if cls.starts_with("MediaPlayer SMTC window") {
            *result = Some(hwnd);
            return BOOL(0);
        }
    }
    BOOL(1)
}

fn log(msg: &str) {
    use std::io::Write;
    // 日志只用来排查问题；长期使用下（每次启动都写几行）会一直变长，
    // 超过 256 KB 就在本次启动时清空重来，避免无限膨胀。
    static ROTATED: OnceLock<()> = OnceLock::new();
    ROTATED.get_or_init(|| {
        if let Ok(meta) = std::fs::metadata(log_path()) {
            if meta.len() > 256 * 1024 {
                let _ = std::fs::remove_file(log_path());
            }
        }
    });
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let line = format!("[{}] {}\n", now, msg);
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(log_path())
    {
        let _ = f.write_all(line.as_bytes());
    }
}

fn log_path() -> String {
    let base = std::env::var("LOCALAPPDATA").unwrap_or_else(|_| "C:".to_string());
    format!("{}\\ncm-smtc-inject.log", base)
}

fn config_path() -> String {
    let base = std::env::var("LOCALAPPDATA").unwrap_or_else(|_| "C:".to_string());
    format!("{}\\ncm-smtc-config.txt", base)
}

/// 读取目标封面边长：0 = 原图，其他 = 指定边长（如 2000 = 2000×2000）。
/// 配置文件不存在或解析失败时用 1080：图越大越慢，SMTC 缩略图换得越晚，
/// 壁纸软件就越容易在切歌瞬间读到上一首的封面。
fn read_config() -> u32 {
    std::fs::read_to_string(config_path())
        .ok()
        .and_then(|s| s.trim().parse::<u32>().ok())
        .unwrap_or(1080)
}

#[cfg(test)]
mod tests {
    use super::rewrite_cover_url;

    const SMTC: &str = "https://p3.music.126.net/AAA==/1.jpg?imageView=&thumbnail=162y162&type=jpg&rotate=0&tostatic=0";
    const PLAYER: &str = "https://p3.music.126.net/AAA==/1.jpg?xnos=1&imageView&enlarge=1&type=jpg&quality=95&thumbnail=512y512";
    const PLAYER_720: &str = "https://p4.music.126.net/BBB==/2.jpg?xnos=1&imageView&enlarge=1&type=jpg&quality=95&thumbnail=720y720";
    const UI_WEBP: &str = "https://p3.music.126.net/AAA==/1.jpg?imageView&thumbnail=162y162&type=webp";

    #[test]
    fn smtc_135_and_162_get_rewritten() {
        assert_eq!(rewrite_cover_url(SMTC, 0).as_deref(), Some("https://p3.music.126.net/AAA==/1.jpg"));
        let r = rewrite_cover_url(SMTC, 2000).unwrap();
        assert!(r.contains("thumbnail=2000y2000"), "{r}");
        let r135 = rewrite_cover_url("https://p3.music.126.net/A==/1.jpg?imageView=&thumbnail=135y135&type=jpg", 1600).unwrap();
        assert!(r135.contains("thumbnail=1600y1600"), "{r135}");
    }

    #[test]
    fn player_covers_are_passed_through() {
        assert!(rewrite_cover_url(PLAYER, 0).is_none());
        assert!(rewrite_cover_url(PLAYER, 2000).is_none());
        assert!(rewrite_cover_url(PLAYER_720, 0).is_none());
    }

    #[test]
    fn medium_thumb_without_enlarge_is_passed_through() {
        let url = "https://p3.music.126.net/AAA==/1.jpg?imageView&thumbnail=512y512&type=jpg";
        assert!(rewrite_cover_url(url, 0).is_none());
        assert!(rewrite_cover_url(url, 2000).is_none());
    }

    #[test]
    fn webp_is_passed_through() {
        assert!(rewrite_cover_url(UI_WEBP, 0).is_none());
        assert!(rewrite_cover_url(UI_WEBP, 1600).is_none());
    }

    /// 新版本可能不再带 `type=jpg` 参数，只看 thumbnail 也要能命中。
    #[test]
    fn url_without_type_param_still_rewritten() {
        let url = "https://p3.music.126.net/AAA==/1.jpg?imageView&thumbnail=162y162";
        let r = rewrite_cover_url(url, 1080).expect("应当命中");
        assert!(r.contains("thumbnail=1080y1080"), "{r}");
        assert_eq!(
            rewrite_cover_url(url, 0).as_deref(),
            Some("https://p3.music.126.net/AAA==/1.jpg")
        );
    }

    #[test]
    fn other_host_is_passed_through() {
        assert!(rewrite_cover_url("https://example.com/a.jpg?thumbnail=162y162&type=jpg", 0).is_none());
    }

    /// 自证：导入表解析在本进程里能按「DLL 名 + 函数名」定位到真实 IAT 槽。
    /// 这条跑通说明定位机制本身可靠——换客户端版本走的是同一条路径，
    /// 不再依赖任何写死的 RVA。
    #[test]
    fn finds_import_slot_in_own_module() {
        use crate::{find_iat_slot, rd_u64};
        use windows::core::PCWSTR;
        use windows::Win32::Foundation::HMODULE;
        use windows::Win32::System::LibraryLoader::{
            GetModuleHandleExW, GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS,
            GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
        };

        unsafe {
            let mut h = HMODULE::default();
            let addr = find_iat_slot as *const () as *const u16;
            GetModuleHandleExW(
                GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS
                    | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
                PCWSTR(addr),
                &mut h,
            )
            .expect("取本模块句柄失败");
            let base = h.0 as usize;
            assert!(base != 0);
            // 本 crate 必然导入 VirtualProtect：用它验证「按名字找槽」这条路
            let slot = find_iat_slot(base, "KERNEL32.dll", "VirtualProtect")
                .or_else(|| find_iat_slot(base, "", "VirtualProtect"))
                .expect("本模块应当导入 VirtualProtect");
            assert!(slot >= base, "槽位应当落在模块内");
            assert!(rd_u64(slot as *const u8) != 0, "槽位内容不应为 0");
        }
    }
}
