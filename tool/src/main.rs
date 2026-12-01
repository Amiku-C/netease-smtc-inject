//! 网易云 SMTC 高清封面 · 一键注入/卸载工具（Windows 原生 GUI）
//!
//! 轻量安装器：启动自动定位网易云 → 显示状态 → 一键注入/卸载/重启。
//! 内嵌编译好的 msimg32.dll（DLL 劫持 + curl hook 高清封面），单 exe 即可使用。
#![windows_subsystem = "windows"]

use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicIsize, AtomicU32, Ordering};

use windows::core::{w, HSTRING, PCWSTR, PWSTR};
use windows::Win32::Foundation::{CloseHandle, HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CreateFontW, DeleteObject, GetStockObject, SetBkMode, COLOR_WINDOW, DEFAULT_CHARSET,
    CLIP_DEFAULT_PRECIS, CLEARTYPE_QUALITY, DEFAULT_PITCH, FF_DONTCARE, FW_NORMAL, HBRUSH, HDC,
    HGDIOBJ, OUT_TT_PRECIS, TRANSPARENT, WHITE_BRUSH,
};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Registry::{
    RegGetValueW, HKEY_LOCAL_MACHINE, REG_VALUE_TYPE, RRF_RT_REG_SZ,
};
use windows::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, TerminateProcess, PROCESS_NAME_FORMAT,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_TERMINATE,
};
use windows::Win32::UI::Controls::Dialogs::{
    GetOpenFileNameW, OPENFILENAMEW, OFN_FILEMUSTEXIST, OFN_HIDEREADONLY, OFN_PATHMUSTEXIST,
};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::HiDpi::{
    GetDpiForSystem, SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, FindWindowW, GetDlgItem, GetMessageW, GetWindowLongPtrW,
    GetWindowTextW, LoadCursorW, LoadIconW, MessageBoxW, MoveWindow, PostQuitMessage,
    RegisterClassW, SendMessageW, SetForegroundWindow, SetWindowLongPtrW, SetWindowPos,
    SetWindowTextW, ShowWindow,
    TranslateMessage, BS_PUSHBUTTON, CBN_SELCHANGE, CB_ADDSTRING, CB_GETCURSEL, CB_SETCURSEL,
    CBS_DROPDOWNLIST, CREATESTRUCTW, CS_HREDRAW, CS_VREDRAW, ES_AUTOHSCROLL, GWLP_USERDATA,
    HMENU, IDC_ARROW, IDI_APPLICATION, MB_ICONERROR, MB_ICONINFORMATION, MB_ICONWARNING, MB_OK, MB_OKCANCEL, IDOK,
    MESSAGEBOX_STYLE, MSG, SWP_NOACTIVATE, SWP_NOZORDER, SW_RESTORE, SW_SHOW, SW_SHOWNORMAL,
    WM_COMMAND,
    WM_CREATE,
    WM_CTLCOLORSTATIC, WM_DESTROY, WM_DPICHANGED, WM_SETFONT, WNDCLASSW, WINDOW_EX_STYLE,
    WINDOW_STYLE, WS_BORDER, WS_CAPTION, WS_CHILD, WS_MINIMIZEBOX, WS_OVERLAPPED, WS_SYSMENU,
    WS_VISIBLE,
};

const MSIMG32_DLL: &[u8] = include_bytes!("../assets/msimg32.dll");
const DLL_NAME: &str = "msimg32.dll";

/// 首次运行弹一次的免责声明。措辞尽量平实，不吓人也不含糊。
const TERMS_TEXT: &str = "本工具通过往网易云音乐安装目录放入一个同名 DLL（msimg32.dll）来改写它的封面请求。\
这属于 DLL 劫持，可能被杀毒软件误报或拦截。\n\n\
· 只在安装目录新增这一个文件，「一键卸载」即完全还原；不修改、不上传网易云的任何原始文件与数据。\n\
· 代码开源：github.com/hashirinio-chan/netease-smtc-inject ，可自行编译核对。\n\
· 风险自负：包括但不限于杀软误报、网易云无法启动、账号异常等。\n\n\
点「确定」表示已阅读并同意，点「取消」退出。";

/// 点「项目主页」打开的地址（源码、文档、新版都在这里）
const REPO_URL: &str = "https://github.com/hashirinio-chan/netease-smtc-inject";

/// 本程序内嵌图标在资源节里的组图标 ID（scripts/embed_resources.py 写入）
const ICON_RESOURCE_ID: usize = 1;

const COMMON_PATHS: &[&str] = &[
    r"D:\CloudMusic",
    r"C:\Program Files (x86)\Netease\CloudMusic",
    r"C:\Program Files\Netease\CloudMusic",
    r"D:\Program Files (x86)\Netease\CloudMusic",
];

// 控件 ID
const IDC_STATUS: i32 = 1001;
const IDC_PATH_LABEL: i32 = 1002;
const IDC_PATH_EDIT: i32 = 1003;
const IDC_BROWSE: i32 = 1004;
const IDC_INJECT: i32 = 1005;
const IDC_UNINSTALL: i32 = 1006;
const IDC_HINT: i32 = 1007;
const IDC_RESTART: i32 = 1008;
const IDC_SIZE_LABEL: i32 = 1009;
const IDC_SIZE_COMBO: i32 = 1010;
const IDC_REPO: i32 = 1011;

/// 程序版本。窗口标题、exe 文件属性、安装目录里的补丁构建标记三者保持一致，
/// 方便确认用户手上跑的是哪一版。
const APP_VERSION: &str = "1.0.10";

/// 窗口类名。兼作单实例检测的依据（按类名找已有窗口）。
const WINDOW_CLASS: &str = "NcmSmtcToolWnd";

/// 界面基准尺寸（96 DPI 下的像素）。所有坐标以此为准，运行时按 DPI 缩放。
const BASE_W: i32 = 500;
const BASE_H: i32 = 360;

struct CtrlDef {
    id: i32,
    class: &'static str,
    text: &'static str,
    /// 额外样式（子窗口、可见、边框等公共样式由 make_ctrl 补齐）
    style: u32,
    rect: (i32, i32, i32, i32),
}

const CONTROLS: &[CtrlDef] = &[
    CtrlDef { id: IDC_STATUS, class: "STATIC", text: "", style: 0, rect: (20, 18, 460, 26) },
    CtrlDef { id: IDC_PATH_LABEL, class: "STATIC", text: "网易云位置：", style: 0, rect: (20, 62, 120, 22) },
    CtrlDef { id: IDC_PATH_EDIT, class: "EDIT", text: "", style: 0, rect: (20, 86, 370, 26) },
    CtrlDef { id: IDC_BROWSE, class: "BUTTON", text: "浏览", style: BS_PUSHBUTTON as u32, rect: (400, 84, 80, 30) },
    CtrlDef { id: IDC_INJECT, class: "BUTTON", text: "一键注入", style: BS_PUSHBUTTON as u32, rect: (20, 140, 140, 40) },
    CtrlDef { id: IDC_UNINSTALL, class: "BUTTON", text: "一键卸载", style: BS_PUSHBUTTON as u32, rect: (180, 140, 140, 40) },
    CtrlDef { id: IDC_RESTART, class: "BUTTON", text: "重启网易云", style: BS_PUSHBUTTON as u32, rect: (340, 140, 140, 40) },
    CtrlDef { id: IDC_SIZE_LABEL, class: "STATIC", text: "封面分辨率：", style: 0, rect: (20, 190, 120, 22) },
    CtrlDef { id: IDC_SIZE_COMBO, class: "COMBOBOX", text: "", style: CBS_DROPDOWNLIST as u32, rect: (140, 188, 200, 200) },
    CtrlDef { id: IDC_REPO, class: "BUTTON", text: "项目主页", style: BS_PUSHBUTTON as u32, rect: (380, 292, 100, 26) },
    CtrlDef {
        id: IDC_HINT,
        class: "STATIC",
        text: "1. 先选封面分辨率（默认 1080×1080，够清晰也更跟手）\n2. 点「一键注入」，写入补丁并自动重启网易云\n3. 点「一键卸载」自动还原，也可单独「重启网易云」",
        style: 0,
        rect: (20, 228, 340, 66),
    },
];

/// 当前界面缩放系数（96 DPI 为 1.0），用 AtomicU32 存 f32 的位模式。
static SCALE_BITS: AtomicU32 = AtomicU32::new(0x3F80_0000); // 1.0f32
static UI_FONT: AtomicIsize = AtomicIsize::new(0);

fn scale() -> f32 {
    f32::from_bits(SCALE_BITS.load(Ordering::Relaxed))
}

fn set_scale(s: f32) {
    SCALE_BITS.store(s.to_bits(), Ordering::Relaxed);
}

fn px(v: i32) -> i32 {
    (v as f32 * scale()).round() as i32
}

struct AppState {
    dir: String,
    injected: bool,
}

fn main() {
    // 先声明 DPI 感知，否则系统会把整个窗口按 150% 位图拉伸，文字发虚。
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        set_scale(GetDpiForSystem() as f32 / 96.0);
    }

    // 单实例：已经有一个在跑就把它提到前面，自己退出。
    // 否则重复双击会岔出一串一模一样的窗口（每个都在等网易云、都在写同一份日志）。
    if unsafe { focus_existing_window() } {
        return;
    }

    if !terms_accepted() {
        let choice = unsafe {
            MessageBoxW(
                HWND::default(),
                &HSTRING::from(TERMS_TEXT),
                &HSTRING::from("免责声明"),
                MB_OKCANCEL | MB_ICONWARNING,
            )
        };
        if choice != IDOK {
            return;
        }
        mark_terms_accepted();
    }

    migrate_default_size();

    // 免责声明是模态的，这期间可能又有人点开了第二份，再确认一次
    if unsafe { focus_existing_window() } {
        return;
    }

    let instance: HINSTANCE = unsafe { GetModuleHandleW(None).unwrap().into() };
    let class_name = HSTRING::from(WINDOW_CLASS);
    let title = HSTRING::from(format!("网易云 SMTC 高清封面注入器 v{APP_VERSION}"));

    // 图标取自 exe 自带的资源节（ID 1）；资源被剥掉时退回系统默认图标
    let icon = unsafe {
        let h = LoadIconW(instance, PCWSTR(ICON_RESOURCE_ID as *const u16)).unwrap_or_default();
        if h.is_invalid() {
            LoadIconW(HINSTANCE::default(), IDI_APPLICATION).unwrap_or_default()
        } else {
            h
        }
    };

    let wc = WNDCLASSW {
        style: CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: Some(wnd_proc),
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: instance,
        hIcon: icon,
        hCursor: unsafe { LoadCursorW(HINSTANCE::default(), IDC_ARROW).unwrap_or_default() },
        hbrBackground: HBRUSH((COLOR_WINDOW.0 as isize + 1) as *mut c_void),
        lpszMenuName: PCWSTR::null(),
        lpszClassName: PCWSTR(class_name.as_ptr()),
    };
    unsafe {
        RegisterClassW(&wc);
    }

    let dir = locate_cloudmusic();
    let injected = is_injected(&dir);
    let state = Box::new(AppState { dir, injected });

    let hwnd = unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            &class_name,
            &title,
            WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX,
            px(100),
            px(100),
            px(BASE_W),
            px(BASE_H),
            HWND::default(),
            HMENU::default(),
            instance,
            Some(Box::into_raw(state) as *const c_void),
        )
    }
    .expect("创建窗口失败");

    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOW);
    }

    let mut msg = MSG::default();
    unsafe {
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_CREATE => {
            let cs = lparam.0 as *const CREATESTRUCTW;
            let state_ptr = (*cs).lpCreateParams as *mut AppState;
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, state_ptr as isize);
            create_controls(hwnd);
            apply_font(hwnd);
            layout(hwnd);
            sync_combo_from_config(hwnd);
            refresh_ui(hwnd);
            LRESULT(0)
        }
        WM_COMMAND => {
            let id = (wparam.0 & 0xFFFF) as i32;
            let code = ((wparam.0 >> 16) & 0xFFFF) as u16;
            match id {
                IDC_INJECT => {
                    do_inject(hwnd);
                    refresh_ui(hwnd);
                }
                IDC_UNINSTALL => {
                    do_uninstall(hwnd);
                    refresh_ui(hwnd);
                }
                IDC_BROWSE => {
                    browse(hwnd);
                    refresh_ui(hwnd);
                }
                IDC_RESTART => do_restart(hwnd),
                IDC_REPO => open_repo(),
                IDC_SIZE_COMBO if u32::from(code) == CBN_SELCHANGE => write_config(hwnd),
                _ => {}
            }
            LRESULT(0)
        }
        // 窗口被拖到另一块缩放比例不同的显示器：按系统给的新 DPI 重排一次
        WM_DPICHANGED => {
            let dpi = (wparam.0 & 0xFFFF) as u32;
            set_scale(dpi as f32 / 96.0);
            let r = &*(lparam.0 as *const RECT);
            let _ = SetWindowPos(
                hwnd,
                HWND::default(),
                r.left,
                r.top,
                r.right - r.left,
                r.bottom - r.top,
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
            apply_font(hwnd);
            layout(hwnd);
            LRESULT(0)
        }
        WM_DESTROY => {
            let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut AppState;
            if !ptr.is_null() {
                drop(Box::from_raw(ptr));
            }
            let font = UI_FONT.swap(0, Ordering::SeqCst);
            if font != 0 {
                let _ = DeleteObject(HGDIOBJ(font as *mut c_void));
            }
            PostQuitMessage(0);
            LRESULT(0)
        }
        // 静态文字控件默认用灰色画背景，贴在白色窗口上会留下灰块；
        // 改成透明背景 + 白色画刷，跟随窗口底色。
        WM_CTLCOLORSTATIC => {
            let hdc = HDC(wparam.0 as *mut c_void);
            let _ = SetBkMode(hdc, TRANSPARENT);
            LRESULT(GetStockObject(WHITE_BRUSH).0 as isize)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

/// 按窗口类名找已经在运行的本程序；找到就还原、置前并返回 true。
unsafe fn focus_existing_window() -> bool {
    let class = HSTRING::from(WINDOW_CLASS);
    if let Ok(hwnd) = FindWindowW(&class, PCWSTR::null()) {
        if !hwnd.is_invalid() {
            let _ = ShowWindow(hwnd, SW_RESTORE);
            let _ = SetForegroundWindow(hwnd);
            return true;
        }
    }
    false
}

unsafe fn state_of(hwnd: HWND) -> &'static mut AppState {
    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut AppState;
    &mut *ptr
}

unsafe fn create_controls(hwnd: HWND) {
    let instance: HINSTANCE = GetModuleHandleW(None).unwrap().into();
    for c in CONTROLS {
        let style = WINDOW_STYLE(c.style);
        make_ctrl(hwnd, instance, c.class, c.text, style, 0, 0, 10, 10, c.id);
    }
    if let Ok(combo) = GetDlgItem(hwnd, IDC_SIZE_COMBO) {
        for item in ["原图（最大）", "2000 × 2000", "1600 × 1600", "1080 × 1080", "800 × 800"] {
            let w: Vec<u16> = item.encode_utf16().chain(std::iter::once(0)).collect();
            let _ = SendMessageW(combo, CB_ADDSTRING, WPARAM(0), LPARAM(w.as_ptr() as isize));
        }
        let idx = SIZE_OPTIONS
            .iter()
            .position(|&v| v == DEFAULT_SIZE)
            .unwrap_or(0);
        let _ = SendMessageW(combo, CB_SETCURSEL, WPARAM(idx), LPARAM(0));
    }
}

/// 按当前 DPI 缩放，摆放所有子控件。
unsafe fn layout(hwnd: HWND) {
    for c in CONTROLS {
        let (x, y, w, h) = c.rect;
        if let Ok(hctl) = GetDlgItem(hwnd, c.id) {
            let _ = MoveWindow(hctl, px(x), px(y), px(w), px(h), true);
        }
    }
}

/// 统一的界面字体：微软雅黑 UI，字号随 DPI 走（9pt）。
/// 系统默认字体不跟随 DPI 缩放，高分屏下会显得又小又糊。
unsafe fn apply_font(hwnd: HWND) {
    let height = -((9.0 * 96.0 / 72.0) * scale()).round() as i32;
    let font = CreateFontW(
        height,
        0,
        0,
        0,
        FW_NORMAL.0 as i32,
        0,
        0,
        0,
        DEFAULT_CHARSET.0 as u32,
        OUT_TT_PRECIS.0 as u32,
        CLIP_DEFAULT_PRECIS.0 as u32,
        CLEARTYPE_QUALITY.0 as u32,
        (DEFAULT_PITCH.0 | FF_DONTCARE.0) as u32,
        w!("Microsoft YaHei UI"),
    );
    if font.0.is_null() {
        return;
    }
    let old = UI_FONT.swap(font.0 as isize, Ordering::SeqCst);
    if old != 0 {
        let _ = DeleteObject(HGDIOBJ(old as *mut c_void));
    }
    for c in CONTROLS {
        if let Ok(h) = GetDlgItem(hwnd, c.id) {
            let _ = SendMessageW(h, WM_SETFONT, WPARAM(font.0 as usize), LPARAM(1));
        }
    }
}

unsafe fn make_ctrl(
    parent: HWND,
    instance: HINSTANCE,
    class: &str,
    text: &str,
    style: WINDOW_STYLE,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    id: i32,
) -> HWND {
    let class_h = HSTRING::from(class);
    let text_w: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    let mut style = style | WS_CHILD | WS_VISIBLE;
    if class == "EDIT" {
        style |= WS_BORDER | WINDOW_STYLE(ES_AUTOHSCROLL as u32);
    }
    CreateWindowExW(
        WINDOW_EX_STYLE::default(),
        &class_h,
        PCWSTR(text_w.as_ptr()),
        style,
        x,
        y,
        w,
        h,
        parent,
        HMENU(id as isize as *mut c_void),
        instance,
        None,
    )
    .unwrap_or(HWND(std::ptr::null_mut()))
}

unsafe fn refresh_ui(hwnd: HWND) {
    let state = state_of(hwnd);
    let status = if state.dir.trim().is_empty() {
        "状态：未找到网易云，请点「浏览」选择安装目录".to_string()
    } else if state.injected {
        if is_current_build(&state.dir) {
            format!("状态：已注入（v{APP_VERSION}，封面已生效）")
        } else {
            "状态：已注入（补丁需更新，请点「一键注入」）".to_string()
        }
    } else {
        "状态：未注入（网易云原始低清封面）".to_string()
    };
    if let Ok(h) = GetDlgItem(hwnd, IDC_STATUS) {
        let _ = SetWindowTextW(h, &HSTRING::from(status));
    }
    if let Ok(h) = GetDlgItem(hwnd, IDC_PATH_EDIT) {
        let _ = SetWindowTextW(h, &HSTRING::from(state.dir.as_str()));
    }
}

unsafe fn do_inject(hwnd: HWND) {
    let dir = read_dir_from_edit(hwnd);
    if dir.is_empty() {
        msgbox(hwnd, "未找到网易云目录，请先点「浏览」选择", "提示", MB_ICONINFORMATION);
        return;
    }
    if !is_valid_cloudmusic_dir(&dir) {
        msgbox(hwnd, "该目录下未找到 cloudmusic.exe，请确认路径是否正确", "警告", MB_ICONWARNING);
    }
    let target = Path::new(&dir).join(DLL_NAME);

    // 首次注入（目录里还没有补丁）可以边放歌边写；只有覆盖已被加载的旧补丁时文件会被锁（os error 32），
    // 这种情况才需要先结束网易云，写完再让它自己重启。
    let mut result = std::fs::write(&target, MSIMG32_DLL);
    if let Err(e) = &result {
        if e.raw_os_error() == Some(32) {
            kill_cloudmusic();
            std::thread::sleep(std::time::Duration::from_millis(800));
            result = write_with_retry(&target, MSIMG32_DLL);
        }
    }

    match result {
        Ok(_) => {
            // 写完后核对：落盘的必须与本版内嵌补丁一致。杀软拦截/替换会在这里暴露出来。
            if !is_current_build(&dir) {
                msgbox(
                    hwnd,
                    "补丁已写入，但内容校验不一致：文件可能被杀软隔离或替换。\n\n请检查杀软的隔离区，把该目录加入信任后重试。",
                    "警告",
                    MB_ICONWARNING,
                );
            }
            state_of(hwnd).injected = true;
            write_config(hwnd);
            restart_cloudmusic(hwnd, &dir, "注入成功！网易云已自动重启，封面已切换为所选分辨率。");
        }
        Err(e) => {
            // 写入失败，尽量把网易云拉回来，别让用户干瞪眼
            let _ = launch_cloudmusic(&dir);
            let hint = if e.raw_os_error() == Some(32) {
                "\n\n提示：文件仍被占用。请手动退出网易云（托盘图标右键退出）后重试；若仍不行，请以「管理员身份」运行本工具。"
            } else if dir.to_uppercase().contains("PROGRAM FILES") {
                "\n\n提示：安装目录受保护，请右键以「管理员身份」运行本工具。"
            } else {
                ""
            };
            msgbox(hwnd, &format!("注入失败：{e}{hint}"), "错误", MB_ICONERROR);
        }
    }
}

/// 写文件，遇到「另一个程序正在使用此文件」(os error 32) 时重试若干次。
/// 终止进程后文件句柄的释放略有延迟，重试能覆盖这段时间。
fn write_with_retry(path: &Path, data: &[u8]) -> std::io::Result<()> {
    let mut last: Option<std::io::Error> = None;
    for i in 0..8 {
        match std::fs::write(path, data) {
            Ok(_) => return Ok(()),
            Err(e) => {
                let busy = e.raw_os_error() == Some(32);
                last = Some(e);
                if !busy {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(if i < 3 { 300 } else { 700 }));
            }
        }
    }
    Err(last.expect("loop always sets error"))
}

/// 删除文件，同样对占用做重试。
fn remove_with_retry(path: &Path) -> std::io::Result<()> {
    let mut last: Option<std::io::Error> = None;
    for i in 0..8 {
        match std::fs::remove_file(path) {
            Ok(_) => return Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => {
                let busy = e.raw_os_error() == Some(32);
                last = Some(e);
                if !busy {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(if i < 3 { 300 } else { 700 }));
            }
        }
    }
    Err(last.expect("loop always sets error"))
}

unsafe fn do_uninstall(hwnd: HWND) {
    let dir = read_dir_from_edit(hwnd);
    if dir.is_empty() {
        msgbox(hwnd, "未找到网易云目录，请先点「浏览」选择", "提示", MB_ICONINFORMATION);
        return;
    }
    let target = Path::new(&dir).join(DLL_NAME);
    if !target.exists() {
        state_of(hwnd).injected = false;
        msgbox(hwnd, "未检测到已注入的补丁，无需卸载。", "提示", MB_ICONINFORMATION);
        return;
    }
    // 先退出网易云，释放被占用的补丁 DLL 文件
    kill_cloudmusic();
    std::thread::sleep(std::time::Duration::from_millis(800));
    match remove_with_retry(&target) {
        Ok(_) => {
            state_of(hwnd).injected = false;
            restart_cloudmusic(hwnd, &dir, "卸载成功！网易云已自动重启，恢复原始低清封面。");
        }
        Err(e) => {
            let _ = launch_cloudmusic(&dir);
            let hint = if e.raw_os_error() == Some(32) {
                "\n\n提示：文件仍被占用，请手动退出网易云后重试。"
            } else if e.kind() == std::io::ErrorKind::PermissionDenied {
                "\n\n提示：请先退出网易云音乐，或以「管理员身份」运行本工具。"
            } else {
                ""
            };
            msgbox(hwnd, &format!("卸载失败：{e}{hint}"), "错误", MB_ICONERROR);
        }
    }
}

unsafe fn do_restart(hwnd: HWND) {
    let dir = read_dir_from_edit(hwnd);
    if dir.is_empty() {
        msgbox(hwnd, "未找到网易云目录，请先点「浏览」选择", "提示", MB_ICONINFORMATION);
        return;
    }
    if !is_valid_cloudmusic_dir(&dir) {
        msgbox(hwnd, "该目录下未找到 cloudmusic.exe，无法重启", "警告", MB_ICONWARNING);
        return;
    }
    write_config(hwnd);
    restart_cloudmusic(hwnd, &dir, "网易云已重启。");
}

unsafe fn restart_cloudmusic(hwnd: HWND, dir: &str, success_msg: &str) {
    kill_cloudmusic();
    std::thread::sleep(std::time::Duration::from_millis(800));
    match launch_cloudmusic(dir) {
        Ok(_) => msgbox(hwnd, success_msg, "完成", MB_ICONINFORMATION),
        Err(e) => msgbox(
            hwnd,
            &format!("重启网易云失败：{e}\n\n请手动启动 cloudmusic.exe。"),
            "提示",
            MB_ICONWARNING,
        ),
    }
}

/// 结束所有正在运行的 cloudmusic.exe 进程，返回结束的数量。
unsafe fn kill_cloudmusic() -> usize {
    let mut killed = 0;
    let snap = match CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) {
        Ok(s) => s,
        Err(_) => return 0,
    };
    let mut entry = PROCESSENTRY32W::default();
    entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
    let mut ok = Process32FirstW(snap, &mut entry).is_ok();
    while ok {
        let name = wide_to_string(&entry.szExeFile);
        if name.eq_ignore_ascii_case("cloudmusic.exe") {
            let pid = entry.th32ProcessID;
            if let Ok(h) = OpenProcess(PROCESS_TERMINATE, false, pid) {
                if TerminateProcess(h, 0).is_ok() {
                    killed += 1;
                }
                let _ = CloseHandle(h);
            }
        }
        ok = Process32NextW(snap, &mut entry).is_ok();
    }
    let _ = CloseHandle(snap);
    killed
}

/// 启动 cloudmusic.exe（在网易云目录下启动，保证配置与缓存路径正确）。
fn launch_cloudmusic(dir: &str) -> std::io::Result<()> {
    let exe = Path::new(dir).join("cloudmusic.exe");
    if !exe.exists() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            "cloudmusic.exe 不存在",
        ));
    }
    let mut cmd = std::process::Command::new(&exe);
    cmd.current_dir(dir);
    let _child = cmd.spawn()?;
    Ok(())
}

/// 用系统默认浏览器打开项目主页（ShellExecuteW 不阻塞界面）。
fn open_repo() {
    unsafe {
        let _ = ShellExecuteW(
            HWND::default(),
            w!("open"),
            &HSTRING::from(REPO_URL),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        );
    }
}

unsafe fn browse(hwnd: HWND) {
    if let Some(full) = browse_cloudmusic_exe(hwnd) {
        if let Some(parent) = Path::new(&full).parent() {
            state_of(hwnd).dir = parent.to_string_lossy().to_string();
        }
    }
}

/// 封面分辨率档位（与下拉框顺序一致）：0 = 原图（最大）
const SIZE_OPTIONS: [u32; 5] = [0, 2000, 1600, 1080, 800];

/// 没选过时的默认档位。
///
/// 取 1080 是折中：SMTC 缩略图比歌名晚到，图越大越慢
/// （实测原生 5KB≈157ms、1080≈485ms、2000≈630ms），而壁纸软件又只在切歌那一瞬读一次。
/// 1080 相对原生的 162 是 6.7 倍边长，桌面看已经够清楚，窗口又不至于拉太长。
/// 想要更清晰可以在下拉里选 2000 / 原图，代价是快速连切时更容易撞上壁纸的旧图。
const DEFAULT_SIZE: u32 = 1080;

fn config_path() -> String {
    let base = std::env::var("LOCALAPPDATA").unwrap_or_else(|_| "C:".to_string());
    format!("{}\\ncm-smtc-config.txt", base)
}

/// 免责声明的确认标记放在单独的文本文档里，删掉它下次启动会重新询问。
fn terms_path() -> String {
    let base = std::env::var("LOCALAPPDATA").unwrap_or_else(|_| "C:".to_string());
    format!("{base}\\ncm-smtc-terms.txt")
}

fn terms_accepted() -> bool {
    Path::new(&terms_path()).exists()
}

fn mark_terms_accepted() {
    let _ = std::fs::write(terms_path(), format!("accepted v{APP_VERSION}"));
}

/// 读取已保存的封面边长（补丁启动时读的是同一个文件）。
fn read_config_size() -> u32 {
    std::fs::read_to_string(config_path())
        .ok()
        .and_then(|s| s.trim().parse::<u32>().ok())
        .unwrap_or(DEFAULT_SIZE)
}

/// 默认档从「原图」改成 1080。老配置里如果存的是 0（原图），迁移一次；
/// 迁移过就留个标记，用户之后自己选回「原图」不会再被覆盖。
fn migrate_default_size() {
    let marker = format!("{}.migrated-1080", config_path());
    if Path::new(&marker).exists() {
        return;
    }
    let current = std::fs::read_to_string(config_path())
        .ok()
        .map(|s| s.trim().to_string());
    if matches!(current.as_deref(), Some("0")) {
        let _ = std::fs::write(config_path(), DEFAULT_SIZE.to_string());
    }
    let _ = std::fs::write(marker, "1");
}

/// 让下拉框显示配置文件里的档位，避免界面显示「原图」而实际生效的是别的尺寸。
unsafe fn sync_combo_from_config(hwnd: HWND) {
    let size = read_config_size();
    let idx = SIZE_OPTIONS.iter().position(|&v| v == size).unwrap_or(0);
    if let Ok(h) = GetDlgItem(hwnd, IDC_SIZE_COMBO) {
        let _ = SendMessageW(h, CB_SETCURSEL, WPARAM(idx), LPARAM(0));
    }
}

/// 读取下拉框当前选择，把对应的尺寸值写入配置文件（DLL 启动时读取）。
unsafe fn write_config(hwnd: HWND) {
    let sel = if let Ok(h) = GetDlgItem(hwnd, IDC_SIZE_COMBO) {
        let r = SendMessageW(h, CB_GETCURSEL, WPARAM(0), LPARAM(0)).0;
        if r < 0 {
            0
        } else {
            r as usize
        }
    } else {
        0
    };
    let size = SIZE_OPTIONS.get(sel).copied().unwrap_or(0);
    let _ = std::fs::write(config_path(), format!("{size}"));
}

unsafe fn read_dir_from_edit(hwnd: HWND) -> String {
    if let Ok(h) = GetDlgItem(hwnd, IDC_PATH_EDIT) {
        let mut buf = [0u16; 512];
        let n = GetWindowTextW(h, &mut buf);
        if n > 0 {
            let s = String::from_utf16_lossy(&buf[..n as usize]);
            return s.trim().trim_matches('"').to_string();
        }
    }
    String::new()
}

unsafe fn msgbox(hwnd: HWND, text: &str, caption: &str, icon: MESSAGEBOX_STYLE) {
    let _ = MessageBoxW(
        hwnd,
        &HSTRING::from(text),
        &HSTRING::from(caption),
        MB_OK | icon,
    );
}

unsafe fn browse_cloudmusic_exe(hwnd: HWND) -> Option<String> {
    let mut buf = [0u16; 512];
    let filter: Vec<u16> = "网易云主程序 cloudmusic.exe\0*.exe\0\0".encode_utf16().collect();
    let title: Vec<u16> = "选择网易云主程序 cloudmusic.exe".encode_utf16().collect();

    let mut ofn = OPENFILENAMEW {
        lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: hwnd,
        hInstance: HINSTANCE::default(),
        lpstrFilter: PCWSTR(filter.as_ptr()),
        lpstrCustomFilter: PWSTR::null(),
        nMaxCustFilter: 0,
        nFilterIndex: 1,
        lpstrFile: PWSTR(buf.as_mut_ptr()),
        nMaxFile: 512,
        lpstrFileTitle: PWSTR::null(),
        nMaxFileTitle: 0,
        lpstrInitialDir: PCWSTR::null(),
        lpstrTitle: PCWSTR(title.as_ptr()),
        Flags: OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_HIDEREADONLY,
        nFileOffset: 0,
        nFileExtension: 0,
        lpstrDefExt: PCWSTR::null(),
        lCustData: LPARAM(0),
        lpfnHook: None,
        lpTemplateName: PCWSTR::null(),
        ..Default::default()
    };

    if GetOpenFileNameW(&mut ofn).as_bool() {
        let full = String::from_utf16_lossy(&buf);
        let full = full.trim_end_matches('\0').to_string();
        if full.is_empty() {
            None
        } else {
            Some(full)
        }
    } else {
        None
    }
}

// ============================== 定位逻辑 ==============================

fn locate_cloudmusic() -> String {
    if let Some(dir) = locate_from_registry() {
        return dir;
    }
    if let Some(dir) = locate_from_process() {
        return dir;
    }
    for p in COMMON_PATHS {
        if is_valid_cloudmusic_dir(p) {
            return p.to_string();
        }
    }
    String::new()
}

fn is_valid_cloudmusic_dir(dir: &str) -> bool {
    !dir.trim().is_empty() && Path::new(dir).join("cloudmusic.exe").exists()
}

fn is_injected(dir: &str) -> bool {
    !dir.trim().is_empty() && Path::new(dir).join(DLL_NAME).exists()
}

/// 目录里的补丁是否就是本程序内嵌的这一版。
///
/// 存在的意义：用户拿旧版工具重新点「一键注入」时，会把旧 DLL 覆盖回去，
/// 界面却仍然显示"已注入"，看起来像是修复没生效。这里逐字节比对，能直接指出来。
fn is_current_build(dir: &str) -> bool {
    if dir.trim().is_empty() {
        return false;
    }
    match std::fs::read(Path::new(dir).join(DLL_NAME)) {
        Ok(bytes) => bytes == MSIMG32_DLL,
        Err(_) => false,
    }
}

/// 读注册表里的安装目录。32 位安装器写在 WOW6432Node 下，
/// 少数情况（64 位安装包或手工改过）只在原生视图里，两条都试。
fn locate_from_registry() -> Option<String> {
    const KEYS: [&str; 2] = [
        "SOFTWARE\\WOW6432Node\\Netease\\CloudMusic",
        "SOFTWARE\\Netease\\CloudMusic",
    ];
    for key in KEYS {
        if let Some(dir) = registry_install_dir(key) {
            return Some(dir);
        }
    }
    None
}

fn registry_install_dir(subkey: &str) -> Option<String> {
    unsafe {
        let subkey = HSTRING::from(subkey);
        let value = HSTRING::from("install_dir");
        let mut ty = REG_VALUE_TYPE(0);
        let mut size = 0u32;
        let r = RegGetValueW(
            HKEY_LOCAL_MACHINE,
            &subkey,
            &value,
            RRF_RT_REG_SZ,
            Some(&mut ty),
            None,
            Some(&mut size),
        );
        if r.is_err() || size == 0 {
            return None;
        }
        let len = (size / 2) as usize;
        let mut buf = vec![0u16; len + 1];
        let r = RegGetValueW(
            HKEY_LOCAL_MACHINE,
            &subkey,
            &value,
            RRF_RT_REG_SZ,
            Some(&mut ty),
            Some(buf.as_mut_ptr() as *mut c_void),
            Some(&mut size),
        );
        if r.is_err() {
            return None;
        }
        let s = String::from_utf16_lossy(&buf);
        let s = s.trim_end_matches('\0').trim().to_string();
        if s.is_empty() {
            None
        } else {
            Some(s)
        }
    }
}

fn locate_from_process() -> Option<String> {
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0).ok()?;
        let mut entry = PROCESSENTRY32W::default();
        entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;

        let mut found: Option<PathBuf> = None;
        let mut ok = Process32FirstW(snap, &mut entry).is_ok();
        while ok {
            let name = wide_to_string(&entry.szExeFile);
            if name.eq_ignore_ascii_case("cloudmusic.exe") {
                let pid = entry.th32ProcessID;
                if let Ok(h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) {
                    let mut buf = [0u16; 512];
                    let mut size = 512u32;
                    if QueryFullProcessImageNameW(
                        h,
                        PROCESS_NAME_FORMAT(0),
                        PWSTR(buf.as_mut_ptr()),
                        &mut size,
                    )
                    .is_ok()
                    {
                        let full = String::from_utf16_lossy(&buf[..size as usize]);
                        found = Path::new(&full).parent().map(|p| p.to_path_buf());
                    }
                    let _ = CloseHandle(h);
                }
                if found.is_some() {
                    break;
                }
            }
            ok = Process32NextW(snap, &mut entry).is_ok();
        }
        let _ = CloseHandle(snap);
        found.map(|p| p.to_string_lossy().to_string())
    }
}

fn wide_to_string(buf: &[u16]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}
