use std::{cell::RefCell, collections::{HashMap, HashSet}, rc::Rc, sync::mpsc};

use snap_core::model::Glyph;
use snap_win::icon::Rgba;
use zgx::{
    image::ImageData,
    reactive::{Runtime, Signal},
    scene::Color,
    style::rgb,
    svg::SvgData,
};
use std::sync::Arc;

const ICON_SIZE: u32 = 32;

/// The one icon-loading worker and the UI-side result cache.
#[derive(Clone)]
pub struct IconCache {
    inner: Rc<RefCell<CacheInner>>,
    revision: Signal<u64>,
    tx: mpsc::Sender<String>,
}

#[derive(Default)]
struct CacheInner {
    loaded: HashMap<String, Option<Arc<ImageData>>>,
    requested: HashSet<String>,
}

impl IconCache {
    /// Start the shell-icon worker. `send` receives each finished load on the
    /// worker thread; the caller wakes the UI.
    pub fn new(runtime: &Runtime, send: impl Fn(String, Option<Rgba>) + Send + 'static) -> Self {
        let (tx, rx) = mpsc::channel::<String>();
        std::thread::spawn(move || {
            while let Ok(name) = rx.recv() {
                let rgba = snap_win::icon::load(&name, ICON_SIZE);
                send(name, rgba);
            }
        });
        Self {
            inner: Rc::new(RefCell::new(CacheInner::default())),
            revision: runtime.signal(0_u64),
            tx,
        }
    }

    /// Ask for `name` once; loaded and in-flight names are skipped.
    pub fn request(&self, name: &str) -> Result<(), String> {
        let fresh = {
            let mut inner = self.inner.borrow_mut();
            if inner.loaded.contains_key(name) || inner.requested.contains(name) {
                false
            } else {
                inner.requested.insert(name.to_owned());
                true
            }
        };
        if !fresh {
            return Ok(());
        }
        if self.tx.send(name.to_owned()).is_err() {
            self.inner.borrow_mut().requested.remove(name);
            return Err("icon worker stopped".into());
        }
        Ok(())
    }

    /// Store a worker result, including a missing icon, and repaint readers.
    pub fn store(&self, name: String, rgba: Option<Rgba>) {
        let image = rgba
            .filter(usable)
            .and_then(|rgba| {
                ImageData::new(rgba.size, rgba.size, rgba.pixels)
                    .ok()
                    .map(Arc::new)
            });
        {
            let mut inner = self.inner.borrow_mut();
            inner.requested.remove(&name);
            inner.loaded.insert(name, image);
        }
        let next = self.revision.with_untracked(|v| v.wrapping_add(1));
        self.revision.set(next);
    }

    /// The loaded image, if one has arrived; reads the cache revision so
    /// reactive views repaint when it changes.
    pub fn get(&self, name: &str) -> Option<Arc<ImageData>> {
        let _ = self.revision.get();
        self.inner.borrow().loaded.get(name).cloned().flatten()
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
    let mut pixels = rgba.pixels.chunks_exact(4);
    let Some(first) = pixels.next() else {
        return false;
    };
    pixels.any(|pixel| pixel != first)
}

/// A colour used only behind a glyph tile.
pub fn glyph_color(glyph: Glyph) -> Color {
    let value = match glyph {
        Glyph::Calculator => 0x2563eb,
        Glyph::Clipboard => 0x0284c7,
        Glyph::Command => 0x475569,
        Glyph::File => 0xd97706,
        Glyph::Folder => 0xca8a04,
        Glyph::Globe => 0x1d4ed8,
        Glyph::Image => 0xdb2777,
        Glyph::Link => 0x0891b2,
        Glyph::Lock => 0x64748b,
        Glyph::Power => 0xdc2626,
        Glyph::Quit => 0xb91c1c,
        Glyph::Search => 0x2563eb,
        Glyph::Settings => 0x475569,
        Glyph::Snippet => 0x7c3aed,
        Glyph::Terminal => 0x059669,
        Glyph::Trash => 0xdc2626,
        Glyph::Volume => 0x16a34a,
        Glyph::Window => 0x4f46e5,
    };
    rgb(value)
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
            .or_insert_with(|| SvgData::new(glyph_source(glyph).as_bytes()).ok().map(Arc::new))
            .clone()
    })
}

fn glyph_source(glyph: Glyph) -> &'static str {
    match glyph {
        Glyph::Calculator => r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#fff" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><rect x="4" y="2.5" width="16" height="19" rx="2"/><path d="M8 7h8M8 12h2M14 12h2M8 16h2M14 16h2M8 19h2"/></svg>"##,
        Glyph::Clipboard => r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#fff" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><rect x="5" y="4" width="14" height="17" rx="2"/><rect x="9" y="2.5" width="6" height="3" rx="1"/><path d="M9 10h6M9 14h6M9 18h4"/></svg>"##,
        Glyph::Command => r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#fff" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M9 9V6a2.5 2.5 0 1 0-2.5 2.5H9zm0 0h6m-6 0v6m6-6V6a2.5 2.5 0 1 1 2.5 2.5H15zm0 0v6m0 0v3a2.5 2.5 0 1 0 2.5-2.5H15zm0 0H9m0 0v3a2.5 2.5 0 1 1-2.5-2.5H9z"/></svg>"##,
        Glyph::File => r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#fff" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M6 2.5h8l4 4v15H6z"/><path d="M14 2.5v4h4"/></svg>"##,
        Glyph::Folder => r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#fff" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M3 6.5h7l2 2h9v11H3z"/></svg>"##,
        Glyph::Globe => r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#fff" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="9"/><path d="M3 12h18M12 3c3 3 3 15 0 18M12 3c-3 3-3 15 0 18"/></svg>"##,
        Glyph::Image => r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#fff" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><rect x="3" y="4" width="18" height="16" rx="2"/><circle cx="8.5" cy="9" r="1.5"/><path d="M4 17l5-5 4 4 2-2 5 5"/></svg>"##,
        Glyph::Link => r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#fff" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M10 14l4-4M8.5 11.5l-2 2a3.5 3.5 0 0 0 5 5l2-2M15.5 12.5l2-2a3.5 3.5 0 0 0-5-5l-2 2"/></svg>"##,
        Glyph::Lock => r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#fff" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><rect x="5" y="10" width="14" height="11" rx="2"/><path d="M8 10V7a4 4 0 0 1 8 0v3"/><path d="M12 14v3"/></svg>"##,
        Glyph::Power => r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#fff" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M12 3v9"/><path d="M6.5 6.5a8 8 0 1 0 11 0"/></svg>"##,
        Glyph::Quit => r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#fff" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M10 4H4v16h6M9 12h11M16 8l4 4-4 4"/></svg>"##,
        Glyph::Search => r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#fff" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><circle cx="10.5" cy="10.5" r="6.5"/><path d="M15.5 15.5L21 21"/></svg>"##,
        Glyph::Settings => r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#fff" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="3"/><path d="M12 2v3M12 19v3M4.9 4.9l2.1 2.1M17 17l2.1 2.1M2 12h3M19 12h3M4.9 19.1L7 17M17 7l2.1-2.1"/></svg>"##,
        Glyph::Snippet => r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#fff" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M8 4H6v16h2M16 4h2v16h-2M10 9h4M10 13h4M10 17h2"/></svg>"##,
        Glyph::Terminal => r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#fff" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><rect x="3" y="4" width="18" height="16" rx="2"/><path d="M7 9l3 3-3 3M13 15h4"/></svg>"##,
        Glyph::Trash => r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#fff" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M4 7h16M9 7V4h6v3M6 7l1 14h10l1-14M10 11v6M14 11v6"/></svg>"##,
        Glyph::Volume => r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#fff" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M4 9v6h4l5 4V5L8 9z"/><path d="M16 9a4 4 0 0 1 0 6M18.5 6.5a8 8 0 0 1 0 11"/></svg>"##,
        Glyph::Window => r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#fff" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><rect x="3" y="4" width="18" height="16" rx="2"/><path d="M3 8h18"/></svg>"##,
    }
}
