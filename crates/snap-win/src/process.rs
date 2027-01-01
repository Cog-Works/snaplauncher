//! Process listing and termination.
use std::collections::HashMap;
use std::io;

use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND, LPARAM};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
use windows::Win32::System::Threading::{
    GetCurrentProcessId, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_TERMINATE,
    TerminateProcess,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId, IsWindowVisible,
};
use windows::core::BOOL;

/// A running process shown in the process list.
#[derive(Clone, Debug, PartialEq)]
pub struct ProcessInfo {
    /// Process id.
    pub pid: u32,
    /// Executable file name, such as `explorer.exe`.
    pub name: String,
    /// Title of the first visible titled top-level window, if any.
    pub title: String,
    /// Working set memory in MiB.
    pub memory_mb: u64,
}

struct OwnedHandle(HANDLE);

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        if !self.0.0.is_null() {
            // SAFETY: the handle came from CreateToolhelp32Snapshot or OpenProcess and is closed once.
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
}

struct TitleContext {
    titles: HashMap<u32, String>,
    buffer: Vec<u16>,
}

unsafe extern "system" fn enum_window_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
    // SAFETY: lparam is the TitleContext pointer passed to EnumWindows for this call.
    let context = unsafe { &mut *(lparam.0 as *mut TitleContext) };
    // SAFETY: hwnd comes from EnumWindows and is a live top-level window.
    if !unsafe { IsWindowVisible(hwnd) }.as_bool() {
        return BOOL(1);
    }
    // SAFETY: hwnd is a live window.
    let length = unsafe { GetWindowTextLengthW(hwnd) };
    if length <= 0 {
        return BOOL(1);
    }
    let capacity = length as usize + 1;
    if context.buffer.len() < capacity {
        context.buffer.resize(capacity, 0);
    }
    // SAFETY: buffer has room for the title plus its NUL terminator.
    let copied = unsafe { GetWindowTextW(hwnd, &mut context.buffer[..capacity]) };
    if copied <= 0 {
        return BOOL(1);
    }
    let mut pid = 0u32;
    // SAFETY: hwnd is live and pid is a valid out-pointer.
    unsafe {
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
    }
    if pid == 0 {
        return BOOL(1);
    }
    if !context.titles.contains_key(&pid) {
        let title = String::from_utf16_lossy(&context.buffer[..copied as usize]);
        context.titles.insert(pid, title);
    }
    BOOL(1)
}

fn visible_titles() -> HashMap<u32, String> {
    let mut context = TitleContext {
        titles: HashMap::new(),
        buffer: vec![0u16; 256],
    };
    // SAFETY: context stays alive for the enumeration and the callback only touches it.
    let _ = unsafe {
        EnumWindows(
            Some(enum_window_proc),
            LPARAM(&mut context as *mut TitleContext as isize),
        )
    };
    context.titles
}

fn entry_name(entry: &PROCESSENTRY32W) -> String {
    let end = entry
        .szExeFile
        .iter()
        .position(|&unit| unit == 0)
        .unwrap_or(entry.szExeFile.len());
    String::from_utf16_lossy(&entry.szExeFile[..end])
}

fn memory_mb(pid: u32) -> u64 {
    // SAFETY: OpenProcess returns an owned handle or an error.
    let Ok(handle) = (unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }) else {
        return 0;
    };
    let _guard = OwnedHandle(handle);
    let mut counters = PROCESS_MEMORY_COUNTERS {
        cb: size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
        ..Default::default()
    };
    // SAFETY: handle is a live process handle and counters is a valid out-pointer.
    if unsafe {
        GetProcessMemoryInfo(
            handle,
            &mut counters,
            size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
        )
    }
    .is_err()
    {
        return 0;
    }
    (counters.WorkingSetSize as u64) / (1024 * 1024)
}

/// Running processes sorted by memory use descending, then executable name.
pub fn list() -> Vec<ProcessInfo> {
    // SAFETY: CreateToolhelp32Snapshot returns an owned snapshot handle or an error.
    let Ok(snapshot) = (unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }) else {
        return Vec::new();
    };
    let _snapshot = OwnedHandle(snapshot);
    let titles = visible_titles();
    let mut entry = PROCESSENTRY32W {
        dwSize: size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    // SAFETY: snapshot is a live process snapshot and entry is valid for writing.
    if unsafe { Process32FirstW(snapshot, &mut entry) }.is_err() {
        return Vec::new();
    }
    let mut processes = Vec::new();
    loop {
        let pid = entry.th32ProcessID;
        if pid != 0 && pid != 4 {
            processes.push(ProcessInfo {
                pid,
                name: entry_name(&entry),
                title: titles.get(&pid).cloned().unwrap_or_default(),
                memory_mb: memory_mb(pid),
            });
        }
        // SAFETY: snapshot is live and entry is valid for writing.
        if unsafe { Process32NextW(snapshot, &mut entry) }.is_err() {
            break;
        }
    }
    processes.sort_by(|a, b| {
        b.memory_mb
            .cmp(&a.memory_mb)
            .then_with(|| a.name.cmp(&b.name))
            .then_with(|| a.pid.cmp(&b.pid))
    });
    processes
}

/// Terminates the process with `pid`. Refuses this process and the system
/// idle processes.
pub fn end(pid: u32) -> io::Result<()> {
    // SAFETY: GetCurrentProcessId has no preconditions.
    let own = unsafe { GetCurrentProcessId() };
    if pid == 0 || pid == 4 || pid == own {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "cannot end this process",
        ));
    }
    // SAFETY: OpenProcess returns an owned handle or an error.
    let handle = unsafe { OpenProcess(PROCESS_TERMINATE, false, pid) }?;
    let _guard = OwnedHandle(handle);
    // SAFETY: handle is a live process handle with terminate access; 1 is the exit code.
    unsafe { TerminateProcess(handle, 1) }?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn list_includes_current_process_and_is_sorted_by_memory() {
        let processes = list();
        assert!(!processes.is_empty());
        let own = std::process::id();
        assert!(
            processes.iter().any(|process| process.pid == own),
            "the current process is missing from the list"
        );
        assert!(
            processes
                .windows(2)
                .all(|pair| pair[0].memory_mb >= pair[1].memory_mb)
        );
    }

    #[test]
    fn end_refuses_current_process_and_system_pids() {
        for pid in [0, 4, std::process::id()] {
            let error = end(pid).expect_err("must refuse protected pid");
            assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
        }
    }
}
