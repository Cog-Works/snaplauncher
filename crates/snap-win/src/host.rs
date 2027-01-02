//! The background thread with a message loop: global hotkey, tray icon,
//! clipboard and foreground changes, single instance.
use crate::input;
use core::ffi::c_void;
use core::mem::size_of;
use std::cell::{Cell, RefCell};
use std::io;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, Ordering};
use std::sync::{Mutex, mpsc};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use windows::Win32::Foundation::{
    CloseHandle, ERROR_ALREADY_EXISTS, ERROR_CLASS_ALREADY_EXISTS, ERROR_SUCCESS, GetLastError,
    HANDLE, HINSTANCE, HWND, LPARAM, LRESULT, POINT, SetLastError, WPARAM,
};
use windows::Win32::System::DataExchange::{
    AddClipboardFormatListener, RemoveClipboardFormatListener,
};
use windows::Win32::System::LibraryLoader::{GetModuleFileNameW, GetModuleHandleW};
use windows::Win32::System::Threading::{CreateMutexW, GetCurrentProcessId};
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, MOD_WIN, RegisterHotKey,
    UnregisterHotKey,
};
use windows::Win32::UI::Shell::{
    ExtractIconExW, NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_INFO, NIM_ADD, NIM_DELETE,
    NIM_MODIFY, NOTIFY_ICON_DATA_FLAGS, NOTIFYICONDATAW, Shell_NotifyIconW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, AppendMenuW, CHILDID_SELF, CreatePopupMenu, CreateWindowExW,
    DefWindowProcW, DestroyIcon, DestroyMenu, DestroyWindow, DispatchMessageW,
    EVENT_SYSTEM_FOREGROUND, EndMenu, FindWindowW, GetCursorPos, GetMessageW, GetWindowTextLengthW,
    GetWindowThreadProcessId, HICON, IDI_APPLICATION, KillTimer, LoadIconW, MF_STRING, MSG,
    OBJID_WINDOW, PostMessageW, PostQuitMessage, RegisterClassExW, RegisterWindowMessageW,
    SendMessageW, SetForegroundWindow, SetTimer, TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenu,
    TranslateMessage, UnregisterClassW, WINDOW_EX_STYLE, WINDOW_STYLE, WINEVENT_OUTOFCONTEXT,
    WM_CLIPBOARDUPDATE, WM_COPYDATA, WM_DESTROY, WM_HOTKEY, WM_LBUTTONUP, WM_NULL, WM_RBUTTONUP,
    WM_TIMER, WNDCLASSEXW,
};
use windows::core::{PCWSTR, w};

const CLASS_NAME_W: PCWSTR = w!("SnapLauncherHost");
const MUTEX_NAME: PCWSTR = w!("Local\\SnapLauncherHostMutex");
/// Magic value identifying a WM_COPYDATA command string between SnapLauncher processes.
const COPYDATA_MAGIC: usize = 0x534C_434D;
/// Largest command payload accepted over WM_COPYDATA.
const COPYDATA_MAX_BYTES: u32 = 1024 * 1024;

/// Layout of Win32 COPYDATASTRUCT for WM_COPYDATA.
#[repr(C)]
struct CopyDataStruct {
    dw_data: usize,
    cb_data: u32,
    lp_data: *const c_void,
}
const TOGGLE_MESSAGE_NAME: PCWSTR = w!("SnapLauncherHostToggle");
const TASKBAR_CREATED_NAME: PCWSTR = w!("TaskbarCreated");

const WM_APP: u32 = 0x8000;
const WM_TRAY: u32 = WM_APP + 1;
const WM_APP_QUIT: u32 = WM_APP + 2;
const WM_APP_REQUEST: u32 = WM_APP + 3;

const TRAY_ID: u32 = 1;
const CLIPBOARD_TIMER: usize = 1;
const CLIPBOARD_CLEAR_TIMER: usize = 2;
const CLIPBOARD_SETTLE_MS: u32 = 120;
const CLIPBOARD_CLEAR_MIN_SECONDS: u64 = 1;
const CLIPBOARD_CLEAR_MAX_SECONDS: u64 = 86_400;
const HOTKEY_ID_A: i32 = 1;
const HOTKEY_ID_B: i32 = 2;
/// Item shortcuts use their own IDs so a queued press of a removed shortcut
/// matches nothing until the counter wraps.
const ITEM_HOTKEY_ID_FIRST: i32 = 16;
const ITEM_HOTKEY_ID_LAST: i32 = 0xBFFF;

const TRAY_OPEN_ID: u32 = 1;
const TRAY_SETTINGS_ID: u32 = 2;
const TRAY_QUIT_ID: u32 = 3;
const TRAY_CLIPBOARD_ID: u32 = 4;

/// Notifications delivered from the Windows message loop to the launcher.
#[derive(Clone, Debug, PartialEq)]
pub enum HostEvent {
    /// The hotkey, or a second launch of the app.
    Toggle,
    /// Another process or a URI invocation asked this instance to run `command`.
    Command(String),
    /// New clipboard text. Not sent for content marked
    /// ExcludeClipboardContentFromMonitorProcessing or
    /// CanIncludeInClipboardHistory = 0 (password managers).
    ClipboardText(String),
    /// New clipboard image bytes (PNG or BMP). Not sent for content marked
    /// ExcludeClipboardContentFromMonitorProcessing or
    /// CanIncludeInClipboardHistory = 0 (password managers).
    ClipboardImage(Vec<u8>),
    /// New clipboard file paths (CF_HDROP). Not sent for content marked
    /// ExcludeClipboardContentFromMonitorProcessing or
    /// CanIncludeInClipboardHistory = 0 (password managers).
    ClipboardFiles(Vec<PathBuf>),
    /// A window of another process came to the front.
    ForegroundChanged(isize),
    /// An item shortcut was pressed; carries the hotkey text.
    ItemHotkey(String),
    /// The user chose Settings from the tray menu.
    TraySettings,
    /// The user chose Pause or Resume Clipboard History from the tray menu.
    TrayToggleClipboard,
    /// The user chose Quit from the tray menu.
    TrayQuit,
}

/// Clipboard capture, clearing and exclusion settings for the host thread.
#[derive(Clone, Debug, PartialEq)]
pub struct ClipboardOptions {
    /// Whether clipboard changes are captured for history.
    pub enabled: bool,
    /// Whether copied images are captured.
    pub images: bool,
    /// Whether copied file lists are captured.
    pub files: bool,
    /// Seconds after which SnapLauncher clears its own clipboard content; 0 keeps it.
    pub clear_after_seconds: u64,
    /// Foreground executable names whose clipboard changes are ignored.
    pub excluded_apps: Vec<String>,
}

impl Default for ClipboardOptions {
    fn default() -> Self {
        Self {
            enabled: true,
            images: true,
            files: true,
            clear_after_seconds: 0,
            excluded_apps: Vec::new(),
        }
    }
}

struct RuntimeState {
    send: Box<dyn Fn(HostEvent) + Send>,
    icon: isize,
}

static RUNTIME: Mutex<Option<RuntimeState>> = Mutex::new(None);
static TOGGLE_MESSAGE: AtomicU32 = AtomicU32::new(0);
static TASKBAR_CREATED_MESSAGE: AtomicU32 = AtomicU32::new(0);
static HOTKEY_ID: AtomicU32 = AtomicU32::new(0);
static ITEM_HOTKEYS: Mutex<Vec<(i32, String)>> = Mutex::new(Vec::new());
static NEXT_ITEM_HOTKEY_ID: AtomicI32 = AtomicI32::new(ITEM_HOTKEY_ID_FIRST);
static CLIPBOARD_ENABLED: AtomicBool = AtomicBool::new(false);

thread_local! {
    // The window procedure can also run inside the tray menu's nested loop.
    static CAPTURING: Cell<bool> = const { Cell::new(false) };
    static CLIPBOARD_HISTORY: Cell<bool> = const { Cell::new(false) };
    static CLIPBOARD_IMAGES: Cell<bool> = const { Cell::new(false) };
    static CLIPBOARD_FILES: Cell<bool> = const { Cell::new(false) };
    static CLIPBOARD_CLEAR_SECONDS: Cell<u64> = const { Cell::new(0) };
    static CLIPBOARD_EXCLUDED_APPS: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

fn set_capture(hwnd: HWND, enabled: bool, images: bool) -> io::Result<()> {
    if CAPTURING.get() != enabled {
        // SAFETY: the caller owns this live window on the host thread.
        unsafe {
            if enabled {
                AddClipboardFormatListener(hwnd)?;
            } else {
                RemoveClipboardFormatListener(hwnd)?;
            }
        }
        CAPTURING.set(enabled);
    }
    CLIPBOARD_IMAGES.set(images);
    Ok(())
}

fn apply_clipboard_options(hwnd: HWND, options: ClipboardOptions) -> io::Result<()> {
    let ClipboardOptions {
        enabled,
        images,
        files,
        clear_after_seconds,
        excluded_apps,
    } = options;
    // A clear-after timer still needs update notifications with history off.
    set_capture(hwnd, enabled || clear_after_seconds > 0, images)?;
    CLIPBOARD_HISTORY.set(enabled);
    CLIPBOARD_FILES.set(files);
    CLIPBOARD_CLEAR_SECONDS.set(clear_after_seconds);
    CLIPBOARD_EXCLUDED_APPS.with(|apps| *apps.borrow_mut() = excluded_apps);
    CLIPBOARD_ENABLED.store(enabled, Ordering::SeqCst);
    if clear_after_seconds == 0 {
        // SAFETY: the live host window, on its own thread.
        let _ = unsafe { KillTimer(Some(hwnd), CLIPBOARD_CLEAR_TIMER) };
    }
    Ok(())
}

fn is_excluded_app(name: &str, excluded_apps: &[String]) -> bool {
    let name = name.trim().to_lowercase();
    !name.is_empty()
        && excluded_apps
            .iter()
            .any(|app| app.trim().to_lowercase() == name)
}

fn foreground_excluded() -> bool {
    let Some(name) = input::foreground_process_name() else {
        return false;
    };
    CLIPBOARD_EXCLUDED_APPS.with(|apps| is_excluded_app(&name, &apps.borrow()))
}

fn lock_runtime() -> std::sync::MutexGuard<'static, Option<RuntimeState>> {
    match RUNTIME.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    }
}

fn emit(event: HostEvent) {
    let runtime = lock_runtime();
    if let Some(state) = runtime.as_ref() {
        (state.send)(event);
    }
}

struct OwnedMutex(isize);

impl Drop for OwnedMutex {
    fn drop(&mut self) {
        if self.0 != 0 {
            // SAFETY: this handle came from CreateMutexW and is not closed elsewhere.
            unsafe {
                let _ = CloseHandle(HANDLE(self.0 as *mut c_void));
            }
        }
    }
}

fn acquire_mutex() -> io::Result<Option<OwnedMutex>> {
    // SAFETY: SetLastError has no preconditions.
    unsafe {
        SetLastError(ERROR_SUCCESS);
    }
    // SAFETY: CreateMutexW returns an owned handle and sets ERROR_ALREADY_EXISTS if it existed.
    let handle = unsafe { CreateMutexW(None, false, MUTEX_NAME) }?;
    let owned = OwnedMutex(handle.0 as isize);
    // SAFETY: GetLastError reads the error from CreateMutexW immediately above.
    let already_exists = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
    if already_exists {
        Ok(None)
    } else {
        Ok(Some(owned))
    }
}

fn notify_existing_instance() {
    // SAFETY: RegisterWindowMessageW registers the cross-process toggle message name.
    let toggle = unsafe { RegisterWindowMessageW(TOGGLE_MESSAGE_NAME) };
    if toggle == 0 {
        return;
    }
    for _ in 0..50 {
        // SAFETY: FindWindowW searches for the host window by class name.
        if let Ok(hwnd) = unsafe { FindWindowW(CLASS_NAME_W, None) }
            && !hwnd.0.is_null()
        {
            let mut pid = 0u32;
            // SAFETY: hwnd is a live window; pid is a valid out-pointer.
            unsafe {
                GetWindowThreadProcessId(hwnd, Some(&mut pid));
            }
            if pid != 0 {
                // SAFETY: this grants the first instance foreground permission.
                let _ = unsafe { AllowSetForegroundWindow(pid) };
            }
            // SAFETY: posting the registered message tells the first instance to toggle.
            if unsafe { PostMessageW(Some(hwnd), toggle, WPARAM(0), LPARAM(0)) }.is_ok() {
                return;
            }
        }
        thread::sleep(Duration::from_millis(10));
    }
}

fn tray_data(hwnd: HWND, icon: isize) -> NOTIFYICONDATAW {
    let flags = NIF_MESSAGE.0 | NIF_TIP.0 | if icon != 0 { NIF_ICON.0 } else { 0 };
    let mut data = NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: TRAY_ID,
        uCallbackMessage: WM_TRAY,
        hIcon: HICON(icon as *mut c_void),
        uFlags: NOTIFY_ICON_DATA_FLAGS(flags),
        ..Default::default()
    };
    for (slot, unit) in data.szTip.iter_mut().zip("SnapLauncher".encode_utf16()) {
        *slot = unit;
    }
    data
}

fn load_tray_icon() -> (HICON, bool) {
    let mut module = vec![0u16; 32768];
    // SAFETY: GetModuleFileNameW writes the current executable path into the buffer.
    let length = unsafe { GetModuleFileNameW(None, &mut module) } as usize;
    if length > 0 && length < module.len() {
        module[length] = 0;
        let mut large = HICON(core::ptr::null_mut());
        // SAFETY: module is NUL-terminated and large is a valid out-pointer.
        let extracted = unsafe {
            ExtractIconExW(
                PCWSTR::from_raw(module.as_ptr()),
                0,
                Some(&mut large as *mut HICON),
                None,
                1,
            )
        };
        if extracted > 0 && !large.0.is_null() {
            return (large, true);
        }
    }
    // SAFETY: IDI_APPLICATION is a valid system icon resource.
    match unsafe { LoadIconW(None, IDI_APPLICATION) } {
        Ok(icon) => (icon, false),
        Err(_) => (HICON(core::ptr::null_mut()), false),
    }
}

fn readd_tray(hwnd: HWND) {
    let icon = {
        let runtime = lock_runtime();
        match runtime.as_ref() {
            Some(state) => state.icon,
            None => return,
        }
    };
    let data = tray_data(hwnd, icon);
    // SAFETY: data is a valid NOTIFYICONDATAW for this window.
    let _ = unsafe { Shell_NotifyIconW(NIM_ADD, &data) };
}

fn show_tray_menu(hwnd: HWND) {
    // SAFETY: CreatePopupMenu returns an owned menu handle on success.
    let Ok(menu) = (unsafe { CreatePopupMenu() }) else {
        return;
    };
    let clipboard_label = if CLIPBOARD_ENABLED.load(Ordering::SeqCst) {
        w!("Pause Clipboard History")
    } else {
        w!("Resume Clipboard History")
    };
    // SAFETY: menu is a valid HMENU receiving the four items.
    let appended = unsafe {
        AppendMenuW(menu, MF_STRING, TRAY_OPEN_ID as usize, w!("Open"))
            .and_then(|()| AppendMenuW(menu, MF_STRING, TRAY_SETTINGS_ID as usize, w!("Settings")))
            .and_then(|()| {
                AppendMenuW(menu, MF_STRING, TRAY_CLIPBOARD_ID as usize, clipboard_label)
            })
            .and_then(|()| AppendMenuW(menu, MF_STRING, TRAY_QUIT_ID as usize, w!("Quit")))
    };
    if appended.is_err() {
        // SAFETY: menu was created above and is not used after this failure.
        unsafe {
            let _ = DestroyMenu(menu);
        }
        return;
    }
    let mut point = POINT::default();
    // SAFETY: point is a valid POINT out-pointer.
    let _ = unsafe { GetCursorPos(&mut point) };
    // SAFETY: the tray window must be foreground for the menu to dismiss correctly.
    let _ = unsafe { SetForegroundWindow(hwnd) };
    // SAFETY: menu and hwnd are valid for the duration of the call.
    let selected = unsafe {
        TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_RIGHTBUTTON,
            point.x,
            point.y,
            None,
            hwnd,
            None,
        )
    };
    // SAFETY: menu was created above and is no longer needed.
    let _ = unsafe { DestroyMenu(menu) };
    // SAFETY: WM_NULL after TrackPopupMenu follows the notification icon documentation.
    let _ = unsafe { PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0)) };
    match selected.0 as u32 {
        TRAY_OPEN_ID => emit(HostEvent::Toggle),
        TRAY_SETTINGS_ID => emit(HostEvent::TraySettings),
        TRAY_CLIPBOARD_ID => emit(HostEvent::TrayToggleClipboard),
        TRAY_QUIT_ID => emit(HostEvent::TrayQuit),
        _ => {}
    }
}

unsafe extern "system" fn win_event_proc(
    _hook: HWINEVENTHOOK,
    event: u32,
    hwnd: HWND,
    idobject: i32,
    idchild: i32,
    _thread: u32,
    _time: u32,
) {
    if event != EVENT_SYSTEM_FOREGROUND
        || idobject != OBJID_WINDOW.0
        || idchild != CHILDID_SELF as i32
    {
        return;
    }
    if hwnd.0.is_null() {
        return;
    }
    let mut pid = 0u32;
    // SAFETY: hwnd is a live window from the event; pid is a valid out-pointer.
    unsafe {
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
    }
    // SAFETY: GetCurrentProcessId has no preconditions.
    let own_pid = unsafe { GetCurrentProcessId() };
    if pid == 0 || pid == own_pid {
        return;
    }
    // SAFETY: hwnd is a live window from the event.
    if unsafe { GetWindowTextLengthW(hwnd) } <= 0 {
        return;
    }
    emit(HostEvent::ForegroundChanged(hwnd.0 as isize));
}

fn lock_item_hotkeys() -> std::sync::MutexGuard<'static, Vec<(i32, String)>> {
    match ITEM_HOTKEYS.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    }
}

fn next_item_hotkey_id(id: i32) -> i32 {
    if id >= ITEM_HOTKEY_ID_LAST {
        ITEM_HOTKEY_ID_FIRST
    } else {
        id + 1
    }
}

fn allocate_item_hotkey_id() -> i32 {
    let mut current = NEXT_ITEM_HOTKEY_ID.load(Ordering::SeqCst);
    loop {
        let next = next_item_hotkey_id(current);
        match NEXT_ITEM_HOTKEY_ID.compare_exchange(
            current,
            next,
            Ordering::SeqCst,
            Ordering::SeqCst,
        ) {
            Ok(_) => return current,
            Err(actual) => current = actual,
        }
    }
}

fn item_hotkey_for(id: usize) -> Option<String> {
    let id = i32::try_from(id).ok()?;
    let hotkeys = lock_item_hotkeys();
    hotkeys
        .iter()
        .find(|(entry_id, _)| *entry_id == id)
        .map(|(_, hotkey)| hotkey.clone())
}

fn unregister_item_hotkeys(hwnd: HWND) {
    let entries = match ITEM_HOTKEYS.lock() {
        Ok(mut guard) => std::mem::take(&mut *guard),
        Err(poisoned) => std::mem::take(&mut *poisoned.into_inner()),
    };
    if hwnd.0.is_null() {
        return;
    }
    for (id, _) in entries {
        // SAFETY: each id was registered on this thread for hwnd.
        unsafe {
            let _ = UnregisterHotKey(Some(hwnd), id);
        }
    }
}

fn register_item_hotkey(hwnd: HWND, hotkey: &str) -> io::Result<()> {
    let (modifiers, vk) = parse_hotkey(hotkey)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "invalid hotkey"))?;
    let id = allocate_item_hotkey_id();
    let with_norepeat = HOT_KEY_MODIFIERS(modifiers.0 | MOD_NOREPEAT.0);
    // SAFETY: hwnd belongs to this thread; RegisterHotKey runs on its owning thread.
    unsafe {
        RegisterHotKey(Some(hwnd), id, with_norepeat, vk)?;
    }
    lock_item_hotkeys().push((id, hotkey.to_owned()));
    Ok(())
}

fn register_item_hotkeys(hwnd: HWND, hotkeys: &[String]) -> Vec<io::Result<()>> {
    unregister_item_hotkeys(hwnd);
    let mut results = Vec::with_capacity(hotkeys.len());
    for hotkey in hotkeys {
        results.push(register_item_hotkey(hwnd, hotkey));
    }
    results
}

unsafe extern "system" fn wndproc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if message == WM_HOTKEY {
        let id = wparam.0 as u32;
        if id != 0 && id == HOTKEY_ID.load(Ordering::SeqCst) {
            emit(HostEvent::Toggle);
        } else if let Some(hotkey) = item_hotkey_for(wparam.0) {
            emit(HostEvent::ItemHotkey(hotkey));
        }
        return LRESULT(0);
    }
    if message == WM_CLIPBOARDUPDATE {
        // Removing the listener doesn't retract messages already queued.
        if CAPTURING.get() || CLIPBOARD_CLEAR_SECONDS.get() > 0 {
            // The app copying may not be done: many put a promise there, then
            // open the clipboard again to fill it in. Reading in between waits
            // for an app that is itself waiting for the clipboard, and its
            // copy fails. Another update starts the wait over.
            // SAFETY: the live host window, on its own thread.
            unsafe { SetTimer(Some(hwnd), CLIPBOARD_TIMER, CLIPBOARD_SETTLE_MS, None) };
        }
        return LRESULT(0);
    }
    if message == WM_TIMER && wparam.0 == CLIPBOARD_TIMER {
        // SAFETY: the live host window, on its own thread.
        let _ = unsafe { KillTimer(Some(hwnd), CLIPBOARD_TIMER) };
        let clear_after_seconds = CLIPBOARD_CLEAR_SECONDS.get();
        if CAPTURING.get() && CLIPBOARD_HISTORY.get() && !foreground_excluded() {
            let images = CLIPBOARD_IMAGES.get();
            let files = CLIPBOARD_FILES.get();
            match input::clipboard_for_history(images, files) {
                Some(input::Copied::Text(text)) => emit(HostEvent::ClipboardText(text)),
                Some(input::Copied::Image(bytes)) => emit(HostEvent::ClipboardImage(bytes)),
                Some(input::Copied::Files(paths)) => emit(HostEvent::ClipboardFiles(paths)),
                None => {}
            }
        }
        if clear_after_seconds > 0 && input::clipboard_owned_by_launcher() {
            let seconds =
                clear_after_seconds.clamp(CLIPBOARD_CLEAR_MIN_SECONDS, CLIPBOARD_CLEAR_MAX_SECONDS);
            let milliseconds = u32::try_from(seconds * 1000).unwrap_or(u32::MAX);
            // SAFETY: the live host window, on its own thread. SetTimer replaces a pending
            // timer with the same id, so a later launcher copy restarts the delay.
            let _ = unsafe { SetTimer(Some(hwnd), CLIPBOARD_CLEAR_TIMER, milliseconds, None) };
        }
        return LRESULT(0);
    }
    if message == WM_TIMER && wparam.0 == CLIPBOARD_CLEAR_TIMER {
        // SAFETY: the live host window, on its own thread.
        let _ = unsafe { KillTimer(Some(hwnd), CLIPBOARD_CLEAR_TIMER) };
        input::clear_if_owned();
        return LRESULT(0);
    }
    if message == WM_COPYDATA {
        // SAFETY: SendMessageW blocks the sender until this returns, and the
        // struct pointer is valid for the whole WM_COPYDATA call.
        let handled = unsafe { copy_data_command(lparam) };
        return LRESULT(if handled { 1 } else { 0 });
    }
    // `run_host` takes these off the queue itself: here, the tray menu's own
    // loop took one, which would lose it and hang whoever waits on it.
    if message == WM_APP_REQUEST || message == WM_APP_QUIT {
        // SAFETY: closes this thread's open menu; hwnd is the live host window.
        unsafe {
            let _ = EndMenu();
            let _ = PostMessageW(Some(hwnd), message, wparam, lparam);
        }
        return LRESULT(0);
    }
    if message == WM_TRAY {
        let event = (lparam.0 as u32) & 0xFFFF;
        match event {
            WM_LBUTTONUP => emit(HostEvent::Toggle),
            WM_RBUTTONUP => show_tray_menu(hwnd),
            _ => {}
        }
        return LRESULT(0);
    }
    let toggle = TOGGLE_MESSAGE.load(Ordering::SeqCst);
    if toggle != 0 && message == toggle {
        emit(HostEvent::Toggle);
        return LRESULT(0);
    }
    let taskbar = TASKBAR_CREATED_MESSAGE.load(Ordering::SeqCst);
    if taskbar != 0 && message == taskbar {
        readd_tray(hwnd);
        return LRESULT(0);
    }
    if message == WM_DESTROY {
        // SAFETY: PostQuitMessage is called on the window's owning thread.
        unsafe {
            PostQuitMessage(0);
        }
        return LRESULT(0);
    }
    // SAFETY: DefWindowProcW handles unhandled messages with the original arguments.
    unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
}

#[derive(Clone, Copy)]
struct HotkeyReg {
    id: i32,
    modifiers: HOT_KEY_MODIFIERS,
    vk: u32,
}

struct HostSession {
    hinstance: HINSTANCE,
    hwnd: HWND,
    class_registered: bool,
    icon: HICON,
    icon_owned: bool,
    hook: HWINEVENTHOOK,
    hotkey: Option<HotkeyReg>,
}

impl Drop for HostSession {
    fn drop(&mut self) {
        unregister_item_hotkeys(self.hwnd);
        if let Some(hotkey) = self.hotkey.take() {
            if !self.hwnd.0.is_null() {
                // SAFETY: hotkey was registered on this thread for this window.
                unsafe {
                    let _ = UnregisterHotKey(Some(self.hwnd), hotkey.id);
                }
            }
            HOTKEY_ID.store(0, Ordering::SeqCst);
        }
        if !self.hook.is_invalid() {
            // SAFETY: hook was returned by SetWinEventHook and not unhooked yet.
            unsafe {
                let _ = UnhookWinEvent(self.hook);
            }
        }
        if !self.hwnd.0.is_null() {
            let _ = set_capture(self.hwnd, false, false);
            CLIPBOARD_ENABLED.store(false, Ordering::SeqCst);
            let data = tray_data(self.hwnd, self.icon.0 as isize);
            // SAFETY: deleting the tray icon is safe even if adding it failed.
            unsafe {
                let _ = Shell_NotifyIconW(NIM_DELETE, &data);
            }
        }
        if self.icon_owned && !self.icon.0.is_null() {
            // SAFETY: icon was extracted with ExtractIconExW and is no longer used.
            unsafe {
                let _ = DestroyIcon(self.icon);
            }
        }
        if !self.hwnd.0.is_null() {
            // SAFETY: hwnd was created on this thread and is no longer used.
            let _ = unsafe { DestroyWindow(self.hwnd) };
        }
        if self.class_registered {
            // SAFETY: the class was registered on this thread with this instance handle.
            let _ = unsafe { UnregisterClassW(CLASS_NAME_W, Some(self.hinstance)) };
        }
        let mut runtime = lock_runtime();
        *runtime = None;
        drop(runtime);
        TOGGLE_MESSAGE.store(0, Ordering::SeqCst);
        TASKBAR_CREATED_MESSAGE.store(0, Ordering::SeqCst);
        HOTKEY_ID.store(0, Ordering::SeqCst);
    }
}

fn setup_session(send: impl Fn(HostEvent) + Send + 'static) -> io::Result<HostSession> {
    // SAFETY: GetModuleHandleW(None) returns the current executable module.
    let module = unsafe { GetModuleHandleW(None) }?;
    let hinstance = HINSTANCE(module.0);
    let window_class = WNDCLASSEXW {
        cbSize: size_of::<WNDCLASSEXW>() as u32,
        lpfnWndProc: Some(wndproc),
        hInstance: hinstance,
        lpszClassName: CLASS_NAME_W,
        ..Default::default()
    };
    // SAFETY: window_class is fully initialized and points to valid static names.
    let atom = unsafe { RegisterClassExW(&window_class) };
    let class_registered = if atom == 0 {
        // SAFETY: GetLastError reads the error set by RegisterClassExW.
        let error = unsafe { GetLastError() };
        if error != ERROR_CLASS_ALREADY_EXISTS {
            return Err(io::Error::from_raw_os_error(error.0 as i32));
        }
        false
    } else {
        true
    };
    let mut session = HostSession {
        hinstance,
        hwnd: HWND(core::ptr::null_mut()),
        class_registered,
        icon: HICON(core::ptr::null_mut()),
        icon_owned: false,
        hook: HWINEVENTHOOK(core::ptr::null_mut()),
        hotkey: None,
    };
    // SAFETY: RegisterWindowMessageW registers the toggle message name.
    let toggle_message = unsafe { RegisterWindowMessageW(TOGGLE_MESSAGE_NAME) };
    if toggle_message == 0 {
        // SAFETY: GetLastError reads the error set by RegisterWindowMessageW.
        let error = unsafe { GetLastError() };
        return Err(io::Error::from_raw_os_error(error.0 as i32));
    }
    // SAFETY: RegisterWindowMessageW registers the TaskbarCreated message name.
    let taskbar_message = unsafe { RegisterWindowMessageW(TASKBAR_CREATED_NAME) };
    if taskbar_message == 0 {
        // SAFETY: GetLastError reads the error set by RegisterWindowMessageW.
        let error = unsafe { GetLastError() };
        return Err(io::Error::from_raw_os_error(error.0 as i32));
    }
    let (icon, icon_owned) = load_tray_icon();
    session.icon = icon;
    session.icon_owned = icon_owned;
    // SAFETY: class is registered and parent None creates a hidden top-level window.
    let hwnd = unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            CLASS_NAME_W,
            // Not the launcher's title: `window::own` looks that up.
            w!("SnapLauncherHost"),
            WINDOW_STYLE(0),
            0,
            0,
            0,
            0,
            None,
            None,
            Some(hinstance),
            None,
        )
    }?;
    session.hwnd = hwnd;
    TOGGLE_MESSAGE.store(toggle_message, Ordering::SeqCst);
    TASKBAR_CREATED_MESSAGE.store(taskbar_message, Ordering::SeqCst);
    {
        let mut runtime = lock_runtime();
        *runtime = Some(RuntimeState {
            send: Box::new(send),
            icon: icon.0 as isize,
        });
    }
    let data = tray_data(hwnd, icon.0 as isize);
    // The tray is best effort here: Explorer may not be ready yet and TaskbarCreated retries it.
    // SAFETY: data is a valid NOTIFYICONDATAW for this window.
    let _ = unsafe { Shell_NotifyIconW(NIM_ADD, &data) };
    // SAFETY: win_event_proc is a valid callback and the hook is unhooked in Drop.
    let hook = unsafe {
        SetWinEventHook(
            EVENT_SYSTEM_FOREGROUND,
            EVENT_SYSTEM_FOREGROUND,
            None,
            Some(win_event_proc),
            0,
            0,
            WINEVENT_OUTOFCONTEXT,
        )
    };
    if hook.is_invalid() {
        // SAFETY: GetLastError reads the error set by SetWinEventHook.
        let error = unsafe { GetLastError() };
        return Err(io::Error::from_raw_os_error(error.0 as i32));
    }
    session.hook = hook;
    Ok(session)
}

enum Command {
    SetClipboard {
        options: ClipboardOptions,
        reply: mpsc::SyncSender<io::Result<()>>,
    },
    Notify {
        title: String,
        body: String,
        reply: mpsc::SyncSender<io::Result<()>>,
    },
    SetHotkey {
        hotkey: String,
        reply: mpsc::SyncSender<io::Result<()>>,
    },
    PauseHotkey {
        reply: mpsc::SyncSender<io::Result<()>>,
    },
    SetItemHotkeys {
        hotkeys: Vec<String>,
        reply: mpsc::SyncSender<Vec<io::Result<()>>>,
    },
}

fn register_hotkey(hwnd: HWND, hotkey: &str, current: &mut Option<HotkeyReg>) -> io::Result<()> {
    let (modifiers, vk) = parse_hotkey(hotkey)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "invalid hotkey"))?;
    if current
        .as_ref()
        .is_some_and(|old| old.modifiers == modifiers && old.vk == vk)
    {
        return Ok(());
    }
    let new_id = match current.as_ref() {
        Some(old) if old.id == HOTKEY_ID_A => HOTKEY_ID_B,
        _ => HOTKEY_ID_A,
    };
    let with_norepeat = HOT_KEY_MODIFIERS(modifiers.0 | MOD_NOREPEAT.0);
    // SAFETY: hwnd belongs to this thread; RegisterHotKey is called on its owning thread.
    unsafe {
        RegisterHotKey(Some(hwnd), new_id, with_norepeat, vk)?;
    }
    if let Some(old) = current.as_ref()
        // SAFETY: old.id was registered on this thread for hwnd.
        && let Err(error) = unsafe { UnregisterHotKey(Some(hwnd), old.id) }
    {
        // SAFETY: undoing the new registration preserves the old hotkey.
        let _ = unsafe { UnregisterHotKey(Some(hwnd), new_id) };
        return Err(error.into());
    }
    HOTKEY_ID.store(new_id as u32, Ordering::SeqCst);
    *current = Some(HotkeyReg {
        id: new_id,
        modifiers,
        vk,
    });
    Ok(())
}

fn process_requests(
    hwnd: HWND,
    commands: &mpsc::Receiver<Command>,
    current: &mut Option<HotkeyReg>,
) {
    while let Ok(command) = commands.try_recv() {
        match command {
            Command::SetClipboard { options, reply } => {
                let _ = reply.send(apply_clipboard_options(hwnd, options));
            }
            Command::SetHotkey { hotkey, reply } => {
                let result = register_hotkey(hwnd, &hotkey, current);
                let _ = reply.send(result);
            }
            Command::PauseHotkey { reply } => {
                let result = match current.take() {
                    // SAFETY: registered on this thread for hwnd.
                    Some(old) => unsafe { UnregisterHotKey(Some(hwnd), old.id) },
                    None => Ok(()),
                };
                HOTKEY_ID.store(0, Ordering::SeqCst);
                unregister_item_hotkeys(hwnd);
                let _ = reply.send(result.map_err(io::Error::from));
            }
            Command::SetItemHotkeys { hotkeys, reply } => {
                let _ = reply.send(register_item_hotkeys(hwnd, &hotkeys));
            }
            Command::Notify { title, body, reply } => {
                let result = show_tray_notification(hwnd, &title, &body);
                let _ = reply.send(result);
            }
        }
    }
}

fn run_host(
    send: impl Fn(HostEvent) + Send + 'static,
    _mutex: OwnedMutex,
    commands: mpsc::Receiver<Command>,
    ready: mpsc::SyncSender<io::Result<isize>>,
) {
    let mut session = match setup_session(send) {
        Ok(session) => session,
        Err(error) => {
            let _ = ready.send(Err(error));
            return;
        }
    };
    if ready.send(Ok(session.hwnd.0 as isize)).is_err() {
        return;
    }
    let mut message = MSG::default();
    loop {
        // SAFETY: message is a valid MSG out-pointer for this thread's queue.
        let got = unsafe { GetMessageW(&mut message, None, 0, 0) };
        if got.0 <= 0 {
            break;
        }
        if message.message == WM_APP_QUIT {
            break;
        }
        if message.message == WM_APP_REQUEST {
            process_requests(session.hwnd, &commands, &mut session.hotkey);
            continue;
        }
        // SAFETY: TranslateMessage and DispatchMessageW accept the retrieved MSG.
        unsafe {
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
}

/// Stops the thread and removes the tray icon on drop.
pub struct Host {
    hwnd: isize,
    commands: mpsc::Sender<Command>,
    join: Option<JoinHandle<()>>,
}

impl Host {
    /// Ok(None) when another instance runs: it was told to show itself, and
    /// this process should exit. `send` is called on the host's thread. Err when the
    /// thread's window can't be made.
    pub fn start(send: impl Fn(HostEvent) + Send + 'static) -> io::Result<Option<Self>> {
        let Some(mutex) = acquire_mutex()? else {
            notify_existing_instance();
            return Ok(None);
        };
        let (ready_tx, ready_rx) = mpsc::sync_channel(1);
        let (command_tx, command_rx) = mpsc::channel();
        let join = thread::Builder::new()
            .name("snap-host".into())
            .spawn(move || {
                run_host(send, mutex, command_rx, ready_tx);
            })?;
        match ready_rx.recv() {
            Ok(Ok(hwnd)) => Ok(Some(Self {
                hwnd,
                commands: command_tx,
                join: Some(join),
            })),
            Ok(Err(error)) => {
                let _ = join.join();
                Err(error)
            }
            Err(_) => {
                let _ = join.join();
                Err(io::Error::other("host thread stopped before starting"))
            }
        }
    }

    /// Subscribe to clipboard updates only while history capture is enabled.
    /// A new host starts unsubscribed until settings have been loaded.
    pub fn set_clipboard_enabled(&self, enabled: bool) -> io::Result<()> {
        self.set_clipboard(ClipboardOptions {
            enabled,
            ..ClipboardOptions::default()
        })
    }

    /// Updates clipboard capture, clearing and excluded-app options on the host thread.
    pub fn set_clipboard(&self, options: ClipboardOptions) -> io::Result<()> {
        self.request(|reply| Command::SetClipboard { options, reply })?
    }

    /// Replaces the global hotkey. Err, keeping the old one, when `hotkey`
    /// doesn't parse or another app holds it (`is_taken`).
    pub fn set_hotkey(&self, hotkey: &str) -> io::Result<()> {
        self.request(|reply| Command::SetHotkey {
            hotkey: hotkey.to_owned(),
            reply,
        })?
    }

    /// Lets go of the hotkey until the next `set_hotkey`, so that pressing it
    /// reaches the window recording a new one.
    pub fn pause_hotkey(&self) -> io::Result<()> {
        self.request(|reply| Command::PauseHotkey { reply })?
    }

    /// Replaces the app and command shortcuts. Every shortcut is attempted;
    /// a failure in one leaves the others registered.
    pub fn set_item_hotkeys(&self, hotkeys: &[String]) -> io::Result<Vec<io::Result<()>>> {
        self.request(|reply| Command::SetItemHotkeys {
            hotkeys: hotkeys.to_vec(),
            reply,
        })
    }

    /// Shows a tray balloon notification. Harmless when the tray icon isn't present.
    pub fn notify(&self, title: &str, body: &str) -> io::Result<()> {
        self.request(|reply| Command::Notify {
            title: title.to_owned(),
            body: body.to_owned(),
            reply,
        })?
    }

    fn request<T>(&self, command: impl FnOnce(mpsc::SyncSender<T>) -> Command) -> io::Result<T> {
        let (reply_tx, reply_rx) = mpsc::sync_channel(1);
        self.commands
            .send(command(reply_tx))
            .map_err(|_| io::Error::new(io::ErrorKind::BrokenPipe, "host thread is gone"))?;
        let hwnd = HWND(self.hwnd as *mut c_void);
        // SAFETY: hwnd is our host window; WM_APP_REQUEST wakes its message loop.
        unsafe {
            PostMessageW(Some(hwnd), WM_APP_REQUEST, WPARAM(0), LPARAM(0))?;
        }
        reply_rx
            .recv()
            .map_err(|_| io::Error::new(io::ErrorKind::BrokenPipe, "host thread is gone"))
    }
}

/// Sends `command` to the running SnapLauncher instance via WM_COPYDATA.
/// Returns Ok(false) when no running instance's host window exists, or when
/// the window did not accept the command.
pub fn send_command(command: &str) -> io::Result<bool> {
    // SAFETY: FindWindowW searches for the host window by class name.
    let hwnd = match unsafe { FindWindowW(CLASS_NAME_W, None) } {
        Ok(hwnd) if !hwnd.0.is_null() => hwnd,
        _ => return Ok(false),
    };
    let bytes = command.as_bytes();
    let len = u32::try_from(bytes.len())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "command too long"))?;
    let data = CopyDataStruct {
        dw_data: COPYDATA_MAGIC,
        cb_data: len,
        lp_data: bytes.as_ptr().cast(),
    };
    // SAFETY: hwnd is a live window; data and bytes remain alive for the
    // synchronous SendMessageW call, which reads them before returning.
    let result = unsafe {
        SendMessageW(
            hwnd,
            WM_COPYDATA,
            Some(WPARAM(0)),
            Some(LPARAM(&data as *const CopyDataStruct as isize)),
        )
    };
    Ok(result.0 != 0)
}

/// Decodes a WM_COPYDATA command sent by `send_command` and emits it.
/// SAFETY: `lparam` must point to a live COPYDATASTRUCT for this call.
unsafe fn copy_data_command(lparam: LPARAM) -> bool {
    let pointer = lparam.0 as *const CopyDataStruct;
    if pointer.is_null() {
        return false;
    }
    // SAFETY: caller guarantees a valid COPYDATASTRUCT pointer.
    let data = unsafe { &*pointer };
    if data.dw_data != COPYDATA_MAGIC || data.cb_data == 0 || data.cb_data > COPYDATA_MAX_BYTES {
        return false;
    }
    if data.lp_data.is_null() {
        return false;
    }
    // SAFETY: cb_data bounds the sender-provided buffer while we are in WM_COPYDATA.
    let bytes =
        unsafe { core::slice::from_raw_parts(data.lp_data.cast::<u8>(), data.cb_data as usize) };
    let Some(command) = decode_command(bytes) else {
        return false;
    };
    let command = command.trim_end_matches('\0').to_owned();
    if command.is_empty() {
        return false;
    }
    emit(HostEvent::Command(command));
    true
}

fn decode_command(bytes: &[u8]) -> Option<String> {
    if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        if rest.len() % 2 == 0 {
            let units: Vec<u16> = rest
                .chunks(2)
                .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
                .collect();
            return String::from_utf16(&units).ok();
        }
        return None;
    }
    if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        if rest.len() % 2 == 0 {
            let units: Vec<u16> = rest
                .chunks(2)
                .map(|pair| u16::from_be_bytes([pair[0], pair[1]]))
                .collect();
            return String::from_utf16(&units).ok();
        }
        return None;
    }
    if let Ok(text) = std::str::from_utf8(bytes) {
        return Some(text.to_owned());
    }
    // Not UTF-8: treat as UTF-16LE without a byte-order mark.
    if bytes.len().is_multiple_of(2) {
        let units: Vec<u16> = bytes
            .chunks(2)
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
            .collect();
        return String::from_utf16(&units).ok();
    }
    None
}

fn write_utf16_z(buffer: &mut [u16], text: &str) {
    if buffer.is_empty() {
        return;
    }
    let limit = buffer.len() - 1;
    let mut used = 0;
    for ch in text.chars() {
        let mut encoded = [0u16; 2];
        let units = ch.encode_utf16(&mut encoded);
        if used + units.len() > limit {
            break;
        }
        buffer[used..used + units.len()].copy_from_slice(units);
        used += units.len();
    }
    buffer[used] = 0;
}

fn show_tray_notification(hwnd: HWND, title: &str, body: &str) -> io::Result<()> {
    let mut data = NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: TRAY_ID,
        uFlags: NIF_INFO,
        dwInfoFlags: NIIF_INFO,
        ..Default::default()
    };
    write_utf16_z(&mut data.szInfoTitle, title);
    write_utf16_z(&mut data.szInfo, body);
    // Best effort: the tray icon may not have been added yet (Explorer restarting).
    // SAFETY: data is a valid NOTIFYICONDATAW for this window.
    let _ = unsafe { Shell_NotifyIconW(NIM_MODIFY, &data) };
    Ok(())
}

/// Whether `error`, from `Host::set_hotkey`, says another app holds the hotkey.
pub fn is_taken(error: &io::Error) -> bool {
    let taken = windows::Win32::Foundation::ERROR_HOTKEY_ALREADY_REGISTERED;
    error.raw_os_error() == Some(taken.to_hresult().0)
}

/// Whether `hotkey` is one `Host::set_hotkey` understands.
pub fn is_hotkey(hotkey: &str) -> bool {
    parse_hotkey(hotkey).is_some()
}

impl Drop for Host {
    fn drop(&mut self) {
        let hwnd = HWND(self.hwnd as *mut c_void);
        // SAFETY: the host window belongs to our thread; a closed window makes posting fail harmlessly.
        unsafe {
            let _ = PostMessageW(Some(hwnd), WM_APP_QUIT, WPARAM(0), LPARAM(0));
        }
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

fn parse_hotkey(input: &str) -> Option<(HOT_KEY_MODIFIERS, u32)> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return None;
    }
    let (body, trailing_plus) = match trimmed.strip_suffix("++") {
        Some(body) => (body, true),
        None => (trimmed, false),
    };
    let tokens = body.split('+').chain(trailing_plus.then_some("+"));
    let mut modifiers = HOT_KEY_MODIFIERS(0);
    let mut key: Option<(u32, bool)> = None;
    for raw in tokens {
        let token = raw.trim();
        if token.is_empty() {
            return None;
        }
        let upper = token.to_ascii_uppercase();
        match upper.as_str() {
            "ALT" => modifiers = HOT_KEY_MODIFIERS(modifiers.0 | MOD_ALT.0),
            "CTRL" | "CONTROL" => modifiers = HOT_KEY_MODIFIERS(modifiers.0 | MOD_CONTROL.0),
            "SHIFT" => modifiers = HOT_KEY_MODIFIERS(modifiers.0 | MOD_SHIFT.0),
            "WIN" | "SUPER" => modifiers = HOT_KEY_MODIFIERS(modifiers.0 | MOD_WIN.0),
            _ => {
                if key.is_some() {
                    return None;
                }
                key = Some(parse_key(&upper)?);
            }
        }
    }
    let (vk, is_function_key) = key?;
    if modifiers.0 == 0 && !is_function_key {
        return None;
    }
    Some((modifiers, vk))
}

fn parse_key(upper: &str) -> Option<(u32, bool)> {
    if let [key] = upper.as_bytes() {
        let vk = if key.is_ascii_alphanumeric() {
            u32::from(*key)
        } else {
            punctuation_key(char::from(*key))?
        };
        return Some((vk, false));
    }
    match upper {
        "SPACE" => return Some((0x20, false)),
        "TAB" => return Some((0x09, false)),
        "ENTER" => return Some((0x0D, false)),
        "ESCAPE" => return Some((0x1B, false)),
        "LEFT" | "ARROWLEFT" => return Some((0x25, false)),
        "UP" | "ARROWUP" => return Some((0x26, false)),
        "RIGHT" | "ARROWRIGHT" => return Some((0x27, false)),
        "DOWN" | "ARROWDOWN" => return Some((0x28, false)),
        "HOME" => return Some((0x24, false)),
        "END" => return Some((0x23, false)),
        "PAGEUP" => return Some((0x21, false)),
        "PAGEDOWN" => return Some((0x22, false)),
        "INSERT" => return Some((0x2D, false)),
        "DELETE" => return Some((0x2E, false)),
        "MINUS" => return Some((0xBD, false)),
        "EQUALS" | "PLUS" => return Some((0xBB, false)),
        "COMMA" => return Some((0xBC, false)),
        "PERIOD" => return Some((0xBE, false)),
        "SLASH" => return Some((0xBF, false)),
        "SEMICOLON" => return Some((0xBA, false)),
        "QUOTE" => return Some((0xDE, false)),
        "LEFTBRACKET" => return Some((0xDB, false)),
        "RIGHTBRACKET" => return Some((0xDD, false)),
        "BACKSLASH" => return Some((0xDC, false)),
        "BACKTICK" | "GRAVE" => return Some((0xC0, false)),
        _ => {}
    }
    let rest = upper.strip_prefix('F')?;
    if !rest.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let number: u32 = rest.parse().ok()?;
    (1..=24)
        .contains(&number)
        .then(|| (0x70 + number - 1, true))
}

fn punctuation_key(ch: char) -> Option<u32> {
    Some(match ch {
        ';' | ':' => 0xBA,
        '=' | '+' => 0xBB,
        ',' | '<' => 0xBC,
        '-' | '_' => 0xBD,
        '.' | '>' => 0xBE,
        '/' | '?' => 0xBF,
        '`' | '~' => 0xC0,
        '[' | '{' => 0xDB,
        '\\' | '|' => 0xDC,
        ']' | '}' => 0xDD,
        '\'' | '"' => 0xDE,
        '!' => 0x31,
        '@' => 0x32,
        '#' => 0x33,
        '$' => 0x34,
        '%' => 0x35,
        '^' => 0x36,
        '&' => 0x37,
        '*' => 0x38,
        '(' => 0x39,
        ')' => 0x30,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn clipboard_subscription_can_be_disabled_and_reenabled_on_the_host_thread() {
        // SAFETY: a hidden, built-in window on this test thread. No host mutex,
        // system hotkeys, clipboard reads or clipboard writes are involved.
        let hwnd = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("STATIC"),
                None,
                WINDOW_STYLE(0),
                0,
                0,
                0,
                0,
                None,
                None,
                None,
                None,
            )
        }
        .unwrap();
        assert!(!CAPTURING.get());
        for enabled in [true, true, false, false, true, false] {
            set_capture(hwnd, enabled, true).unwrap();
            assert_eq!(CAPTURING.get(), enabled);
        }
        // SAFETY: our hidden test window, on its owning thread.
        unsafe { DestroyWindow(hwnd) }.unwrap();
    }

    #[test]
    fn hotkey_parser_table() {
        let cases: &[(&str, u32, u32)] = &[
            ("Alt+Space", MOD_ALT.0, 0x20),
            ("Ctrl+Shift+K", MOD_CONTROL.0 | MOD_SHIFT.0, 0x4B),
            ("control+alt+f12", MOD_CONTROL.0 | MOD_ALT.0, 0x7B),
            ("Super+1", MOD_WIN.0, 0x31),
            ("Win+Left", MOD_WIN.0, 0x25),
            ("Shift+Right", MOD_SHIFT.0, 0x27),
            ("Alt+Up", MOD_ALT.0, 0x26),
            ("Ctrl+Down", MOD_CONTROL.0, 0x28),
            ("Ctrl+Tab", MOD_CONTROL.0, 0x09),
            ("Alt+Enter", MOD_ALT.0, 0x0D),
            ("Ctrl+Escape", MOD_CONTROL.0, 0x1B),
            ("Ctrl+Home", MOD_CONTROL.0, 0x24),
            ("Ctrl+End", MOD_CONTROL.0, 0x23),
            ("Ctrl+PageUp", MOD_CONTROL.0, 0x21),
            ("Ctrl+PageDown", MOD_CONTROL.0, 0x22),
            ("Ctrl+Insert", MOD_CONTROL.0, 0x2D),
            ("Ctrl+Delete", MOD_CONTROL.0, 0x2E),
            ("Ctrl+.", MOD_CONTROL.0, 0xBE),
            ("Ctrl+-", MOD_CONTROL.0, 0xBD),
            ("Ctrl+=", MOD_CONTROL.0, 0xBB),
            ("Ctrl+;", MOD_CONTROL.0, 0xBA),
            ("Ctrl+'", MOD_CONTROL.0, 0xDE),
            ("Ctrl+[", MOD_CONTROL.0, 0xDB),
            ("Ctrl+]", MOD_CONTROL.0, 0xDD),
            ("Ctrl+\\", MOD_CONTROL.0, 0xDC),
            ("Ctrl+`", MOD_CONTROL.0, 0xC0),
            ("Ctrl++", MOD_CONTROL.0, 0xBB),
            ("F1", 0, 0x70),
            ("f5", 0, 0x74),
            ("Ctrl+F24", MOD_CONTROL.0, 0x87),
            (
                "Ctrl+Shift+Alt+Win+9",
                MOD_CONTROL.0 | MOD_SHIFT.0 | MOD_ALT.0 | MOD_WIN.0,
                0x39,
            ),
            ("cOnTrOl+super+ArRoWlEfT", MOD_CONTROL.0 | MOD_WIN.0, 0x25),
        ];
        for &(text, modifiers, vk) in cases {
            assert_eq!(
                parse_hotkey(text),
                Some((HOT_KEY_MODIFIERS(modifiers), vk)),
                "{text}"
            );
        }
    }

    #[test]
    fn hotkey_parser_rejects_invalid_input() {
        for bad in [
            "",
            "A",
            "Space",
            "Ctrl",
            "Ctrl+",
            "Ctrl+Nope",
            "Ctrl+A+B",
            "F0",
            "F25",
            "Ctrl+F0",
            "Ctrl+F25",
            "Alt+Ctrl+K+Shift+Up",
            "Ctrl+Alt+F25",
            "Ctrl+\\n",
        ] {
            assert_eq!(parse_hotkey(bad), None, "{bad}");
        }
    }

    #[test]
    fn host_start_reports_hotkey_clipboard_and_joins_on_drop() {
        let (events_tx, events_rx) = mpsc::channel();
        let host = Host::start(move |event| {
            let _ = events_tx.send(event);
        })
        .expect("host start")
        .expect("first instance");

        host.set_clipboard_enabled(true)
            .expect("subscribe to clipboard");
        input::set_clipboard_text("wörld\n日本語").expect("set clipboard");
        let mut got_clipboard = false;
        for _ in 0..5 {
            match events_rx.recv_timeout(Duration::from_secs(2)) {
                Ok(HostEvent::ClipboardText(text)) => {
                    assert_eq!(text, "wörld\n日本語");
                    got_clipboard = true;
                    break;
                }
                Ok(_) => {}
                Err(error) => panic!("clipboard event missing: {error}"),
            }
        }
        assert!(got_clipboard);

        assert!(host.set_hotkey("DefinitelyNotAHotkey").is_err());
        host.set_hotkey("Ctrl+Alt+Shift+F12").expect("valid hotkey");
        host.set_hotkey("Ctrl+Alt+Shift+F11")
            .expect("replacement hotkey");
        assert!(host.set_hotkey("Ctrl+NotAKey").is_err());
        drop(host);
    }

    #[test]
    fn host_drop_joins_thread() {
        let alive = Arc::new(());
        let weak = Arc::downgrade(&alive);
        let held = alive.clone();
        let host = Host::start(move |_| {
            let _ = &held;
        })
        .expect("host start")
        .expect("first instance");
        drop(alive);
        assert!(weak.upgrade().is_some());
        drop(host);
        assert!(weak.upgrade().is_none());
    }

    #[test]
    fn host_second_instance_toggles_first() {
        let (events_tx, events_rx) = mpsc::channel();
        let first = Host::start(move |event| {
            let _ = events_tx.send(event);
        })
        .expect("host start")
        .expect("first instance");
        let second = Host::start(|_| {}).expect("second host start");
        assert!(second.is_none());
        match events_rx.recv_timeout(Duration::from_secs(2)) {
            Ok(HostEvent::Toggle) => {}
            other => panic!("expected Toggle, got {other:?}"),
        }
        drop(first);
    }

    #[test]
    fn clipboard_options_default_to_enabled_with_images_and_files() {
        let options = ClipboardOptions::default();
        assert!(options.enabled);
        assert!(options.images);
        assert!(options.files);
        assert_eq!(options.clear_after_seconds, 0);
        assert!(options.excluded_apps.is_empty());
    }

    #[test]
    fn excluded_app_matching_ignores_case_and_surrounding_space() {
        let excluded = vec![" KeePass.EXE ".to_owned(), "bankapp.exe".to_owned()];
        assert!(is_excluded_app("keepass.exe", &excluded));
        assert!(is_excluded_app("BANKAPP.EXE", &excluded));
        assert!(!is_excluded_app("notepad.exe", &excluded));
        assert!(!is_excluded_app("", &excluded));
        assert!(!is_excluded_app("keepass", &excluded));
    }

    #[test]
    fn item_hotkey_ids_start_above_the_main_ones_and_wrap() {
        assert_eq!(
            next_item_hotkey_id(ITEM_HOTKEY_ID_FIRST),
            ITEM_HOTKEY_ID_FIRST + 1
        );
        assert_eq!(
            next_item_hotkey_id(ITEM_HOTKEY_ID_LAST - 1),
            ITEM_HOTKEY_ID_LAST
        );
        assert_eq!(
            next_item_hotkey_id(ITEM_HOTKEY_ID_LAST),
            ITEM_HOTKEY_ID_FIRST
        );
    }
}
