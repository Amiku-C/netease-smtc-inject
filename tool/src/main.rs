//! 网易云 SMTC 高清封面 · 一键注入/卸载工具（Windows 原生 GUI）
//!
//! 轻量安装器：启动自动定位网易云 → 显示状态 → 一键注入/卸载/重启。
//! 内嵌编译好的 msimg32.dll（DLL 劫持 + curl hook 高清封面），单 exe 即可使用。
#![windows_subsystem = "windows"]

use std::ffi::c_void;
use std::path::{Path, PathBuf};

use windows::core::{HSTRING, PCWSTR, PWSTR};
use windows::Win32::Foundation::{CloseHandle, HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    GetStockObject, SetBkMode, COLOR_WINDOW, DEFAULT_GUI_FONT, HBRUSH, HDC, TRANSPARENT, WHITE_BRUSH,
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
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, GetDlgItem, GetMessageW, GetWindowLongPtrW,
    GetWindowTextW, LoadCursorW, LoadIconW, MessageBoxW, PostQuitMessage, RegisterClassW,
    SendMessageW, SetWindowLongPtrW, SetWindowTextW, ShowWindow, TranslateMessage, BS_PUSHBUTTON,
    CB_ADDSTRING, CB_GETCURSEL, CB_SETCURSEL, CBS_DROPDOWNLIST, CREATESTRUCTW, CS_HREDRAW, CS_VREDRAW,
    ES_AUTOHSCROLL, GWLP_USERDATA, HMENU, IDC_ARROW, IDI_APPLICATION, MB_ICONINFORMATION, MB_OK,
    MSG, SW_SHOW, WM_COMMAND, WM_CREATE, WM_DESTROY, WM_SETFONT, WINDOW_EX_STYLE, WINDOW_STYLE,
    WNDCLASSW, WS_BORDER, WS_CAPTION, WS_CHILD, WS_MINIMIZEBOX, WS_OVERLAPPED, WS_SYSMENU, WS_VISIBLE,
};

const MSIMG32_DLL: &[u8] = include_bytes!("../assets/msimg32.dll");
const DLL_NAME: &str = "msimg32.dll";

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

/// WM_CTLCOLORSTATIC：静态控件询问画刷时的消息（winuser.h 定义，0x0138）
const WM_CTLCOLORSTATIC: u32 = 0x0138;

struct AppState {
    dir: String,
    injected: bool,
}

/// 程序版本。同时写进窗口标题，方便确认用户手上跑的是哪一版。
const APP_VERSION: &str = "1.0.4";

fn main() {
    let instance: HINSTANCE = unsafe { GetModuleHandleW(None).unwrap().into() };
    let class_name = HSTRING::from("NcmSmtcToolWnd");
    let title = HSTRING::from(format!("网易云 SMTC 高清封面注入器 v{APP_VERSION}"));

    // 注册窗口类
    let wc = WNDCLASSW {
        style: CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: Some(wnd_proc),
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: instance,
        hIcon: unsafe { LoadIconW(HINSTANCE::default(), IDI_APPLICATION).unwrap_or_default() },
        hCursor: unsafe { LoadCursorW(HINSTANCE::default(), IDC_ARROW).unwrap_or_default() },
        hbrBackground: HBRUSH((COLOR_WINDOW.0 as isize + 1) as *mut c_void),
        lpszMenuName: PCWSTR::null(),
        lpszClassName: PCWSTR(class_name.as_ptr()),
    };
    unsafe {
        RegisterClassW(&wc);
    }

    // 准备初始状态
    let dir = locate_cloudmusic();
    let injected = is_injected(&dir);
    let state = Box::new(AppState { dir, injected });

    // 创建窗口（state 指针经 lpParam 传入，在 WM_CREATE 里挂到 GWLP_USERDATA）
    let hwnd = unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            &class_name,
            &title,
            WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX,
            100,
            100,
            500,
            360,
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

    // 消息循环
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
            set_default_font(hwnd);
            refresh_ui(hwnd);
            LRESULT(0)
        }
        WM_COMMAND => {
            let id = (wparam.0 & 0xFFFF) as i32;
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
                IDC_RESTART => {
                    do_restart(hwnd);
                }
                _ => {}
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut AppState;
            if !ptr.is_null() {
                drop(Box::from_raw(ptr));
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

unsafe fn state_of(hwnd: HWND) -> &'static mut AppState {
    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut AppState;
    &mut *ptr
}

unsafe fn create_controls(hwnd: HWND) {
    let instance: HINSTANCE = GetModuleHandleW(None).unwrap().into();
    let child = WINDOW_STYLE(WS_CHILD.0 | WS_VISIBLE.0);

    // 状态文本
    make_ctrl(hwnd, instance, "STATIC", "", child, 20, 18, 460, 26, IDC_STATUS);
    // 路径标签
    make_ctrl(hwnd, instance, "STATIC", "网易云位置：", child, 20, 62, 120, 22, IDC_PATH_LABEL);
    // 路径编辑框
    make_ctrl(
        hwnd, instance, "EDIT", "",
        child | WINDOW_STYLE(WS_BORDER.0 | ES_AUTOHSCROLL as u32),
        20, 86, 370, 26, IDC_PATH_EDIT,
    );
    // 浏览按钮
    make_ctrl(
        hwnd, instance, "BUTTON", "浏览",
        child | WINDOW_STYLE(BS_PUSHBUTTON as u32),
        400, 84, 80, 30, IDC_BROWSE,
    );
    // 注入按钮
    make_ctrl(
        hwnd, instance, "BUTTON", "一键注入",
        child | WINDOW_STYLE(BS_PUSHBUTTON as u32),
        20, 140, 140, 40, IDC_INJECT,
    );
    // 卸载按钮
    make_ctrl(
        hwnd, instance, "BUTTON", "一键卸载",
        child | WINDOW_STYLE(BS_PUSHBUTTON as u32),
        180, 140, 140, 40, IDC_UNINSTALL,
    );
    // 重启按钮
    make_ctrl(
        hwnd, instance, "BUTTON", "重启网易云",
        child | WINDOW_STYLE(BS_PUSHBUTTON as u32),
        340, 140, 140, 40, IDC_RESTART,
    );
    // 封面分辨率标签
    make_ctrl(hwnd, instance, "STATIC", "封面分辨率：", child, 20, 190, 120, 22, IDC_SIZE_LABEL);
    // 封面分辨率下拉（只读，不可自由输入）
    let combo = CreateWindowExW(
        WINDOW_EX_STYLE::default(),
        &HSTRING::from("COMBOBOX"),
        PCWSTR::null(),
        WINDOW_STYLE(WS_CHILD.0 | WS_VISIBLE.0 | CBS_DROPDOWNLIST as u32),
        140,
        188,
        200,
        200,
        hwnd,
        HMENU(IDC_SIZE_COMBO as isize as *mut c_void),
        instance,
        None,
    )
    .unwrap_or(HWND(std::ptr::null_mut()));
    for item in ["原图（最大）", "2000 × 2000", "1600 × 1600", "1080 × 1080", "800 × 800"] {
        let w: Vec<u16> = item.encode_utf16().chain(std::iter::once(0)).collect();
        let _ = SendMessageW(combo, CB_ADDSTRING, WPARAM(0), LPARAM(w.as_ptr() as isize));
    }
    let _ = SendMessageW(combo, CB_SETCURSEL, WPARAM(0), LPARAM(0));
    // 说明文本
    make_ctrl(
        hwnd, instance, "STATIC",
        "1. 先选封面分辨率（默认「原图」最完整）\n2. 点「一键注入」，写入补丁并自动重启网易云\n3. 点「一键卸载」自动还原，也可单独「重启网易云」",
        child, 20, 228, 460, 90, IDC_HINT,
    );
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
    CreateWindowExW(
        WINDOW_EX_STYLE::default(),
        &class_h,
        PCWSTR(text_w.as_ptr()),
        style | WINDOW_STYLE(WS_CHILD.0 | WS_VISIBLE.0),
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

unsafe fn set_default_font(hwnd: HWND) {
    let font = GetStockObject(DEFAULT_GUI_FONT);
    for id in [
        IDC_STATUS,
        IDC_PATH_LABEL,
        IDC_PATH_EDIT,
        IDC_BROWSE,
        IDC_INJECT,
        IDC_UNINSTALL,
        IDC_RESTART,
        IDC_SIZE_LABEL,
        IDC_HINT,
    ] {
        if let Ok(h) = GetDlgItem(hwnd, id) {
            let _ = SendMessageW(h, WM_SETFONT, WPARAM(font.0 as usize), LPARAM(1));
        }
    }
}

unsafe fn refresh_ui(hwnd: HWND) {
    let state = state_of(hwnd);
    let status = if state.injected {
        if is_current_build(&state.dir) {
            format!("状态：已注入（v{APP_VERSION}，封面已生效）")
        } else {
            "状态：已注入（旧版本补丁，请点「一键注入」覆盖更新）".to_string()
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
        msgbox(hwnd, "未找到网易云目录，请先点「浏览」选择", "提示");
        return;
    }
    if !is_valid_cloudmusic_dir(&dir) {
        msgbox(hwnd, "该目录下未找到 cloudmusic.exe，请确认路径是否正确", "警告");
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
            msgbox(hwnd, &format!("注入失败：{e}{hint}"), "错误");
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
        msgbox(hwnd, "未找到网易云目录，请先点「浏览」选择", "提示");
        return;
    }
    let target = Path::new(&dir).join(DLL_NAME);
    if !target.exists() {
        state_of(hwnd).injected = false;
        msgbox(hwnd, "未检测到已注入的补丁，无需卸载。", "提示");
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
            msgbox(hwnd, &format!("卸载失败：{e}{hint}"), "错误");
        }
    }
}

unsafe fn do_restart(hwnd: HWND) {
    let dir = read_dir_from_edit(hwnd);
    if dir.is_empty() {
        msgbox(hwnd, "未找到网易云目录，请先点「浏览」选择", "提示");
        return;
    }
    if !is_valid_cloudmusic_dir(&dir) {
        msgbox(hwnd, "该目录下未找到 cloudmusic.exe，无法重启", "警告");
        return;
    }
    write_config(hwnd);
    restart_cloudmusic(hwnd, &dir, "网易云已重启。");
}

unsafe fn restart_cloudmusic(hwnd: HWND, dir: &str, success_msg: &str) {
    kill_cloudmusic();
    std::thread::sleep(std::time::Duration::from_millis(800));
    match launch_cloudmusic(dir) {
        Ok(_) => msgbox(hwnd, success_msg, "完成"),
        Err(e) => msgbox(
            hwnd,
            &format!("重启网易云失败：{e}\n\n请手动启动 cloudmusic.exe。"),
            "提示",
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

unsafe fn browse(hwnd: HWND) {
    if let Some(full) = browse_cloudmusic_exe(hwnd) {
        if let Some(parent) = Path::new(&full).parent() {
            state_of(hwnd).dir = parent.to_string_lossy().to_string();
        }
    }
}

/// 封面分辨率档位（与下拉框顺序一致）：0 = 原图（最大）
const SIZE_OPTIONS: [u32; 5] = [0, 2000, 1600, 1080, 800];

fn config_path() -> String {
    let base = std::env::var("LOCALAPPDATA").unwrap_or_else(|_| "C:".to_string());
    format!("{}\\ncm-smtc-config.txt", base)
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

unsafe fn msgbox(hwnd: HWND, text: &str, caption: &str) {
    let _ = MessageBoxW(
        hwnd,
        &HSTRING::from(text),
        &HSTRING::from(caption),
        MB_OK | MB_ICONINFORMATION,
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

fn locate_from_registry() -> Option<String> {
    unsafe {
        let subkey = HSTRING::from("SOFTWARE\\WOW6432Node\\Netease\\CloudMusic");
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
