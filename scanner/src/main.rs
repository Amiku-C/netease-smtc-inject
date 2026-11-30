//! 网易云进程内存封面 URL 探针
//!
//! 跨进程扫描 cloudmusic.exe 主进程内存，dump 所有 music.126.net 相关 URL，
//! 用于验证「网易云进程内存里持有高清封面 URL」这一前提，并观察 URL 形态
//! （是否带 ?param= 低清参数）。

use std::collections::BTreeMap;
use std::ffi::c_void;

use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::System::Diagnostics::Debug::ReadProcessMemory;
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Memory::{
    VirtualQueryEx, MEMORY_BASIC_INFORMATION, MEM_COMMIT, PAGE_GUARD, PAGE_NOACCESS,
};
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_QUERY_INFORMATION, PROCESS_VM_READ,
};

const NEEDLE: &[u8] = b"music.126.net";

fn main() {
    let Some(pid) = find_main_pid() else {
        eprintln!("未找到 cloudmusic.exe 主进程");
        std::process::exit(1);
    };
    println!("目标主进程 PID = {pid}");

    let process = unsafe {
        OpenProcess(PROCESS_QUERY_INFORMATION | PROCESS_VM_READ, false, pid)
    };
    let Ok(process) = process else {
        eprintln!("OpenProcess 失败");
        std::process::exit(1);
    };

    let mut urls: BTreeMap<String, usize> = BTreeMap::new();
    scan(process, &mut urls);
    unsafe { let _ = CloseHandle(process); }

    println!("\n===== 内存中的 music.126.net URL（按出现频率降序）=====");
    let mut sorted: Vec<(&String, &usize)> = urls.iter().collect();
    sorted.sort_by(|a, b| b.1.cmp(a.1));
    for (u, n) in sorted {
        let tag = classify(u);
        println!("{tag} x{n}  {u}");
    }
}

fn classify(url: &str) -> &'static str {
    if url.contains("?imageView=") && url.contains("thumbnail=40y40") {
        "[40x40小图]"
    } else if url.contains("thumbnail=800y800") {
        "[800x800缩略]"
    } else if url.contains("?") {
        "[带参数]"
    } else {
        "[原图]"
    }
}

fn find_main_pid() -> Option<u32> {
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0).ok()?;
        let mut entry = PROCESSENTRY32W::default();
        entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        let mut list: Vec<(u32, u32)> = Vec::new();
        let mut ok = Process32FirstW(snap, &mut entry).is_ok();
        while ok {
            let name = wide_to_string(&entry.szExeFile);
            if name.eq_ignore_ascii_case("cloudmusic.exe") {
                list.push((entry.th32ProcessID, entry.th32ParentProcessID));
            }
            ok = Process32NextW(snap, &mut entry).is_ok();
        }
        let _ = CloseHandle(snap);
        let pids: std::collections::HashSet<u32> = list.iter().map(|(p, _)| *p).collect();
        list.into_iter()
            .find(|(_, ppid)| !pids.contains(ppid))
            .map(|(p, _)| p)
    }
}

fn wide_to_string(buf: &[u16]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

fn scan(process: HANDLE, urls: &mut BTreeMap<String, usize>) {
    let mut addr: usize = 0;
    let mut regions = 0usize;
    let mut readable = 0usize;
    loop {
        let mut mbi: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
        let n = unsafe {
            VirtualQueryEx(
                process,
                Some(addr as *const c_void),
                &mut mbi,
                std::mem::size_of::<MEMORY_BASIC_INFORMATION>(),
            )
        };
        if n == 0 {
            break;
        }
        let base = mbi.BaseAddress as usize;
        let size = mbi.RegionSize;
        regions += 1;

        let is_commit = mbi.State == MEM_COMMIT;
        let no_access = (mbi.Protect & PAGE_NOACCESS).0 != 0;
        let guard = (mbi.Protect & PAGE_GUARD).0 != 0;
        if is_commit && !no_access && !guard {
            readable += 1;
            let mut offset = 0usize;
            while offset < size {
                let chunk = (size - offset).min(4 * 1024 * 1024);
                let mut buf = vec![0u8; chunk];
                let mut read = 0usize;
                let ok = unsafe {
                    ReadProcessMemory(
                        process,
                        (base + offset) as *const c_void,
                        buf.as_mut_ptr() as *mut c_void,
                        chunk,
                        Some(&mut read),
                    )
                };
                if ok.is_ok() && read > 0 {
                    scan_chunk(&buf[..read], urls);
                }
                offset += chunk;
            }
        }

        addr = base + size;
        if addr >= 0x0000_7FFF_FFFF_0000 {
            break;
        }
    }
    eprintln!("扫描完成：共 {regions} 个区域，可读 {readable} 个");
}

fn scan_chunk(buf: &[u8], urls: &mut BTreeMap<String, usize>) {
    let mut i = 0;
    while i + NEEDLE.len() <= buf.len() {
        if &buf[i..i + NEEDLE.len()] == NEEDLE {
            if let Some(url) = extract_url(buf, i) {
                if looks_like_cover(&url) {
                    *urls.entry(url).or_insert(0) += 1;
                }
            }
        }
        i += 1;
    }
}

fn extract_url(buf: &[u8], hit: usize) -> Option<String> {
    // 向前找 http:// 或 https://
    let mut start = hit;
    let mut has_scheme = false;
    while start > 0 {
        if start >= 7 && &buf[start - 7..start] == b"http://" {
            start -= 7;
            has_scheme = true;
            break;
        }
        if start >= 8 && &buf[start - 8..start] == b"https://" {
            start -= 8;
            has_scheme = true;
            break;
        }
        let prev = buf[start - 1];
        if prev == 0 || prev == b' ' || prev == b'"' || prev == b'\'' || prev > 0x7f {
            break;
        }
        start -= 1;
        if hit - start > 64 {
            break;
        }
    }
    if !has_scheme {
        return None;
    }
    // 向后找结束
    let mut end = hit + NEEDLE.len();
    while end < buf.len() {
        let c = buf[end];
        if c == 0 || c == b' ' || c == b'"' || c == b'\'' || c == b'<' || c == b'>' || c > 0x7f {
            break;
        }
        end += 1;
        if end - start > 512 {
            break;
        }
    }
    Some(String::from_utf8_lossy(&buf[start..end]).to_string())
}

fn looks_like_cover(url: &str) -> bool {
    // 封面 URL 特征：路径以 .jpg/.jpeg 结尾（可能带 ?param=）
    let path = url.split('?').next().unwrap_or(url).to_ascii_lowercase();
    path.ends_with(".jpg") || path.ends_with(".jpeg") || path.contains("1099511")
}
