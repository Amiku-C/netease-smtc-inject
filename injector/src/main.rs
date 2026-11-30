use std::ffi::c_void;
use std::os::windows::ffi::OsStrExt;
use std::path::PathBuf;
use std::process::exit;

use windows::core::{s, w};
use windows::Win32::Foundation::{CloseHandle, FARPROC};
use windows::Win32::System::Diagnostics::Debug::WriteProcessMemory;
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows::Win32::System::Memory::{
    VirtualAllocEx, VirtualFreeEx, MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE,
};
use windows::Win32::System::Threading::{
    CreateRemoteThread, OpenProcess, WaitForSingleObject, LPTHREAD_START_ROUTINE,
    PROCESS_CREATE_THREAD, PROCESS_QUERY_INFORMATION, PROCESS_VM_OPERATION, PROCESS_VM_READ,
    PROCESS_VM_WRITE,
};

fn main() {
    // 1. 定位 payload（网易云进程无防注入限制，普通用户权限即可注入，无需提权）
    let exe_dir = match std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()))
    {
        Some(d) => d,
        None => {
            eprintln!("无法定位 injector.exe 所在目录");
            exit(1);
        }
    };
    let dll_name = std::env::var("NCM_PAYLOAD_DLL").unwrap_or_else(|_| "payload.dll".to_string());
    let dll_path: PathBuf = exe_dir.join(dll_name);
    if !dll_path.exists() {
        eprintln!("找不到 DLL：{}", dll_path.display());
        exit(1);
    }

    // 4. 找主进程并注入
    let pid = match find_main_pid() {
        Some(p) => p,
        None => {
            eprintln!("未找到 cloudmusic.exe 主进程（请先启动网易云音乐）");
            exit(1);
        }
    };
    println!("[injector] 目标主进程 PID = {pid}");
    println!("[injector] payload = {}", dll_path.display());

    match inject(pid, &dll_path) {
        Ok(()) => println!("[injector] 注入成功，日志见 %LOCALAPPDATA%\\ncm-smtc-inject.log"),
        Err(e) => {
            eprintln!("[injector] 注入失败：{e}");
            exit(1);
        }
    }
}

/// 在进程快照里找 cloudmusic.exe 的主进程（父进程不是 cloudmusic.exe 的那个）。
fn find_main_pid() -> Option<u32> {
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0).ok()?;
        let mut entry = PROCESSENTRY32W::default();
        entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;

        let mut cloudmusic: Vec<(u32, u32)> = Vec::new();
        let mut ok = Process32FirstW(snap, &mut entry).is_ok();
        while ok {
            let name = wide_to_string(&entry.szExeFile);
            if name.eq_ignore_ascii_case("cloudmusic.exe") {
                cloudmusic.push((entry.th32ProcessID, entry.th32ParentProcessID));
            }
            ok = Process32NextW(snap, &mut entry).is_ok();
        }
        let _ = CloseHandle(snap);

        let pids: std::collections::HashSet<u32> =
            cloudmusic.iter().map(|(p, _)| *p).collect();
        cloudmusic
            .into_iter()
            .find(|(_, ppid)| !pids.contains(ppid))
            .map(|(p, _)| p)
    }
}

fn wide_to_string(buf: &[u16]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

/// 标准 DLL 注入：VirtualAllocEx 写 DLL 路径 → CreateRemoteThread 执行 LoadLibraryW。
fn inject(pid: u32, dll_path: &PathBuf) -> Result<(), String> {
    unsafe {
        let access = PROCESS_CREATE_THREAD
            | PROCESS_QUERY_INFORMATION
            | PROCESS_VM_OPERATION
            | PROCESS_VM_WRITE
            | PROCESS_VM_READ;
        let process = OpenProcess(access, false, pid)
            .map_err(|e| format!("OpenProcess 失败：{e}"))?;

        let wide: Vec<u16> = dll_path
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let path_bytes = wide.len() * 2;

        let remote = VirtualAllocEx(
            process,
            None,
            path_bytes,
            MEM_COMMIT | MEM_RESERVE,
            PAGE_READWRITE,
        );
        if remote.is_null() {
            let _ = CloseHandle(process);
            return Err("VirtualAllocEx 失败".into());
        }

        WriteProcessMemory(
            process,
            remote,
            wide.as_ptr() as *const c_void,
            path_bytes,
            None,
        )
        .map_err(|e| format!("WriteProcessMemory 失败：{e}"))?;

        let kernel32 = GetModuleHandleW(w!("kernel32.dll"))
            .map_err(|e| format!("GetModuleHandleW 失败：{e}"))?;
        let load_library_addr: FARPROC = GetProcAddress(kernel32, s!("LoadLibraryW"));
        let load_library: LPTHREAD_START_ROUTINE = std::mem::transmute(load_library_addr);

        let thread = CreateRemoteThread(process, None, 0, load_library, Some(remote), 0, None)
            .map_err(|e| format!("CreateRemoteThread 失败：{e}"))?;

        let _ = WaitForSingleObject(thread, 10000);
        let _ = VirtualFreeEx(process, remote, 0, MEM_RELEASE);
        let _ = CloseHandle(thread);
        let _ = CloseHandle(process);
        Ok(())
    }
}
