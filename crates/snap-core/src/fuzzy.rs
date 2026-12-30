//! Fuzzy matching.

use std::borrow::Cow;
use std::str::Chars;

pub(crate) const EXACT: u32 = 10_000;
const PREFIX: u32 = 8_000;
const WORD_PREFIX: u32 = 6_500;
const ACRONYM: u32 = 5_000;
pub(crate) const SUBSTRING: u32 = 3_500;
const SUBSEQUENCE: u32 = 1_500;
const BONUS_SPAN: u32 = 999;

/// How well `query` matches `text`; None when it doesn't. Higher is better.
/// Case- and diacritic-insensitive. Order: exact > prefix > word prefix >
/// acronym ("vsc" for "Visual Studio Code") > substring > subsequence.
/// An empty query is Some(0). Allocates nothing per call for ASCII.
pub fn score(query: &str, text: &str) -> Option<u32> {
    Query::new(query).score(text)
}

/// Whether `text` holds `query` as it is typed, by `score`'s folding: for long
/// text, where nearly any query is a subsequence.
pub fn contains(query: &str, text: &str) -> bool {
    Query::new(query).contains(text)
}

/// A query prepared once for matching many candidates. ASCII stays borrowed;
/// other queries may fold to ASCII and use the same byte comparisons.
pub(crate) struct Query<'a> {
    needle: Cow<'a, str>,
    len: usize,
    raw_empty: bool,
}

impl<'a> Query<'a> {
    pub(crate) fn new(raw: &'a str) -> Self {
        if raw.is_ascii() {
            return Self {
                needle: Cow::Borrowed(raw),
                len: raw.len(),
                raw_empty: raw.is_empty(),
            };
        }
        let mut needle = String::with_capacity(raw.len());
        let mut len = 0;
        for c in raw.chars().filter_map(fold_char) {
            needle.push(c);
            len += 1;
        }
        Self {
            needle: Cow::Owned(needle),
            len,
            raw_empty: false,
        }
    }

    /// A case-folded needle for searching text already normalized by `fold_char`.
    pub(crate) fn folded(&self) -> Cow<'_, str> {
        if self.needle.bytes().any(|b| b.is_ascii_uppercase()) {
            Cow::Owned(self.needle.to_ascii_lowercase())
        } else {
            Cow::Borrowed(&self.needle)
        }
    }

    pub(crate) fn score(&self, text: &str) -> Option<u32> {
        if self.raw_empty {
            return Some(0);
        }
        // A nonempty query of combining marks used to compare as a folded
        // empty slice: exact against another empty slice, prefix otherwise.
        if self.len == 0 {
            return Some(if text.chars().all(is_combining_mark) {
                EXACT
            } else {
                PREFIX
            });
        }
        if self.len > text.len() {
            return None;
        }
        if text.is_ascii() {
            // A remaining multibyte character cannot match ASCII text.
            if self.len != self.needle.len() {
                return None;
            }
            return score_ascii(self.needle.as_bytes(), text.as_bytes());
        }
        self.score_unicode(text)
    }

    pub(crate) fn contains_ascii(&self, text: &str) -> bool {
        if self.len == 0 {
            return true;
        }
        if self.len != self.needle.len() || self.len > text.len() {
            return false;
        }
        let q = self.needle.as_bytes();
        let bytes = text.as_bytes();
        if bytes.len() >= 128 {
            // Look for the query's rarest byte where it would have to be, and
            // compare only there; keeps overlapping and final matches.
            let at = (0..q.len()).min_by_key(|&i| commonness(q[i])).unwrap_or(0);
            let places = &bytes[at..=at + bytes.len() - q.len()];
            return memchr::memchr2_iter(
                q[at].to_ascii_lowercase(),
                q[at].to_ascii_uppercase(),
                places,
            )
            .any(|i| bytes[i..i + q.len()].eq_ignore_ascii_case(q));
        }
        bytes
            .windows(q.len())
            .any(|w| w[0].eq_ignore_ascii_case(&q[0]) && w[1..].eq_ignore_ascii_case(&q[1..]))
    }

    pub(crate) fn contains(&self, text: &str) -> bool {
        if self.len == 0 {
            return true;
        }
        if self.len > text.len() {
            return false;
        }
        if text.is_ascii() {
            return self.contains_ascii(text);
        }

        let mut q = self.needle.chars();
        let Some(first) = q.next() else { return true };
        let mut t = text.chars();
        while let Some(raw) = t.next() {
            if fold_char(raw) == Some(first.to_ascii_lowercase())
                && matches_tail(q.clone(), t.clone())
            {
                return true;
            }
        }
        false
    }

    fn score_unicode(&self, text: &str) -> Option<u32> {
        let mut tail = self.needle.chars();
        let first = tail.next()?.to_ascii_lowercase();
        let mut subsequence = self.needle.chars().peekable();
        let mut acronym = subsequence.clone();
        let mut span_start = None;
        let mut span_end = 0;
        let mut substring = false;
        let mut words = 0;
        let mut len = 0;
        let mut prev_raw: Option<char> = None;
        let mut after_sep = true;
        let mut t = text.chars();
        while let Some(raw) = t.next() {
            let Some(c) = fold_char(raw) else {
                continue;
            };
            let start =
                after_sep || prev_raw.is_some_and(|p| p.is_lowercase() && raw.is_uppercase());
            prev_raw = Some(raw);
            after_sep = !c.is_alphanumeric();

            if subsequence
                .next_if(|q| q.eq_ignore_ascii_case(&c))
                .is_some()
            {
                span_start.get_or_insert(len);
                span_end = len + 1;
            }
            if start {
                words += 1;
                acronym.next_if(|q| q.eq_ignore_ascii_case(&c));
            }
            if (start || !substring) && c == first && matches_tail(tail.clone(), t.clone()) {
                if start {
                    // Only the folded length is needed once the best tier is known.
                    let total = len + 1 + t.filter_map(fold_char).count();
                    if self.len == total {
                        return Some(EXACT);
                    }
                    let tier = if len == 0 { PREFIX } else { WORD_PREFIX };
                    return Some(tier + bonus(self.len, total));
                }
                substring = true;
            }
            len += 1;
        }
        if subsequence.next().is_some() {
            return None;
        }
        if acronym.next().is_none() {
            return Some(ACRONYM + bonus(self.len, words));
        }
        if substring {
            return Some(SUBSTRING + bonus(self.len, len));
        }
        Some(subsequence_score(span_end - span_start? - self.len, len))
    }
}

// Probe a contiguous match without materializing the text or advancing the
// search cursor: a failed match may overlap the next one.
fn matches_tail(mut query: Chars<'_>, text: Chars<'_>) -> bool {
    let mut folded = text.filter_map(fold_char);
    query.all(|q| folded.next() == Some(q.to_ascii_lowercase()))
}

fn bonus(matched: usize, total: usize) -> u32 {
    BONUS_SPAN * matched as u32 / total as u32
}

fn subsequence_score(gaps: usize, len: usize) -> u32 {
    SUBSEQUENCE + BONUS_SPAN - bonus(gaps, len).min(BONUS_SPAN)
}

fn score_ascii(q: &[u8], t: &[u8]) -> Option<u32> {
    // Every tier below is also a subsequence, so most candidates end here.
    let mut qi = 0;
    let mut first = 0usize;
    let mut last = 0usize;
    for (i, &b) in t.iter().enumerate() {
        if b.eq_ignore_ascii_case(&q[qi]) {
            if qi == 0 {
                first = i;
            }
            last = i;
            qi += 1;
            if qi == q.len() {
                break;
            }
        }
    }
    if qi != q.len() {
        return None;
    }
    // Greedy matching found the earliest possible end of a full match.
    if q.len() == t.len() {
        return Some(EXACT);
    }
    let earliest = last + 1 - q.len();
    if earliest == 0 {
        return Some(PREFIX + bonus(q.len(), t.len()));
    }

    let mut initials = 0;
    let mut words = 0;
    let mut substring = false;
    for (i, &b) in t.iter().enumerate() {
        let start = is_word_start_ascii(t, i);
        if start {
            words += 1;
            if initials < q.len() && b.eq_ignore_ascii_case(&q[initials]) {
                initials += 1;
            }
        }
        if (start || !substring)
            && i >= earliest
            && i <= t.len() - q.len()
            && b.eq_ignore_ascii_case(&q[0])
            && t[i + 1..i + q.len()].eq_ignore_ascii_case(&q[1..])
        {
            if start {
                return Some(WORD_PREFIX + bonus(q.len(), t.len()));
            }
            substring = true;
        }
    }
    if initials == q.len() {
        return Some(ACRONYM + bonus(q.len(), words));
    }
    if substring {
        return Some(SUBSTRING + bonus(q.len(), t.len()));
    }
    Some(subsequence_score(earliest - first, t.len()))
}

fn is_word_start_ascii(t: &[u8], i: usize) -> bool {
    i == 0
        || !t[i - 1].is_ascii_alphanumeric()
        || (t[i - 1].is_ascii_lowercase() && t[i].is_ascii_uppercase())
}

/// One bit for each kind of character in `text`, folded as a query is. A text
/// missing one of a query's bits can't match it, even as a subsequence.
pub(crate) fn char_mask(text: &str) -> u64 {
    text.chars().filter_map(fold_char).fold(0, |mask, c| {
        mask | 1
            << match c {
                'a'..='z' => c as u32 - 'a' as u32,
                '0'..='9' => 26 + c as u32 - '0' as u32,
                _ if c.is_ascii() => 36 + c as u32 % 27,
                _ => 63,
            }
    })
}

/// Roughly how common a byte is in text and code: lower is rarer.
fn commonness(b: u8) -> u8 {
    match b.to_ascii_lowercase() {
        b' ' | b'e' => 9,
        b't' | b'a' | b'o' | b'i' | b'n' | b's' | b'r' => 8,
        b'h' | b'l' | b'd' | b'c' | b'u' | b'm' => 6,
        b'p' | b'f' | b'g' | b'y' | b'b' | b'w' | b'.' | b',' | b'\n' => 4,
        b'v' | b'k' | b'0'..=b'9' | b'-' | b'_' | b'/' | b'"' | b'(' | b')' => 3,
        _ => 1,
    }
}

pub(crate) fn fold_char(c: char) -> Option<char> {
    if c.is_ascii() {
        return Some(c.to_ascii_lowercase());
    }
    if is_combining_mark(c) {
        return None;
    }
    let lower = c.to_lowercase().next().unwrap_or(c);
    Some(match lower {
        'á' | 'à' | 'â' | 'ä' | 'ã' | 'å' | 'ā' | 'ă' | 'ą' => 'a',
        'ç' | 'ć' | 'č' => 'c',
        'ď' | 'đ' | 'ð' => 'd',
        'é' | 'è' | 'ê' | 'ë' | 'ē' | 'ĕ' | 'ė' | 'ę' | 'ě' => 'e',
        'ĝ' | 'ğ' | 'ġ' | 'ģ' => 'g',
        'ĥ' | 'ħ' => 'h',
        'í' | 'ì' | 'î' | 'ï' | 'ĩ' | 'ī' | 'ĭ' | 'į' | 'ı' => 'i',
        'ĵ' => 'j',
        'ķ' => 'k',
        'ĺ' | 'ļ' | 'ľ' | 'ŀ' | 'ł' => 'l',
        'ñ' | 'ń' | 'ņ' | 'ň' | 'ŉ' => 'n',
        'ó' | 'ò' | 'ô' | 'ö' | 'õ' | 'ø' | 'ō' | 'ŏ' | 'ő' => 'o',
        'ŕ' | 'ŗ' | 'ř' => 'r',
        'ś' | 'ŝ' | 'ş' | 'š' => 's',
        'ß' => 's',
        'ţ' | 'ť' | 'ŧ' => 't',
        'ú' | 'ù' | 'û' | 'ü' | 'ũ' | 'ū' | 'ŭ' | 'ů' | 'ű' | 'ų' => 'u',
        'ŵ' => 'w',
        'ý' | 'ÿ' | 'ŷ' => 'y',
        'ź' | 'ż' | 'ž' => 'z',
        'æ' => 'a',
        'œ' => 'o',
        other => other,
    })
}

fn is_combining_mark(c: char) -> bool {
    matches!(c as u32, 0x0300..=0x036F | 0x1AB0..=0x1AFF | 0x1DC0..=0x1DFF | 0x20D0..=0x20FF | 0xFE20..=0xFE2F)
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranking_order() {
        let exact = score("vsc", "vsc").unwrap();
        let prefix = score("vsc", "vscode").unwrap();
        let word = score("vsc", "my vsc thing").unwrap();
        let acronym = score("vsc", "Visual Studio Code").unwrap();
        let substring = score("vsc", "xvscz").unwrap();
        let subsequence = score("vsc", "vaxsxc").unwrap();
        assert!(exact > prefix, "{exact} <= {prefix}");
        assert!(prefix > word, "{prefix} <= {word}");
        assert!(word > acronym, "{word} <= {acronym}");
        assert!(acronym > substring, "{acronym} <= {substring}");
        assert!(substring > subsequence, "{substring} <= {subsequence}");
        assert_eq!(score("", "anything"), Some(0));
        assert_eq!(score("zzz", "abc"), None);
    }

    #[test]
    fn prepared_queries_keep_the_same_tiers_across_ascii_and_unicode() {
        for raw in ["AB", "Áb", "a\u{301}b"] {
            let query = Query::new(raw);
            for (text, expected, contiguous) in [
                ("ab", Some(EXACT), true),
                ("A\u{301}B", Some(EXACT), true),
                ("Ábc", Some(PREFIX + 666), true),
                ("xab Ab", Some(WORD_PREFIX + 333), true),
                ("xa\u{301}b Áb", Some(WORD_PREFIX + 333), true),
                ("axBy ab", Some(WORD_PREFIX + 285), true),
                ("aabB", Some(ACRONYM + 999), true),
                ("áa\u{301}bB", Some(ACRONYM + 999), true),
                ("á\u{301}By", Some(PREFIX + 666), true),
                ("áx\u{301}By c", Some(ACRONYM + 666), false),
                ("xaab", Some(SUBSTRING + 499), true),
                ("xááb", Some(SUBSTRING + 499), true),
                ("axaabx", Some(SUBSTRING + 333), true),
                ("xaxxb", Some(SUBSEQUENCE + 600), false),
                ("xáxxb", Some(SUBSEQUENCE + 600), false),
                ("á\u{301}", None, false),
                ("", None, false),
            ] {
                assert_eq!(query.score(text), expected, "{raw:?} in {text:?}");
                assert_eq!(query.contains(text), contiguous, "{raw:?} in {text:?}");
            }
        }
    }

    #[test]
    fn empty_and_combining_only_queries_have_distinct_scores() {
        let empty = Query::new("");
        let marks = Query::new("\u{301}\u{20dd}");
        for (text, expected) in [
            ("", EXACT),
            ("\u{300}", EXACT),
            ("a", PREFIX),
            ("é", PREFIX),
        ] {
            assert_eq!(empty.score(text), Some(0));
            assert_eq!(marks.score(text), Some(expected));
            assert!(empty.contains(text));
            assert!(marks.contains(text));
        }
    }

    #[test]
    fn non_ascii_query_can_overlap_a_failed_match() {
        let query = Query::new("Жя");
        assert_eq!(query.score("жж\u{301}Я"), Some(ACRONYM + 999));
        assert!(query.contains("жж\u{301}Я"));
        assert_eq!(query.score("zhya"), None);
        assert!(!query.contains("zhya"));
    }

    #[test]
    fn long_ascii_contains_checks_last_position_overlaps_and_punctuation() {
        let text = format!("{};aAbC", "0".repeat(512));
        assert!(contains("ABC", &text));
        assert!(contains(";A", &text));
        assert!(contains("c", &text));
        assert!(!contains("abcd", &text));
        assert!(!contains("ж", &text));
    }

    #[test]
    fn case_and_diacritics_ignored() {
        assert_eq!(score("cafe", "Café"), Some(EXACT));
        assert_eq!(score("RESUME", "Résumé"), Some(EXACT));
        assert_eq!(score("cafe", "cafe\u{0301}"), Some(EXACT));
        assert_eq!(
            score("VSC", "Visual Studio Code").unwrap(),
            score("vsc", "Visual Studio Code").unwrap()
        );
        assert!(score("github", "GitHub Desktop").is_some());
        assert!(score("desktop", "GitHub Desktop").is_some());
    }
}
