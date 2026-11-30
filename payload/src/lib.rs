//! payload DLL —— 复用网易云自带的 SMTC 会话，替换其 Thumbnail 为高清封面。
//! 流程：找 "MediaPlayer SMTC window" → GetForWindow 复用会话 →
//!       读本地高清封面 (%LOCALAPPDATA%\ncm-smtc-cover.jpg) → SetThumbnail + Update。

use std::ffi::c_void;

use windows::core::{HSTRING, Interface};
use windows::Win32::Foundation::*;
use windows::Win32::System::WinRT::{
    RoGetActivationFactory, RoInitialize, ISystemMediaTransportControlsInterop,
    RO_INIT_MULTITHREADED,
};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::Media::SystemMediaTransportControls;
use windows::Storage::Streams::{
    DataWriter, IRandomAccessStream, InMemoryRandomAccessStream, RandomAccessStreamReference,
};

#[no_mangle]
extern "system" fn DllMain(_inst: *mut c_void, reason: u32, _reserved: *mut c_void) -> i32 {
    if reason == 1 {
        std::thread::spawn(worker);
    }
    1
}

fn worker() {
    std::thread::sleep(std::time::Duration::from_millis(800));
    unsafe {
        let _ = RoInitialize(RO_INIT_MULTITHREADED);
    }
    // 持续维护：复用 SMTC 会话，监视封面文件变化并自动替换
    match do_work() {
        Ok(()) => {}
        Err(e) => {
            let _ = std::fs::write(log_path(), format!("payload error: {e}"));
        }
    }
}

fn log_path() -> String {
    let base = std::env::var("LOCALAPPDATA").unwrap_or_else(|_| "C:".to_string());
    format!("{}\\ncm-smtc-inject.log", base)
}

fn cover_path() -> String {
    let base = std::env::var("LOCALAPPDATA").unwrap_or_else(|_| "C:".to_string());
    format!("{}\\ncm-smtc-cover.jpg", base)
}

/// 枚举顶层窗口，找类名以 "MediaPlayer SMTC window" 开头的窗口（网易云 SMTC 专用窗口）。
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
    let cur = std::process::id();
    let mut pid = 0u32;
    GetWindowThreadProcessId(hwnd, Some(&mut pid));
    if pid == cur {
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

/// 把 JPEG 字节写入 SMTC 会话的 Thumbnail 并提交。
fn set_cover(smtc: &SystemMediaTransportControls, jpeg: &[u8]) -> windows::core::Result<()> {
    let stream = InMemoryRandomAccessStream::new()?;
    let output = stream.GetOutputStreamAt(0)?;
    let writer = DataWriter::CreateDataWriter(&output)?;
    writer.WriteBytes(jpeg)?;
    writer.StoreAsync()?.get()?;
    let _ = writer.DetachStream();

    let ras: IRandomAccessStream = stream.cast()?;
    let reference = RandomAccessStreamReference::CreateFromStream(&ras)?;

    let updater = smtc.DisplayUpdater()?;
    updater.SetThumbnail(&reference)?;
    updater.Update()?;
    Ok(())
}

fn do_work() -> windows::core::Result<()> {
    let mut log = format!(
        "===== SMTC 高清封面维护 =====\nPID = {}\n",
        std::process::id()
    );

    let hwnd = match find_smtc_window() {
        Some(h) => {
            log.push_str(&format!("找到 SMTC 窗口 hwnd={:?}\n", h.0));
            h
        }
        None => {
            log.push_str("未找到 MediaPlayer SMTC window（网易云未创建 SMTC 会话）\n");
            std::fs::write(log_path(), log).ok();
            return Ok(());
        }
    };

    let smtc: SystemMediaTransportControls = unsafe {
        let interop: ISystemMediaTransportControlsInterop = RoGetActivationFactory(&HSTRING::from(
            "Windows.Media.SystemMediaTransportControls",
        ))?;
        interop.GetForWindow(hwnd)?
    };
    log.push_str("已复用网易云 SMTC 会话，开始持续维护封面\n");
    std::fs::write(log_path(), log).ok();

    // 持续监视封面文件，一旦更新（切歌后 bridge 写入高清封面）就替换 SMTC Thumbnail
    let mut last_mtime: Option<std::time::SystemTime> = None;
    loop {
        match std::fs::metadata(cover_path()) {
            Ok(meta) => {
                if let Ok(mtime) = meta.modified() {
                    if last_mtime != Some(mtime) {
                        last_mtime = Some(mtime);
                        match std::fs::read(cover_path()) {
                            Ok(bytes) => match set_cover(&smtc, &bytes) {
                                Ok(()) => {
                                    std::fs::write(
                                        log_path(),
                                        format!("已替换 SMTC 封面（{} 字节）\n", bytes.len()),
                                    )
                                    .ok();
                                }
                                Err(e) => {
                                    std::fs::write(
                                        log_path(),
                                        format!("替换封面失败：{e}\n"),
                                    )
                                    .ok();
                                }
                            },
                            Err(_) => {}
                        }
                    }
                }
            }
            Err(_) => {}
        }
        std::thread::sleep(std::time::Duration::from_secs(2));
    }
}
