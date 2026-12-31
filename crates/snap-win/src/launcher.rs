//! The launcher's own window: always there, and out of sight between uses.
//!
//! Showing a hidden window costs Windows some 11 ms. This one is shown once
//! and then cloaked, a window like any other but for being composed: uncloaked,
//! it is on screen with the next frame, with what was drawn into it before.
use crate::backdrop::{Backdrop, Pane};
use crate::window::{self, focus};
use core::ffi::c_void;
use std::{cell::Cell, io};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DWMNCRENDERINGPOLICY, DWMNCRP_DISABLED, DWMWA_CLOAK, DWMWA_NCRENDERING_POLICY,
    DwmSetWindowAttribute,
};
use windows::Win32::UI::Input::KeyboardAndMouse::EnableWindow;
use windows::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::{
    GWL_EXSTYLE, GetForegroundWindow, GetShellWindow, GetWindowLongPtrW, GetWindowRect,
    IsWindowVisible, STYLESTRUCT, SWP_NOACTIVATE, SWP_NOZORDER, SWP_SHOWWINDOW,
    SetForegroundWindow, SetWindowLongPtrW, SetWindowPos, WINDOWPOS, WM_STYLECHANGING,
    WM_WINDOWPOSCHANGED, WS_EX_APPWINDOW, WS_EX_TOOLWINDOW,
};
use windows::core::BOOL;

const SUBCLASS_ID: usize = 1;

/// Out of sight until `show`. For the window's own thread.
pub struct Launcher {
    state: Box<State>,
}

struct State {
    hwnd: HWND,
    /// Whether it should be on screen. Until Windows has shown the window
    /// for the first time, `subclass` sees to it as that happens.
    wanted: Cell<bool>,
    /// The blur under it, where Windows has it.
    backdrop: Option<Backdrop>,
}

impl Launcher {
    /// Takes over `hwnd`, this thread's window, not shown yet.
    pub fn new(hwnd: isize) -> io::Result<Self> {
        let hwnd = HWND(hwnd as *mut c_void);
        // Without the frame, caption button and shadow Windows would show
        // through and around its glass.
        set_attribute(hwnd, DWMWA_NCRENDERING_POLICY.0, &DWMNCRP_DISABLED);
        let state = Box::new(State {
            hwnd,
            wanted: Cell::new(false),
            backdrop: Backdrop::behind(hwnd.0 as isize).ok(),
        });
        state.cloak(true);
        state.disable();
        // SAFETY: this thread owns the window; the state outlives the
        // subclass, which `Drop` removes first.
        unsafe {
            SetWindowSubclass(
                hwnd,
                Some(subclass),
                SUBCLASS_ID,
                &raw const *state as usize,
            )
            .ok()?;
            // winit writes its own extended style on every change, so the bits
            // are put right as each write happens: this one runs it once.
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, GetWindowLongPtrW(hwnd, GWL_EXSTYLE));
        }
        Ok(Self { state })
    }

    /// Puts it on screen at (x, y, width, height), in front and with the keyboard.
    pub fn show(&self, place: (i32, i32, i32, i32)) {
        self.state.wanted.set(true);
        self.state.place(place);
        // SAFETY: only reads the window's state.
        if unsafe { IsWindowVisible(self.state.hwnd) }.as_bool() {
            self.state.reveal();
        }
    }

    /// Takes it off screen and gives the keyboard to `next`, if it had it.
    pub fn hide(&self, next: Option<isize>) {
        self.state.wanted.set(false);
        // SAFETY: GetForegroundWindow has no preconditions.
        let had_keyboard = unsafe { GetForegroundWindow() } == self.state.hwnd;
        self.state.cloak(true);
        if had_keyboard {
            let next = next
                .filter(|&hwnd| window::is_usable(hwnd))
                .or_else(|| window::list().first().map(|window| window.hwnd));
            if next.is_none_or(|hwnd| focus(hwnd).is_err()) {
                // SAFETY: the desktop's window, or null, which it refuses.
                let _ = unsafe { SetForegroundWindow(GetShellWindow()) };
            }
        }
        self.state.disable();
    }

    /// Blurs what is behind the panes by `sigma` physical pixels.
    pub fn frost(&self, sigma: f32) {
        if let Some(backdrop) = &self.state.backdrop {
            backdrop.frost(sigma);
        }
    }

    /// Shows the blur in `panes` alone. False where there is none.
    pub fn shape(&self, panes: &[Pane], radius: f32) -> bool {
        self.state
            .backdrop
            .as_ref()
            .is_some_and(|backdrop| backdrop.shape(panes, radius).is_ok())
    }
}

impl Drop for Launcher {
    fn drop(&mut self) {
        // SAFETY: undoes this value's own SetWindowSubclass, on its thread.
        let _ = unsafe { RemoveWindowSubclass(self.state.hwnd, Some(subclass), SUBCLASS_ID) };
    }
}

impl State {
    fn cloak(&self, on: bool) {
        let value = BOOL::from(on);
        // Remove the content first on dismissal. On reveal, put the glass
        // back before the content so we never expose text without its backing.
        if on {
            set_attribute(self.hwnd, DWMWA_CLOAK.0, &value);
        }
        if let Some(backdrop) = &self.backdrop {
            set_attribute(backdrop.hwnd(), DWMWA_CLOAK.0, &value);
        }
        if !on {
            set_attribute(self.hwnd, DWMWA_CLOAK.0, &value);
        }
    }

    /// Cloaked it could still be handed the keyboard, as when the window in
    /// front closes. Disabled, Windows passes over it.
    fn disable(&self) {
        // SAFETY: this thread's own window.
        let _ = unsafe { EnableWindow(self.hwnd, false) };
    }

    fn reveal(&self) {
        // SAFETY: this thread's own window.
        let _ = unsafe { EnableWindow(self.hwnd, true) };
        self.cloak(false);
        // Not winit's `focus_window`: that types an Alt first, which makes the
        // window in front the last to get input, and so the one Windows lets
        // keep the foreground. Refused, a click still gives it the keyboard.
        let _ = focus(self.hwnd.0 as isize);
    }

    fn place(&self, (x, y, width, height): (i32, i32, i32, i32)) {
        // On a display of another scale, winit first sizes it for that scale.
        for _ in 0..2 {
            let mut now = RECT::default();
            // SAFETY: now is a valid out-pointer.
            let read = unsafe { GetWindowRect(self.hwnd, &mut now) };
            let there = (
                now.left,
                now.top,
                now.right - now.left,
                now.bottom - now.top,
            );
            if read.is_err() || there == (x, y, width, height) {
                return;
            }
            // SAFETY: this thread's own window.
            let _ = unsafe {
                SetWindowPos(
                    self.hwnd,
                    None,
                    x,
                    y,
                    width,
                    height,
                    SWP_NOACTIVATE | SWP_NOZORDER,
                )
            };
        }
    }
}

fn set_attribute<T>(hwnd: HWND, attribute: i32, value: &T) {
    // SAFETY: value is live and of the size given. Refused, the look is
    // Windows' own.
    let _ = unsafe {
        DwmSetWindowAttribute(
            hwnd,
            windows::Win32::Graphics::Dwm::DWMWINDOWATTRIBUTE(attribute),
            (&raw const *value).cast(),
            size_of::<T>() as u32,
        )
    };
}

unsafe extern "system" fn subclass(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _id: usize,
    state: usize,
) -> LRESULT {
    if message == WM_STYLECHANGING && wparam.0 as i32 == GWL_EXSTYLE.0 {
        // Out of the taskbar and Alt+Tab.
        // SAFETY: for WM_STYLECHANGING lparam points to a STYLESTRUCT to amend.
        let styles = unsafe { &mut *(lparam.0 as *mut STYLESTRUCT) };
        styles.styleNew = (styles.styleNew | WS_EX_TOOLWINDOW.0) & !WS_EX_APPWINDOW.0;
    }
    // SAFETY: passes the original message on down the subclass chain.
    let result = unsafe { DefSubclassProc(hwnd, message, wparam, lparam) };
    if message == WM_WINDOWPOSCHANGED {
        // SAFETY: for WM_WINDOWPOSCHANGED lparam points to a WINDOWPOS.
        let change = unsafe { &*(lparam.0 as *const WINDOWPOS) };
        // SAFETY: the `Launcher` that set this subclass keeps its state alive.
        let state = unsafe { &*(state as *const State) };
        if change.flags.contains(SWP_SHOWWINDOW) && state.wanted.get() {
            state.reveal();
        }
    }
    result
}

const _: () = assert!(size_of::<DWMNCRENDERINGPOLICY>() == 4);
