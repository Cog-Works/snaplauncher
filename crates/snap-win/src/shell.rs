//! Opening things, and where the app keeps its own.
use core::ffi::c_void;
use snap_core::config::LocalTime;
use std::ffi::{OsStr, OsString};
use std::io::{self, Read};
use std::mem::size_of;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex, MutexGuard, mpsc::Sender};
use std::thread;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{
    CloseHandle, ERROR_CANCELLED, ERROR_FILE_NOT_FOUND, ERROR_SUCCESS, HANDLE, RPC_E_CHANGED_MODE,
    S_FALSE, S_OK, WIN32_ERROR,
};
use windows::Win32::Globalization::{CP_OEMCP, MULTI_BYTE_TO_WIDE_CHAR_FLAGS, MultiByteToWideChar};
use windows::Win32::System::Com::{
    COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoTaskMemFree, CoUninitialize,
};
use windows::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, TerminateJobObject,
};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_SET_VALUE, REG_OPTION_NON_VOLATILE, REG_SZ, RegCloseKey,
    RegCreateKeyExW, RegDeleteValueW, RegOpenKeyExW, RegSetValueExW,
};
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::System::Threading::{
    CREATE_NO_WINDOW, OpenProcess, PROCESS_SET_QUOTA, PROCESS_TERMINATE,
};
use windows::Win32::UI::Controls::Dialogs::{
    GetOpenFileNameW, GetSaveFileNameW, OFN_EXPLORER, OFN_FILEMUSTEXIST, OFN_NOCHANGEDIR,
    OFN_OVERWRITEPROMPT, OFN_PATHMUSTEXIST, OPEN_FILENAME_FLAGS, OPENFILENAMEW,
};
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::{
    BIF_NEWDIALOGSTYLE, BIF_RETURNONLYFSDIRS, BROWSEINFOW, FO_DELETE, FOF_ALLOWUNDO,
    FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT, FOLDERID_RoamingAppData, ILCreateFromPathW,
    ILFree, KF_FLAG_DEFAULT, SEE_MASK_FLAG_NO_UI, SHBrowseForFolderW, SHELLEXECUTEINFOW,
    SHFILEOPSTRUCTW, SHFileOperationW, SHGetKnownFolderPath, SHGetPathFromIDListW,
    SHOpenFolderAndSelectItems, ShellExecuteExW,
};
use windows::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW, SW_SHOWNORMAL};
use windows::core::{GUID, HRESULT, HSTRING, PCWSTR, PWSTR};

/// ShellExecuteEx with the default verb: paths, URLs, `shell:` names.
pub fn open(target: &str) -> io::Result<()> {
    shell_execute(None, target, None)
}

/// The `runas` verb. The user declining UAC is Ok.
pub fn open_as_admin(target: &str) -> io::Result<()> {
    shell_execute(Some("runas"), target, None)
}

/// Explorer, with `path` selected.
pub fn reveal(path: &Path) -> io::Result<()> {
    let _com = ComGuard::init().map_err(hresult_to_io)?;
    let wide = HSTRING::from(path);
    // SAFETY: wide is a valid path string; the returned PIDL is owned by the guard.
    let pidl = unsafe { ILCreateFromPathW(&wide) };
    if !pidl.is_null() {
        let guard = PidlGuard(pidl);
        // SAFETY: guard owns a valid absolute PIDL; null apidl with cidl 0 selects it.
        if unsafe { SHOpenFolderAndSelectItems(guard.0, None, 0) }.is_ok() {
            return Ok(());
        }
    }
    let params = format!("/select,\"{}\"", path.to_string_lossy());
    shell_execute(None, "explorer.exe", Some(&params))
}

const MAX_OUTPUT_BYTES: usize = 1024 * 1024;
const OUTPUT_CUT_MARKER: &str = "… output cut";
const READ_BUFFER_BYTES: usize = 16 * 1024;
const WAIT_POLL: Duration = Duration::from_millis(10);
/// How long a finished script's output may still arrive. A program it left
/// running can hold the pipes open for as long as it lives.
const LATE_OUTPUT: Duration = Duration::from_millis(500);

/// Options for running a script file.
#[derive(Clone, Debug, Default)]
pub struct ScriptOptions {
    /// Positional arguments passed to the script.
    pub arguments: Vec<String>,
    /// Working directory for the script process.
    pub working_dir: Option<PathBuf>,
    /// Extra environment variables to set for the script process.
    pub environment: Vec<(String, String)>,
}

/// Runs a script command without a console window: .ps1 by powershell
/// (-NoProfile -ExecutionPolicy Bypass -File), .py by py, .js by node,
/// .bat/.cmd/.exe directly. Doesn't wait.
pub fn run_script(path: &Path, args: &[String]) -> io::Result<()> {
    script_command(path, args)?.spawn()?;
    Ok(())
}

/// Runs a script command with options, without a console window. Doesn't wait.
pub fn run_script_with(path: &Path, options: &ScriptOptions) -> io::Result<()> {
    script_command_with(path, options)?.spawn()?;
    Ok(())
}

/// Builds the command for a script file with its working directory and
/// environment applied. .bat/.cmd with arguments are launched directly so the
/// standard library escapes them; without arguments they keep the explicit
/// cmd.exe line, which accepts every path. Never opens a console.
pub fn script_command_with(path: &Path, options: &ScriptOptions) -> io::Result<Command> {
    let args = &options.arguments;
    let extension = path
        .extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| ext.to_ascii_lowercase())
        .unwrap_or_default();
    let mut command = match extension.as_str() {
        "ps1" => {
            let mut command = Command::new("powershell.exe");
            command
                .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"])
                .arg(path)
                .args(args);
            command
        }
        "py" => {
            let mut command = Command::new("py.exe");
            command.arg(path).args(args);
            command.env("PYTHONIOENCODING", "utf-8");
            command
        }
        "js" => {
            let mut command = Command::new("node.exe");
            command.arg(path).args(args);
            command
        }
        "bat" | "cmd" if args.is_empty() => {
            let mut command = Command::new("cmd.exe");
            command.raw_arg(batch_command_line(path));
            command
        }
        "bat" | "cmd" => {
            let mut command = Command::new(path);
            command.args(args);
            command
        }
        "exe" => {
            let mut command = Command::new(path);
            command.args(args);
            command
        }
        _ => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "unsupported script extension",
            ));
        }
    };
    command.creation_flags(CREATE_NO_WINDOW.0);
    apply_script_options(&mut command, options);
    Ok(command)
}

fn script_command(path: &Path, args: &[String]) -> io::Result<Command> {
    script_command_with(
        path,
        &ScriptOptions {
            arguments: args.to_vec(),
            ..ScriptOptions::default()
        },
    )
}

fn apply_script_options(command: &mut Command, options: &ScriptOptions) {
    if let Some(dir) = &options.working_dir {
        command.current_dir(dir);
    }
    for (name, value) in &options.environment {
        command.env(name, value);
    }
}

fn batch_command_line(path: &Path) -> OsString {
    let mut line = OsString::from("/d /s /c \"\"");
    line.push(path.as_os_str());
    line.push("\"\"");
    line
}

/// Runs `path` with its output in UTF-8: into a pipe, Windows PowerShell
/// writes the OEM code page, which has no "₹".
fn powershell_utf8_command(path: &Path, args: &[String]) -> Command {
    let mut line =
        String::from("[Console]::OutputEncoding = New-Object System.Text.UTF8Encoding $false; & ");
    push_powershell_literal(&mut line, &path.to_string_lossy());
    for arg in args {
        line.push(' ');
        push_powershell_literal(&mut line, arg);
    }
    // Of the script's `exit`; none leaves it unset, which is success.
    line.push_str("; exit $LASTEXITCODE");
    let mut command = Command::new("powershell.exe");
    command
        .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-Command"])
        .arg(line)
        .creation_flags(CREATE_NO_WINDOW.0);
    command
}

/// `text` as a single-quoted string, in which PowerShell expands nothing. It
/// takes the typographic quotes for the plain one, so they are doubled too.
fn push_powershell_literal(line: &mut String, text: &str) {
    line.push('\'');
    for ch in text.chars() {
        line.push(ch);
        if matches!(ch, '\'' | '\u{2018}'..='\u{201B}') {
            line.push(ch);
        }
    }
    line.push('\'');
}

/// The result of a finished script: combined output text and exit code.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScriptOutput {
    /// Standard output followed by standard error, at most 1 MiB plus a cut marker.
    pub text: String,
    /// The process exit code, when available.
    pub code: Option<i32>,
}

#[derive(Default)]
struct Capture {
    bytes: Vec<u8>,
    cut: bool,
}

/// A script running with piped output that can be waited on or killed.
pub struct RunningScript {
    child: Arc<Mutex<Child>>,
    job: Option<Job>,
    stdout_thread: Mutex<Option<thread::JoinHandle<()>>>,
    stderr_thread: Mutex<Option<thread::JoinHandle<()>>>,
    stdout: Arc<Mutex<Capture>>,
    stderr: Arc<Mutex<Capture>>,
}

impl RunningScript {
    /// Starts a script with the same command rules as `run_script`, piping output.
    pub fn start(path: &Path, args: &[String]) -> io::Result<Self> {
        Self::start_with(
            path,
            &ScriptOptions {
                arguments: args.to_vec(),
                ..ScriptOptions::default()
            },
        )
    }

    /// Starts a script with options, piping output.
    pub fn start_with(path: &Path, options: &ScriptOptions) -> io::Result<Self> {
        Self::spawn(path, options, None)
    }

    /// Starts a script with options, piping output and forwarding every raw
    /// chunk read from stdout and stderr to `chunks`.
    pub fn start_streaming(
        path: &Path,
        options: &ScriptOptions,
        chunks: Sender<Vec<u8>>,
    ) -> io::Result<Self> {
        Self::spawn(path, options, Some(chunks))
    }

    fn spawn(
        path: &Path,
        options: &ScriptOptions,
        chunks: Option<Sender<Vec<u8>>>,
    ) -> io::Result<Self> {
        let powershell = path
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("ps1"));
        let mut command = if powershell {
            let mut command = powershell_utf8_command(path, &options.arguments);
            apply_script_options(&mut command, options);
            command
        } else {
            script_command_with(path, options)?
        };
        command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let job = create_job().ok();
        let mut child = command.spawn()?;
        let job = job.filter(|job| assign_to_job(job, child.id()).is_ok());
        let stdout = match child.stdout.take() {
            Some(pipe) => pipe,
            None => {
                let _ = child.kill();
                return Err(io::Error::other("script stdout was not piped"));
            }
        };
        let stderr = match child.stderr.take() {
            Some(pipe) => pipe,
            None => {
                let _ = child.kill();
                return Err(io::Error::other("script stderr was not piped"));
            }
        };
        let stdout_capture = Arc::new(Mutex::new(Capture::default()));
        let stderr_capture = Arc::new(Mutex::new(Capture::default()));
        let stdout_reader = Arc::clone(&stdout_capture);
        let stdout_chunks = chunks.clone();
        let stdout_thread = thread::spawn(move || drain(stdout, &stdout_reader, stdout_chunks));
        let stderr_reader = Arc::clone(&stderr_capture);
        let stderr_thread = thread::spawn(move || drain(stderr, &stderr_reader, chunks));
        Ok(Self {
            child: Arc::new(Mutex::new(child)),
            job,
            stdout_thread: Mutex::new(Some(stdout_thread)),
            stderr_thread: Mutex::new(Some(stderr_thread)),
            stdout: stdout_capture,
            stderr: stderr_capture,
        })
    }

    /// Waits for the script to exit and returns its combined output.
    pub fn wait(&self) -> ScriptOutput {
        self.wait_timeout(None)
    }

    /// Waits up to `timeout` for the script to exit, killing it when the
    /// timeout elapses, then returns its output.
    pub fn wait_timeout(&self, timeout: Option<Duration>) -> ScriptOutput {
        let deadline = timeout.map(|timeout| Instant::now() + timeout);
        let mut timed_out = false;
        let code = loop {
            let exit = {
                let mut child = lock(&self.child);
                match child.try_wait() {
                    Ok(Some(status)) => Some(status.code()),
                    Ok(None) => None,
                    Err(_) => Some(None),
                }
            };
            if let Some(code) = exit {
                break code;
            }
            match deadline {
                Some(deadline) => {
                    let now = Instant::now();
                    if now >= deadline {
                        timed_out = true;
                        break None;
                    }
                    thread::sleep(WAIT_POLL.min(deadline - now));
                }
                None => thread::sleep(WAIT_POLL),
            }
        };
        if timed_out {
            self.kill();
        }
        self.join_readers();
        let stdout = lock(&self.stdout);
        let stderr = lock(&self.stderr);
        ScriptOutput {
            text: combine_output(&stdout, &stderr),
            code,
        }
    }

    /// Terminates the script and any child processes it started.
    pub fn kill(&self) {
        if let Some(job) = &self.job {
            // SAFETY: job owns a valid job handle; terminating it ends every process in the job.
            let _ = unsafe { TerminateJobObject(job.handle(), 1) };
        } else {
            let mut child = lock(&self.child);
            let _ = child.kill();
        }
    }

    fn join_readers(&self) {
        let deadline = Instant::now() + LATE_OUTPUT;
        for slot in [&self.stdout_thread, &self.stderr_thread] {
            let Some(handle) = lock(slot).take() else {
                continue;
            };
            while !handle.is_finished() && Instant::now() < deadline {
                thread::sleep(WAIT_POLL);
            }
            if handle.is_finished() {
                let _ = handle.join();
            }
        }
    }
}

struct Job(isize);

impl Job {
    fn handle(&self) -> HANDLE {
        HANDLE(self.0 as *mut c_void)
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        // SAFETY: the handle is owned by this job and closed once. Without
        // KILL_ON_JOB_CLOSE, programs the script opened stay open.
        let _ = unsafe { CloseHandle(self.handle()) };
    }
}

fn create_job() -> io::Result<Job> {
    // SAFETY: no attributes or name are supplied; the returned handle is owned by Job.
    let handle = unsafe { CreateJobObjectW(None, PCWSTR::null()) }?;
    Ok(Job(handle.0 as isize))
}

fn assign_to_job(job: &Job, pid: u32) -> io::Result<()> {
    // SAFETY: pid comes from a live child process; the process handle is closed below.
    let process = unsafe { OpenProcess(PROCESS_SET_QUOTA | PROCESS_TERMINATE, false, pid) }?;
    // SAFETY: both handles are valid and open for the duration of the call.
    let result = unsafe { AssignProcessToJobObject(job.handle(), process) };
    // SAFETY: process was opened above and is closed once here.
    let _ = unsafe { CloseHandle(process) };
    result.map_err(io::Error::from)
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn drain(mut reader: impl Read, capture: &Mutex<Capture>, chunks: Option<Sender<Vec<u8>>>) {
    let mut buffer = [0u8; READ_BUFFER_BYTES];
    loop {
        let read = match reader.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => read,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        };
        if let Some(sender) = &chunks {
            let _ = sender.send(buffer[..read].to_vec());
        }
        let mut capture = lock(capture);
        let remaining = MAX_OUTPUT_BYTES.saturating_sub(capture.bytes.len());
        if read > remaining {
            capture.bytes.extend_from_slice(&buffer[..remaining]);
            capture.cut = true;
        } else {
            capture.bytes.extend_from_slice(&buffer[..read]);
        }
    }
}

fn combine_output(stdout: &Capture, stderr: &Capture) -> String {
    let mut text = decode_output(&stdout.bytes);
    text.push_str(&decode_output(&stderr.bytes));
    let mut cut = stdout.cut || stderr.cut;
    if text.len() > MAX_OUTPUT_BYTES {
        let mut end = MAX_OUTPUT_BYTES;
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        text.truncate(end);
        cut = true;
    }
    if cut {
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        text.push_str(OUTPUT_CUT_MARKER);
    }
    text
}

fn decode_output(bytes: &[u8]) -> String {
    match std::str::from_utf8(bytes) {
        Ok(text) => text.to_owned(),
        Err(_) => decode_oem(bytes),
    }
}

pub(crate) fn decode_oem(bytes: &[u8]) -> String {
    if bytes.is_empty() {
        return String::new();
    }
    // SAFETY: the input slice stays alive; a null output buffer asks for the required length.
    let len =
        unsafe { MultiByteToWideChar(CP_OEMCP, MULTI_BYTE_TO_WIDE_CHAR_FLAGS(0), bytes, None) };
    if len <= 0 {
        return String::from_utf8_lossy(bytes).into_owned();
    }
    let mut wide = vec![0u16; len as usize];
    // SAFETY: wide has exactly len units; the input slice is unchanged.
    let written = unsafe {
        MultiByteToWideChar(
            CP_OEMCP,
            MULTI_BYTE_TO_WIDE_CHAR_FLAGS(0),
            bytes,
            Some(&mut wide),
        )
    };
    if written <= 0 {
        return String::from_utf8_lossy(bytes).into_owned();
    }
    String::from_utf16_lossy(&wide[..written as usize])
}

fn shell_execute(verb: Option<&str>, target: &str, params: Option<&str>) -> io::Result<()> {
    let _com = ComGuard::init().map_err(hresult_to_io)?;
    let file = HSTRING::from(target);
    let verb_wide = verb.map(HSTRING::from);
    let params_wide = params.map(HSTRING::from);
    let lp_verb = match &verb_wide {
        Some(wide) => PCWSTR::from_raw(wide.as_ptr()),
        None => PCWSTR::null(),
    };
    let lp_params = match &params_wide {
        Some(wide) => PCWSTR::from_raw(wide.as_ptr()),
        None => PCWSTR::null(),
    };
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_FLAG_NO_UI,
        lpVerb: lp_verb,
        lpFile: PCWSTR::from_raw(file.as_ptr()),
        lpParameters: lp_params,
        lpDirectory: PCWSTR::null(),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    // SAFETY: every pointer in info references a live HSTRING for the duration of the call.
    match unsafe { ShellExecuteExW(&mut info) } {
        Ok(()) => Ok(()),
        Err(err) if is_cancelled(&err) => Ok(()),
        Err(err) => Err(error_to_io(err)),
    }
}

fn is_cancelled(err: &windows::core::Error) -> bool {
    win32_code(err.code().0 as u32) == Some(ERROR_CANCELLED.0)
}

fn win32_code(hr: u32) -> Option<u32> {
    if hr & 0xFFFF_0000 == 0x8007_0000 {
        Some(hr & 0xFFFF)
    } else if hr <= 0xFFFF {
        Some(hr)
    } else {
        None
    }
}

fn error_to_io(err: windows::core::Error) -> io::Error {
    let hr = err.code().0 as u32;
    io::Error::from_raw_os_error(win32_code(hr).unwrap_or(hr) as i32)
}

fn hresult_to_io(hr: HRESULT) -> io::Error {
    let raw = hr.0 as u32;
    io::Error::from_raw_os_error(win32_code(raw).unwrap_or(raw) as i32)
}

fn win32_error_to_io(status: WIN32_ERROR) -> io::Error {
    io::Error::from_raw_os_error(status.0 as i32)
}

/// Whether the launcher was started with `--portable`.
fn portable_flag() -> bool {
    std::env::args_os().skip(1).any(|arg| arg == "--portable")
}

/// The app's data directory.
///
/// `SNAPLAUNCHER_DATA_DIR` wins when set and non-empty. Otherwise a portable
/// install (a `portable.txt` file or `portable` directory next to the
/// executable, or a `--portable` switch) keeps its data in `<exe folder>\data`,
/// and everything else in `%APPDATA%\SnapLauncher`.
pub fn data_dir() -> PathBuf {
    let override_dir = std::env::var_os("SNAPLAUNCHER_DATA_DIR");
    let exe_dir = executable_dir();
    let appdata = std::env::var_os("APPDATA")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| known_folder(&FOLDERID_RoamingAppData));
    resolve_data_dir(
        override_dir.as_deref(),
        exe_dir.as_deref(),
        appdata.as_deref(),
        portable_flag(),
    )
}

/// Whether the launcher runs portably: started with `--portable`, or sitting
/// beside a `portable.txt` file or `portable` directory.
pub fn is_portable() -> bool {
    portable_flag() || executable_dir().is_some_and(|dir| is_portable_dir(&dir))
}

/// The directory containing the running executable.
pub fn installed_exe_dir() -> Option<PathBuf> {
    executable_dir()
}

fn executable_dir() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    exe.parent().map(Path::to_path_buf)
}

fn is_portable_dir(dir: &Path) -> bool {
    dir.join("portable.txt").is_file() || dir.join("portable").is_dir()
}

/// Pure directory decision shared by [`data_dir`] and its tests.
fn resolve_data_dir(
    override_dir: Option<&OsStr>,
    exe_dir: Option<&Path>,
    appdata: Option<&Path>,
    force_portable: bool,
) -> PathBuf {
    if let Some(dir) = override_dir.filter(|dir| !dir.is_empty()) {
        return PathBuf::from(dir);
    }
    if let Some(dir) = exe_dir.filter(|dir| force_portable || is_portable_dir(dir)) {
        return dir.join("data");
    }
    appdata.map_or_else(
        || PathBuf::from("SnapLauncher"),
        |base| base.join("SnapLauncher"),
    )
}

fn known_folder(id: &GUID) -> Option<PathBuf> {
    // SAFETY: id is a valid known-folder GUID and no token handle is supplied.
    let pw = unsafe { SHGetKnownFolderPath(std::ptr::from_ref(id), KF_FLAG_DEFAULT, None) }.ok()?;
    let pw = CoTaskPwstr(pw);
    if pw.0.is_null() {
        return None;
    }
    // SAFETY: the guard owns a null-terminated string valid until drop.
    let s = unsafe { pw.0.to_string() }.ok()?;
    Some(PathBuf::from(s))
}

/// HKCU\…\Run, for this executable.
pub fn set_launch_at_login(on: bool) -> io::Result<()> {
    const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
    const VALUE_NAME: &str = "SnapLauncher";
    let run_key = HSTRING::from(RUN_KEY);
    let value_name = HSTRING::from(VALUE_NAME);
    if on {
        let exe = std::env::current_exe()?;
        let mut wide = Vec::new();
        wide.push(b'"' as u16);
        wide.extend(exe.as_os_str().encode_wide());
        wide.push(b'"' as u16);
        wide.push(0);
        let mut data = Vec::with_capacity(wide.len() * 2);
        for unit in wide {
            data.extend_from_slice(&unit.to_le_bytes());
        }
        let mut key = HKEY::default();
        // SAFETY: run_key is valid; key receives the opened handle on success.
        let status = unsafe {
            RegCreateKeyExW(
                HKEY_CURRENT_USER,
                &run_key,
                None,
                PCWSTR::null(),
                REG_OPTION_NON_VOLATILE,
                KEY_SET_VALUE,
                None,
                &mut key,
                None,
            )
        };
        if status != ERROR_SUCCESS {
            return Err(win32_error_to_io(status));
        }
        let key = KeyGuard(key);
        // SAFETY: key is valid; value_name and data outlive the call; data includes a null.
        let status = unsafe { RegSetValueExW(key.0, &value_name, None, REG_SZ, Some(&data)) };
        if status != ERROR_SUCCESS {
            return Err(win32_error_to_io(status));
        }
        Ok(())
    } else {
        let mut key = HKEY::default();
        // SAFETY: run_key is valid; key receives the opened handle on success.
        let status =
            unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, &run_key, None, KEY_SET_VALUE, &mut key) };
        if status == ERROR_FILE_NOT_FOUND {
            return Ok(());
        }
        if status != ERROR_SUCCESS {
            return Err(win32_error_to_io(status));
        }
        let key = KeyGuard(key);
        // SAFETY: key is valid and value_name outlives the call.
        let status = unsafe { RegDeleteValueW(key.0, &value_name) };
        if status == ERROR_SUCCESS || status == ERROR_FILE_NOT_FOUND {
            Ok(())
        } else {
            Err(win32_error_to_io(status))
        }
    }
}

/// Read the local calendar and clock for snippet expansion.
pub fn local_time() -> LocalTime {
    // SAFETY: GetLocalTime takes no arguments and returns a SYSTEMTIME value.
    let time = unsafe { GetLocalTime() };
    LocalTime {
        year: time.wYear,
        month: time.wMonth as u8,
        day: time.wDay as u8,
        hour: time.wHour as u8,
        minute: time.wMinute as u8,
    }
}

/// A blocking error box, for failures before there is a window.
pub fn error_box(message: &str) {
    let text = HSTRING::from(message);
    let caption = HSTRING::from("SnapLauncher");
    // SAFETY: both HSTRING buffers outlive the call and MessageBoxW only reads them.
    let _ = unsafe { MessageBoxW(None, &text, &caption, MB_OK | MB_ICONERROR) };
}

/// Opens the "Open with" dialog for `path`.
pub fn open_with(path: &Path) -> io::Result<()> {
    shell_execute(Some("openas"), &path.to_string_lossy(), None)
}

const ERROR_NOT_SAME_DEVICE: i32 = 17;

/// Sends `paths` to the Recycle Bin without confirmation or error dialogs.
pub fn recycle_paths(paths: &[PathBuf]) -> io::Result<()> {
    if paths.is_empty() {
        return Ok(());
    }
    let _com = ComGuard::init().map_err(hresult_to_io)?;
    let mut from: Vec<u16> = Vec::new();
    for path in paths {
        from.extend(path.as_os_str().encode_wide());
        from.push(0);
    }
    from.push(0);
    let mut operation = SHFILEOPSTRUCTW {
        wFunc: FO_DELETE,
        pFrom: PCWSTR::from_raw(from.as_ptr()),
        fFlags: (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_SILENT | FOF_NOERRORUI).0 as u16,
        ..Default::default()
    };
    // SAFETY: `from` is a double-NUL-terminated UTF-16 list alive across the call.
    let result = unsafe { SHFileOperationW(&mut operation) };
    if result != 0 {
        return Err(io::Error::from_raw_os_error(result));
    }
    if operation.fAnyOperationsAborted.as_bool() {
        return Err(io::Error::new(
            io::ErrorKind::Interrupted,
            "the operation was cancelled",
        ));
    }
    Ok(())
}

/// Copies `path` into `dest_dir`, choosing a numbered name if the target exists.
pub fn copy_to_folder(path: &Path, dest_dir: &Path) -> io::Result<PathBuf> {
    let target = destination_path(path, dest_dir)?;
    std::fs::copy(path, &target)?;
    Ok(target)
}

/// Moves `path` into `dest_dir`, copying and removing across volumes.
pub fn move_to_folder(path: &Path, dest_dir: &Path) -> io::Result<PathBuf> {
    let target = destination_path(path, dest_dir)?;
    match std::fs::rename(path, &target) {
        Ok(()) => Ok(target),
        Err(error) if error.raw_os_error() == Some(ERROR_NOT_SAME_DEVICE) => {
            std::fs::copy(path, &target)?;
            std::fs::remove_file(path)?;
            Ok(target)
        }
        Err(error) => Err(error),
    }
}

fn destination_path(path: &Path, dest_dir: &Path) -> io::Result<PathBuf> {
    let metadata = std::fs::metadata(dest_dir)?;
    if !metadata.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "the destination is not a folder",
        ));
    }
    let name = path
        .file_name()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "the path has no file name"))?;
    let direct = dest_dir.join(name);
    if !direct.exists() {
        return Ok(direct);
    }
    let mut number = 2u32;
    loop {
        let candidate = numbered_path(dest_dir, name, number);
        if !candidate.exists() {
            return Ok(candidate);
        }
        number += 1;
    }
}

fn numbered_path(dir: &Path, file_name: &OsStr, number: u32) -> PathBuf {
    let name = Path::new(file_name);
    let mut numbered = OsString::new();
    match (name.file_stem(), name.extension()) {
        (Some(stem), Some(extension)) => {
            numbered.push(stem);
            numbered.push(format!(" ({number})."));
            numbered.push(extension);
        }
        _ => {
            numbered.push(file_name);
            numbered.push(format!(" ({number})"));
        }
    }
    dir.join(numbered)
}

/// Compresses `path` into a sibling `.zip` archive and returns the archive path.
pub fn compress_zip(path: &Path) -> io::Result<PathBuf> {
    let archive = unique_archive_path(path);
    let script = compress_archive_command(path, &archive);
    let status = Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-Command"])
        .arg(script)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW.0)
        .status()?;
    if !status.success() {
        return Err(io::Error::other("could not create the zip archive"));
    }
    Ok(archive)
}

fn unique_archive_path(path: &Path) -> PathBuf {
    let mut number = 1u32;
    loop {
        let candidate = archive_path(path, number);
        if !candidate.exists() {
            return candidate;
        }
        number += 1;
    }
}

fn archive_path(path: &Path, number: u32) -> PathBuf {
    let parent = path.parent().unwrap_or(Path::new(""));
    let stem = path.file_stem().unwrap_or(path.as_os_str());
    let mut name = OsString::from(stem);
    if number > 1 {
        name.push(format!(" ({number})"));
    }
    name.push(".zip");
    parent.join(name)
}

fn compress_archive_command(source: &Path, archive: &Path) -> String {
    let mut line = String::from("Compress-Archive -LiteralPath ");
    push_powershell_literal(&mut line, &source.to_string_lossy());
    line.push_str(" -DestinationPath ");
    push_powershell_literal(&mut line, &archive.to_string_lossy());
    line.push_str(" -Force");
    line
}

/// Shows a folder picker; returns `None` when cancelled.
pub fn pick_folder(title: &str) -> Option<PathBuf> {
    let _com = ComGuard::init().ok()?;
    let title = HSTRING::from(title);
    let mut display = [0u16; 260];
    let info = BROWSEINFOW {
        pszDisplayName: PWSTR(display.as_mut_ptr()),
        lpszTitle: PCWSTR::from_raw(title.as_ptr()),
        ulFlags: BIF_RETURNONLYFSDIRS | BIF_NEWDIALOGSTYLE,
        ..Default::default()
    };
    // SAFETY: info and its buffers stay alive for the duration of the dialog.
    let pidl = unsafe { SHBrowseForFolderW(&info) };
    if pidl.is_null() {
        return None;
    }
    let mut buffer = [0u16; 260];
    // SAFETY: pidl is valid and buffer holds the MAX_PATH output.
    let ok = unsafe { SHGetPathFromIDListW(pidl, &mut buffer) }.as_bool();
    // SAFETY: the PIDL came from SHBrowseForFolderW and is freed once here.
    unsafe { CoTaskMemFree(Some(pidl as *const c_void)) };
    if !ok {
        return None;
    }
    path_from_wide_nul(&buffer)
}

/// Shows an Open File dialog; `filter` holds `description\0pattern` pairs
/// separated by NULs, like Win32. Returns `None` when cancelled.
pub fn pick_open_file(title: &str, filter: &str) -> Option<PathBuf> {
    show_file_dialog(
        title,
        filter,
        None,
        OFN_EXPLORER | OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR,
        false,
    )
}

/// Shows a Save File dialog; `filter` holds `description\0pattern` pairs
/// separated by NULs, like Win32. Returns `None` when cancelled.
pub fn pick_save_file(title: &str, filter: &str, default_ext: &str) -> Option<PathBuf> {
    show_file_dialog(
        title,
        filter,
        Some(default_ext),
        OFN_EXPLORER | OFN_OVERWRITEPROMPT | OFN_NOCHANGEDIR,
        true,
    )
}

fn show_file_dialog(
    title: &str,
    filter: &str,
    default_ext: Option<&str>,
    flags: OPEN_FILENAME_FLAGS,
    save: bool,
) -> Option<PathBuf> {
    let _com = ComGuard::init().ok()?;
    let title = HSTRING::from(title);
    let filter = filter_wide(filter);
    let extension = default_ext
        .map(|ext| ext.strip_prefix('.').unwrap_or(ext))
        .filter(|ext| !ext.is_empty())
        .map(HSTRING::from);
    let mut buffer = vec![0u16; 32_768];
    let mut info = OPENFILENAMEW {
        lStructSize: size_of::<OPENFILENAMEW>() as u32,
        lpstrFilter: PCWSTR::from_raw(filter.as_ptr()),
        nFilterIndex: 1,
        lpstrFile: PWSTR(buffer.as_mut_ptr()),
        nMaxFile: buffer.len() as u32,
        lpstrTitle: PCWSTR::from_raw(title.as_ptr()),
        Flags: flags,
        lpstrDefExt: extension
            .as_ref()
            .map_or(PCWSTR::null(), |ext| PCWSTR::from_raw(ext.as_ptr())),
        ..Default::default()
    };
    // SAFETY: every pointer in info references a live buffer for the dialog.
    let chosen = unsafe {
        if save {
            GetSaveFileNameW(&mut info)
        } else {
            GetOpenFileNameW(&mut info)
        }
    };
    if !chosen.as_bool() {
        return None;
    }
    path_from_wide_nul(&buffer)
}

fn filter_wide(filter: &str) -> Vec<u16> {
    let mut wide: Vec<u16> = filter.encode_utf16().collect();
    while wide.last() == Some(&0) {
        wide.pop();
    }
    wide.push(0);
    wide.push(0);
    wide
}

fn path_from_wide_nul(buffer: &[u16]) -> Option<PathBuf> {
    let len = buffer
        .iter()
        .position(|&unit| unit == 0)
        .unwrap_or(buffer.len());
    if len == 0 {
        return None;
    }
    Some(PathBuf::from(OsString::from_wide(&buffer[..len])))
}

pub(crate) struct ComGuard {
    uninit: bool,
}

impl ComGuard {
    pub(crate) fn init() -> Result<Self, HRESULT> {
        // SAFETY: no pointer arguments; initializes COM for the calling thread.
        let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) };
        if hr == S_OK || hr == S_FALSE {
            Ok(Self { uninit: true })
        } else if hr == RPC_E_CHANGED_MODE {
            Ok(Self { uninit: false })
        } else {
            Err(hr)
        }
    }
}

impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.uninit {
            // SAFETY: balances a successful CoInitializeEx on this thread.
            unsafe { CoUninitialize() };
        }
    }
}

struct PidlGuard(*mut ITEMIDLIST);

impl Drop for PidlGuard {
    fn drop(&mut self) {
        // SAFETY: the guard owns this PIDL allocated by ILCreateFromPathW and frees it once.
        unsafe { ILFree(Some(self.0 as *const ITEMIDLIST)) };
    }
}

struct KeyGuard(HKEY);

impl Drop for KeyGuard {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: the guard owns this registry key handle and closes it once.
            let _ = unsafe { RegCloseKey(self.0) };
        }
    }
}

struct CoTaskPwstr(PWSTR);

impl Drop for CoTaskPwstr {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: the pointer is a shell allocation owned by this guard and freed once.
            unsafe { CoTaskMemFree(Some(self.0.as_ptr() as *const core::ffi::c_void)) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn archive_path_names_avoid_collisions() {
        let source = Path::new(r"C:\work\notes.txt");
        assert_eq!(archive_path(source, 1), Path::new(r"C:\work\notes.zip"));
        assert_eq!(archive_path(source, 2), Path::new(r"C:\work\notes (2).zip"));
    }

    #[test]
    fn compress_command_escapes_powershell_single_quotes() {
        let source = Path::new(r"C:\it's\a.txt");
        let archive = Path::new(r"C:\it's\a.zip");
        let command = compress_archive_command(source, archive);
        assert!(
            command.contains(r"-LiteralPath 'C:\it''s\a.txt'"),
            "{command}"
        );
        assert!(
            command.contains(r"-DestinationPath 'C:\it''s\a.zip'"),
            "{command}"
        );
    }

    #[test]
    fn numbered_path_inserts_before_extension() {
        let dir = Path::new(r"C:\work");
        assert_eq!(
            numbered_path(dir, OsStr::new("a.txt"), 2),
            Path::new(r"C:\work\a (2).txt")
        );
        assert_eq!(
            numbered_path(dir, OsStr::new("a.tar.gz"), 3),
            Path::new(r"C:\work\a.tar (3).gz")
        );
        assert_eq!(
            numbered_path(dir, OsStr::new("notes"), 2),
            Path::new(r"C:\work\notes (2)")
        );
    }

    #[test]
    fn filter_wide_is_double_nul_terminated() {
        let wide = filter_wide("Text files\0*.txt\0Images\0*.png");
        let expected: Vec<u16> = "Text files\0*.txt\0Images\0*.png\0\0"
            .encode_utf16()
            .collect();
        assert_eq!(wide, expected);
        assert_eq!(filter_wide("Text\0*.txt\0\0"), filter_wide("Text\0*.txt"));
    }

    #[test]
    fn data_dir_ends_in_snaplauncher() {
        if std::env::var_os("SNAPLAUNCHER_DATA_DIR").is_some_and(|value| !value.is_empty()) {
            return;
        }
        let dir = data_dir();
        if is_portable() {
            assert_eq!(dir.file_name().and_then(|name| name.to_str()), Some("data"));
        } else {
            assert_eq!(
                dir.file_name().and_then(|name| name.to_str()),
                Some("SnapLauncher")
            );
        }
    }

    #[test]
    fn resolve_data_dir_honors_override_portable_then_appdata() {
        let appdata = Path::new(r"C:\Users\me\AppData\Roaming");
        let exe_dir = Path::new(r"C:\Apps\SnapLauncher");
        assert_eq!(
            resolve_data_dir(
                Some(OsStr::new(r"D:\LauncherData")),
                Some(exe_dir),
                Some(appdata),
                true
            ),
            PathBuf::from(r"D:\LauncherData")
        );
        assert_eq!(
            resolve_data_dir(Some(OsStr::new("")), Some(exe_dir), Some(appdata), false),
            appdata.join("SnapLauncher")
        );
        assert_eq!(
            resolve_data_dir(None, Some(exe_dir), Some(appdata), false),
            appdata.join("SnapLauncher")
        );
        assert_eq!(
            resolve_data_dir(None, None, None, false),
            PathBuf::from("SnapLauncher")
        );
        // `--portable` keeps data beside the executable even without a marker.
        assert_eq!(
            resolve_data_dir(None, Some(exe_dir), Some(appdata), true),
            exe_dir.join("data")
        );
    }

    #[test]
    fn resolve_data_dir_uses_a_portable_exe_folder() {
        let dir =
            std::env::temp_dir().join(format!("snaplauncher-portable-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create temp folder");
        let appdata = Path::new(r"C:\Users\me\AppData\Roaming");
        assert_eq!(
            resolve_data_dir(None, Some(&dir), Some(appdata), false),
            appdata.join("SnapLauncher")
        );
        std::fs::write(dir.join("portable.txt"), b"").expect("write marker");
        assert_eq!(
            resolve_data_dir(None, Some(&dir), Some(appdata), false),
            dir.join("data")
        );
        std::fs::remove_file(dir.join("portable.txt")).expect("remove marker");
        std::fs::create_dir_all(dir.join("portable")).expect("create portable folder");
        assert_eq!(
            resolve_data_dir(
                Some(OsStr::new(r"D:\Override")),
                Some(&dir),
                Some(appdata),
                false
            ),
            PathBuf::from(r"D:\Override")
        );
        assert_eq!(
            resolve_data_dir(None, Some(&dir), Some(appdata), false),
            dir.join("data")
        );
        assert_eq!(
            resolve_data_dir(None, Some(&dir), Some(appdata), true),
            dir.join("data")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn temp_script(name: &str, body: &str) -> PathBuf {
        let path =
            std::env::temp_dir().join(format!("snaplauncher-test-{}-{name}", std::process::id()));
        std::fs::write(&path, body).expect("write temp script");
        path
    }

    #[test]
    fn running_script_reports_output_and_exit_code() {
        let path = temp_script(
            "exit3.bat",
            "@echo off\r\necho hello from script\r\nexit /b 3\r\n",
        );
        let script = RunningScript::start(&path, &[]).expect("start script");
        let output = script.wait();
        let _ = std::fs::remove_file(&path);
        assert!(
            output.text.contains("hello from script"),
            "{:?}",
            output.text
        );
        assert_eq!(output.code, Some(3));
    }

    #[test]
    fn powershell_script_keeps_unicode_and_quotes_of_its_argument() {
        // The BOM is what makes Windows PowerShell read the file as UTF-8.
        let path = temp_script(
            "it's.ps1",
            "\u{feff}param([string]$Text)\r\n\"$Text|é₹\"\r\nexit 3\r\n",
        );
        let text = "-é₹ 'a' ’b’ \"c\" $env:PATH; exit 9";
        let script = RunningScript::start(&path, &[text.to_owned()]).expect("start script");
        let output = script.wait();
        let _ = std::fs::remove_file(&path);
        assert_eq!(output.text.trim(), format!("{text}|é₹"));
        assert_eq!(output.code, Some(3));
    }

    #[test]
    fn batch_argument_cannot_start_a_second_command() {
        let path = temp_script("arg.bat", "@echo off\r\necho got %1\r\n");
        let script = RunningScript::start(&path, &["a & echo injected".to_owned()]);
        let output = script.expect("start script").wait();
        let _ = std::fs::remove_file(&path);
        assert_eq!(output.text.trim(), "got \"a & echo injected\"");
    }

    #[test]
    fn wait_returns_while_a_program_the_script_left_running_holds_the_pipes() {
        let path = temp_script(
            "leave.bat",
            "@echo off\r\necho done\r\nstart /b ping -n 8 127.0.0.1\r\n",
        );
        let script = RunningScript::start(&path, &[]).expect("start script");
        let started = Instant::now();
        let output = script.wait();
        let elapsed = started.elapsed();
        script.kill();
        let _ = std::fs::remove_file(&path);
        assert!(output.text.contains("done"), "{:?}", output.text);
        assert!(elapsed < Duration::from_secs(5), "wait took {elapsed:?}");
    }

    #[test]
    fn kill_ends_a_sleeping_script_promptly() {
        let path = temp_script("sleep.bat", "@echo off\r\nping -n 31 127.0.0.1 >nul\r\n");
        let script = RunningScript::start(&path, &[]).expect("start script");
        thread::sleep(Duration::from_millis(200));
        let started = std::time::Instant::now();
        script.kill();
        let _ = script.wait();
        let elapsed = started.elapsed();
        let _ = std::fs::remove_file(&path);
        assert!(elapsed < Duration::from_secs(5), "kill took {elapsed:?}");
    }
}
