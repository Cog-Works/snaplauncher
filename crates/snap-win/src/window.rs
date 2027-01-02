//! Other apps' windows, and the launcher's own.
use core::ffi::c_void;
use snap_core::config::PresetWindow;
use snap_core::model::{OpenWindow, Placement};
use std::collections::{HashMap, hash_map::Entry};
use std::io;
use std::path::PathBuf;
use std::sync::{LazyLock, Mutex};

use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND, LPARAM, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITOR_DEFAULTTONEAREST,
    MONITOR_DEFAULTTOPRIMARY, MONITORINFO, MonitorFromPoint, MonitorFromWindow,
};
use windows::Win32::System::Threading::{
    AttachThreadInput, GetCurrentProcessId, GetCurrentThreadId, OpenProcess, PROCESS_NAME_WIN32,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_TERMINATE, QueryFullProcessImageNameW,
    TerminateProcess,
};
use windows::Win32::UI::WindowsAndMessaging::{
    BringWindowToTop, EnumWindows, GWL_EXSTYLE, GWL_STYLE, GetClassNameW, GetCursorPos,
    GetForegroundWindow, GetWindowLongPtrW, GetWindowRect, GetWindowTextLengthW, GetWindowTextW,
    GetWindowThreadProcessId, HWND_NOTOPMOST, HWND_TOPMOST, IsHungAppWindow, IsIconic, IsWindow,
    IsWindowVisible, IsZoomed, PostMessageW, SW_MAXIMIZE, SW_MINIMIZE, SW_RESTORE,
    SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SetForegroundWindow,
    SetWindowLongPtrW, SetWindowPos, ShowWindow, WM_CLOSE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_OVERLAPPEDWINDOW, WS_THICKFRAME,
};
use windows::core::{BOOL, PWSTR};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Rect {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

impl Rect {
    fn from_rect(rect: RECT) -> Self {
        Self {
            left: rect.left,
            top: rect.top,
            right: rect.right,
            bottom: rect.bottom,
        }
    }

    fn xywh(x: i32, y: i32, width: i32, height: i32) -> Self {
        Self {
            left: x,
            top: y,
            right: x + width,
            bottom: y + height,
        }
    }

    fn width(self) -> i32 {
        self.right - self.left
    }

    fn height(self) -> i32 {
        self.bottom - self.top
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Insets {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

fn frame_insets(window: Rect, visible: Rect) -> Insets {
    Insets {
        left: visible.left - window.left,
        top: visible.top - window.top,
        right: window.right - visible.right,
        bottom: window.bottom - visible.bottom,
    }
}

fn expand_for_frame(target: Rect, insets: Insets) -> Rect {
    Rect {
        left: target.left - insets.left,
        top: target.top - insets.top,
        right: target.right + insets.right,
        bottom: target.bottom + insets.bottom,
    }
}

fn span(origin: i32, length: i32, start: i32, end: i32, denominator: i32) -> (i32, i32) {
    let origin = i64::from(origin);
    let length = i64::from(length);
    let denominator = i64::from(denominator);
    let first = origin + length * i64::from(start) / denominator;
    let last = origin + length * i64::from(end) / denominator;
    (first as i32, (last - first) as i32)
}

fn placement_rect(
    current: Rect,
    work: Rect,
    placement: Placement,
    next_work: Option<Rect>,
) -> Rect {
    let width = work.width().max(0);
    let height = work.height().max(0);
    let (half_left_x, half_left_w) = span(work.left, width, 0, 1, 2);
    let (half_right_x, half_right_w) = span(work.left, width, 1, 2, 2);
    let (top_y, top_h) = span(work.top, height, 0, 1, 2);
    let (bottom_y, bottom_h) = span(work.top, height, 1, 2, 2);
    let (left_x, left_w) = span(work.left, width, 0, 1, 3);
    let (center_x, center_w) = span(work.left, width, 1, 2, 3);
    let (right_x, right_w) = span(work.left, width, 2, 3, 3);
    match placement {
        Placement::LeftHalf => Rect::xywh(half_left_x, work.top, half_left_w, height),
        Placement::RightHalf => Rect::xywh(half_right_x, work.top, half_right_w, height),
        Placement::TopHalf => Rect::xywh(work.left, top_y, width, top_h),
        Placement::BottomHalf => Rect::xywh(work.left, bottom_y, width, bottom_h),
        Placement::TopLeft => Rect::xywh(half_left_x, top_y, half_left_w, top_h),
        Placement::TopRight => Rect::xywh(half_right_x, top_y, half_right_w, top_h),
        Placement::BottomLeft => Rect::xywh(half_left_x, bottom_y, half_left_w, bottom_h),
        Placement::BottomRight => Rect::xywh(half_right_x, bottom_y, half_right_w, bottom_h),
        Placement::LeftThird => Rect::xywh(left_x, work.top, left_w, height),
        Placement::CenterThird => Rect::xywh(center_x, work.top, center_w, height),
        Placement::RightThird => Rect::xywh(right_x, work.top, right_w, height),
        Placement::Maximize => work,
        Placement::Center => {
            let cw = current.width().min(width).max(0);
            let ch = current.height().min(height).max(0);
            let x = work.left + (width - cw) / 2;
            let y = work.top + (height - ch) / 2;
            Rect::xywh(x, y, cw, ch)
        }
        Placement::Restore => current,
        Placement::NextDisplay => {
            let destination = next_work.unwrap_or(work);
            let cw = current.width().max(0);
            let ch = current.height().max(0);
            let offset_x = current.left - work.left;
            let offset_y = current.top - work.top;
            let max_x = (destination.right - cw).max(destination.left);
            let max_y = (destination.bottom - ch).max(destination.top);
            let x = (destination.left + offset_x).clamp(destination.left, max_x);
            let y = (destination.top + offset_y).clamp(destination.top, max_y);
            Rect::xywh(x, y, cw, ch)
        }
    }
}

struct OwnedHandle(isize);

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        if self.0 != 0 {
            // SAFETY: the handle was opened by OpenProcess and not closed elsewhere.
            unsafe {
                let _ = CloseHandle(HANDLE(self.0 as *mut c_void));
            }
        }
    }
}

fn window_title(hwnd: HWND, buffer: &mut Vec<u16>) -> Option<String> {
    // SAFETY: hwnd is a live window handle supplied by the caller or EnumWindows.
    let length = unsafe { GetWindowTextLengthW(hwnd) };
    if length <= 0 {
        return None;
    }
    let capacity = length as usize + 1;
    if buffer.len() < capacity {
        buffer.resize(capacity, 0);
    }
    // SAFETY: buffer has room for the title plus NUL terminator.
    let copied = unsafe { GetWindowTextW(hwnd, &mut buffer[..capacity]) };
    if copied <= 0 {
        return None;
    }
    Some(String::from_utf16_lossy(&buffer[..copied as usize]))
}

fn process_exe(pid: u32, buffer: &mut Vec<u16>) -> Option<PathBuf> {
    // SAFETY: OpenProcess only queries the process id; failure returns Err.
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.ok()?;
    let _guard = OwnedHandle(handle.0 as isize);
    buffer.resize(32768, 0);
    let mut length = buffer.len() as u32;
    // SAFETY: handle is a valid process handle; buffer and length are valid for writing.
    if unsafe {
        QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_WIN32,
            PWSTR(buffer.as_mut_ptr()),
            &mut length,
        )
    }
    .is_err()
    {
        return None;
    }
    Some(PathBuf::from(String::from_utf16_lossy(
        &buffer[..length as usize],
    )))
}

struct ListContext {
    own_pid: u32,
    windows: Vec<OpenWindow>,
    first_by_pid: HashMap<u32, usize>,
    buffer: Vec<u16>,
}

unsafe extern "system" fn enum_window_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
    // SAFETY: lparam is the ListContext pointer passed to EnumWindows for this call.
    let context = unsafe { &mut *(lparam.0 as *mut ListContext) };
    // SAFETY: hwnd comes from EnumWindows.
    if !unsafe { IsWindowVisible(hwnd) }.as_bool() {
        return BOOL(1);
    }
    // SAFETY: hwnd is a live top-level window.
    let ex_style = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as u32;
    if ex_style & WS_EX_TOOLWINDOW.0 != 0 {
        return BOOL(1);
    }
    let mut cloaked = 0u32;
    // SAFETY: cloaked is a valid u32 out-pointer for DWMWA_CLOAKED.
    if unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED,
            &mut cloaked as *mut u32 as *mut c_void,
            size_of::<u32>() as u32,
        )
    }
    .is_ok()
        && cloaked != 0
    {
        return BOOL(1);
    }
    let Some(title) = window_title(hwnd, &mut context.buffer) else {
        return BOOL(1);
    };
    let mut pid = 0u32;
    // SAFETY: pid is a valid out-pointer and hwnd is a live window.
    unsafe {
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
    }
    if pid == 0 || pid == context.own_pid {
        return BOOL(1);
    }
    // The first window owns the cached path, including an empty path on failure.
    let exe = match context.first_by_pid.entry(pid) {
        Entry::Occupied(first) => context.windows[*first.get()].exe.clone(),
        Entry::Vacant(first) => {
            first.insert(context.windows.len());
            process_exe(pid, &mut context.buffer).unwrap_or_default()
        }
    };
    context.windows.push(OpenWindow {
        hwnd: hwnd.0 as isize,
        title,
        exe,
    });
    BOOL(1)
}

/// Alt+Tab's windows, front to back: visible, titled, not tool windows, not
/// cloaked, not this process's.
pub fn list() -> Vec<OpenWindow> {
    // SAFETY: GetCurrentProcessId has no preconditions.
    let own_pid = unsafe { GetCurrentProcessId() };
    let mut context = ListContext {
        own_pid,
        windows: Vec::new(),
        first_by_pid: HashMap::new(),
        buffer: Vec::new(),
    };
    // SAFETY: context stays alive for the duration of EnumWindows.
    let _ = unsafe {
        EnumWindows(
            Some(enum_window_proc),
            LPARAM(&mut context as *mut ListContext as isize),
        )
    };
    context.windows
}

struct Monitors {
    list: Vec<(HMONITOR, Rect)>,
}

unsafe extern "system" fn enum_monitor_proc(
    monitor: HMONITOR,
    _hdc: HDC,
    _rect: *mut RECT,
    lparam: LPARAM,
) -> BOOL {
    // SAFETY: lparam is the Monitors pointer passed to EnumDisplayMonitors for this call.
    let context = unsafe { &mut *(lparam.0 as *mut Monitors) };
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: info is a valid MONITORINFO with cbSize set.
    if unsafe { GetMonitorInfoW(monitor, &mut info) }.as_bool() {
        context.list.push((monitor, Rect::from_rect(info.rcWork)));
    }
    BOOL(1)
}

fn monitor_rect(monitor: HMONITOR) -> Option<Rect> {
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: info is a valid MONITORINFO with cbSize set.
    if unsafe { GetMonitorInfoW(monitor, &mut info) }.as_bool() {
        Some(Rect::from_rect(info.rcMonitor))
    } else {
        None
    }
}

fn monitor_work_area(monitor: HMONITOR) -> Option<Rect> {
    if monitor.0.is_null() {
        return None;
    }
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: info is a valid MONITORINFO with cbSize set.
    if unsafe { GetMonitorInfoW(monitor, &mut info) }.as_bool() {
        Some(Rect::from_rect(info.rcWork))
    } else {
        None
    }
}

fn next_monitor_work(current: HMONITOR) -> Option<Rect> {
    let mut context = Monitors { list: Vec::new() };
    // SAFETY: context stays alive for the duration of EnumDisplayMonitors.
    let _ = unsafe {
        EnumDisplayMonitors(
            None,
            None,
            Some(enum_monitor_proc),
            LPARAM(&mut context as *mut Monitors as isize),
        )
    };
    if context.list.len() <= 1 {
        return None;
    }
    let index = context
        .list
        .iter()
        .position(|(monitor, _)| *monitor == current)
        .unwrap_or(0);
    let next = (index + 1) % context.list.len();
    Some(context.list[next].1)
}

fn require_window(hwnd: isize) -> io::Result<HWND> {
    let target = HWND(hwnd as *mut c_void);
    // SAFETY: IsWindow validates the caller-provided handle.
    if !unsafe { IsWindow(Some(target)) }.as_bool() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "window does not exist",
        ));
    }
    Ok(target)
}

/// Monitors sorted left to right, top to bottom, with their work areas.
fn sorted_monitor_works() -> Vec<(HMONITOR, Rect)> {
    let mut context = Monitors { list: Vec::new() };
    // SAFETY: context stays alive for the duration of EnumDisplayMonitors.
    let _ = unsafe {
        EnumDisplayMonitors(
            None,
            None,
            Some(enum_monitor_proc),
            LPARAM(&mut context as *mut Monitors as isize),
        )
    };
    sort_monitors(&mut context.list);
    context.list
}

fn sort_monitors(list: &mut [(HMONITOR, Rect)]) {
    list.sort_by_key(|(_, rect)| (rect.left, rect.top));
}

fn centered_in_work(size: (i32, i32), work: Rect) -> Rect {
    let work_width = work.width().max(0);
    let work_height = work.height().max(0);
    let width = size.0.clamp(0, work_width);
    let height = size.1.clamp(0, work_height);
    let left = work.left + (work_width - width) / 2;
    let top = work.top + (work_height - height) / 2;
    Rect {
        left,
        top,
        right: left + width,
        bottom: top + height,
    }
}

fn window_rect(hwnd: HWND) -> io::Result<Rect> {
    let mut rect = RECT::default();
    // SAFETY: rect is a valid RECT out-pointer for the live window.
    unsafe { GetWindowRect(hwnd, &mut rect)? };
    Ok(Rect::from_rect(rect))
}

fn extended_frame(hwnd: HWND) -> Option<Rect> {
    let mut rect = RECT::default();
    // SAFETY: rect is a valid RECT out-pointer for the live window.
    if unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            &mut rect as *mut RECT as *mut c_void,
            size_of::<RECT>() as u32,
        )
    }
    .is_ok()
    {
        let visible = Rect::from_rect(rect);
        if visible.width() > 0 && visible.height() > 0 {
            return Some(visible);
        }
    }
    None
}

struct AttachedInput {
    current: u32,
    other: u32,
    attached: bool,
}

impl Drop for AttachedInput {
    fn drop(&mut self) {
        if self.attached {
            // SAFETY: this pair was attached by AttachThreadInput in focus().
            unsafe {
                let _ = AttachThreadInput(self.current, self.other, false);
            }
        }
    }
}

/// Whether it can take the keyboard back: still there and on screen.
pub fn is_usable(hwnd: isize) -> bool {
    let target = HWND(hwnd as *mut c_void);
    // SAFETY: both validate the handle they are given.
    unsafe { IsWindow(Some(target)).as_bool() && IsWindowVisible(target).as_bool() }
}

/// Whether `hwnd` is the window in front now.
pub fn is_front(hwnd: isize) -> bool {
    // SAFETY: GetForegroundWindow has no preconditions.
    unsafe { GetForegroundWindow() }.0 as isize == hwnd
}

/// Restores it if minimized and brings it to the front.
pub fn focus(hwnd: isize) -> io::Result<()> {
    let target = HWND(hwnd as *mut c_void);
    // SAFETY: IsWindow validates the caller-provided handle.
    if !unsafe { IsWindow(Some(target)) }.as_bool() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "window does not exist",
        ));
    }
    // SAFETY: target is a live window.
    if unsafe { IsIconic(target) }.as_bool() {
        // SAFETY: target is a live window; SW_RESTORE restores minimized windows.
        unsafe {
            let _ = ShowWindow(target, SW_RESTORE);
        }
    }
    // SAFETY: GetForegroundWindow has no preconditions.
    if unsafe { GetForegroundWindow() } == target {
        return Ok(());
    }
    // SAFETY: target is a live window; GetForegroundWindow has no preconditions.
    if unsafe { SetForegroundWindow(target).as_bool() && GetForegroundWindow() == target } {
        return Ok(());
    }
    // SAFETY: GetForegroundWindow has no preconditions.
    let foreground = unsafe { GetForegroundWindow() };
    let foreground_thread = if foreground.0.is_null() {
        0
    } else {
        // SAFETY: foreground is a live window; None only omits the process id output.
        unsafe { GetWindowThreadProcessId(foreground, None) }
    };
    // SAFETY: GetCurrentThreadId has no preconditions.
    let current_thread = unsafe { GetCurrentThreadId() };
    // Attached to a hung app's input, this thread would hang with it.
    // SAFETY: only reads the window's state.
    let hung = unsafe { IsHungAppWindow(foreground) }.as_bool();
    let attached = if foreground_thread != 0 && foreground_thread != current_thread && !hung {
        // SAFETY: attaching the two GUI threads lets us survive the foreground lock.
        unsafe { AttachThreadInput(current_thread, foreground_thread, true) }.as_bool()
    } else {
        false
    };
    let _guard = AttachedInput {
        current: current_thread,
        other: foreground_thread,
        attached,
    };
    // SAFETY: target is a live window; the attach above grants foreground permission.
    unsafe {
        let _ = SetForegroundWindow(target);
        let _ = BringWindowToTop(target);
    }
    // SAFETY: GetForegroundWindow has no preconditions.
    let now_front = unsafe { GetForegroundWindow() } == target;
    if now_front {
        Ok(())
    } else {
        Err(io::Error::other("could not bring window to the foreground"))
    }
}

/// Posts WM_CLOSE.
pub fn close(hwnd: isize) -> io::Result<()> {
    let target = HWND(hwnd as *mut c_void);
    // SAFETY: PostMessageW accepts any window handle and reports invalid handles as Err.
    unsafe {
        PostMessageW(Some(target), WM_CLOSE, WPARAM(0), LPARAM(0))?;
    }
    Ok(())
}

/// Terminates the process that owns the window.
pub fn end_task(hwnd: isize) -> io::Result<()> {
    let target = HWND(hwnd as *mut c_void);
    let mut pid = 0u32;
    // SAFETY: GetWindowThreadProcessId writes the process id only for a live handle.
    unsafe { GetWindowThreadProcessId(target, Some(&mut pid)) };
    if pid == 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "window does not exist",
        ));
    }
    // SAFETY: GetCurrentProcessId has no preconditions.
    let own = unsafe { GetCurrentProcessId() };
    if pid == own {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "cannot end this process",
        ));
    }
    // SAFETY: OpenProcess returns a valid handle or an error.
    let handle = unsafe { OpenProcess(PROCESS_TERMINATE, false, pid) }?;
    let _guard = OwnedHandle(handle.0 as isize);
    // SAFETY: handle is valid for the guard's lifetime; 1 is the exit code.
    unsafe { TerminateProcess(handle, 1) }?;
    Ok(())
}

/// Minimizes the window.
pub fn minimize(hwnd: isize) -> io::Result<()> {
    let target = require_window(hwnd)?;
    // SAFETY: target is a live window.
    unsafe {
        let _ = ShowWindow(target, SW_MINIMIZE);
    }
    Ok(())
}

/// Toggles whether the window stays above other windows, returning the new state.
pub fn toggle_always_on_top(hwnd: isize) -> io::Result<bool> {
    let target = require_window(hwnd)?;
    // SAFETY: target is a live window; GWL_EXSTYLE reads its extended style.
    let ex_style = unsafe { GetWindowLongPtrW(target, GWL_EXSTYLE) };
    let was_topmost = (ex_style as u32) & WS_EX_TOPMOST.0 != 0;
    let insert_after = if was_topmost {
        HWND_NOTOPMOST
    } else {
        HWND_TOPMOST
    };
    // SAFETY: target is live; only the topmost state changes.
    unsafe {
        SetWindowPos(
            target,
            Some(insert_after),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        )?;
    }
    Ok(!was_topmost)
}

type FullscreenState = (isize, i32, i32, i32, i32);

static FULLSCREEN: LazyLock<Mutex<HashMap<isize, FullscreenState>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// Toggles borderless fullscreen, returning whether the window is now fullscreen.
pub fn toggle_fullscreen(hwnd: isize) -> io::Result<bool> {
    let target = require_window(hwnd)?;
    let exiting = {
        let mut states = FULLSCREEN
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        states.remove(&hwnd)
    };
    if let Some((style, left, top, right, bottom)) = exiting {
        // SAFETY: target is live; style is the value read from this window on entry.
        unsafe {
            SetWindowLongPtrW(target, GWL_STYLE, style);
        }
        // SAFETY: target is live; the stored rect is its rect before fullscreen.
        unsafe {
            SetWindowPos(
                target,
                None,
                left,
                top,
                right - left,
                bottom - top,
                SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
            )?;
        }
        return Ok(false);
    }
    // SAFETY: target is a live window; GWL_STYLE reads its style.
    let style = unsafe { GetWindowLongPtrW(target, GWL_STYLE) };
    let current = window_rect(target)?;
    // SAFETY: MonitorFromWindow with MONITOR_DEFAULTTONEAREST always yields a monitor.
    let monitor = unsafe { MonitorFromWindow(target, MONITOR_DEFAULTTONEAREST) };
    let area =
        monitor_rect(monitor).ok_or_else(|| io::Error::other("monitor bounds unavailable"))?;
    {
        let mut states = FULLSCREEN
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        states.insert(
            hwnd,
            (
                style,
                current.left,
                current.top,
                current.right,
                current.bottom,
            ),
        );
    }
    let new_style = style & !((WS_OVERLAPPEDWINDOW.0 | WS_THICKFRAME.0) as isize);
    // SAFETY: target is live; new_style only removes the frame styles, keeping WS_VISIBLE.
    unsafe {
        SetWindowLongPtrW(target, GWL_STYLE, new_style);
    }
    // SAFETY: target is live; area is its monitor's full bounds.
    let positioned = unsafe {
        SetWindowPos(
            target,
            None,
            area.left,
            area.top,
            area.width(),
            area.height(),
            SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
        )
    };
    if let Err(err) = positioned {
        // SAFETY: target is live; restoring the saved style undoes the partial change.
        unsafe {
            SetWindowLongPtrW(target, GWL_STYLE, style);
        }
        let mut states = FULLSCREEN
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        states.remove(&hwnd);
        return Err(err.into());
    }
    Ok(true)
}

/// Moves the window to the display at `index` (monitors sorted by left, then
/// top), keeping its size and centring it in that display's work area.
pub fn move_to_display(hwnd: isize, index: usize) -> io::Result<()> {
    let target = require_window(hwnd)?;
    let monitors = sorted_monitor_works();
    let Some((_, work)) = monitors.get(index) else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "display does not exist",
        ));
    };
    let raw = window_rect(target)?;
    let rect = centered_in_work((raw.width(), raw.height()), *work);
    // SAFETY: target is a live window; rect lies within the chosen work area.
    unsafe {
        SetWindowPos(
            target,
            None,
            rect.left,
            rect.top,
            rect.width(),
            rect.height(),
            SWP_NOZORDER | SWP_NOACTIVATE,
        )?;
    }
    Ok(())
}

/// The work area `(left, top, right, bottom)` of the display the window is on.
pub fn monitor_work_for_window(hwnd: isize) -> Option<(i32, i32, i32, i32)> {
    let target = HWND(hwnd as *mut c_void);
    // SAFETY: MonitorFromWindow tolerates any handle and DEFAULTTONEAREST falls back.
    let monitor = unsafe { MonitorFromWindow(target, MONITOR_DEFAULTTONEAREST) };
    let work = monitor_work_area(monitor)?;
    Some((work.left, work.top, work.right, work.bottom))
}

/// The work area `(left, top, right, bottom)` of the primary display.
pub fn primary_work_area() -> Option<(i32, i32, i32, i32)> {
    // SAFETY: the origin with MONITOR_DEFAULTTOPRIMARY yields the primary monitor.
    let monitor = unsafe { MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY) };
    let work = monitor_work_area(monitor)?;
    Some((work.left, work.top, work.right, work.bottom))
}

/// Within its monitor's work area, allowing for DWM's invisible borders.
pub fn place(hwnd: isize, placement: Placement) -> io::Result<()> {
    let target = HWND(hwnd as *mut c_void);
    // SAFETY: IsWindow validates the caller-provided handle.
    if !unsafe { IsWindow(Some(target)) }.as_bool() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "window does not exist",
        ));
    }
    // SAFETY: target is a live window; SW_RESTORE leaves maximized windows in their normal size.
    if unsafe { IsZoomed(target) }.as_bool() {
        // SAFETY: target is a live window.
        unsafe {
            let _ = ShowWindow(target, SW_RESTORE);
        }
    }
    match placement {
        Placement::Maximize => {
            // SAFETY: target is a live window.
            unsafe {
                let _ = ShowWindow(target, SW_MAXIMIZE);
            }
            return Ok(());
        }
        Placement::Restore => {
            // SAFETY: target is a live window.
            unsafe {
                let _ = ShowWindow(target, SW_RESTORE);
            }
            return Ok(());
        }
        _ => {}
    }
    let raw = window_rect(target)?;
    let visible = extended_frame(target).unwrap_or(raw);
    // SAFETY: target is a live window; the nearest monitor is returned even off-screen.
    let monitor = unsafe { MonitorFromWindow(target, MONITOR_DEFAULTTONEAREST) };
    let work = monitor_work_area(monitor)
        .ok_or_else(|| io::Error::other("monitor work area unavailable"))?;
    let next = if placement == Placement::NextDisplay {
        next_monitor_work(monitor)
    } else {
        None
    };
    let target_rect = placement_rect(visible, work, placement, next);
    let insets = frame_insets(raw, visible);
    let window_target = expand_for_frame(target_rect, insets);
    // SAFETY: target is a live window; the coordinates come from its monitor work area.
    unsafe {
        SetWindowPos(
            target,
            None,
            window_target.left,
            window_target.top,
            window_target.width(),
            window_target.height(),
            SWP_NOZORDER | SWP_NOACTIVATE,
        )?;
    }
    Ok(())
}

struct OwnContext<'a> {
    own_pid: u32,
    title: &'a str,
    found: Option<isize>,
    buffer: Vec<u16>,
}

unsafe extern "system" fn own_window_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
    // SAFETY: lparam is the OwnContext pointer passed to EnumWindows for this call.
    let context = unsafe { &mut *(lparam.0 as *mut OwnContext) };
    let mut pid = 0u32;
    // SAFETY: pid is a valid out-pointer and hwnd is a live top-level window.
    unsafe {
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
    }
    if pid == context.own_pid
        && context.found.is_none()
        && window_title(hwnd, &mut context.buffer).as_deref() == Some(context.title)
    {
        context.found = Some(hwnd.0 as isize);
    }
    BOOL(1)
}

/// This process's top-level window titled `title`.
pub fn own(title: &str) -> Option<isize> {
    // SAFETY: GetCurrentProcessId has no preconditions.
    let own_pid = unsafe { GetCurrentProcessId() };
    let mut context = OwnContext {
        own_pid,
        title,
        found: None,
        buffer: Vec::new(),
    };
    // SAFETY: context stays alive for the duration of EnumWindows.
    let _ = unsafe {
        EnumWindows(
            Some(own_window_proc),
            LPARAM(&mut context as *mut OwnContext as isize),
        )
    };
    context.found
}

/// Visible normal top-level windows, front to back, for saving a layout.
///
/// Shell surfaces (the desktop, taskbar and Start/Search hosts) are left out.
pub fn capture_layout() -> Vec<PresetWindow> {
    let mut entries = Vec::new();
    for window in list() {
        let Some(exe) = exe_file_name(&window.exe) else {
            continue;
        };
        let target = HWND(window.hwnd as *mut c_void);
        // SAFETY: hwnd came from EnumWindows in list() and names a live window.
        if unsafe { IsIconic(target) }.as_bool() {
            continue;
        }
        let class = window_class(target);
        if is_shell_surface(&exe, &window.title, &class) {
            continue;
        }
        let Ok(rect) = window_rect(target) else {
            continue;
        };
        let width = rect.width();
        let height = rect.height();
        if width <= 0 || height <= 0 {
            continue;
        }
        entries.push(PresetWindow {
            exe,
            title: window.title,
            x: rect.left,
            y: rect.top,
            width,
            height,
        });
    }
    entries
}

/// Moves matching visible windows back to stored bounds, restoring minimized
/// ones first. Returns how many windows were moved.
pub fn restore_layout(presets: &[PresetWindow]) -> io::Result<usize> {
    let current = list();
    let candidates: Vec<(String, String)> = current
        .iter()
        .map(|window| {
            (
                exe_file_name(&window.exe).unwrap_or_default(),
                window.title.clone(),
            )
        })
        .collect();
    let mut used = vec![false; current.len()];
    let mut moved = 0usize;
    let mut last_error: Option<io::Error> = None;
    for preset in presets {
        let Some(index) = choose_window(&candidates, &mut used, &preset.exe, &preset.title) else {
            continue;
        };
        if preset.width <= 0 || preset.height <= 0 {
            continue;
        }
        let target = HWND(current[index].hwnd as *mut c_void);
        // SAFETY: hwnd came from list() and names a live window; restoring does not close it.
        unsafe {
            let _ = ShowWindow(target, SW_RESTORE);
        }
        // SAFETY: hwnd is a live window; the stored bounds passed validation above.
        match unsafe {
            SetWindowPos(
                target,
                None,
                preset.x,
                preset.y,
                preset.width,
                preset.height,
                SWP_NOZORDER | SWP_NOACTIVATE,
            )
        } {
            Ok(()) => moved += 1,
            Err(error) => {
                last_error.get_or_insert_with(|| error.into());
            }
        }
    }
    if moved == 0
        && let Some(error) = last_error
    {
        return Err(error);
    }
    Ok(moved)
}

fn exe_file_name(path: &std::path::Path) -> Option<String> {
    path.file_name()
        .and_then(|name| name.to_str())
        .map(str::to_owned)
}

fn window_class(hwnd: HWND) -> String {
    let mut buffer = [0u16; 256];
    // SAFETY: buffer is a valid writable slice for GetClassNameW.
    let length = unsafe { GetClassNameW(hwnd, &mut buffer) };
    if length <= 0 {
        return String::new();
    }
    String::from_utf16_lossy(&buffer[..length as usize])
}

fn is_shell_surface(exe: &str, title: &str, class: &str) -> bool {
    let lower_exe = exe.to_ascii_lowercase();
    if matches!(
        lower_exe.as_str(),
        "shellexperiencehost.exe"
            | "startmenuexperiencehost.exe"
            | "searchhost.exe"
            | "lockapp.exe"
            | "textinputhost.exe"
    ) {
        return true;
    }
    if lower_exe == "explorer.exe" {
        if title == "Program Manager" {
            return true;
        }
        if matches!(
            class,
            "Progman" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd" | "WorkerW"
        ) {
            return true;
        }
    }
    false
}

fn choose_window(
    candidates: &[(String, String)],
    used: &mut [bool],
    exe: &str,
    title: &str,
) -> Option<usize> {
    let exe = exe.trim();
    if exe.is_empty() || candidates.len() != used.len() {
        return None;
    }
    if !title.trim().is_empty() {
        let titled = (0..candidates.len()).find(|&index| {
            !used[index]
                && candidates[index].0.eq_ignore_ascii_case(exe)
                && candidates[index].1.eq_ignore_ascii_case(title)
        });
        if let Some(index) = titled {
            used[index] = true;
            return Some(index);
        }
    }
    let fallback = (0..candidates.len())
        .find(|&index| !used[index] && candidates[index].0.eq_ignore_ascii_case(exe))?;
    used[fallback] = true;
    Some(fallback)
}

/// Physical (x, y) that centres a window of physical `size` horizontally,
/// a fifth of the way down the monitor under the pointer.
pub fn launcher_position(size: (u32, u32)) -> (i32, i32) {
    let mut point = POINT::default();
    // SAFETY: point is a valid POINT out-pointer.
    if unsafe { GetCursorPos(&mut point) }.is_err() {
        point = POINT { x: 0, y: 0 };
    }
    // SAFETY: MonitorFromPoint with MONITOR_DEFAULTTONEAREST always returns a monitor or null.
    let monitor = unsafe { MonitorFromPoint(point, MONITOR_DEFAULTTONEAREST) };
    let Some(work) = monitor_work_area(monitor) else {
        // SAFETY: MonitorFromPoint with MONITOR_DEFAULTTOPRIMARY may still yield a monitor.
        let primary = unsafe { MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY) };
        let Some(work) = monitor_work_area(primary) else {
            return (0, 0);
        };
        return position_in_work(size, work);
    };
    position_in_work(size, work)
}

fn position_in_work(size: (u32, u32), work: Rect) -> (i32, i32) {
    let width = i64::from(work.width().max(0));
    let height = i64::from(work.height().max(0));
    let window_width = i64::from(size.0.min(i32::MAX as u32));
    let x = i64::from(work.left) + (width - window_width) / 2;
    let y = i64::from(work.top) + height / 5;
    (x as i32, y as i32)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn work() -> Rect {
        Rect {
            left: 0,
            top: 0,
            right: 1200,
            bottom: 800,
        }
    }

    fn current() -> Rect {
        Rect {
            left: 100,
            top: 100,
            right: 600,
            bottom: 500,
        }
    }

    fn next_work() -> Rect {
        Rect {
            left: 1200,
            top: 0,
            right: 2200,
            bottom: 800,
        }
    }

    #[test]
    fn placement_rectangles_cover_every_placement() {
        let cases = [
            (
                Placement::LeftHalf,
                Rect {
                    left: 0,
                    top: 0,
                    right: 600,
                    bottom: 800,
                },
            ),
            (
                Placement::RightHalf,
                Rect {
                    left: 600,
                    top: 0,
                    right: 1200,
                    bottom: 800,
                },
            ),
            (
                Placement::TopHalf,
                Rect {
                    left: 0,
                    top: 0,
                    right: 1200,
                    bottom: 400,
                },
            ),
            (
                Placement::BottomHalf,
                Rect {
                    left: 0,
                    top: 400,
                    right: 1200,
                    bottom: 800,
                },
            ),
            (
                Placement::TopLeft,
                Rect {
                    left: 0,
                    top: 0,
                    right: 600,
                    bottom: 400,
                },
            ),
            (
                Placement::TopRight,
                Rect {
                    left: 600,
                    top: 0,
                    right: 1200,
                    bottom: 400,
                },
            ),
            (
                Placement::BottomLeft,
                Rect {
                    left: 0,
                    top: 400,
                    right: 600,
                    bottom: 800,
                },
            ),
            (
                Placement::BottomRight,
                Rect {
                    left: 600,
                    top: 400,
                    right: 1200,
                    bottom: 800,
                },
            ),
            (
                Placement::LeftThird,
                Rect {
                    left: 0,
                    top: 0,
                    right: 400,
                    bottom: 800,
                },
            ),
            (
                Placement::CenterThird,
                Rect {
                    left: 400,
                    top: 0,
                    right: 800,
                    bottom: 800,
                },
            ),
            (
                Placement::RightThird,
                Rect {
                    left: 800,
                    top: 0,
                    right: 1200,
                    bottom: 800,
                },
            ),
            (
                Placement::Maximize,
                Rect {
                    left: 0,
                    top: 0,
                    right: 1200,
                    bottom: 800,
                },
            ),
            (
                Placement::Center,
                Rect {
                    left: 350,
                    top: 200,
                    right: 850,
                    bottom: 600,
                },
            ),
            (
                Placement::Restore,
                Rect {
                    left: 100,
                    top: 100,
                    right: 600,
                    bottom: 500,
                },
            ),
            (
                Placement::NextDisplay,
                Rect {
                    left: 1300,
                    top: 100,
                    right: 1800,
                    bottom: 500,
                },
            ),
        ];
        for (placement, expected) in cases {
            let actual = placement_rect(current(), work(), placement, Some(next_work()));
            assert_eq!(actual, expected, "{placement:?}");
        }
    }

    #[test]
    fn monitors_sort_by_left_then_top() {
        let rect = |left, top| Rect {
            left,
            top,
            right: left + 100,
            bottom: top + 100,
        };
        let first = HMONITOR(core::ptr::null_mut());
        let second = HMONITOR(core::ptr::without_provenance_mut(1));
        let third = HMONITOR(core::ptr::without_provenance_mut(2));
        let mut list = [
            (third, rect(1920, 0)),
            (second, rect(0, 200)),
            (first, rect(0, 0)),
        ];
        sort_monitors(&mut list);
        assert_eq!(
            list.map(|(monitor, _)| monitor.0 as usize),
            [first.0 as usize, second.0 as usize, third.0 as usize]
        );
    }

    #[test]
    fn centered_in_work_centres_and_clamps() {
        let area = Rect {
            left: 100,
            top: 50,
            right: 1300,
            bottom: 850,
        };
        assert_eq!(
            centered_in_work((600, 400), area),
            Rect {
                left: 400,
                top: 250,
                right: 1000,
                bottom: 650,
            }
        );
        assert_eq!(centered_in_work((2000, 1000), area), area);
    }

    #[test]
    fn frame_insets_expand_visible_target_back_to_window_rect() {
        let raw = Rect {
            left: 10,
            top: 20,
            right: 610,
            bottom: 520,
        };
        let visible = Rect {
            left: 17,
            top: 20,
            right: 603,
            bottom: 513,
        };
        let insets = frame_insets(raw, visible);
        let target = Rect {
            left: 100,
            top: 150,
            right: 700,
            bottom: 650,
        };
        assert_eq!(
            expand_for_frame(target, insets),
            Rect {
                left: 93,
                top: 150,
                right: 707,
                bottom: 657
            }
        );
        assert_eq!(expand_for_frame(raw, frame_insets(raw, raw)), raw);
    }

    #[test]
    fn choose_window_prefers_title_match_then_unused_exe() {
        let candidates = vec![
            (
                "Code.exe".to_string(),
                "main.rs - Visual Studio Code".to_string(),
            ),
            (
                "Code.exe".to_string(),
                "lib.rs - Visual Studio Code".to_string(),
            ),
            ("notepad.exe".to_string(), "notes.txt - Notepad".to_string()),
        ];
        let mut used = vec![false; candidates.len()];
        assert_eq!(
            choose_window(
                &candidates,
                &mut used,
                "code.exe",
                "lib.rs - Visual Studio Code"
            ),
            Some(1)
        );
        assert_eq!(
            choose_window(&candidates, &mut used, "code.exe", "missing title"),
            Some(0)
        );
        assert_eq!(
            choose_window(
                &candidates,
                &mut used,
                "code.exe",
                "lib.rs - Visual Studio Code"
            ),
            None
        );
        assert_eq!(
            choose_window(&candidates, &mut used, "NOTEPAD.EXE", "anything"),
            Some(2)
        );
        assert_eq!(
            choose_window(&candidates, &mut used, "", "notes.txt - Notepad"),
            None
        );
    }

    #[test]
    fn shell_surfaces_are_excluded_but_folders_are_kept() {
        assert!(is_shell_surface(
            "explorer.exe",
            "Program Manager",
            "Progman"
        ));
        assert!(is_shell_surface("explorer.exe", "", "Shell_TrayWnd"));
        assert!(is_shell_surface(
            "SearchHost.exe",
            "Search",
            "Windows.UI.Core.CoreWindow"
        ));
        assert!(!is_shell_surface(
            "explorer.exe",
            "Downloads",
            "CabinetWClass"
        ));
        assert!(!is_shell_surface(
            "chrome.exe",
            "New Tab",
            "Chrome_WidgetWin_1"
        ));
    }
}
