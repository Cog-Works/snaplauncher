//! The settings window. Every change applies and is saved as it is made.
use std::{cell::RefCell, collections::HashMap, path::PathBuf, rc::Rc};

use snap_core::{
    config::{
        Accent, AccessibilityConfig, Appearance, Background, DisplayChoice, ItemHotkey,
        ThemeChoice, ThemeSchedule, UpdateChannel, UpdatePolicy,
    },
    model::Glyph,
};
use snap_win::{host::is_hotkey, shell, window};
use zgx::{
    canvas::GradientStop,
    compose::{
        NodeHandle, View, button, column, div, row, scroll, slider, text, text_input, text_signal,
    },
    input::{EventContext, EventPhase, InputEvent, Key, Modifiers},
    reactive::Signal,
    scene::Color,
    semantics::{Live, Role},
    style::{Styled, Styles, rgb},
    theme::{ColorToken, ThemeKind, Themes, tok},
};
use zgx_desktop::{Titlebar, WindowContext, WindowFactory, WindowHandle, WindowOptions};

use crate::{
    app::App,
    i18n::{t, t_args},
    icons::Mark,
    library::{self, Editing, Entry, Library},
    theme,
    ui::{CLEAR, corners, glyph_tile, grain, key_cap, mark, rail, rule, veil},
};

pub const TITLE: &str = "SnapLauncher Settings";
const WIDTH: f32 = 620.;
pub(crate) const EDGE: f32 = 24.;

pub fn open(windows: &WindowFactory, app: Rc<App>) -> WindowHandle {
    let options = WindowOptions {
        title: TITLE.into(),
        width: f64::from(WIDTH),
        height: 720.,
        resizable: false,
        titlebar: Titlebar::Inset,
        ..Default::default()
    };
    windows.open(options, move |cx| build(cx, app))
}

/// Which shortcut row is waiting for keys.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Recording {
    Main,
    Item(String),
}

/// What the window shows. Its signals are its own: each window has a runtime.
pub(crate) struct Settings {
    pub(crate) app: Rc<App>,
    themes: Rc<Themes>,
    appearance: Signal<Appearance>,
    accessibility: Signal<AccessibilityConfig>,
    transparency: Signal<f32>,
    frost: Signal<f32>,
    accent_hex: Signal<String>,
    dots_hex: Signal<String>,
    background_hex: Signal<String>,
    font: Signal<Option<String>>,
    font_scale: Signal<f32>,
    schedule_light: Signal<String>,
    schedule_dark: Signal<String>,
    hotkey: Signal<String>,
    hotkey_ok: Signal<bool>,
    hotkeys: Signal<Vec<ItemHotkey>>,
    recording: Signal<Option<Recording>>,
    language: Signal<String>,
    window_size: Signal<(f32, f32)>,
    window_display: Signal<DisplayChoice>,
    login: Signal<bool>,
    clipboard: Signal<bool>,
    images: Signal<bool>,
    clipboard_files: Signal<bool>,
    clear_after: Signal<u64>,
    clips: Signal<usize>,
    sync_folder: Signal<Option<PathBuf>>,
    sync_settings: Signal<bool>,
    sync_clipboard: Signal<bool>,
    sync_frecency: Signal<bool>,
    sync_encrypted: Signal<bool>,
    sync_passphrase: Signal<String>,
    backup_rotation: Signal<u8>,
    updates: Signal<bool>,
    currency: Signal<bool>,
    update_channel: Signal<UpdateChannel>,
    update_policy: Signal<UpdatePolicy>,
    rollback: Signal<Option<String>>,
    pub(crate) library: Signal<Library>,
    pub(crate) editing: Signal<Option<Editing>>,
    pub(crate) entry_name: Signal<String>,
    pub(crate) entry_detail: Signal<String>,
    pub(crate) deleting: Signal<Option<Entry>>,
    /// How far the window is scrolled.
    offset: Signal<f32>,
    /// The items' recorders, by item id. One assigned from the launcher wasn't
    /// clicked, and only a focused one hears the keys.
    recorders: RefCell<HashMap<String, NodeHandle>>,
    /// The unsaved row added by a shortcut assignment from the launcher.
    pending: RefCell<Option<String>>,
    error: Signal<Option<String>>,
    notice: Signal<Option<String>>,
    resetting: Signal<bool>,
}

fn build(cx: &mut WindowContext, app: Rc<App>) {
    let runtime = cx.ui.runtime.clone();
    let hotkey_ok = !app.hotkey_failed();
    let rollback = app.rollback_available();
    let engine = app.engine.borrow();
    let config = &engine.sources.config;
    let appearance = runtime.signal(config.appearance.clone());
    let accessibility = runtime.signal(config.accessibility);
    let accent_hex = runtime.signal(hex_text(Some(config.appearance.accent)));
    let dots_hex = runtime.signal(hex_text(config.appearance.dots_color));
    let background_hex = runtime.signal(hex_text(config.appearance.background_color));
    let font = runtime.signal(config.appearance.font.clone());
    let font_scale = runtime.signal(config.appearance.font_scale);
    let schedule = config.appearance.schedule.clone().unwrap_or_default();
    // The preview has a wallpaper of its own to show through.
    let see_through = runtime.signal(true);
    let look = theme::install(
        &runtime,
        cx.ui.theme(),
        see_through,
        appearance.clone(),
        accessibility.clone(),
        cx.tasks.clone(),
    );
    let settings = Rc::new(Settings {
        app: app.clone(),
        themes: cx.ui.theme().clone(),
        transparency: runtime.signal(f32::from(config.appearance.transparency)),
        frost: runtime.signal(f32::from(config.appearance.frost)),
        accent_hex,
        dots_hex,
        background_hex,
        font,
        font_scale,
        schedule_light: runtime.signal(schedule.light_at),
        schedule_dark: runtime.signal(schedule.dark_at),
        appearance,
        accessibility,
        hotkey: runtime.signal(config.hotkey.clone()),
        hotkey_ok: runtime.signal(hotkey_ok),
        hotkeys: runtime.signal(config.hotkeys.clone()),
        recording: runtime.signal(None),
        language: runtime.signal(config.language.clone()),
        window_size: runtime.signal((config.window.width, config.window.height)),
        window_display: runtime.signal(config.window.display),
        login: runtime.signal(config.launch_at_login),
        clipboard: runtime.signal(config.clipboard.enabled),
        images: runtime.signal(config.clipboard.images),
        clipboard_files: runtime.signal(config.clipboard.files),
        clear_after: runtime.signal(config.clipboard.clear_after_seconds),
        clips: runtime.signal(config.clipboard.max_items),
        sync_folder: runtime.signal(config.sync.folder.clone()),
        sync_settings: runtime.signal(config.sync.settings),
        sync_clipboard: runtime.signal(config.sync.clipboard),
        sync_frecency: runtime.signal(config.sync.frecency),
        sync_encrypted: runtime.signal(config.sync.encrypted),
        sync_passphrase: runtime.signal(config.sync.passphrase.clone().unwrap_or_default()),
        backup_rotation: runtime.signal(config.backup_rotation),
        updates: runtime.signal(config.online.updates),
        currency: runtime.signal(config.online.currency),
        update_channel: runtime.signal(config.online.channel),
        update_policy: runtime.signal(config.online.update_policy),
        rollback: runtime.signal(rollback),
        library: runtime.signal(Library::from_config(config)),
        editing: runtime.signal(None),
        entry_name: runtime.signal(String::new()),
        entry_detail: runtime.signal(String::new()),
        deleting: runtime.signal(None),
        offset: runtime.signal(0.),
        recorders: RefCell::new(HashMap::new()),
        pending: RefCell::new(None),
        error: runtime.signal(None),
        notice: runtime.signal(None),
        resetting: runtime.signal(false),
    });

    drop(engine);

    let slide = settings.clone();
    let slide = runtime.effect(move || {
        let transparency = slide.transparency.get().round() as u8;
        let frost = slide.frost.get().round() as u8;
        if slide
            .appearance
            .with_untracked(|a| (a.transparency, a.frost))
            != (transparency, frost)
        {
            slide.restyle(|a| {
                a.transparency = transparency;
                a.frost = frost;
            });
        }
    });
    let field = settings.clone();
    let accent_field = runtime.effect(move || {
        let text = field.accent_hex.get();
        if let Some(accent) = Accent::from_hex(&text)
            && field.appearance.with_untracked(|a| a.accent) != accent
        {
            field.restyle(|a| a.accent = accent);
        }
    });
    let field = settings.clone();
    let dots_field = runtime.effect(move || {
        let text = field.dots_hex.get();
        if let Some(accent) = Accent::from_hex(&text)
            && field.appearance.with_untracked(|a| a.dots_color) != Some(accent)
        {
            field.restyle(|a| a.dots_color = Some(accent));
        }
    });
    let field = settings.clone();
    let background_field = runtime.effect(move || {
        let text = field.background_hex.get();
        if let Some(accent) = Accent::from_hex(&text)
            && field.appearance.with_untracked(|a| a.background_color) != Some(accent)
        {
            field.restyle(|a| a.background_color = Some(accent));
        }
    });
    let field = settings.clone();
    let light_field = runtime.effect(move || {
        let text = field.schedule_light.get();
        let text = text.trim().to_owned();
        if valid_time(&text)
            && let Some(schedule) = field.appearance.with_untracked(|a| a.schedule.clone())
            && schedule.light_at != text
        {
            field.save_appearance(|a| {
                if let Some(schedule) = a.schedule.as_mut() {
                    schedule.light_at = text;
                }
            });
        }
    });
    let field = settings.clone();
    let dark_field = runtime.effect(move || {
        let text = field.schedule_dark.get();
        let text = text.trim().to_owned();
        if valid_time(&text)
            && let Some(schedule) = field.appearance.with_untracked(|a| a.schedule.clone())
            && schedule.dark_at != text
        {
            field.save_appearance(|a| {
                if let Some(schedule) = a.schedule.as_mut() {
                    schedule.dark_at = text;
                }
            });
        }
    });
    let field = settings.clone();
    let passphrase_field = runtime.effect(move || {
        let text = field.sync_passphrase.get();
        let stored = (!text.is_empty()).then(|| text.clone());
        if field.app.config().sync.passphrase == stored {
            return;
        }
        let changed = field.app.change_config(|config| {
            config.sync.passphrase = stored;
            Ok(())
        });
        field.accept(changed);
    });
    // Left for another app's window, it no longer records: the hotkey works again.
    let left = settings.clone();
    settings
        .app
        .on_left(Some(Box::new(move || left.stop_recording())));
    let assigned = settings.clone();
    settings
        .app
        .on_hotkey_assigned(Some(Rc::new(move |id: &str, title: &str| {
            assigned.adopt_pending(id.to_owned(), title.to_owned());
        })));
    // Opened from the launcher as it gives the keyboard back, Windows would
    // leave it behind the window that got it.
    let ready = cx.window_info.ready.clone();
    let assigning = settings.clone();
    let front = runtime.effect(move || {
        if ready.get()
            && let Some(hwnd) = window::own(TITLE)
        {
            // Refused, its taskbar button blinks.
            let _ = window::focus(hwnd);
            // Only in front does it get to record.
            if let Some((id, title)) = assigning.app.take_pending_hotkey() {
                assigning.adopt_pending(id, title);
            }
        }
    });
    let closing = settings.clone();
    cx.on_closed(move || {
        closing.app.on_left(None);
        closing.app.on_hotkey_assigned(None);
        closing.stop_recording();
        drop((
            look,
            slide,
            accent_field,
            dots_field,
            background_field,
            light_field,
            dark_field,
            passphrase_field,
            front,
        ));
    });
    cx.render(root(settings));
}

impl Settings {
    fn restyle(&self, change: impl FnOnce(&mut Appearance)) {
        let mut appearance = self.appearance.with_untracked(|a| a.clone());
        change(&mut appearance);
        self.appearance.set(appearance.clone());
        self.app.change_appearance(appearance);
    }

    /// Saves appearance changes that apply at once, such as the font or the
    /// light and dark schedule.
    fn save_appearance(&self, change: impl FnOnce(&mut Appearance)) {
        let mut appearance = self.appearance.with_untracked(|a| a.clone());
        change(&mut appearance);
        let changed = self.app.change_config(|config| {
            config.appearance = appearance.clone();
            Ok(())
        });
        if self.accept(changed) {
            self.appearance.set(appearance);
        } else {
            self.appearance.set(self.app.config().appearance);
        }
    }

    fn refresh_hotkey_ok(&self) {
        self.hotkey_ok.set(!self.app.hotkey_failed());
    }

    /// Updates every control from the config in use, after an import or reset.
    fn refresh_from_config(&self) {
        let config = self.app.config();
        let appearance = config.appearance;
        self.appearance.set(appearance.clone());
        self.transparency.set(f32::from(appearance.transparency));
        self.frost.set(f32::from(appearance.frost));
        self.accent_hex.set(hex_text(Some(appearance.accent)));
        self.dots_hex.set(hex_text(appearance.dots_color));
        self.background_hex
            .set(hex_text(appearance.background_color));
        self.font.set(appearance.font);
        self.font_scale.set(appearance.font_scale);
        self.accessibility.set(config.accessibility);
        let schedule = appearance.schedule.unwrap_or_default();
        self.schedule_light.set(schedule.light_at);
        self.schedule_dark.set(schedule.dark_at);
        self.hotkey.set(config.hotkey.clone());
        self.hotkey_ok.set(!self.app.hotkey_failed());
        self.hotkeys.set(config.hotkeys.clone());
        *self.pending.borrow_mut() = None;
        self.language.set(config.language.clone());
        self.window_size
            .set((config.window.width, config.window.height));
        self.window_display.set(config.window.display);
        self.login.set(config.launch_at_login);
        self.clipboard.set(config.clipboard.enabled);
        self.images.set(config.clipboard.images);
        self.clipboard_files.set(config.clipboard.files);
        self.clear_after.set(config.clipboard.clear_after_seconds);
        self.clips.set(config.clipboard.max_items);
        self.sync_folder.set(config.sync.folder.clone());
        self.sync_settings.set(config.sync.settings);
        self.sync_clipboard.set(config.sync.clipboard);
        self.sync_frecency.set(config.sync.frecency);
        self.sync_encrypted.set(config.sync.encrypted);
        self.sync_passphrase
            .set(config.sync.passphrase.clone().unwrap_or_default());
        self.backup_rotation.set(config.backup_rotation);
        self.updates.set(config.online.updates);
        self.currency.set(config.online.currency);
        self.update_channel.set(config.online.channel);
        self.update_policy.set(config.online.update_policy);
        self.rollback.set(self.app.rollback_available());
        self.editing.set(None);
        self.entry_name.set(String::new());
        self.entry_detail.set(String::new());
        self.deleting.set(None);
        library::refresh_library(self);
        self.resetting.set(false);
    }

    /// Shows why `result` failed, or that nothing is wrong. Whether it held.
    pub(crate) fn accept(&self, result: Result<(), String>) -> bool {
        let held = result.is_ok();
        self.error.set(result.err());
        if held {
            self.notice.set(None);
        }
        self.resetting.set(false);
        held
    }

    /// Shows a message on success, or the reason in the error bar.
    fn accept_result(&self, result: Result<String, String>) {
        self.resetting.set(false);
        match result {
            Ok(message) => {
                self.error.set(None);
                self.notice.set(Some(message));
            }
            Err(reason) => {
                self.notice.set(None);
                self.error.set(Some(reason));
            }
        }
    }

    fn start_recording(&self, target: Recording) {
        if self.recording.with_untracked(|current| current.is_some()) {
            self.stop_recording();
        }
        self.error.set(None);
        self.app.pause_hotkey();
        self.recording.set(Some(target));
    }

    fn stop_recording(&self) {
        let Some(current) = self.recording.with_untracked(Clone::clone) else {
            return;
        };
        self.recording.set(None);
        if let Recording::Item(id) = current {
            self.discard_pending(&id);
        }
        let resumed = self.app.resume_hotkey();
        self.accept(resumed);
        self.refresh_hotkey_ok();
    }

    /// Shows the item assignment from the launcher as a new row recording.
    fn adopt_pending(&self, id: String, title: String) {
        if self.recording.with_untracked(|current| current.is_some()) {
            self.stop_recording();
        }
        let exists = self
            .hotkeys
            .with_untracked(|entries| entries.iter().any(|entry| entry.id == id));
        if !exists {
            let mut entries = self.hotkeys.with_untracked(Clone::clone);
            entries.push(ItemHotkey {
                hotkey: String::new(),
                id: id.clone(),
                title,
            });
            self.hotkeys.set(entries);
            *self.pending.borrow_mut() = Some(id.clone());
        }
        self.error.set(None);
        self.app.pause_hotkey();
        self.recording.set(Some(Recording::Item(id.clone())));
        // A new row's recorder takes the focus as it mounts.
        if let Some(recorder) = self.recorders.borrow().get(&id)
            && recorder.is_mounted()
        {
            recorder.focus();
        }
        // Its row is at the top, wherever the window was scrolled to.
        self.offset.set(0.);
    }

    fn discard_pending(&self, id: &str) {
        let pending = self.pending.borrow().clone();
        if pending.as_deref() != Some(id) {
            return;
        }
        *self.pending.borrow_mut() = None;
        let mut entries = self.hotkeys.with_untracked(Clone::clone);
        entries.retain(|entry| entry.id != id);
        self.hotkeys.set(entries);
    }

    fn refresh_hotkeys(&self) {
        self.hotkeys.set(self.app.config().hotkeys);
    }

    fn remove_item_hotkey(&self, id: &str) {
        let was_recording = self.recording.with_untracked(
            |current| matches!(current, Some(Recording::Item(target)) if target == id),
        );
        if was_recording {
            self.recording.set(None);
        }
        let pending = self.pending.borrow().clone();
        if pending.as_deref() == Some(id) {
            self.discard_pending(id);
            let _ = self.accept(self.app.resume_hotkey());
            self.refresh_hotkey_ok();
            return;
        }
        let changed = self.app.change_config(|config| {
            config.hotkeys.retain(|entry| entry.id != id);
            Ok(())
        });
        if self.accept(changed) {
            self.refresh_hotkeys();
            if was_recording {
                let _ = self.accept(self.app.resume_main_hotkey());
            }
        } else if was_recording {
            let _ = self.app.resume_hotkey();
        }
        self.refresh_hotkey_ok();
    }

    fn record(&self, cx: &mut EventContext) {
        if cx.phase == EventPhase::Capture {
            return;
        }
        let Some(target) = self.recording.with_untracked(Clone::clone) else {
            return;
        };
        let InputEvent::KeyDown { key, modifiers, .. } = &cx.event else {
            return;
        };
        let cancel = *key == Key::Escape && *modifiers == Modifiers::default();
        let shortcut = (!cancel).then(|| hotkey_text(key, *modifiers));
        cx.prevent_default();
        cx.stop_propagation();
        let Some(shortcut) = shortcut else {
            self.stop_recording();
            return;
        };
        let hotkey = match shortcut {
            Ok(hotkey) => hotkey,
            Err(reason) => {
                self.error.set(Some(t(reason)));
                return;
            }
        };
        let config = self.app.config();
        let current = match &target {
            Recording::Main => config.hotkey.clone(),
            Recording::Item(id) => self
                .hotkeys
                .with_untracked(|entries| {
                    entries
                        .iter()
                        .find(|entry| &entry.id == id)
                        .map(|entry| entry.hotkey.clone())
                })
                .unwrap_or_default(),
        };
        if !current.is_empty() && current == hotkey {
            self.recording.set(None);
            if let Recording::Item(id) = &target {
                self.discard_pending(id);
            }
            let _ = self.accept(self.app.resume_hotkey());
            self.refresh_hotkey_ok();
            return;
        }
        let skip = match &target {
            Recording::Main => None,
            Recording::Item(id) => Some(id.as_str()),
        };
        if let Some(title) = config.hotkey_conflict(&hotkey, skip) {
            self.error.set(Some(t_args(
                "{hotkey} already opens {title}.",
                &[("hotkey", &hotkey), ("title", title)],
            )));
            return;
        }
        match target {
            Recording::Main => {
                self.recording.set(None);
                let chosen = self.app.change_config(|config| {
                    config.hotkey = hotkey.clone();
                    Ok(())
                });
                if self.accept(chosen) {
                    self.hotkey.set(hotkey);
                    let _ = self.accept(self.app.resume_hotkey());
                } else {
                    let _ = self.app.resume_hotkey();
                }
                self.refresh_hotkey_ok();
            }
            Recording::Item(id) => {
                let title = self
                    .hotkeys
                    .with_untracked(|entries| {
                        entries
                            .iter()
                            .find(|entry| entry.id == id)
                            .map(|entry| entry.title.clone())
                    })
                    .unwrap_or_default();
                self.recording.set(None);
                let saved_id = id.clone();
                let saved_title = title;
                let saved_hotkey = hotkey;
                let chosen = self.app.change_config(move |config| {
                    if let Some(entry) =
                        config.hotkeys.iter_mut().find(|entry| entry.id == saved_id)
                    {
                        entry.hotkey = saved_hotkey;
                        entry.title = saved_title;
                    } else {
                        config.hotkeys.push(ItemHotkey {
                            hotkey: saved_hotkey,
                            id: saved_id,
                            title: saved_title,
                        });
                    }
                    Ok(())
                });
                if self.accept(chosen) {
                    *self.pending.borrow_mut() = None;
                    self.refresh_hotkeys();
                    let _ = self.accept(self.app.resume_main_hotkey());
                } else {
                    self.discard_pending(&id);
                    let _ = self.app.resume_hotkey();
                }
                self.refresh_hotkey_ok();
            }
        }
    }
}

/// `key` with `modifiers` as config.json has it, or why it can't be a hotkey.
fn hotkey_text(key: &Key, modifiers: Modifiers) -> Result<String, &'static str> {
    let name = match key {
        Key::Tab => "Tab".to_owned(),
        Key::Enter => "Enter".to_owned(),
        Key::Space => "Space".to_owned(),
        Key::Escape => "Escape".to_owned(),
        Key::Delete => "Delete".to_owned(),
        Key::Insert => "Insert".to_owned(),
        Key::ArrowLeft => "Left".to_owned(),
        Key::ArrowRight => "Right".to_owned(),
        Key::ArrowUp => "Up".to_owned(),
        Key::ArrowDown => "Down".to_owned(),
        Key::Home => "Home".to_owned(),
        Key::End => "End".to_owned(),
        Key::PageUp => "PageUp".to_owned(),
        Key::PageDown => "PageDown".to_owned(),
        Key::Function(number) => format!("F{number}"),
        Key::Character(character) if character == " " => "Space".to_owned(),
        Key::Character(character) => character.to_uppercase(),
        _ => return Err("That key can't be part of a shortcut. Try another."),
    };
    let held = [
        (modifiers.control, "Ctrl"),
        (modifiers.alt, "Alt"),
        (modifiers.shift, "Shift"),
        (modifiers.meta, "Win"),
    ];
    let strong = modifiers.control || modifiers.alt || modifiers.meta;
    if !strong && !matches!(key, Key::Function(_)) {
        return Err("Hold Ctrl, Alt or Win too, so the shortcut doesn't get in the way of typing.");
    }
    let mut hotkey = String::new();
    for (_, modifier) in held.into_iter().filter(|(held, _)| *held) {
        hotkey.push_str(modifier);
        hotkey.push('+');
    }
    hotkey.push_str(&name);
    if is_hotkey(&hotkey) {
        Ok(hotkey)
    } else {
        Err("That key can't be part of a shortcut. Try another.")
    }
}

/// A hotkey's keys, as config.json has it: "Ctrl++" is Ctrl and the plus key.
fn hotkey_keys(hotkey: &str) -> Vec<String> {
    let (body, plus) = match hotkey.strip_suffix("++") {
        Some(body) => (body, true),
        None => (hotkey, false),
    };
    let keys = body.split('+').map(|key| key.trim().to_owned());
    keys.chain(plus.then(|| "+".to_owned())).collect()
}

fn root(settings: Rc<Settings>) -> View {
    let error = settings.clone();
    let notice = settings.clone();
    let record = settings.clone();
    column()
        .w_full()
        .h_full()
        .bg(tok::BACKGROUND)
        .text_color(tok::TEXT_PRIMARY)
        .text_size(theme::text_size(14.))
        .child(
            row()
                .w_full()
                .h(52.)
                .px(EDGE)
                .items_center()
                .shrink_0()
                .window_drag()
                .child(
                    text(t("Settings"))
                        .text_size(theme::text_size(17.))
                        .font_weight(600)
                        .letter_spacing(-0.3),
                ),
        )
        .child(
            div()
                .relative()
                .w_full()
                .grow()
                .min_h(0.)
                .child(rule().absolute().left(0.).top(0.))
                .child(
                    scroll(settings.offset.clone())
                        .w_full()
                        .h_full()
                        .scrollbar_style(rail())
                        .child(
                            column()
                                .w_full()
                                .px(EDGE)
                                .pt(16.)
                                .pb(EDGE)
                                .gap(EDGE)
                                .child(shortcuts_section(settings.clone()))
                                .child(appearance_section(settings.clone()))
                                .child(accessibility_section(settings.clone()))
                                .child(library::section(settings.clone()))
                                .child(general_section(settings.clone()))
                                .child(sync_section(settings.clone()))
                                .child(online_section(settings)),
                        ),
                )
                .child(veil()),
        )
        .child_when(
            move || notice.notice.get(),
            |message, _| notice_bar(message),
        )
        .child_when(move || error.error.get(), |reason, _| error_bar(reason))
        .on_event(move |cx| record.record(cx))
}

fn notice_bar(message: String) -> View {
    column()
        .role(Role::Status)
        .live(Live::Polite)
        .w_full()
        .shrink_0()
        .bg(tok::SURFACE_BASE)
        .child(rule())
        .child(
            row()
                .w_full()
                .px(EDGE)
                .py(14.)
                .text_color(tok::TEXT_SECONDARY)
                .child(
                    text(message)
                        .grow()
                        .flex_basis(0.)
                        .min_w(0.)
                        .text_wrap(true)
                        .text_size(theme::text_size(13.))
                        .line_height(18.)
                        .font_weight(500),
                ),
        )
}

fn error_bar(reason: String) -> View {
    column()
        .role(Role::Status)
        .live(Live::Assertive)
        .w_full()
        .shrink_0()
        .bg(tok::SURFACE_BASE)
        .child(rule())
        .child(
            row()
                .w_full()
                .px(EDGE)
                .py(14.)
                .gap(12.)
                .items_center()
                .text_color(tok::DANGER)
                .child(mark(Mark::Alert, 16.))
                .child(
                    text(reason)
                        .grow()
                        .flex_basis(0.)
                        .min_w(0.)
                        .text_wrap(true)
                        .text_size(theme::text_size(13.))
                        .line_height(18.)
                        .font_weight(500),
                ),
        )
}

pub(crate) fn section(title: &str, rows: Vec<View>) -> View {
    let mut card = column()
        .w_full()
        .rounded(12.)
        .border(1.)
        .border_color(tok::BORDER_SUBTLE)
        .bg(tok::SURFACE_BASE)
        .overflow_hidden();
    for (index, row) in rows.into_iter().enumerate() {
        if index > 0 {
            card = card.child(rule());
        }
        card = card.child(row);
    }
    column()
        .w_full()
        .gap(8.)
        .child(
            text(t(title))
                .heading(2)
                .text_size(theme::text_size(14.))
                .font_weight(600),
        )
        .child(card)
}

/// A setting: what it is, what it does if that isn't plain, and its control.
pub(crate) fn setting(label: &str, hint: &str, control: View) -> View {
    let hint = (!hint.is_empty()).then(|| hint_text(text(t(hint))));
    setting_row(&t(label), hint, control)
}

/// Like [`setting`], with a hint that follows what it reads.
fn setting_live(label: &str, mut hint: impl FnMut() -> String + 'static, control: View) -> View {
    setting_row(
        &t(label),
        Some(hint_text(text_signal(move || t(&hint())))),
        control,
    )
}

pub(crate) fn hint_text(view: View) -> View {
    view.w_full()
        .text_wrap(true)
        .text_size(theme::text_size(12.))
        .line_height(17.)
        .text_color(tok::TEXT_SECONDARY)
}

pub(crate) fn setting_row(label: &str, hint: Option<View>, control: View) -> View {
    let mut words = column()
        .grow()
        .flex_basis(0.)
        .min_w(0.)
        .gap(2.)
        .child(text(label.to_owned()).font_weight(500).line_height(20.));
    if let Some(hint) = hint {
        words = words.child(hint);
    }
    row()
        .w_full()
        .min_h(56.)
        .px(16.)
        .py(10.)
        .gap(20.)
        .items_center()
        .child(words)
        .child(control.shrink_0())
}

fn shortcuts_section(settings: Rc<Settings>) -> View {
    let read = settings.clone();
    zgx::compose::switch(
        move || (read.hotkeys.get(), read.hotkey_ok.get()),
        move |(hotkeys, ok), _| {
            let mut rows = Vec::with_capacity(hotkeys.len() + 3);
            rows.push(shortcut_row(settings.clone()));
            if !ok {
                rows.push(shortcut_warning(settings.clone()));
            }
            for entry in &hotkeys {
                rows.push(item_shortcut_row(settings.clone(), entry));
            }
            rows.push(
                row().w_full().px(16.).py(12.).child(hint_text(text(t(
                    "To add one, select an app or command in SnapLauncher, press Ctrl+K and choose Set Shortcut.",
                )))),
            );
            section("Shortcuts", rows)
        },
    )
}

fn shortcut_row(settings: Rc<Settings>) -> View {
    let recorder = recorder(settings, Recording::Main, t("Open SnapLauncher"));
    setting(
        "Open SnapLauncher",
        "Click, then press the keys. If nothing happens, another app is using them.",
        recorder,
    )
}

fn shortcut_warning(settings: Rc<Settings>) -> View {
    let retry = settings;
    let button = plain_button("Try Again", move || {
        let result = retry.app.retry_hotkey();
        if retry.accept(result) {
            retry.refresh_from_config();
            retry.hotkey_ok.set(true);
        } else {
            retry.hotkey_ok.set(false);
        }
    });
    column()
        .w_full()
        .gap(8.)
        .px(16.)
        .py(12.)
        .child(
            text(t(
                "Another app is using this shortcut. Close it, then click Try Again, or record another.",
            ))
            .w_full()
            .text_wrap(true)
            .text_size(theme::text_size(12.))
            .line_height(17.)
            .text_color(tok::DANGER),
        )
        .child(row().w_full().child(button))
}

fn item_shortcut_row(settings: Rc<Settings>, entry: &ItemHotkey) -> View {
    let recorder = recorder(
        settings.clone(),
        Recording::Item(entry.id.clone()),
        entry.title.clone(),
    );
    let remove = {
        let id = entry.id.clone();
        plain_button("Remove", move || settings.remove_item_hotkey(&id))
    };
    let controls = row().gap(8.).items_center().child(recorder).child(remove);
    setting_row(&entry.title, None, controls)
}

fn shown_hotkey(settings: &Settings, target: &Recording) -> String {
    match target {
        Recording::Main => settings.hotkey.get(),
        Recording::Item(id) => settings
            .hotkeys
            .get()
            .into_iter()
            .find(|entry| &entry.id == id)
            .map(|entry| entry.hotkey)
            .unwrap_or_default(),
    }
}

fn recorder(settings: Rc<Settings>, target: Recording, label: String) -> View {
    let mounted = settings.clone();
    let (style, keys, press, spoken) = (
        settings.clone(),
        settings.clone(),
        settings.clone(),
        settings,
    );
    let style_target = target.clone();
    let key_target = target.clone();
    let click_target = target.clone();
    let speak_target = target.clone();
    button()
        .on_mount(move |handle| {
            let Recording::Item(id) = &target else {
                return;
            };
            if mounted
                .recording
                .with_untracked(|current| current.as_ref() == Some(&target))
            {
                handle.focus();
            }
            mounted.recorders.borrow_mut().insert(id.clone(), handle);
        })
        .accessible_label_when(move || {
            if spoken.recording.get().as_ref() == Some(&speak_target) {
                t("Press the new shortcut, or Escape to cancel")
            } else {
                format!("{label}: {}. Change", shown_hotkey(&spoken, &speak_target))
            }
        })
        .flex_row()
        .min_w(190.)
        .h(38.)
        .py(0.)
        .px(12.)
        .gap(6.)
        .items_center()
        .justify_center()
        .rounded(10.)
        .border(1.)
        .text_size(theme::text_size(13.))
        .font_weight(500)
        .hover(|s| s.bg(theme::wash()))
        .reactive_style(move || {
            if style.recording.get().as_ref() == Some(&style_target) {
                Styles::new()
                    .bg(tok::SELECTION_ITEM)
                    .border_color(tok::ACCENT)
            } else {
                Styles::new().bg(CLEAR).border_color(tok::BORDER_STRONG)
            }
        })
        .on_click(move || {
            if press
                .recording
                .with_untracked(|current| current.as_ref() == Some(&click_target))
            {
                press.stop_recording();
            } else {
                press.start_recording(click_target.clone());
            }
        })
        .child(zgx::compose::switch(
            move || {
                if keys.recording.get().as_ref() == Some(&key_target) {
                    String::new()
                } else {
                    shown_hotkey(&keys, &key_target)
                }
            },
            |hotkey, _| {
                if hotkey.is_empty() {
                    return text(t("Press a shortcut…"));
                }
                let mut caps = row().gap(4.).items_center();
                for key in hotkey_keys(&hotkey) {
                    caps = caps.child(key_cap(text(key)));
                }
                caps
            },
        ))
}

fn appearance_section(settings: Rc<Settings>) -> View {
    let theme = {
        let (read, write) = (settings.clone(), settings.clone());
        segmented(
            "Theme",
            vec![
                (ThemeChoice::System, "System".into()),
                (ThemeChoice::Light, "Light".into()),
                (ThemeChoice::Dark, "Dark".into()),
            ],
            move || read.appearance.get().theme,
            move |theme| write.restyle(|a| a.theme = theme),
        )
    };
    let accent = {
        let (value, choose) = (settings.clone(), settings.clone());
        let value = move || Some(value.appearance.get().accent);
        let choose = move |accent: Option<Accent>| {
            if let Some(accent) = accent {
                choose.restyle(|a| a.accent = accent);
            }
        };
        let controls = accents(
            settings.themes.clone(),
            "Accent",
            "Custom accent color",
            None,
            settings.accent_hex.clone(),
            value,
            choose,
        );
        let (read, themes) = (settings.clone(), settings.themes.clone());
        setting_live(
            "Accent",
            move || {
                let text = read.accent_hex.get();
                if hex_invalid(&text) {
                    "Not a color yet: use #RRGGBB".to_owned()
                } else {
                    accent_name(
                        Some(read.appearance.get().accent),
                        themes.color(tok::SELECTION),
                    )
                }
            },
            controls,
        )
    };
    let background = {
        let (read, write) = (settings.clone(), settings.clone());
        segmented(
            "Background",
            vec![
                (Background::Glass, "Frosted glass".into()),
                (Background::Solid, "Solid".into()),
            ],
            move || read.appearance.get().background,
            move |background| write.restyle(|a| a.background = background),
        )
    };
    let background_color = {
        let value = settings.clone();
        let value = move || value.appearance.get().background_color;
        let choose = settings.clone();
        let choose = move |choice: Option<Accent>| {
            choose.restyle(|a| a.background_color = choice);
        };
        let controls = accents(
            settings.themes.clone(),
            "Background color",
            "Custom background color",
            Some("Same as theme"),
            settings.background_hex.clone(),
            value,
            choose,
        );
        let read = settings.clone();
        setting_live(
            "Background color",
            move || {
                let text = read.background_hex.get();
                if hex_invalid(&text) {
                    "Not a color yet: use #RRGGBB".to_owned()
                } else {
                    "Used with the solid background.".to_owned()
                }
            },
            controls,
        )
    };
    let font = {
        let read = settings.clone();
        let choose_settings = settings.clone();
        let default_settings = settings.clone();
        zgx::compose::switch(
            move || read.font.get(),
            move |font, _| {
                let label = t(&font.clone().unwrap_or_else(|| "Geist (default)".to_owned()));
                let pick = choose_settings.clone();
                let choose = plain_button("Choose Font…", move || {
                    let Some(path) =
                        shell::pick_open_file("Choose font file", "Font files\0*.ttf;*.otf")
                    else {
                        return;
                    };
                    let path = path.to_string_lossy().into_owned();
                    pick.save_appearance(|a| a.font = Some(path));
                });
                let controls = row()
                    .gap(8.)
                    .items_center()
                    .child(
                        text(label)
                            .max_w(150.)
                            .truncate()
                            .text_size(theme::text_size(13.))
                            .text_color(tok::TEXT_SECONDARY),
                    )
                    .child(choose);
                if font.is_some() {
                    let reset = default_settings.clone();
                    let default = plain_button("Default", move || {
                        reset.save_appearance(|a| a.font = None);
                    });
                    controls.child(default)
                } else {
                    controls
                }
            },
        )
    };
    let font_scale = {
        let (read, write) = (settings.clone(), settings.clone());
        let options = font_scale_options(settings.font_scale.with_untracked(|scale| *scale));
        segmented(
            "Text size",
            options,
            move || read.font_scale.get(),
            move |scale| write.save_appearance(|a| a.font_scale = scale),
        )
    };
    let glass_rows = {
        let shown = settings.clone();
        let sliders = settings.clone();
        column()
            .w_full()
            .child(setting("Background", "", background))
            .child(rule())
            .child(background_color)
            .child_when(
                move || (shown.appearance.get().background == Background::Glass).then_some(()),
                move |(), _| {
                    let transparency = percent_slider(
                        "Transparency",
                        sliders.transparency.clone(),
                        0. ..=f32::from(Appearance::MAX_TRANSPARENCY),
                    );
                    let frost = percent_slider("Frost", sliders.frost.clone(), 0. ..=100.);
                    column()
                        .w_full()
                        .child(rule())
                        .child(setting("Transparency", "", transparency))
                        .child(rule())
                        .child(setting(
                            "Frost",
                            "How much the desktop behind blurs, and how grainy the glass is.",
                            frost,
                        ))
                },
            )
    };
    let dots = {
        let (read, write) = (settings.clone(), settings.clone());
        toggle(
            "Dots",
            move || read.appearance.get().has_dots(),
            move |on| write.restyle(|a| a.dots = Some(on)),
        )
    };
    let schedule_rows = {
        let use_schedule = {
            let read = settings.clone();
            let write = settings.clone();
            toggle(
                "Use schedule",
                move || read.appearance.get().schedule.is_some(),
                move |on| {
                    if on {
                        let light = write.schedule_light.with_untracked(|text| text.clone());
                        let light = if valid_time(&light) {
                            light.trim().to_owned()
                        } else {
                            ThemeSchedule::default().light_at
                        };
                        let dark = write.schedule_dark.with_untracked(|text| text.clone());
                        let dark = if valid_time(&dark) {
                            dark.trim().to_owned()
                        } else {
                            ThemeSchedule::default().dark_at
                        };
                        write.save_appearance(|a| {
                            a.schedule = Some(ThemeSchedule {
                                light_at: light.clone(),
                                dark_at: dark.clone(),
                            });
                        });
                        write.schedule_light.set(light);
                        write.schedule_dark.set(dark);
                    } else {
                        write.save_appearance(|a| a.schedule = None);
                    }
                },
            )
        };
        let visible = settings.clone();
        let rows = settings.clone();
        column()
            .w_full()
            .child(setting(
                "Use schedule",
                "Overrides the theme at these times.",
                use_schedule,
            ))
            .child_when(
                move || visible.appearance.get().schedule.is_some().then_some(()),
                move |(), _| {
                    let light = rows.clone();
                    let light_field = time_field("Light from", light.schedule_light.clone());
                    let light_hint = light;
                    let light_row = setting_live(
                        "Light from",
                        move || {
                            if valid_time(&light_hint.schedule_light.get()) {
                                "Overrides the theme at these times.".to_owned()
                            } else {
                                "Use HH:MM, such as 07:00".to_owned()
                            }
                        },
                        light_field,
                    );
                    let dark = rows.clone();
                    let dark_field = time_field("Dark from", dark.schedule_dark.clone());
                    let dark_hint = dark;
                    let dark_row = setting_live(
                        "Dark from",
                        move || {
                            if valid_time(&dark_hint.schedule_dark.get()) {
                                "Overrides the theme at these times.".to_owned()
                            } else {
                                "Use HH:MM, such as 07:00".to_owned()
                            }
                        },
                        dark_field,
                    );
                    column()
                        .w_full()
                        .child(rule())
                        .child(light_row)
                        .child(rule())
                        .child(dark_row)
                },
            )
    };
    let glow = {
        let (read, write) = (settings.clone(), settings.clone());
        toggle(
            "Corner glow",
            move || read.appearance.get().glow,
            move |glow| {
                write.restyle(|a| {
                    a.dots = Some(a.has_dots());
                    a.glow = glow;
                });
            },
        )
    };
    let corner_rows = {
        let visible = settings.clone();
        let color = settings;
        column()
            .w_full()
            .child(setting("Corner glow", "", glow))
            .child_when(
                move || {
                    let appearance = visible.appearance.get();
                    (appearance.has_dots() || appearance.glow).then_some(())
                },
                move |(), _| {
                    let (value, choose) = (color.clone(), color.clone());
                    let value = move || value.appearance.get().dots_color;
                    let choose =
                        move |choice: Option<Accent>| choose.restyle(|a| a.dots_color = choice);
                    let controls = accents(
                        color.themes.clone(),
                        "Dot and glow color",
                        "Custom dot and glow color",
                        Some("Match accent"),
                        color.dots_hex.clone(),
                        value,
                        choose,
                    );
                    let (read, themes) = (color.clone(), color.themes.clone());
                    let row = setting_live(
                        "Dot and glow color",
                        move || {
                            let text = read.dots_hex.get();
                            if hex_invalid(&text) {
                                "Not a color yet: use #RRGGBB".to_owned()
                            } else {
                                accent_name(
                                    read.appearance.get().dots_color,
                                    themes.color(tok::SELECTION),
                                )
                            }
                        },
                        controls,
                    );
                    column().w_full().child(rule()).child(row)
                },
            )
    };
    section(
        "Appearance",
        vec![
            preview(),
            setting(
                "Theme",
                "System follows Windows' light or dark mode.",
                theme,
            ),
            setting("Font", "Restart SnapLauncher to use it.", font),
            setting("Text size", "Restart SnapLauncher to apply.", font_scale),
            accent,
            glass_rows,
            schedule_rows,
            setting("Dots", "", dots),
            corner_rows,
        ],
    )
}

/// The launcher in small, in the look being chosen, over a wallpaper.
fn preview() -> View {
    const PANEL: f32 = 380.;
    let stop = |offset: f32, color: u32| GradientStop {
        offset,
        color: rgb(color),
    };
    let line = |icon: Glyph, title: &str, kind: &str| {
        row()
            .relative()
            .w_full()
            .h(38.)
            .px(14.)
            .gap(10.)
            .items_center()
            .text_size(theme::text_size(13.))
            .child(glyph_tile(icon))
            .child(text(title.to_owned()).grow().font_weight(500))
            .child(
                text(kind.to_owned())
                    .text_size(theme::text_size(11.))
                    .text_color(tok::TEXT_SECONDARY),
            )
    };
    row()
        .relative()
        .accessible_hidden()
        .pointer_events(false)
        .w_full()
        .h(170.)
        .items_center()
        .justify_center()
        .bg_gradient(
            2.2,
            vec![
                stop(0., 0x8fb4d9),
                stop(0.45, 0x3a5a86),
                stop(0.75, 0xb2705c),
                stop(1., 0xe9b27c),
            ],
        )
        .child(
            div()
                .absolute()
                .left(44.)
                .top(18.)
                .size(150., 84.)
                .bg(rgb(0xf2d675)),
        )
        .child(
            div()
                .absolute()
                .right(54.)
                .top(62.)
                .size(96., 96.)
                .bg(rgb(0x24304f)),
        )
        .child(
            div()
                .absolute()
                .left(210.)
                .bottom(12.)
                .size(120., 56.)
                .bg(rgb(0xf6f2ea)),
        )
        .child(
            column()
                .relative()
                .w(PANEL)
                .rounded(12.)
                .border(1.)
                .border_color(theme::edge())
                .bg(theme::glass())
                .backdrop_blur(theme::blur())
                .overflow_hidden()
                .child(grain())
                .child(corners(PANEL - 2.))
                .child(
                    row()
                        .w_full()
                        .h(40.)
                        .px(14.)
                        .gap(10.)
                        .items_center()
                        .text_color(tok::TEXT_SECONDARY)
                        .text_size(theme::text_size(13.))
                        .child(mark(Mark::Search, 15.))
                        .child(text(t("Search for apps and commands…"))),
                )
                .child(rule())
                .child(
                    line(Glyph::Clipboard, &t("Clipboard History"), &t("Command"))
                        .bg(tok::SELECTION_ITEM)
                        .child(
                            div()
                                .absolute()
                                .left(0.)
                                .top(0.)
                                .bottom(0.)
                                .w(3.)
                                .bg(tok::ACCENT),
                        ),
                )
                .child(line(Glyph::Window, &t("Switch Windows"), &t("Command"))),
        )
}

fn hex_text(accent: Option<Accent>) -> String {
    match accent {
        Some(accent @ Accent::Custom(_)) => accent.into(),
        _ => String::new(),
    }
}

fn accent_name(accent: Option<Accent>, windows: Color) -> String {
    match accent {
        None => "Same as the accent".to_owned(),
        Some(Accent::Windows) => {
            let Color(r, g, b, _) = windows;
            format!("Windows accent, #{r:02x}{g:02x}{b:02x}")
        }
        Some(Accent::Orange) => "Orange".to_owned(),
        Some(Accent::Blue) => "Blue".to_owned(),
        Some(Accent::Teal) => "Teal".to_owned(),
        Some(Accent::Violet) => "Violet".to_owned(),
        Some(Accent::Slate) => "Slate".to_owned(),
        Some(Accent::Custom(_)) => "Custom".to_owned(),
    }
}

fn percent_slider(
    label: &'static str,
    value: Signal<f32>,
    range: std::ops::RangeInclusive<f32>,
) -> View {
    let shown = value.clone();
    row()
        .gap(12.)
        .items_center()
        .child(
            slider(t(label), value, range)
                .w(180.)
                .bg(CLEAR)
                .border(0.)
                .text_color(tok::ACCENT),
        )
        .child(
            row().w(36.).justify_end().child(
                text_signal(move || format!("{:.0}%", shown.get()))
                    .text_size(theme::text_size(13.))
                    .text_color(tok::TEXT_SECONDARY),
            ),
        )
}

const SWATCHES: [(Option<Accent>, &str); 7] = [
    (None, "Match accent"),
    (Some(Accent::Windows), "Windows accent"),
    (Some(Accent::Orange), "Orange"),
    (Some(Accent::Blue), "Blue"),
    (Some(Accent::Teal), "Teal"),
    (Some(Accent::Violet), "Violet"),
    (Some(Accent::Slate), "Slate"),
];

fn accents(
    themes: Rc<Themes>,
    label: &'static str,
    hex_label: &'static str,
    none_label: Option<&'static str>,
    hex: Signal<String>,
    value: impl Fn() -> Option<Accent> + Clone + 'static,
    choose: impl Fn(Option<Accent>) + Clone + 'static,
) -> View {
    let mut swatches = row()
        .role(Role::RadioGroup)
        .accessible_label(t(label))
        .gap(4.);
    for (option, name) in SWATCHES {
        if option.is_none() && none_label.is_none() {
            continue;
        }
        let name = if option.is_none() {
            none_label.unwrap_or(name)
        } else {
            name
        };
        let checked = value.clone();
        let ring = value.clone();
        let choose = choose.clone();
        let clear = hex.clone();
        let disc = themes.clone();
        swatches = swatches.child(
            button()
                .role(Role::RadioButton)
                .accessible_label(t(name))
                .checked_when(move || checked() == option)
                .size(32., 32.)
                .p(0.)
                .items_center()
                .justify_center()
                .rounded(16.)
                .border(2.)
                .bg(CLEAR)
                .hover(|s| s.bg(theme::wash()))
                .reactive_style(move || {
                    if ring() == option {
                        Styles::new().border_color(tok::TEXT_PRIMARY)
                    } else {
                        Styles::new().border_color(CLEAR)
                    }
                })
                .on_click(move || {
                    clear.set(String::new());
                    choose(option);
                })
                .child(swatch(option, disc)),
        );
    }
    row()
        .gap(8.)
        .items_center()
        .child(swatches)
        .child(hex_field(hex_label, hex))
}

fn swatch(option: Option<Accent>, themes: Rc<Themes>) -> View {
    let disc = row()
        .size(20., 20.)
        .rounded(10.)
        .items_center()
        .justify_center();
    match option {
        None => disc
            .reactive_style(move || Styles::new().bg(themes.color(tok::ACCENT)))
            .child(mark(Mark::Link, 11.).text_color(tok::ACCENT_TEXT)),
        Some(Accent::Windows) => disc
            .reactive_style({
                let themes = themes.clone();
                move || {
                    let Color(r, g, b, _) = themes.color(tok::SELECTION);
                    Styles::new().bg(Color(r, g, b, 255))
                }
            })
            .child(mark(Mark::Windows, 11.).reactive_style(move || {
                let Color(r, g, b, _) = themes.color(tok::SELECTION);
                Styles::new().text_color(theme::ink(Color(r, g, b, 255)))
            })),
        Some(accent) => disc.reactive_style(move || {
            let Color(r, g, b, _) = themes.color(tok::SELECTION);
            let (dark, light) = theme::accent_colors(accent, Color(r, g, b, 255));
            // Read for its changes: the kind alone doesn't tell of them.
            let _ = themes.current();
            let on_dark = themes.kind() == ThemeKind::Dark;
            Styles::new().bg(if on_dark { dark } else { light })
        }),
    }
}

fn hex_invalid(text: &str) -> bool {
    !text.trim().is_empty() && Accent::from_hex(text).is_none()
}

fn hex_border(text: &str) -> ColorToken {
    if text.trim().is_empty() {
        tok::BORDER_STRONG
    } else if hex_invalid(text) {
        tok::DANGER
    } else {
        tok::ACCENT
    }
}

fn hex_field(label: &'static str, value: Signal<String>) -> View {
    let border = value.clone();
    let focus = value.clone();
    text_input(t(label), value)
        .w(92.)
        .h(34.)
        .px(8.)
        .rounded(9.)
        .text_size(theme::text_size(13.))
        .bg(CLEAR)
        .border(1.)
        .placeholder("#RRGGBB")
        .reactive_style(move || Styles::new().border_color(hex_border(&border.get())))
        .reactive_interaction(move || {
            let text = focus.get();
            let danger = hex_invalid(&text).then(|| {
                Styles::new()
                    .outline_width(2.)
                    .outline_color(tok::DANGER)
                    .outline_offset(1.)
                    .outline_inner(1., tok::BACKGROUND)
            });
            Some([None, None, danger, None])
        })
}

fn time_field(label: &'static str, value: Signal<String>) -> View {
    text_input(t(label), value)
        .w(84.)
        .h(34.)
        .px(8.)
        .rounded(9.)
        .text_size(theme::text_size(13.))
        .bg(CLEAR)
        .border(1.)
        .border_color(tok::BORDER_STRONG)
        .placeholder("07:00")
}

fn valid_time(text: &str) -> bool {
    let bytes = text.trim().as_bytes();
    if bytes.len() != 5 || bytes[2] != b':' {
        return false;
    }
    let digits = [bytes[0], bytes[1], bytes[3], bytes[4]];
    if !digits.iter().all(u8::is_ascii_digit) {
        return false;
    }
    let hours = (bytes[0] - b'0') * 10 + (bytes[1] - b'0');
    let minutes = (bytes[3] - b'0') * 10 + (bytes[4] - b'0');
    hours < 24 && minutes < 60
}

const FONT_SCALES: [(f32, &str); 4] = [(0.9, "90%"), (1.0, "100%"), (1.15, "115%"), (1.3, "130%")];

fn font_scale_options(current: f32) -> Vec<(f32, String)> {
    let mut options: Vec<(f32, String)> = FONT_SCALES
        .iter()
        .map(|(scale, label)| (*scale, (*label).to_owned()))
        .collect();
    if !options.iter().any(|(scale, _)| *scale == current) {
        options.push((current, format!("{:.0}%", current * 100.0)));
    }
    options.sort_by(|a, b| a.0.total_cmp(&b.0));
    options
}

const CLEAR_AFTER: [(u64, &str); 4] = [(0, "Never"), (30, "30 s"), (60, "1 min"), (300, "5 min")];

fn clear_after_options(current: u64) -> Vec<(u64, String)> {
    let mut options: Vec<(u64, String)> = CLEAR_AFTER
        .iter()
        .map(|(seconds, label)| (*seconds, (*label).to_owned()))
        .collect();
    if !options.iter().any(|(seconds, _)| *seconds == current) {
        options.push((current, format!("{current} s")));
    }
    options.sort_by_key(|(seconds, _)| *seconds);
    options
}

const WINDOW_SIZES: [(f32, f32, &str); 4] = [
    (620., 420., "Small"),
    (750., 480., "Default"),
    (900., 600., "Large"),
    (1100., 680., "Wide"),
];

fn window_size_options(current: (f32, f32)) -> Vec<((f32, f32), String)> {
    let mut options: Vec<((f32, f32), String)> = WINDOW_SIZES
        .iter()
        .map(|(width, height, label)| ((*width, *height), (*label).to_owned()))
        .collect();
    if !options.iter().any(|(known, _)| *known == current) {
        options.push((current, format!("{}×{}", current.0, current.1)));
    }
    options
}

fn language_options(current: &str) -> Vec<(String, String)> {
    let mut codes: Vec<String> = snap_core::i18n::languages()
        .iter()
        .map(|(code, _)| (*code).to_owned())
        .collect();
    if !codes.iter().any(|code| code == current) {
        codes.push(current.to_owned());
    }
    codes
        .into_iter()
        .map(|code| {
            let name = snap_core::i18n::languages()
                .iter()
                .find(|(known, _)| *known == code)
                .map_or_else(|| code.clone(), |(_, name)| (*name).to_owned());
            (code, name)
        })
        .collect()
}

fn general_section(settings: Rc<Settings>) -> View {
    let language = {
        let (read, write) = (settings.clone(), settings.clone());
        let options = language_options(&settings.language.with_untracked(|code| code.clone()));
        segmented(
            "Language",
            options,
            move || read.language.get(),
            move |chosen| {
                let changed = write.app.change_config(|config| {
                    config.language = chosen.clone();
                    Ok(())
                });
                if write.accept(changed) {
                    write.language.set(chosen);
                }
            },
        )
    };
    let window_size = {
        let (read, write) = (settings.clone(), settings.clone());
        let options = window_size_options(settings.window_size.with_untracked(|size| *size));
        segmented(
            "Window size",
            options,
            move || read.window_size.get(),
            move |size| {
                let (width, height) = size;
                let changed = write.app.change_config(|config| {
                    config.window.width = width;
                    config.window.height = height;
                    Ok(())
                });
                if write.accept(changed) {
                    write.window_size.set(size);
                }
            },
        )
    };
    let window_display = {
        let (read, write) = (settings.clone(), settings.clone());
        segmented(
            "Open on display",
            vec![
                (DisplayChoice::Cursor, "Pointer".to_owned()),
                (DisplayChoice::Focused, "Active window".to_owned()),
                (DisplayChoice::Primary, "Primary".to_owned()),
            ],
            move || read.window_display.get(),
            move |display| {
                let changed = write.app.change_config(|config| {
                    config.window.display = display;
                    Ok(())
                });
                if write.accept(changed) {
                    write.window_display.set(display);
                }
            },
        )
    };
    let login = {
        let (read, write) = (settings.clone(), settings.clone());
        toggle(
            "Open at login",
            move || read.login.get(),
            move |on| {
                let changed = write.app.change_config(|config| {
                    config.launch_at_login = on;
                    Ok(())
                });
                if write.accept(changed) {
                    write.login.set(on);
                }
            },
        )
    };
    let clipboard = {
        let (read, write) = (settings.clone(), settings.clone());
        toggle(
            "Clipboard history",
            move || read.clipboard.get(),
            move |on| {
                let changed = write.app.change_config(|config| {
                    config.clipboard.enabled = on;
                    Ok(())
                });
                if write.accept(changed) {
                    write.clipboard.set(on);
                }
            },
        )
    };
    let images = {
        let (read, write) = (settings.clone(), settings.clone());
        toggle(
            "Keep images",
            move || read.images.get(),
            move |on| {
                let changed = write.app.change_config(|config| {
                    config.clipboard.images = on;
                    Ok(())
                });
                if write.accept(changed) {
                    write.images.set(on);
                }
            },
        )
    };
    let clips = {
        let (read, write) = (settings.clone(), settings.clone());
        // A number written into config.json by hand keeps its place.
        let mut sizes = vec![50, 200, 1000, settings.clips.with_untracked(|n| *n)];
        sizes.sort_unstable();
        sizes.dedup();
        segmented(
            "Clips to keep",
            sizes
                .into_iter()
                .map(|size| (size, size.to_string()))
                .collect(),
            move || read.clips.get(),
            move |size| {
                let changed = write.app.change_config(|config| {
                    config.clipboard.max_items = size;
                    Ok(())
                });
                if write.accept(changed) {
                    write.clips.set(size);
                }
            },
        )
    };
    let clipboard_files = {
        let (read, write) = (settings.clone(), settings.clone());
        toggle(
            "Keep copied files",
            move || read.clipboard_files.get(),
            move |on| {
                let changed = write.app.change_config(|config| {
                    config.clipboard.files = on;
                    Ok(())
                });
                if write.accept(changed) {
                    write.clipboard_files.set(on);
                }
            },
        )
    };
    let clear_after = {
        let (read, write) = (settings.clone(), settings.clone());
        let options = clear_after_options(settings.clear_after.with_untracked(|seconds| *seconds));
        segmented(
            "Clear copied text after",
            options,
            move || read.clear_after.get(),
            move |seconds| {
                let changed = write.app.change_config(|config| {
                    config.clipboard.clear_after_seconds = seconds;
                    Ok(())
                });
                if write.accept(changed) {
                    write.clear_after.set(seconds);
                }
            },
        )
    };
    let config = {
        let run = settings.clone();
        plain_button("Edit config file", move || {
            let opened = run.app.open_path(&run.app.paths.config);
            run.accept(opened);
        })
    };
    let scripts = {
        let run = settings.clone();
        plain_button("Open folder", move || {
            let opened = run.app.open_path(&run.app.paths.scripts);
            run.accept(opened);
        })
    };
    let plugins = {
        let run = settings.clone();
        plain_button("Open Plugins Folder", move || {
            let opened = run.app.open_path(&run.app.plugins_folder());
            run.accept(opened);
        })
    };
    let export = {
        let run = settings.clone();
        plain_button("Export Settings…", move || {
            run.resetting.set(false);
            let result = run.app.export_backup();
            run.accept_result(result);
        })
    };
    let import = {
        let run = settings.clone();
        plain_button("Import Settings…", move || {
            run.resetting.set(false);
            let result = run.app.import_backup();
            if result.is_ok() {
                run.refresh_from_config();
            }
            run.accept_result(result);
        })
    };
    let reset = reset_button(settings);
    section(
        "General",
        vec![
            setting("Language", "Restart SnapLauncher to apply.", language),
            setting("Window size", "Restart SnapLauncher to apply.", window_size),
            setting(
                "Open on display",
                "Which display the launcher appears on.",
                window_display,
            ),
            setting(
                "Open at login",
                "SnapLauncher starts with Windows and waits out of sight.",
                login,
            ),
            setting(
                "Clipboard history",
                "Keeps the text you copy, on this PC only.",
                clipboard,
            ),
            setting(
                "Keep images",
                "Copied pictures and screenshots, up to 200 MB.",
                images,
            ),
            setting(
                "Keep copied files",
                "Files copied in Explorer show up in clipboard history.",
                clipboard_files,
            ),
            setting(
                "Clear copied text after",
                "SnapLauncher clears what it copied if it is still on the clipboard.",
                clear_after,
            ),
            setting(
                "Clips to keep",
                "Pinned clips stay whatever the number.",
                clips,
            ),
            setting(
                "Config file",
                "Everything else lives in the config file. Run Reload in SnapLauncher after editing it.",
                config,
            ),
            setting(
                "Scripts",
                "Scripts in this folder show up as commands.",
                scripts,
            ),
            setting("Plugins", "Open the folder plugins live in.", plugins),
            setting(
                "Export Settings",
                "Save your settings to a backup file.",
                export,
            ),
            setting(
                "Import Settings",
                "Load settings from a backup file.",
                import,
            ),
            setting(
                "Reset Settings",
                "Restore all settings to their defaults.",
                reset,
            ),
        ],
    )
}

fn sync_section(settings: Rc<Settings>) -> View {
    let sync_folder = {
        let read = settings.clone();
        let choose_settings = settings.clone();
        let clear_settings = settings.clone();
        zgx::compose::switch(
            move || read.sync_folder.get(),
            move |folder, _| {
                let label = match &folder {
                    Some(path) => path.display().to_string(),
                    None => t("Not set"),
                };
                let pick = choose_settings.clone();
                let choose = plain_button("Choose Folder…", move || {
                    let Some(path) = shell::pick_folder(&t("Choose sync folder")) else {
                        return;
                    };
                    let changed = pick.app.change_config(|config| {
                        config.sync.folder = Some(path.clone());
                        Ok(())
                    });
                    if pick.accept(changed) {
                        pick.sync_folder.set(Some(path));
                    }
                });
                let controls = row()
                    .gap(8.)
                    .items_center()
                    .child(
                        text(label)
                            .max_w(160.)
                            .truncate()
                            .text_size(theme::text_size(13.))
                            .text_color(tok::TEXT_SECONDARY),
                    )
                    .child(choose);
                if folder.is_some() {
                    let reset = clear_settings.clone();
                    let clear = plain_button("Clear", move || {
                        let changed = reset.app.change_config(|config| {
                            config.sync.folder = None;
                            Ok(())
                        });
                        if reset.accept(changed) {
                            reset.sync_folder.set(None);
                        }
                    });
                    controls.child(clear)
                } else {
                    controls
                }
            },
        )
    };
    let sync_settings = {
        let (read, write) = (settings.clone(), settings.clone());
        toggle(
            "Sync settings",
            move || read.sync_settings.get(),
            move |on| {
                let changed = write.app.change_config(|config| {
                    config.sync.settings = on;
                    Ok(())
                });
                if write.accept(changed) {
                    write.sync_settings.set(on);
                }
            },
        )
    };
    let sync_frecency = {
        let (read, write) = (settings.clone(), settings.clone());
        toggle(
            "Sync frecency",
            move || read.sync_frecency.get(),
            move |on| {
                let changed = write.app.change_config(|config| {
                    config.sync.frecency = on;
                    Ok(())
                });
                if write.accept(changed) {
                    write.sync_frecency.set(on);
                }
            },
        )
    };
    let sync_clipboard = {
        let (read, write) = (settings.clone(), settings.clone());
        toggle(
            "Sync clipboard history",
            move || read.sync_clipboard.get(),
            move |on| {
                let changed = write.app.change_config(|config| {
                    config.sync.clipboard = on;
                    Ok(())
                });
                if write.accept(changed) {
                    write.sync_clipboard.set(on);
                }
            },
        )
    };
    let sync_encrypted = {
        let (read, write) = (settings.clone(), settings.clone());
        toggle(
            "Encrypt sync files",
            move || read.sync_encrypted.get(),
            move |on| {
                let changed = write.app.change_config(|config| {
                    config.sync.encrypted = on;
                    Ok(())
                });
                if write.accept(changed) {
                    write.sync_encrypted.set(on);
                }
            },
        )
    };
    let passphrase = text_input(t("Passphrase"), settings.sync_passphrase.clone())
        .secure(true)
        .placeholder(t("Passphrase"))
        .w(220.)
        .h(34.)
        .px(8.)
        .rounded(9.)
        .text_size(theme::text_size(13.))
        .bg(CLEAR)
        .border(1.)
        .border_color(tok::BORDER_STRONG);
    let backup_rotation = {
        let (read, write) = (settings.clone(), settings.clone());
        let options = backup_rotation_options(settings.backup_rotation.with_untracked(|n| *n));
        segmented(
            "Backup copies to keep",
            options,
            move || read.backup_rotation.get(),
            move |copies| {
                let changed = write.app.change_config(|config| {
                    config.backup_rotation = copies;
                    Ok(())
                });
                if write.accept(changed) {
                    write.backup_rotation.set(copies);
                }
            },
        )
    };
    let sync_now = {
        let run = settings;
        plain_button("Sync Now", move || {
            let result = run.app.sync_now();
            run.accept_result(result);
        })
    };
    section(
        "Sync",
        vec![
            setting(
                "Sync folder",
                "Keep settings, usage and optionally clipboard history in sync through a cloud folder.",
                sync_folder,
            ),
            setting(
                "Sync settings",
                "Keep your settings in sync through the sync folder.",
                sync_settings,
            ),
            setting(
                "Sync frecency",
                "Share which apps and commands you use most between devices.",
                sync_frecency,
            ),
            setting(
                "Sync clipboard history",
                "Also sync copied text and images. On by default only if you turn it on.",
                sync_clipboard,
            ),
            setting(
                "Encrypt sync files",
                "Protect synchronized files with a passphrase.",
                sync_encrypted,
            ),
            setting(
                "Passphrase",
                "Use the same passphrase on every device. Stored locally, never synced.",
                passphrase,
            ),
            setting(
                "Backup copies to keep",
                "Automatic local backups kept in the data folder.",
                backup_rotation,
            ),
            setting("Sync now", "", sync_now),
        ],
    )
}

/// Options for the backup rotation control, keeping a hand-edited value.
fn backup_rotation_options(current: u8) -> Vec<(u8, String)> {
    let mut copies = vec![0, 3, 5, 10, 20, current];
    copies.sort_unstable();
    copies.dedup();
    copies.into_iter().map(|n| (n, n.to_string())).collect()
}

fn accessibility_section(settings: Rc<Settings>) -> View {
    let reduced_motion = {
        let (read, write) = (settings.clone(), settings.clone());
        toggle(
            "Reduced motion",
            move || read.accessibility.get().reduced_motion,
            move |on| {
                let changed = write.app.change_config(|config| {
                    config.accessibility.reduced_motion = on;
                    Ok(())
                });
                if write.accept(changed) {
                    let mut next = write.accessibility.with_untracked(|a| *a);
                    next.reduced_motion = on;
                    write.accessibility.set(next);
                }
            },
        )
    };
    let high_contrast = {
        let (read, write) = (settings.clone(), settings);
        toggle(
            "High contrast",
            move || read.accessibility.get().high_contrast,
            move |on| {
                let changed = write.app.change_config(|config| {
                    config.accessibility.high_contrast = on;
                    Ok(())
                });
                if write.accept(changed) {
                    let mut next = write.accessibility.with_untracked(|a| *a);
                    next.high_contrast = on;
                    write.accessibility.set(next);
                }
            },
        )
    };
    section(
        "Accessibility",
        vec![
            setting(
                "Reduced motion",
                "Turns off non-essential animations.",
                reduced_motion,
            ),
            setting(
                "High contrast",
                "Uses a high-contrast palette in the launcher and Settings.",
                high_contrast,
            ),
        ],
    )
}

fn reset_button(settings: Rc<Settings>) -> View {
    let click = settings.clone();
    let label = settings.clone();
    let style = settings;
    button()
        .h(34.)
        .py(0.)
        .px(14.)
        .items_center()
        .justify_center()
        .rounded(9.)
        .border(1.)
        .bg(CLEAR)
        .hover(|s| s.bg(theme::wash()))
        .text_size(theme::text_size(13.))
        .font_weight(500)
        .reactive_style(move || {
            if style.resetting.get() {
                Styles::new()
                    .border_color(tok::DANGER)
                    .text_color(tok::DANGER)
            } else {
                Styles::new()
                    .border_color(tok::BORDER_STRONG)
                    .text_color(tok::TEXT_PRIMARY)
            }
        })
        .on_click(move || click_reset(&click))
        .child(text_signal(move || {
            if label.resetting.get() {
                t("Reset?")
            } else {
                t("Reset Settings…")
            }
        }))
}

fn click_reset(settings: &Settings) {
    if !settings.resetting.with_untracked(|armed| *armed) {
        settings.resetting.set(true);
        settings.error.set(None);
        settings.notice.set(None);
        return;
    }
    settings.resetting.set(false);
    let result = settings.app.reset_settings();
    if result.is_ok() {
        settings.refresh_from_config();
    }
    settings.accept_result(result);
}

fn online_section(settings: Rc<Settings>) -> View {
    let updates = {
        let (read, write) = (settings.clone(), settings.clone());
        toggle(
            "Check for updates",
            move || read.updates.get(),
            move |on| {
                let changed = write.app.change_config(|config| {
                    config.online.updates = on;
                    Ok(())
                });
                if write.accept(changed) {
                    write.refresh_from_config();
                }
            },
        )
    };
    let hint = {
        let settings = settings.clone();
        move || {
            let _ = settings.updates.get();
            settings.app.update_hint()
        }
    };
    let update_channel = {
        let (read, write) = (settings.clone(), settings.clone());
        segmented(
            "Update channel",
            vec![
                (UpdateChannel::Stable, "Stable".to_owned()),
                (UpdateChannel::Beta, "Beta".to_owned()),
            ],
            move || read.update_channel.get(),
            move |channel| {
                let changed = write.app.change_config(|config| {
                    config.online.channel = channel;
                    Ok(())
                });
                if write.accept(changed) {
                    write.update_channel.set(channel);
                }
            },
        )
    };
    let update_policy = {
        let (read, write) = (settings.clone(), settings.clone());
        segmented(
            "Update policy",
            vec![
                (UpdatePolicy::Notify, "Notify".to_owned()),
                (UpdatePolicy::Automatic, "Automatic".to_owned()),
                (UpdatePolicy::Manual, "Manual".to_owned()),
            ],
            move || read.update_policy.get(),
            move |policy| {
                let changed = write.app.change_config(|config| {
                    config.online.update_policy = policy;
                    Ok(())
                });
                if write.accept(changed) {
                    write.update_policy.set(policy);
                }
            },
        )
    };
    let currency = {
        let (read, write) = (settings.clone(), settings.clone());
        toggle(
            "Currency rates",
            move || read.currency.get(),
            move |on| {
                let changed = write.app.change_config(|config| {
                    config.online.currency = on;
                    Ok(())
                });
                if write.accept(changed) {
                    write.refresh_from_config();
                }
            },
        )
    };
    let check_now = {
        let click = settings.clone();
        plain_button("Check Now", move || {
            let result = click.app.check_updates_now();
            click.accept_result(result);
        })
    };
    let rollback = {
        let show = settings.clone();
        let run = settings;
        column().w_full().child_when(
            move || show.rollback.get(),
            move |prev, _| {
                let click = run.clone();
                let label = t_args("Roll back to {version}", &[("version", &prev)]);
                let button = plain_button(&label, move || {
                    let result = click.app.rollback();
                    click.accept_result(result);
                    click.rollback.set(click.app.rollback_available());
                });
                setting_row(
                    &label,
                    Some(hint_text(text(t(
                        "Restore the previous version kept in your data folder.",
                    )))),
                    button,
                )
            },
        )
    };
    section(
        "Online",
        vec![
            setting_live("Check for updates", hint, updates),
            setting(
                "Update channel",
                "Beta also includes prerelease versions.",
                update_channel,
            ),
            setting(
                "Update policy",
                "Automatic installs new versions for you. Manual only checks when you ask.",
                update_policy,
            ),
            setting(
                "Check now",
                "Ask GitHub right away, whatever the update policy.",
                check_now,
            ),
            setting(
                "Currency rates",
                "Daily rates from the European Central Bank, through frankfurter.dev. What you type isn't sent.",
                currency,
            ),
            rollback,
        ],
    )
}

pub(crate) fn plain_button(label: &str, run: impl FnMut() + 'static) -> View {
    button()
        .h(34.)
        .py(0.)
        .px(14.)
        .items_center()
        .justify_center()
        .rounded(9.)
        .border(1.)
        .border_color(tok::BORDER_STRONG)
        .bg(CLEAR)
        .hover(|s| s.bg(theme::wash()))
        .text_color(tok::TEXT_PRIMARY)
        .text_size(theme::text_size(13.))
        .font_weight(500)
        .on_click(run)
        .child(text(t(label)))
}

fn segmented<T: Clone + PartialEq + 'static>(
    label: &str,
    options: Vec<(T, String)>,
    value: impl Fn() -> T + Clone + 'static,
    choose: impl Fn(T) + Clone + 'static,
) -> View {
    let mut group = row()
        .role(Role::RadioGroup)
        .accessible_label(t(label))
        .p(3.)
        .gap(2.)
        .rounded(10.)
        .bg(theme::wash());
    for (option, name) in options {
        let (checked, style, choose) = (value.clone(), value.clone(), choose.clone());
        let (checked_value, style_value, click_value) = (option.clone(), option.clone(), option);
        group = group.child(
            button()
                .role(Role::RadioButton)
                .checked_when(move || checked() == checked_value)
                .h(30.)
                .py(0.)
                .px(14.)
                .items_center()
                .justify_center()
                .rounded(8.)
                .border(0.)
                .text_size(theme::text_size(13.))
                .hover(|s| s.bg(theme::wash()))
                .reactive_style(move || {
                    if style() == style_value {
                        Styles::new()
                            .font_weight(600)
                            .bg(tok::SELECTION_ITEM)
                            .text_color(tok::TEXT_PRIMARY)
                    } else {
                        Styles::new()
                            .font_weight(500)
                            .bg(CLEAR)
                            .text_color(tok::TEXT_SECONDARY)
                    }
                })
                .on_click(move || choose(click_value.clone()))
                .child(text(t(&name))),
        );
    }
    group
}

fn toggle(
    label: &str,
    value: impl Fn() -> bool + Clone + 'static,
    set: impl Fn(bool) + 'static,
) -> View {
    let (checked, track, thumb) = (value.clone(), value.clone(), value.clone());
    button()
        .role(Role::Switch)
        .accessible_label(t(label))
        .checked_when(checked)
        .relative()
        .size(44., 24.)
        .p(0.)
        .rounded(12.)
        .border(0.)
        .reactive_style(move || {
            Styles::new().bg(if track() {
                tok::ACCENT
            } else {
                tok::BORDER_STRONG
            })
        })
        .on_click(move || set(!value()))
        .child(
            div()
                .absolute()
                .top(3.)
                .size(18., 18.)
                .rounded(9.)
                .bg(tok::SURFACE_BASE)
                .reactive_style(move || Styles::new().left(if thumb() { 23. } else { 3. })),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn held(control: bool, alt: bool, shift: bool, meta: bool) -> Modifiers {
        Modifiers {
            control,
            alt,
            shift,
            meta,
        }
    }

    #[test]
    fn recorded_hotkeys_are_ones_windows_can_register() {
        let character = |c: &str| Key::Character(c.to_owned());
        for (key, modifiers, expected) in [
            (Key::Space, held(false, true, false, false), "Alt+Space"),
            (
                character("j"),
                held(true, false, true, false),
                "Ctrl+Shift+J",
            ),
            (character("+"), held(true, false, false, false), "Ctrl++"),
            (
                character("!"),
                held(true, false, true, false),
                "Ctrl+Shift+!",
            ),
            (Key::ArrowUp, held(false, false, false, true), "Win+Up"),
            (Key::Function(9), Modifiers::default(), "F9"),
        ] {
            assert_eq!(hotkey_text(&key, modifiers).as_deref(), Ok(expected));
        }
    }

    #[test]
    fn a_hotkey_that_would_swallow_typing_is_refused() {
        let key = Key::Character("j".to_owned());
        assert!(hotkey_text(&key, Modifiers::default()).is_err());
        assert!(hotkey_text(&key, held(false, false, true, false)).is_err());
        assert!(hotkey_text(&Key::Space, held(false, false, true, false)).is_err());
    }

    #[test]
    fn the_plus_key_is_a_key_of_its_own() {
        assert_eq!(hotkey_keys("Ctrl++"), ["Ctrl", "+"]);
        assert_eq!(hotkey_keys("Ctrl+Alt+J"), ["Ctrl", "Alt", "J"]);
    }

    #[test]
    fn schedule_times_are_hh_mm() {
        for valid in ["00:00", "07:00", "23:59", " 19:30 "] {
            assert!(valid_time(valid), "{valid:?}");
        }
        for invalid in [
            "", "7:00", "07:0", "24:00", "07:60", "ab:cd", "07-00", "07:00:00",
        ] {
            assert!(!valid_time(invalid), "{invalid:?}");
        }
    }

    #[test]
    fn clear_after_options_map_seconds_to_labels() {
        assert_eq!(
            clear_after_options(0),
            [
                (0, "Never".to_owned()),
                (30, "30 s".to_owned()),
                (60, "1 min".to_owned()),
                (300, "5 min".to_owned()),
            ]
        );
        assert_eq!(
            clear_after_options(45),
            [
                (0, "Never".to_owned()),
                (30, "30 s".to_owned()),
                (45, "45 s".to_owned()),
                (60, "1 min".to_owned()),
                (300, "5 min".to_owned()),
            ]
        );
    }

    #[test]
    fn window_size_options_include_a_custom_size() {
        assert_eq!(
            window_size_options((750., 480.)),
            [
                ((620., 420.), "Small".to_owned()),
                ((750., 480.), "Default".to_owned()),
                ((900., 600.), "Large".to_owned()),
                ((1100., 680.), "Wide".to_owned()),
            ]
        );
        let options = window_size_options((768., 500.));
        assert_eq!(options.len(), 5);
        assert_eq!(options.last(), Some(&((768., 500.), "768×500".to_owned())));
    }

    #[test]
    fn font_scale_options_map_scales_to_percent() {
        assert_eq!(
            font_scale_options(1.0),
            [
                (0.9, "90%".to_owned()),
                (1.0, "100%".to_owned()),
                (1.15, "115%".to_owned()),
                (1.3, "130%".to_owned()),
            ]
        );
        assert_eq!(
            font_scale_options(1.05),
            [
                (0.9, "90%".to_owned()),
                (1.0, "100%".to_owned()),
                (1.05, "105%".to_owned()),
                (1.15, "115%".to_owned()),
                (1.3, "130%".to_owned()),
            ]
        );
    }
}
