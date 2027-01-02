use std::{
    cell::RefCell,
    collections::{HashMap, VecDeque},
    sync::{Arc, mpsc},
};

use snap_core::model::{Effect, Glyph, SystemCommand};
use snap_win::icon::Rgba;
use zgx::{
    image::ImageData,
    reactive::{Runtime, Signal},
    svg::SvgData,
};

use crate::theme::Tone;

const ICON_SIZE: u32 = 32;

// 2 MiB of 32 x 32 RGBA pixels, plus images still held by mounted rows.
const MAX_CACHED: usize = 512;
type IconSignal = Signal<Option<Arc<ImageData>>>;

/// The one icon-loading worker and the UI-side result cache.
pub struct IconCache {
    runtime: Runtime,
    inner: RefCell<CacheInner>,
    tx: mpsc::Sender<Arc<str>>,
}

#[derive(Default)]
struct CacheInner {
    signals: HashMap<Arc<str>, IconSignal>,
    completed: VecDeque<Arc<str>>,
}

impl IconCache {
    /// Start the shell-icon worker. The callback wakes the UI on completion.
    pub fn new(runtime: &Runtime, send: impl Fn(Arc<str>, Option<Rgba>) + Send + 'static) -> Self {
        let (tx, rx) = mpsc::channel::<Arc<str>>();
        std::thread::spawn(move || {
            let loader = snap_win::icon::Loader::default();
            while let Ok(name) = rx.recv() {
                let rgba = loader.load(&name, ICON_SIZE);
                send(name, rgba);
            }
        });
        Self {
            runtime: runtime.clone(),
            inner: RefCell::default(),
            tx,
        }
    }

    /// Duplicate requests share the same signal, including while loading.
    pub fn request(&self, name: Arc<str>) -> Result<IconSignal, &'static str> {
        let mut inner = self.inner.borrow_mut();
        if let Some(signal) = inner.signals.get(&name) {
            return Ok(signal.clone());
        }
        self.tx
            .send(name.clone())
            .map_err(|_| "icon worker stopped")?;
        let signal = self.runtime.signal(None);
        inner.signals.insert(name, signal.clone());
        Ok(signal)
    }

    pub fn store(&self, name: Arc<str>, rgba: Option<Rgba>) {
        let signal = {
            let mut inner = self.inner.borrow_mut();
            if inner.completed.len() == MAX_CACHED
                && let Some(old) = inner.completed.pop_front()
            {
                inner.signals.remove(&old);
            }
            let signal = inner.signals[&name].clone();
            inner.completed.push_back(name);
            signal
        };
        // Release the cache borrow before notifying subscribers. Misses
        // already show the fallback and need no second paint.
        if let Some(rgba) = rgba.filter(usable)
            && let Ok(image) = ImageData::new(rgba.size, rgba.size, rgba.pixels)
        {
            signal.mutate(|value| {
                *value = Some(Arc::new(image));
                true
            });
        }
    }
}

/// A uniform or empty icon carries no picture (some shells hand back a solid
/// black HICON); leaving it unset lets the row keep its glyph tile instead.
fn usable(rgba: &Rgba) -> bool {
    let Some(expected) = (rgba.size as usize)
        .checked_mul(rgba.size as usize)
        .and_then(|pixels| pixels.checked_mul(4))
    else {
        return false;
    };
    if rgba.size == 0 || rgba.pixels.len() != expected {
        return false;
    }
    let (pixels, _) = rgba.pixels.as_chunks::<4>();
    let Some((first, rest)) = pixels.split_first() else {
        return false;
    };
    rest.iter().any(|pixel| pixel != first)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeated_requests_coalesce_and_a_mounted_icon_survives_eviction() {
        let (tx, rx) = mpsc::channel();
        let cache = IconCache {
            runtime: Runtime::new(),
            inner: RefCell::default(),
            tx,
        };
        let visible = cache.request("icon".into()).unwrap();
        let duplicate = cache.request("icon".into()).unwrap();
        let key = rx.try_recv().unwrap();
        assert!(rx.try_recv().is_err());
        let mut pixels = vec![0; 16];
        pixels[3] = 255;
        cache.store(key, Some(Rgba { size: 2, pixels }));
        assert!(duplicate.get().is_some());
        for i in 0..MAX_CACHED {
            let _ = cache.request(i.to_string().into()).unwrap();
            cache.store(rx.try_recv().unwrap(), None);
        }
        assert!(visible.get().is_some());
        let _ = cache.request("icon".into()).unwrap();
        assert_eq!(&*rx.try_recv().unwrap(), "icon");
    }
}

/// A glyph tile's colours.
pub fn glyph_tone(glyph: Glyph) -> Tone {
    match glyph {
        Glyph::Calculator | Glyph::Clipboard | Glyph::Globe | Glyph::History | Glyph::Link => {
            Tone::Blue
        }
        Glyph::Image | Glyph::Process | Glyph::Window => Tone::Lavender,
        Glyph::Snippet | Glyph::Terminal => Tone::Green,
        Glyph::Emoji | Glyph::File | Glyph::Folder | Glyph::Search => Tone::Peach,
        Glyph::Command
        | Glyph::Lock
        | Glyph::Power
        | Glyph::Quit
        | Glyph::Settings
        | Glyph::Trash
        | Glyph::Volume => Tone::Neutral,
    }
}

/// The parsed SVG for a glyph, cached on the UI thread.
pub fn glyph_svg(glyph: Glyph) -> Option<Arc<SvgData>> {
    thread_local! {
        static CACHE: RefCell<HashMap<Glyph, Option<Arc<SvgData>>>> = RefCell::new(HashMap::new());
    }
    CACHE.with(|cache| {
        let mut cache = cache.borrow_mut();
        cache
            .entry(glyph)
            .or_insert_with(|| {
                SvgData::new(glyph_source(glyph).as_bytes())
                    .ok()
                    .map(|svg| Arc::new(svg.current_color()))
            })
            .clone()
    })
}

fn glyph_source(glyph: Glyph) -> &'static str {
    match glyph {
        Glyph::Calculator => {
            r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#fff" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><rect x="4" y="2.5" width="16" height="19" rx="2"/><path d="M8 7h8M8 12h2M14 12h2M8 16h2M14 16h2M8 19h2"/></svg>"##
        }
        Glyph::Clipboard => {
            r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#fff" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><rect x="5" y="4" width="14" height="17" rx="2"/><rect x="9" y="2.5" width="6" height="3" rx="1"/><path d="M9 10h6M9 14h6M9 18h4"/></svg>"##
        }
        Glyph::Emoji => {
            r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#fff" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="9"/><circle cx="9" cy="10" r="1" fill="#fff" stroke="none"/><circle cx="15" cy="10" r="1" fill="#fff" stroke="none"/><path d="M8 14.5a5 5 0 0 0 8 0"/></svg>"##
        }
        Glyph::Command => {
            r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#fff" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M9 9V6a2.5 2.5 0 1 0-2.5 2.5H9zm0 0h6m-6 0v6m6-6V6a2.5 2.5 0 1 1 2.5 2.5H15zm0 0v6m0 0v3a2.5 2.5 0 1 0 2.5-2.5H15zm0 0H9m0 0v3a2.5 2.5 0 1 1-2.5-2.5H9z"/></svg>"##
        }
        Glyph::File => {
            r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#fff" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M6 2.5h8l4 4v15H6z"/><path d="M14 2.5v4h4"/></svg>"##
        }
        Glyph::Folder => {
            r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#fff" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M3 6.5h7l2 2h9v11H3z"/></svg>"##
        }
        Glyph::Globe => {
            r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#fff" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="9"/><path d="M3 12h18M12 3c3 3 3 15 0 18M12 3c-3 3-3 15 0 18"/></svg>"##
        }
        Glyph::Image => {
            r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#fff" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><rect x="3" y="4" width="18" height="16" rx="2"/><circle cx="8.5" cy="9" r="1.5"/><path d="M4 17l5-5 4 4 2-2 5 5"/></svg>"##
        }
        Glyph::Link => {
            r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#fff" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M10 14l4-4M8.5 11.5l-2 2a3.5 3.5 0 0 0 5 5l2-2M15.5 12.5l2-2a3.5 3.5 0 0 0-5-5l-2 2"/></svg>"##
        }
        Glyph::Lock => {
            r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#fff" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><rect x="5" y="10" width="14" height="11" rx="2"/><path d="M8 10V7a4 4 0 0 1 8 0v3"/><path d="M12 14v3"/></svg>"##
        }
        Glyph::Power => {
            r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#fff" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M12 3v9"/><path d="M6.5 6.5a8 8 0 1 0 11 0"/></svg>"##
        }
        Glyph::Process => {
            r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#fff" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><rect x="6" y="6" width="12" height="12" rx="2"/><path d="M9 2.5v3.5M15 2.5v3.5M9 18v3.5M15 18v3.5M2.5 9H6M2.5 15H6M18 9h3.5M18 15h3.5"/></svg>"##
        }
        Glyph::History => {
            r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#fff" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M3.5 12a8.5 8.5 0 1 0 2.6-6.1L3.5 8.5"/><path d="M3.5 4v4.5H8"/><path d="M12 7.5V12l3 2"/></svg>"##
        }
        Glyph::Quit => {
            r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#fff" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M10 4H4v16h6M9 12h11M16 8l4 4-4 4"/></svg>"##
        }
        Glyph::Search => {
            r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#fff" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><circle cx="10.5" cy="10.5" r="6.5"/><path d="M15.5 15.5L21 21"/></svg>"##
        }
        Glyph::Settings => {
            r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#fff" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="3"/><path d="M12 2v3M12 19v3M4.9 4.9l2.1 2.1M17 17l2.1 2.1M2 12h3M19 12h3M4.9 19.1L7 17M17 7l2.1-2.1"/></svg>"##
        }
        Glyph::Snippet => {
            r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#fff" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M8 4H6v16h2M16 4h2v16h-2M10 9h4M10 13h4M10 17h2"/></svg>"##
        }
        Glyph::Terminal => {
            r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#fff" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><rect x="3" y="4" width="18" height="16" rx="2"/><path d="M7 9l3 3-3 3M13 15h4"/></svg>"##
        }
        Glyph::Trash => {
            r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#fff" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M4 7h16M9 7V4h6v3M6 7l1 14h10l1-14M10 11v6M14 11v6"/></svg>"##
        }
        Glyph::Volume => {
            r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#fff" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M4 9v6h4l5 4V5L8 9z"/><path d="M16 9a4 4 0 0 1 0 6M18.5 6.5a8 8 0 0 1 0 11"/></svg>"##
        }
        Glyph::Window => {
            r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#fff" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><rect x="3" y="4" width="18" height="16" rx="2"/><path d="M3 8h18"/></svg>"##
        }
    }
}

/// A line icon of the launcher's own controls.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Mark {
    Alert,
    Back,
    Close,
    Copy,
    Enter,
    Erase,
    Focus,
    Folder,
    Globe,
    Open,
    Paste,
    Pin,
    Power,
    Reload,
    Run,
    Search,
    Settings,
    Shield,
    Trash,
    Unpin,
    Link,
    Windows,
}

/// An action's icon. `title` tells Unpin from Pin, which share an effect.
pub fn effect_mark(effect: &Effect, title: &str) -> Mark {
    match effect {
        Effect::Open(_) | Effect::Push(_) | Effect::Place(_) | Effect::OpenWith(_) => Mark::Open,
        Effect::OpenAsAdmin(_) => Mark::Shield,
        Effect::Reveal(_)
        | Effect::MovePathsTo(_)
        | Effect::CopyPathsTo(_)
        | Effect::CompressPaths(_)
        | Effect::OpenPluginsFolder => Mark::Folder,
        Effect::OpenUrl(_) => Mark::Globe,
        Effect::Copy(_) | Effect::CopyImage(_) | Effect::CopyPaths(_) | Effect::EditClip(_) => {
            Mark::Copy
        }
        Effect::Paste(_) | Effect::PasteImage(_) | Effect::PasteFiles(_) => Mark::Paste,
        Effect::RunScript(_) | Effect::InstallUpdate { .. } => Mark::Run,
        Effect::System(SystemCommand::EmptyRecycleBin)
        | Effect::DeleteClip(_)
        | Effect::RecyclePath(_) => Mark::Trash,
        Effect::System(_) | Effect::Quit | Effect::EndTask(_) | Effect::EndProcess(_) => {
            Mark::Power
        }
        Effect::FocusWindow(_) => Mark::Focus,
        Effect::CloseWindow(_) | Effect::MinimizeWindow(_) => Mark::Close,
        Effect::ToggleAlwaysOnTop(_) => Mark::Pin,
        Effect::ToggleFullScreen(_) | Effect::MoveWindowToDisplay(_, _) => Mark::Windows,
        Effect::RestoreClips => Mark::Reload,
        Effect::TogglePinned { .. } | Effect::TogglePinClip(_) if title.contains("Unpin") => {
            Mark::Unpin
        }
        Effect::TogglePinned { .. } | Effect::TogglePinClip(_) => Mark::Pin,
        Effect::ClearClips => Mark::Erase,
        Effect::ExportBackup | Effect::ImportBackup => Mark::Settings,
        Effect::ResetSettings => Mark::Reload,
        Effect::OpenSettings | Effect::EditConfig | Effect::SetHotkey { .. } => Mark::Settings,
        Effect::Reload | Effect::SyncNow => Mark::Reload,
        Effect::StartTimer { .. }
        | Effect::CancelTimer(_)
        | Effect::Screenshot(_)
        | Effect::OcrClipboard
        | Effect::AnnotateClipboard
        | Effect::GeneratePassword(_)
        | Effect::InstallPlugin
        | Effect::UpdatePlugins
        | Effect::Rollback => Mark::Run,
        Effect::AddNote | Effect::DeleteNote(_) => Mark::Copy,
        Effect::PickColor => Mark::Settings,
        Effect::SaveWindowLayout
        | Effect::RestoreWindowLayout(_)
        | Effect::DeleteWindowLayout(_)
        | Effect::ConnectWifi(_) => Mark::Windows,
        Effect::RunMacro(_) => Mark::Run,
    }
}

/// The parsed SVG for a mark in the text colour, cached on the UI thread.
pub fn mark_svg(mark: Mark) -> Option<Arc<SvgData>> {
    thread_local! {
        static CACHE: RefCell<HashMap<Mark, Option<Arc<SvgData>>>> = RefCell::new(HashMap::new());
    }
    CACHE.with(|cache| {
        cache
            .borrow_mut()
            .entry(mark)
            .or_insert_with(|| {
                let source = format!(
                    r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#fff" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">{}</svg>"##,
                    mark_geometry(mark)
                );
                SvgData::new(source.into_bytes()).ok().map(|svg| Arc::new(svg.current_color()))
            })
            .clone()
    })
}

fn mark_geometry(mark: Mark) -> &'static str {
    match mark {
        Mark::Alert => r#"<path d="M12 3.5L2.5 20h19z"/><path d="M12 10v4M12 17h.01"/>"#,
        Mark::Back => r#"<path d="M15 18l-6-6 6-6"/>"#,
        Mark::Close => r#"<path d="M18 6L6 18M6 6l12 12"/>"#,
        Mark::Copy => {
            r#"<rect x="8" y="8" width="13" height="13" rx="2"/><path d="M4 16a2 2 0 0 1-1-2V5a2 2 0 0 1 2-2h9a2 2 0 0 1 2 1"/>"#
        }
        Mark::Enter => r#"<path d="M20 5v6a4 4 0 0 1-4 4H4M9 10l-5 5 5 5"/>"#,
        Mark::Erase => {
            r#"<path d="M7 21l-4.3-4.3a1.5 1.5 0 0 1 0-2.1L13.6 3.7a1.5 1.5 0 0 1 2.1 0l5.6 5.6a1.5 1.5 0 0 1 0 2.1L12 21M22 21H7M8.5 8.8l7.7 7.7"/>"#
        }
        Mark::Focus => {
            r#"<path d="M4 8V6a2 2 0 0 1 2-2h2M16 4h2a2 2 0 0 1 2 2v2M20 16v2a2 2 0 0 1-2 2h-2M8 20H6a2 2 0 0 1-2-2v-2"/><circle cx="12" cy="12" r="3"/>"#
        }
        Mark::Folder => {
            r#"<path d="M6 14l1.5-3h13.8l-1.8 7.3a2 2 0 0 1-2 1.7H4a2 2 0 0 1-2-2V6a2 2 0 0 1 2-2h4l2.5 3H18a2 2 0 0 1 2 2v2"/>"#
        }
        Mark::Globe => {
            r#"<circle cx="12" cy="12" r="9"/><path d="M3 12h18M12 3c3 3 3 15 0 18M12 3c-3 3-3 15 0 18"/>"#
        }
        Mark::Open => {
            r#"<rect x="3" y="4" width="18" height="16" rx="2"/><path d="M3 9h18M7 4v5"/>"#
        }
        Mark::Paste => {
            r#"<path d="M9 5H7a2 2 0 0 0-2 2v12a2 2 0 0 0 2 2h10a2 2 0 0 0 2-2M15 5h2a2 2 0 0 1 2 2v3"/><rect x="9" y="3" width="6" height="4" rx="1"/><path d="M11 14.5h10M18 11.5l3 3-3 3"/>"#
        }
        Mark::Pin => r#"<path d="M12 17v5M9 4v6.5L6 14v3h12v-3l-3-3.5V4M7.5 3.5h9"/>"#,
        Mark::Power => r#"<path d="M12 3v9M6.5 6.5a8 8 0 1 0 11 0"/>"#,
        Mark::Reload => {
            r#"<path d="M20 11a8 8 0 0 0-14.3-4L3 9.5M3 4v5.500h5.500M4 13a8 8 0 0 0 14.3 4l2.700-2.500M21 20v-5.500h-5.500"/>"#
        }
        Mark::Run => r#"<path d="M7 4l12 8-12 8z"/>"#,
        Mark::Search => r#"<circle cx="11" cy="11" r="7.500"/><path d="M21 21l-4.600-4.600"/>"#,
        Mark::Settings => {
            r#"<path d="M4 7h9M19 7h1M4 17h1M11 17h9"/><circle cx="16" cy="7" r="3"/><circle cx="8" cy="17" r="3"/>"#
        }
        Mark::Shield => {
            r#"<path d="M12 3l7.500 2.500V12c0 4.500-3 7.500-7.500 9-4.500-1.500-7.500-4.500-7.500-9V5.500z"/>"#
        }
        Mark::Trash => r#"<path d="M4 7h16M9 7V4h6v3M6 7l1 14h10l1-14M10 11v6M14 11v6"/>"#,
        Mark::Link => {
            r#"<path d="M10 14a4 4 0 0 0 6 .4l3-3a4 4 0 0 0-5.700-5.700l-1 1M14 10a4 4 0 0 0-6-.4l-3 3a4 4 0 0 0 5.700 5.700l1-1"/>"#
        }
        Mark::Windows => r#"<path d="M4 4h7v7H4zM13 4h7v7h-7zM4 13h7v7H4zM13 13h7v7h-7z"/>"#,
        Mark::Unpin => {
            r#"<path d="M12 17v5M9 9v1.500L6 14v3h11M15 10V4M9.500 3.500h7M18 14l-1.500-1.700M3 3l18 18"/>"#
        }
    }
}

/// A square of faint light and dark specks, to repeat over the glass.
pub fn grain_image() -> Option<Arc<ImageData>> {
    thread_local! {
        static GRAIN: Option<Arc<ImageData>> = {
            let mut seed = 0x9e37_79b9u32;
            let mut pixels = Vec::with_capacity((GRAIN_SIZE * GRAIN_SIZE * 4) as usize);
            for _ in 0..GRAIN_SIZE * GRAIN_SIZE {
                // xorshift: any noise without a visible pattern does.
                seed ^= seed << 13;
                seed ^= seed >> 17;
                seed ^= seed << 5;
                let shade = if seed & 1 == 0 { 0 } else { 255 };
                pixels.extend([shade, shade, shade, (seed >> 8) as u8 % 20]);
            }
            ImageData::new(GRAIN_SIZE, GRAIN_SIZE, pixels).ok().map(Arc::new)
        };
    }
    GRAIN.with(Clone::clone)
}

pub const GRAIN_SIZE: u32 = 128;

/// A soft light in the bottom corners of a panel `width` across, in the text colour.
pub fn glow_svg(width: f32) -> Option<Arc<SvgData>> {
    let height = CORNERS_HEIGHT;
    let source = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {width} {height}"><defs><radialGradient id="g"><stop offset="0" stop-color="#fff" stop-opacity=".24"/><stop offset="1" stop-color="#fff" stop-opacity="0"/></radialGradient></defs><g fill="url(#g)"><ellipse cx="0" cy="{height}" rx="300" ry="{height}"/><ellipse cx="{width}" cy="{height}" rx="300" ry="{height}"/></g></svg>"##
    );
    SvgData::new(source.into_bytes())
        .ok()
        .map(|svg| Arc::new(svg.current_color()))
}

/// Halftone dots in the bottom corners of a panel `width` across, in the text
/// colour: strongest in the corners, gone toward the middle, and thinner where
/// rows put their icons and labels.
pub fn dots_svg(width: f32) -> Option<Arc<SvgData>> {
    use std::fmt::Write;
    const STEP: usize = 6;
    const REACH: (f32, f32) = (260., 140.);
    const BAYER: [[f32; 4]; 4] = [
        [0., 8., 2., 10.],
        [12., 4., 14., 6.],
        [3., 11., 1., 9.],
        [15., 7., 13., 5.],
    ];
    let height = CORNERS_HEIGHT;
    // Faint, middling and bright dots: one path each, not one node a dot.
    let mut paths = [String::new(), String::new(), String::new()];
    for (row, y) in (3..height as usize).step_by(STEP).enumerate() {
        for (column, x) in (2..width as usize).step_by(STEP).enumerate() {
            let (fx, fy) = (x as f32, y as f32);
            let from_edge = fx.min(width - fx);
            let strength = 1. - (from_edge / REACH.0).hypot((height - fy) / REACH.1);
            if strength <= 0. || strength < BAYER[row % 4][column % 4] / 16. * 0.75 {
                continue;
            }
            let content = (12. ..48.).contains(&fx) || (width - 88. ..width - 10.).contains(&fx);
            if content && fy < height - 46. {
                continue;
            }
            let path = if strength > 0.62 {
                2
            } else if strength > 0.32 {
                1
            } else {
                0
            };
            let _ = write!(paths[path], "M{x} {y}h2v2h-2z");
        }
    }
    let [faint, middling, bright] = paths;
    let source = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {width} {height}"><g fill="#fff"><path d="{faint}" opacity=".1"/><path d="{middling}" opacity=".18"/><path d="{bright}" opacity=".32"/></g></svg>"##
    );
    SvgData::new(source.into_bytes())
        .ok()
        .map(|svg| Arc::new(svg.current_color()))
}

pub const CORNERS_HEIGHT: f32 = 170.;
