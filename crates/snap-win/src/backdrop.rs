//! Blurred glass behind the launcher, in rounded panes of any place and size.
//!
//! Windows' own window blur fills a window's whole rectangle, whatever its
//! region. A window of our own right under the launcher shows the blur in
//! panes instead, and leaves the desktop between them untouched.
use core::ffi::c_void;
use std::io;
use windows::System::DispatcherQueueController;
use windows::UI::Composition::Desktop::DesktopWindowTarget;
use windows::UI::Composition::{
    CompositionBrush, CompositionEffectBrush, Compositor, ContainerVisual,
};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Dwm::{DWMWA_USE_HOSTBACKDROPBRUSH, DwmSetWindowAttribute};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::WinRT::Composition::ICompositorDesktopInterop;
use windows::Win32::System::WinRT::{
    CreateDispatcherQueueController, DQTAT_COM_NONE, DQTYPE_THREAD_CURRENT, DispatcherQueueOptions,
};
use windows::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetWindowRect, IsWindowVisible, RegisterClassW,
    SET_WINDOW_POS_FLAGS, SWP_HIDEWINDOW, SWP_NOACTIVATE, SWP_SHOWWINDOW, SetWindowPos, WINDOWPOS,
    WM_WINDOWPOSCHANGED, WNDCLASSW, WS_EX_NOACTIVATE, WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::{BOOL, Interface, PCWSTR, w};
use windows_numerics::{Vector2, Vector3};

use crate::frost;

const CLASS: PCWSTR = w!("SnapLauncherBackdrop");
const SUBCLASS_ID: usize = 2;

/// A pane, in physical pixels from the launcher's top left corner.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pane {
    /// Left edge relative to the launcher.
    pub x: f32,
    /// Top edge relative to the launcher.
    pub y: f32,
    /// Horizontal extent in pixels.
    pub width: f32,
    /// Vertical extent in pixels.
    pub height: f32,
}

/// Follows the launcher, under it, until dropped. For the launcher's thread.
pub struct Backdrop {
    launcher: HWND,
    window: OwnWindow,
    compositor: Compositor,
    brush: CompositionBrush,
    /// `brush` again. `None` where Windows refused the effect: its own
    /// lighter blur shows then.
    frosted: Option<CompositionEffectBrush>,
    root: ContainerVisual,
    // Both keep what the window shows alive.
    _target: DesktopWindowTarget,
    _queue: Option<DispatcherQueueController>,
}

struct OwnWindow(HWND);

impl Drop for OwnWindow {
    fn drop(&mut self) {
        // SAFETY: created by this thread and destroyed once.
        let _ = unsafe { DestroyWindow(self.0) };
    }
}

impl Backdrop {
    pub fn behind(launcher: isize) -> io::Result<Self> {
        Ok(Self::create(HWND(launcher as *mut c_void))?)
    }

    fn create(launcher: HWND) -> windows::core::Result<Self> {
        let queue = dispatcher_queue()?;
        let window = OwnWindow(create_window()?);
        let on = BOOL::from(true);
        // SAFETY: our own window; the attribute is a BOOL of the size given.
        unsafe {
            DwmSetWindowAttribute(
                window.0,
                DWMWA_USE_HOSTBACKDROPBRUSH,
                (&raw const on).cast(),
                size_of::<BOOL>() as u32,
            )
        }?;
        let compositor = Compositor::new()?;
        let interop: ICompositorDesktopInterop = compositor.cast()?;
        // SAFETY: our own live window, which has no other composition target.
        let target = unsafe { interop.CreateDesktopWindowTarget(window.0, false) }?;
        let root = compositor.CreateContainerVisual()?;
        target.SetRoot(&root)?;
        let behind: CompositionBrush = compositor.CreateHostBackdropBrush()?.cast()?;
        let frosted = frost::brush(&compositor, &behind).ok();
        let brush = match &frosted {
            Some(frosted) => frosted.cast()?,
            None => behind,
        };
        // SAFETY: this thread owns the launcher; the procedure is 'static and
        // the window it is handed outlives it (`Drop` removes it first).
        unsafe { SetWindowSubclass(launcher, Some(follow), SUBCLASS_ID, window.0.0 as usize) }
            .ok()?;
        Ok(Self {
            launcher,
            window,
            compositor,
            brush,
            frosted,
            root,
            _target: target,
            _queue: queue,
        })
    }

    pub fn hwnd(&self) -> HWND {
        self.window.0
    }

    /// Blurs what is behind by `sigma` physical pixels, on top of Windows' own blur.
    pub fn frost(&self, sigma: f32) {
        if let Some(frosted) = &self.frosted {
            let _ = frost::set_blur(frosted, sigma);
        }
    }

    /// Shows the blur in `panes` alone, their corners rounded by `radius`.
    pub fn shape(&self, panes: &[Pane], radius: f32) -> io::Result<()> {
        Ok(self.set_panes(panes, radius)?)
    }

    fn set_panes(&self, panes: &[Pane], radius: f32) -> windows::core::Result<()> {
        let children = self.root.Children()?;
        children.RemoveAll()?;
        for pane in panes {
            let size = Vector2 {
                X: pane.width,
                Y: pane.height,
            };
            let outline = self.compositor.CreateRoundedRectangleGeometry()?;
            outline.SetSize(size)?;
            outline.SetCornerRadius(Vector2 {
                X: radius,
                Y: radius,
            })?;
            let visual = self.compositor.CreateSpriteVisual()?;
            visual.SetOffset(Vector3 {
                X: pane.x,
                Y: pane.y,
                Z: 0.,
            })?;
            visual.SetSize(size)?;
            visual.SetBrush(&self.brush)?;
            visual.SetClip(&self.compositor.CreateGeometricClipWithGeometry(&outline)?)?;
            children.InsertAtTop(&visual)?;
        }
        place_under(self.launcher, self.window.0);
        Ok(())
    }
}

impl Drop for Backdrop {
    fn drop(&mut self) {
        // SAFETY: undoes this value's own SetWindowSubclass, on its thread.
        let _ = unsafe { RemoveWindowSubclass(self.launcher, Some(follow), SUBCLASS_ID) };
    }
}

/// Composition needs a dispatcher queue on its thread; `None` where it has one.
fn dispatcher_queue() -> windows::core::Result<Option<DispatcherQueueController>> {
    if windows::System::DispatcherQueue::GetForCurrentThread().is_ok() {
        return Ok(None);
    }
    let options = DispatcherQueueOptions {
        dwSize: size_of::<DispatcherQueueOptions>() as u32,
        threadType: DQTYPE_THREAD_CURRENT,
        apartmentType: DQTAT_COM_NONE,
    };
    // SAFETY: options is initialised and sized.
    unsafe { CreateDispatcherQueueController(options) }.map(Some)
}

fn create_window() -> windows::core::Result<HWND> {
    // SAFETY: this executable's own module.
    let module = unsafe { GetModuleHandleW(None) }?;
    let class = WNDCLASSW {
        lpfnWndProc: Some(window_proc),
        hInstance: module.into(),
        lpszClassName: CLASS,
        ..Default::default()
    };
    // SAFETY: class is initialised. A class registered before keeps serving,
    // and a real failure shows in CreateWindowExW.
    unsafe { RegisterClassW(&class) };
    // SAFETY: the class is registered; no parent, menu or creation data.
    unsafe {
        CreateWindowExW(
            WS_EX_NOREDIRECTIONBITMAP | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
            CLASS,
            None,
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(module.into()),
            None,
        )
    }
}

unsafe extern "system" fn window_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    // SAFETY: passes the original message on.
    unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
}

/// The launcher's place, order and visibility, taken over as each changes.
unsafe extern "system" fn follow(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _id: usize,
    backdrop: usize,
) -> LRESULT {
    if message == WM_WINDOWPOSCHANGED {
        // SAFETY: for WM_WINDOWPOSCHANGED lparam points to a WINDOWPOS.
        let change = unsafe { &*(lparam.0 as *const WINDOWPOS) };
        debug_assert_eq!(change.hwnd, hwnd);
        place_under(hwnd, HWND(backdrop as *mut c_void));
    }
    // SAFETY: passes the original message on down the subclass chain.
    unsafe { DefSubclassProc(hwnd, message, wparam, lparam) }
}

fn place_under(launcher: HWND, backdrop: HWND) {
    let mut rect = windows::Win32::Foundation::RECT::default();
    // SAFETY: rect is a valid out-pointer; a window that is gone just fails.
    if unsafe { GetWindowRect(launcher, &mut rect) }.is_err() {
        return;
    }
    // SAFETY: only reads the window's state.
    let shown: SET_WINDOW_POS_FLAGS = if unsafe { IsWindowVisible(launcher) }.as_bool() {
        SWP_SHOWWINDOW
    } else {
        SWP_HIDEWINDOW
    };
    // SAFETY: both windows are this thread's; inserted right after (under) the launcher.
    let _ = unsafe {
        SetWindowPos(
            backdrop,
            Some(launcher),
            rect.left,
            rect.top,
            rect.right - rect.left,
            rect.bottom - rect.top,
            shown | SWP_NOACTIVATE,
        )
    };
}
