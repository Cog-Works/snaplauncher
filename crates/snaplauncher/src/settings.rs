//! The settings window. Every change applies and is saved as it is made.
use std::rc::Rc;

use snap_core::{
    config::{Accent, Appearance, Background, ThemeChoice},
    model::Glyph,
};
use snap_win::{host::is_hotkey, window};
use zgx::{
    canvas::GradientStop,
    compose::{View, button, column, div, row, scroll, slider, text, text_input, text_signal},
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
    icons::Mark,
    theme,
    ui::{CLEAR, corners, glyph_tile, grain, key_cap, mark, rail, rule, veil},
};

pub const TITLE: &str = "SnapLauncher Settings";
const WIDTH: f32 = 620.;
const EDGE: f32 = 24.;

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

/// What the window shows. Its signals are its own: each window has a runtime.
struct Settings {
    app: Rc<App>,
    themes: Rc<Themes>,
    appearance: Signal<Appearance>,
    transparency: Signal<f32>,
    frost: Signal<f32>,
    accent_hex: Signal<String>,
    dots_hex: Signal<String>,
    hotkey: Signal<String>,
    recording: Signal<bool>,
    login: Signal<bool>,
    clipboard: Signal<bool>,
    clips: Signal<usize>,
    error: Signal<Option<String>>,
}

fn build(cx: &mut WindowContext, app: Rc<App>) {
    let runtime = cx.ui.runtime.clone();
    let engine = app.engine.borrow();
    let config = &engine.sources.config;
    let appearance = runtime.signal(config.appearance);
    let accent_hex = runtime.signal(hex_text(Some(config.appearance.accent)));
    let dots_hex = runtime.signal(hex_text(config.appearance.dots_color));
    // The preview has a wallpaper of its own to show through.
    let see_through = runtime.signal(true);
    let look = theme::install(&runtime, cx.ui.theme(), see_through, appearance.clone());
    let settings = Rc::new(Settings {
        app: app.clone(),
        themes: cx.ui.theme().clone(),
        transparency: runtime.signal(f32::from(config.appearance.transparency)),
        frost: runtime.signal(f32::from(config.appearance.frost)),
        accent_hex,
        dots_hex,
        appearance,
        hotkey: runtime.signal(config.hotkey.clone()),
        recording: runtime.signal(false),
        login: runtime.signal(config.launch_at_login),
        clipboard: runtime.signal(config.clipboard.enabled),
        clips: runtime.signal(config.clipboard.max_items),
        error: runtime.signal(None),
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
    // Left for another app's window, it no longer records: the hotkey works again.
    let left = settings.clone();
    settings
        .app
        .on_left(Some(Box::new(move || left.stop_recording())));
    // Opened from the launcher as it gives the keyboard back, Windows would
    // leave it behind the window that got it.
    let ready = cx.window_info.ready.clone();
    let front = runtime.effect(move || {
        if ready.get()
            && let Some(hwnd) = window::own(TITLE)
        {
            // Refused, its taskbar button blinks.
            let _ = window::focus(hwnd);
        }
    });
    let closing = settings.clone();
    cx.on_closed(move || {
        closing.app.on_left(None);
        closing.stop_recording();
        drop((look, slide, accent_field, dots_field, front));
    });
    let offset = runtime.signal(0.);
    cx.render(root(settings, offset));
}

impl Settings {
    fn restyle(&self, change: impl FnOnce(&mut Appearance)) {
        let mut appearance = self.appearance.with_untracked(|a| *a);
        change(&mut appearance);
        self.appearance.set(appearance);
        self.app.change_appearance(appearance);
    }

    /// Shows why `result` failed, or that nothing is wrong. Whether it held.
    fn accept(&self, result: Result<(), String>) -> bool {
        let held = result.is_ok();
        self.error.set(result.err());
        held
    }

    fn start_recording(&self) {
        self.error.set(None);
        self.app.pause_hotkey();
        self.recording.set(true);
    }

    fn stop_recording(&self) {
        if self.recording.with_untracked(|on| *on) {
            self.recording.set(false);
            let resumed = self.app.resume_hotkey();
            self.accept(resumed);
        }
    }

    fn record(&self, cx: &mut EventContext) {
        if cx.phase == EventPhase::Capture || !self.recording.with_untracked(|on| *on) {
            return;
        }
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
        match shortcut {
            Ok(hotkey) => {
                self.recording.set(false);
                let chosen = if self.hotkey.with_untracked(|old| *old == hotkey) {
                    self.app.resume_hotkey()
                } else {
                    self.app
                        .change_config(|config| config.hotkey = hotkey.clone())
                };
                if self.accept(chosen) {
                    self.hotkey.set(hotkey);
                } else {
                    // The reason stays up; the old one works again.
                    let _ = self.app.resume_hotkey();
                }
            }
            Err(reason) => {
                self.error.set(Some(reason.to_owned()));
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

fn root(settings: Rc<Settings>, offset: Signal<f32>) -> View {
    let error = settings.clone();
    column()
        .w_full()
        .h_full()
        .bg(tok::BACKGROUND)
        .text_color(tok::TEXT_PRIMARY)
        .text_size(14.)
        .child(
            row()
                .w_full()
                .h(52.)
                .px(EDGE)
                .items_center()
                .shrink_0()
                .window_drag()
                .child(
                    text("Settings")
                        .text_size(17.)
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
                    scroll(offset)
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
                                .child(section("Shortcut", vec![shortcut_row(settings.clone())]))
                                .child(appearance_section(settings.clone()))
                                .child(general_section(settings)),
                        ),
                )
                .child(veil()),
        )
        .child_when(move || error.error.get(), |reason, _| error_bar(reason))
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
                        .text_size(13.)
                        .line_height(18.)
                        .font_weight(500),
                ),
        )
}

fn section(title: &str, rows: Vec<View>) -> View {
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
            text(title.to_owned())
                .heading(2)
                .text_size(14.)
                .font_weight(600),
        )
        .child(card)
}

/// A setting: what it is, what it does if that isn't plain, and its control.
fn setting(label: &str, hint: &str, control: View) -> View {
    let hint = (!hint.is_empty()).then(|| hint_text(text(hint.to_owned())));
    setting_row(label, hint, control)
}

/// Like [`setting`], with a hint that follows what it reads.
fn setting_live(label: &str, hint: impl FnMut() -> String + 'static, control: View) -> View {
    setting_row(label, Some(hint_text(text_signal(hint))), control)
}

fn hint_text(view: View) -> View {
    view.w_full()
        .text_wrap(true)
        .text_size(12.)
        .line_height(17.)
        .text_color(tok::TEXT_SECONDARY)
}

fn setting_row(label: &str, hint: Option<View>, control: View) -> View {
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

fn shortcut_row(settings: Rc<Settings>) -> View {
    let (style, keys, press, listen) = (
        settings.clone(),
        settings.clone(),
        settings.clone(),
        settings.clone(),
    );
    let spoken = settings;
    let recorder = button()
        .accessible_label_when(move || {
            if spoken.recording.get() {
                "Press the new shortcut, or Escape to cancel".to_owned()
            } else {
                format!("Open SnapLauncher: {}. Change", spoken.hotkey.get())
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
        .text_size(13.)
        .font_weight(500)
        .hover(|s| s.bg(theme::wash()))
        .reactive_style(move || {
            if style.recording.get() {
                Styles::new()
                    .bg(tok::SELECTION_ITEM)
                    .border_color(tok::ACCENT)
            } else {
                Styles::new().bg(CLEAR).border_color(tok::BORDER_STRONG)
            }
        })
        .on_event(move |cx| listen.record(cx))
        .on_click(move || {
            if press.recording.with_untracked(|on| *on) {
                press.stop_recording();
            } else {
                press.start_recording();
            }
        })
        .child(zgx::compose::switch(
            move || {
                if keys.recording.get() {
                    String::new()
                } else {
                    keys.hotkey.get()
                }
            },
            |hotkey, _| {
                if hotkey.is_empty() {
                    return text("Press a shortcut…");
                }
                let mut caps = row().gap(4.).items_center();
                for key in hotkey_keys(&hotkey) {
                    caps = caps.child(key_cap(text(key)));
                }
                caps
            },
        ));
    setting(
        "Open SnapLauncher",
        "Click, then press the keys. If nothing happens, another app is using them.",
        recorder,
    )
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
            false,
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
    let glass_rows = {
        let shown = settings.clone();
        let sliders = settings.clone();
        column()
            .w_full()
            .child(setting("Background", "", background))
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
                        true,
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
            accent,
            glass_rows,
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
    let line = |icon: Glyph, title: &'static str, kind: &'static str| {
        row()
            .relative()
            .w_full()
            .h(38.)
            .px(14.)
            .gap(10.)
            .items_center()
            .text_size(13.)
            .child(glyph_tile(icon))
            .child(text(title).grow().font_weight(500))
            .child(text(kind).text_size(11.).text_color(tok::TEXT_SECONDARY))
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
                        .text_size(13.)
                        .child(mark(Mark::Search, 15.))
                        .child(text("Search for apps and commands…")),
                )
                .child(rule())
                .child(
                    line(Glyph::Clipboard, "Clipboard History", "Command")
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
                .child(line(Glyph::Window, "Switch Windows", "Command")),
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
            slider(label, value, range)
                .w(180.)
                .bg(CLEAR)
                .border(0.)
                .text_color(tok::ACCENT),
        )
        .child(
            row().w(36.).justify_end().child(
                text_signal(move || format!("{:.0}%", shown.get()))
                    .text_size(13.)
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
    allow_match: bool,
    hex: Signal<String>,
    value: impl Fn() -> Option<Accent> + Clone + 'static,
    choose: impl Fn(Option<Accent>) + Clone + 'static,
) -> View {
    let mut swatches = row().role(Role::RadioGroup).accessible_label(label).gap(4.);
    for (option, name) in SWATCHES {
        if option.is_none() && !allow_match {
            continue;
        }
        let checked = value.clone();
        let ring = value.clone();
        let choose = choose.clone();
        let clear = hex.clone();
        let disc = themes.clone();
        swatches = swatches.child(
            button()
                .role(Role::RadioButton)
                .accessible_label(name)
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
    text_input(label, value)
        .w(92.)
        .h(34.)
        .px(8.)
        .rounded(9.)
        .text_size(13.)
        .font_family(tok::FONT_MONO)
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

fn general_section(settings: Rc<Settings>) -> View {
    let login = {
        let (read, write) = (settings.clone(), settings.clone());
        toggle(
            "Open at login",
            move || read.login.get(),
            move |on| {
                let changed = write
                    .app
                    .change_config(|config| config.launch_at_login = on);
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
                let changed = write
                    .app
                    .change_config(|config| config.clipboard.enabled = on);
                if write.accept(changed) {
                    write.clipboard.set(on);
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
                let changed = write
                    .app
                    .change_config(|config| config.clipboard.max_items = size);
                if write.accept(changed) {
                    write.clips.set(size);
                }
            },
        )
    };
    let config = {
        let settings = settings.clone();
        plain_button("Edit config file", move || {
            let opened = settings.app.open_path(&settings.app.paths.config);
            settings.accept(opened);
        })
    };
    let scripts = plain_button("Open folder", move || {
        let opened = settings.app.open_path(&settings.app.paths.scripts);
        settings.accept(opened);
    });
    section(
        "General",
        vec![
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
                "Clips to keep",
                "Pinned clips stay whatever the number.",
                clips,
            ),
            setting(
                "Snippets, quicklinks and search folders",
                "They live in the config file. Run Reload in SnapLauncher after editing it.",
                config,
            ),
            setting(
                "Scripts",
                "Scripts in this folder show up as commands.",
                scripts,
            ),
        ],
    )
}

fn plain_button(label: &str, run: impl FnMut() + 'static) -> View {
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
        .text_size(13.)
        .font_weight(500)
        .on_click(run)
        .child(text(label.to_owned()))
}

fn segmented<T: Copy + PartialEq + 'static>(
    label: &str,
    options: Vec<(T, String)>,
    value: impl Fn() -> T + Clone + 'static,
    choose: impl Fn(T) + Clone + 'static,
) -> View {
    let mut group = row()
        .role(Role::RadioGroup)
        .accessible_label(label)
        .p(3.)
        .gap(2.)
        .rounded(10.)
        .bg(theme::wash());
    for (option, name) in options {
        let (checked, style, choose) = (value.clone(), value.clone(), choose.clone());
        group = group.child(
            button()
                .role(Role::RadioButton)
                .checked_when(move || checked() == option)
                .h(30.)
                .py(0.)
                .px(14.)
                .items_center()
                .justify_center()
                .rounded(8.)
                .border(0.)
                .text_size(13.)
                .hover(|s| s.bg(theme::wash()))
                .reactive_style(move || {
                    if style() == option {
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
                .on_click(move || choose(option))
                .child(text(name)),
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
        .accessible_label(label)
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
}
