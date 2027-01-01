//! Emoji and typographic symbol lookup.

use std::sync::LazyLock;

/// One searchable emoji or symbol.
pub struct Entry {
    /// Pasted text (the emoji or the symbol itself).
    pub text: &'static str,
    /// Text shown in the row's icon; differs from `text` for invisible symbols.
    pub shown: &'static str,
    /// Searchable English name.
    pub name: &'static str,
    /// GitHub-style shortcodes, without colons.
    pub shortcodes: Vec<&'static str>,
    /// Skin-tone variants beyond the default, as `(label, text)`.
    pub tones: Vec<(String, String)>,
    /// Frecency key.
    pub id: String,
}

static ENTRIES: LazyLock<Vec<Entry>> = LazyLock::new(|| {
    let mut entries: Vec<Entry> = emojis::iter()
        .map(|emoji| {
            let text = emoji.as_str();
            let tones = emoji
                .skin_tones()
                .into_iter()
                .flatten()
                .filter_map(|variant| {
                    let tone = variant.skin_tone()?;
                    (tone != emojis::SkinTone::Default).then(|| {
                        (
                            skin_tone_label(tone).to_owned(),
                            variant.as_str().to_owned(),
                        )
                    })
                })
                .collect();
            Entry {
                text,
                shown: text,
                name: emoji.name(),
                shortcodes: emoji.shortcodes().collect(),
                tones,
                id: format!("emoji:{text}"),
            }
        })
        .collect();
    entries.extend(SYMBOLS.iter().map(|&(text, name)| Entry {
        text,
        shown: if text == "\u{a0}" { "␣" } else { text },
        name,
        shortcodes: Vec::new(),
        tones: Vec::new(),
        id: format!("emoji:{text}"),
    }));
    entries
});

fn skin_tone_label(tone: emojis::SkinTone) -> &'static str {
    use emojis::SkinTone::*;
    match tone {
        Default => "Default",
        Light => "Light",
        MediumLight => "Medium-Light",
        Medium => "Medium",
        MediumDark => "Medium-Dark",
        Dark => "Dark",
        LightAndMediumLight => "Light and Medium-Light",
        LightAndMedium => "Light and Medium",
        LightAndMediumDark => "Light and Medium-Dark",
        LightAndDark => "Light and Dark",
        MediumLightAndLight => "Medium-Light and Light",
        MediumLightAndMedium => "Medium-Light and Medium",
        MediumLightAndMediumDark => "Medium-Light and Medium-Dark",
        MediumLightAndDark => "Medium-Light and Dark",
        MediumAndLight => "Medium and Light",
        MediumAndMediumLight => "Medium and Medium-Light",
        MediumAndMediumDark => "Medium and Medium-Dark",
        MediumAndDark => "Medium and Dark",
        MediumDarkAndLight => "Medium-Dark and Light",
        MediumDarkAndMediumLight => "Medium-Dark and Medium-Light",
        MediumDarkAndMedium => "Medium-Dark and Medium",
        MediumDarkAndDark => "Medium-Dark and Dark",
        DarkAndLight => "Dark and Light",
        DarkAndMediumLight => "Dark and Medium-Light",
        DarkAndMedium => "Dark and Medium",
        DarkAndMediumDark => "Dark and Medium-Dark",
        _ => "Other",
    }
}

/// Every emoji and symbol, emoji first in Unicode order.
pub fn entries() -> &'static [Entry] {
    &ENTRIES
}

const SYMBOLS: &[(&str, &str)] = &[
    ("→", "right arrow"),
    ("←", "left arrow"),
    ("↑", "up arrow"),
    ("↓", "down arrow"),
    ("↔", "left-right arrow"),
    ("⇒", "right double arrow"),
    ("•", "bullet"),
    ("·", "middle dot"),
    ("…", "ellipsis"),
    ("–", "en dash"),
    ("—", "em dash"),
    ("©", "copyright sign"),
    ("®", "registered sign"),
    ("™", "trade mark sign"),
    ("°", "degree sign"),
    ("±", "plus-minus sign"),
    ("×", "multiplication sign"),
    ("÷", "division sign"),
    ("≈", "almost equal to"),
    ("≠", "not equal to"),
    ("≤", "less than or equal to"),
    ("≥", "greater than or equal to"),
    ("∞", "infinity"),
    ("√", "square root"),
    ("π", "pi"),
    ("µ", "micro sign"),
    ("∑", "summation"),
    ("Δ", "delta"),
    ("Ω", "ohm sign"),
    ("€", "euro sign"),
    ("£", "pound sign"),
    ("¥", "yen sign"),
    ("₹", "indian rupee sign"),
    ("₩", "won sign"),
    ("₿", "bitcoin sign"),
    ("¢", "cent sign"),
    ("§", "section sign"),
    ("¶", "pilcrow sign"),
    ("†", "dagger"),
    ("✓", "check mark"),
    ("✗", "ballot x"),
    ("★", "black star"),
    ("☆", "white star"),
    ("«", "left double angle quote"),
    ("»", "right double angle quote"),
    ("“", "left double quotation mark"),
    ("”", "right double quotation mark"),
    ("‘", "left single quotation mark"),
    ("’", "right single quotation mark"),
    ("½", "one half"),
    ("¼", "one quarter"),
    ("¾", "three quarters"),
    ("²", "superscript two"),
    ("³", "superscript three"),
    ("\u{a0}", "no-break space"),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn emoji_carry_skin_tone_variants_and_symbols_have_none() {
        let entry = entries()
            .iter()
            .find(|entry| entry.text == "🙌")
            .expect("raised hands emoji");
        let labels: Vec<&str> = entry
            .tones
            .iter()
            .map(|(label, _)| label.as_str())
            .collect();
        assert_eq!(
            labels,
            ["Light", "Medium-Light", "Medium", "Medium-Dark", "Dark"]
        );
        assert_eq!(entry.tones[0].1, "🙌🏻");
        assert_eq!(entry.tones[4].1, "🙌🏿");

        let couple = entries()
            .iter()
            .find(|entry| entry.text == "👩‍❤️‍👨")
            .expect("couple emoji");
        assert!(
            couple
                .tones
                .iter()
                .any(|(label, text)| label == "Dark and Medium-Light" && !text.is_empty())
        );

        let arrow = entries()
            .iter()
            .find(|entry| entry.text == "→")
            .expect("right arrow symbol");
        assert!(arrow.tones.is_empty());
    }
}
