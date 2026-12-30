//! The look: warm accents over glass, in a dark and a light theme that follow Windows.
use std::rc::Rc;

use snap_core::config::{Accent, Appearance, Background, ThemeChoice};
use zgx::{
    reactive::{Effect, Runtime, Signal},
    scene::Color,
    text_layout::FontFamily,
    theme::{ColorToken, Theme, ThemeKind, Themes, alpha, mix, tok, token},
};

const DARK: &str = "snap-dark";
const LIGHT: &str = "snap-light";
const WHITE: Color = Color(255, 255, 255, 255);
const BLACK: Color = Color(0, 0, 0, 255);

/// What the panel and the action bar lay over the blurred desktop.
pub fn glass() -> ColorToken {
    named("snap.glass")
}

/// The glow and dots in the panel's bottom corners.
pub fn ember() -> ColorToken {
    named("snap.ember")
}

/// Keycaps, the back button and the row an open actions menu belongs to.
pub fn wash() -> ColorToken {
    named("snap.wash")
}

/// The outer edge of a glass surface.
pub fn edge() -> ColorToken {
    named("snap.edge")
}

/// A glyph tile's colour pair.
#[derive(Clone, Copy)]
pub enum Tone {
    Blue,
    Lavender,
    Green,
    Peach,
    Neutral,
}

impl Tone {
    pub fn fill(self) -> ColorToken {
        match self {
            Self::Blue => named("snap.blue.fill"),
            Self::Lavender => named("snap.lavender.fill"),
            Self::Green => named("snap.green.fill"),
            Self::Peach => named("snap.peach.fill"),
            Self::Neutral => wash(),
        }
    }

    pub fn ink(self) -> ColorToken {
        match self {
            Self::Blue => named("snap.blue.ink"),
            Self::Lavender => named("snap.lavender.ink"),
            Self::Green => named("snap.green.ink"),
            Self::Peach => named("snap.peach.ink"),
            Self::Neutral => tok::TEXT_SECONDARY,
        }
    }
}

fn named(name: &str) -> ColorToken {
    ColorToken(token(name))
}

/// Registers the themes and follows Windows' light or dark while the returned
/// effect lives. A contrast theme's own colours reach only what an app leaves
/// to zgx, so under one the look is zgx's, on the defaults declared here.
/// The glass is solid unless something `blurred` is behind it, and with
/// Windows' Transparency effects off.
#[must_use]
pub fn install(
    runtime: &Runtime,
    themes: &Rc<Themes>,
    blurred: Signal<bool>,
    appearance: Signal<Appearance>,
) -> Effect {
    for (token, default) in [
        (glass(), tok::BACKGROUND),
        (ember(), tok::BACKGROUND),
        (wash(), tok::SURFACE_BASE),
        (edge(), tok::BORDER),
        (Tone::Blue.fill(), tok::SURFACE_BASE),
        (Tone::Blue.ink(), tok::TEXT_PRIMARY),
        (Tone::Lavender.fill(), tok::SURFACE_BASE),
        (Tone::Lavender.ink(), tok::TEXT_PRIMARY),
        (Tone::Green.fill(), tok::SURFACE_BASE),
        (Tone::Green.ink(), tok::TEXT_PRIMARY),
        (Tone::Peach.fill(), tok::SURFACE_BASE),
        (Tone::Peach.ink(), tok::TEXT_PRIMARY),
    ] {
        themes.declare(token, default);
    }
    let themes = themes.clone();
    let mut registered = None;
    runtime.effect(move || {
        let preferences = themes.system_preferences();
        let appearance = appearance.get();
        let solid = preferences.reduced_transparency
            || !blurred.get()
            || appearance.background == Background::Solid;
        if registered != Some((appearance, solid)) {
            registered = Some((appearance, solid));
            for theme in palettes(appearance, solid) {
                themes.register(theme);
            }
        }
        themes.follow_system(Some(if preferences.increased_contrast {
            (zgx::theme::DARK, zgx::theme::LIGHT)
        } else {
            match appearance.theme {
                ThemeChoice::System => (DARK, LIGHT),
                ThemeChoice::Dark => (DARK, DARK),
                ThemeChoice::Light => (LIGHT, LIGHT),
            }
        }));
    })
}

/// An accent's colour on dark and on light.
pub fn accent_colors(accent: Accent) -> (Color, Color) {
    let (dark, light) = match accent {
        Accent::Orange => (0xff8054, 0xb83f14),
        Accent::Blue => (0x8ab7ff, 0x245bab),
        Accent::Teal => (0x65d5c8, 0x09685d),
        Accent::Violet => (0xc6afff, 0x6240a6),
        Accent::Slate => (0xc2cbe0, 0x47556e),
    };
    (hex(dark), hex(light))
}

fn palettes(appearance: Appearance, solid: bool) -> [Theme; 2] {
    let (dark_accent, light_accent) = accent_colors(appearance.accent);
    let through = f32::from(appearance.transparency.min(Appearance::MAX_TRANSPARENCY)) / 100.;
    let tint = |through: f32| {
        if solid {
            255
        } else {
            (255. * (1. - through)).round() as u8
        }
    };
    let ember_color = |color: Color| {
        if appearance.glow {
            color
        } else {
            alpha(color, 0.)
        }
    };
    let orange = appearance.accent == Accent::Orange;
    let dark = Theme::new(DARK, ThemeKind::Dark)
        .extending(zgx::theme::DARK)
        .with(tok::TEXT_PRIMARY, hex(0xf4f4f7))
        .with(tok::TEXT_SECONDARY, hex(0xb6b7c2))
        .with(tok::TEXT_TERTIARY, hex(0xb6b7c2))
        .with(tok::BORDER_SUBTLE, Color(255, 255, 255, 28))
        .with(tok::BORDER, hex(0x303139))
        .with(tok::BORDER_STRONG, hex(0x5b5e6b))
        .with(tok::SURFACE_RAISED, hex(0x1f2027))
        .with(tok::SURFACE_BASE, hex(0x1b1c23))
        .with(tok::ACCENT, dark_accent)
        .with(tok::ACCENT_HOVER, mix(dark_accent, WHITE, 0.08))
        .with(tok::ACCENT_TEXT, hex(0x101115))
        .with(tok::FOCUS_RING, dark_accent)
        .with(tok::SELECTION_ITEM, alpha(dark_accent, 0.19))
        .with(tok::DANGER, hex(0xff8b86))
        .with(tok::SCROLLBAR_THUMB, Color(255, 255, 255, 64))
        .with(glass(), Color(18, 19, 23, tint(through)))
        .with(ember(), ember_color(dark_accent))
        .with(wash(), Color(255, 255, 255, 20))
        .with(edge(), Color(255, 255, 255, 46))
        .with(Tone::Blue.fill(), Color(128, 157, 248, 46))
        .with(Tone::Blue.ink(), hex(0x9db3ff))
        .with(Tone::Lavender.fill(), Color(184, 164, 255, 46))
        .with(Tone::Lavender.ink(), hex(0xc6b6ff))
        .with(Tone::Green.fill(), Color(118, 215, 182, 41))
        .with(Tone::Green.ink(), hex(0x76d7b6))
        .with(Tone::Peach.fill(), Color(255, 128, 84, 46))
        .with(Tone::Peach.ink(), hex(0xffb284));
    let light = Theme::new(LIGHT, ThemeKind::Light)
        .extending(zgx::theme::LIGHT)
        .with(tok::TEXT_PRIMARY, hex(0x0a1220))
        .with(tok::TEXT_SECONDARY, hex(0x3d4a5e))
        .with(tok::TEXT_TERTIARY, hex(0x3d4a5e))
        .with(tok::BORDER_SUBTLE, Color(10, 18, 32, 31))
        .with(tok::BORDER, hex(0xbcc8d8))
        .with(tok::BORDER_STRONG, hex(0x8796ab))
        .with(tok::SURFACE_RAISED, hex(0xffffff))
        .with(tok::SURFACE_BASE, hex(0xffffff))
        .with(tok::ACCENT, light_accent)
        .with(tok::ACCENT_HOVER, mix(light_accent, BLACK, 0.08))
        .with(tok::ACCENT_TEXT, hex(0xffffff))
        .with(tok::FOCUS_RING, light_accent)
        // The light orange is a brown: washed out it needs its own peach.
        .with(
            tok::SELECTION_ITEM,
            if orange {
                Color(255, 190, 160, 128)
            } else {
                alpha(light_accent, 0.17)
            },
        )
        .with(tok::DANGER, hex(0xc42121))
        .with(tok::SCROLLBAR_THUMB, Color(10, 18, 32, 72))
        .with(glass(), Color(250, 251, 253, tint(through * 0.75)))
        .with(ember(), ember_color(mix(light_accent, WHITE, 0.3)))
        .with(wash(), Color(10, 18, 32, 15))
        .with(edge(), Color(255, 255, 255, 230))
        .with(Tone::Blue.fill(), hex(0xdfe8ff))
        .with(Tone::Blue.ink(), hex(0x345abf))
        .with(Tone::Lavender.fill(), hex(0xebe3ff))
        .with(Tone::Lavender.ink(), hex(0x7043bd))
        .with(Tone::Green.fill(), hex(0xd6efe6))
        .with(Tone::Green.ink(), hex(0x047857))
        .with(Tone::Peach.fill(), hex(0xffe0d2))
        .with(Tone::Peach.ink(), hex(0x984516));
    [dark, light].map(|theme| {
        theme
            .with(tok::FONT_SANS, FontFamily::from("Geist"))
            .with(tok::FONT_MONO, FontFamily::from("Geist Mono"))
    })
}

fn hex(value: u32) -> Color {
    zgx::style::rgb(value)
}
