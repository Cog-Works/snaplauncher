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
    /// Frecency key.
    pub id: String,
}

static ENTRIES: LazyLock<Vec<Entry>> = LazyLock::new(|| {
    let mut entries: Vec<Entry> = emojis::iter()
        .map(|emoji| {
            let text = emoji.as_str();
            Entry {
                text,
                shown: text,
                name: emoji.name(),
                shortcodes: emoji.shortcodes().collect(),
                id: format!("emoji:{text}"),
            }
        })
        .collect();
    entries.extend(SYMBOLS.iter().map(|&(text, name)| Entry {
        text,
        shown: if text == "\u{a0}" { "␣" } else { text },
        name,
        shortcodes: Vec::new(),
        id: format!("emoji:{text}"),
    }));
    entries
});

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
