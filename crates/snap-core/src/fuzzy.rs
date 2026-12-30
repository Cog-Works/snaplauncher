//! Fuzzy matching.

const EXACT: u32 = 10_000;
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
    if query.is_empty() {
        return Some(0);
    }
    if query.is_ascii() && text.is_ascii() {
        return score_ascii(query.as_bytes(), text.as_bytes());
    }
    let q = normalize(query);
    let t = normalize(text);
    score_chars(&q.chars, &t.chars, &t.starts)
}

/// Whether `text` holds `query` as it is typed, by `score`'s folding: for long
/// text, where nearly any query is a subsequence.
pub fn contains(query: &str, text: &str) -> bool {
    if query.is_ascii() && text.is_ascii() {
        let (q, t) = (query.as_bytes(), text.as_bytes());
        let Some(&first) = q.first() else { return true };
        let (lower, upper) = (first.to_ascii_lowercase(), first.to_ascii_uppercase());
        return t.len() >= q.len()
            && (0..=t.len() - q.len()).any(|i| {
                (t[i] == lower || t[i] == upper) && t[i..i + q.len()].eq_ignore_ascii_case(q)
            });
    }
    let (q, t) = (normalize(query), normalize(text));
    q.chars.is_empty() || t.chars.windows(q.chars.len()).any(|w| w == q.chars)
}

fn score_ascii(q: &[u8], t: &[u8]) -> Option<u32> {
    if q.len() > t.len() {
        return None;
    }
    // Every tier below is also a subsequence, so most candidates end here.
    let mut qi = 0;
    let mut first = 0usize;
    let mut last = 0usize;
    for (i, &b) in t.iter().enumerate() {
        if qi < q.len() && b.eq_ignore_ascii_case(&q[qi]) {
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
    if q.len() == t.len() && t.eq_ignore_ascii_case(q) {
        return Some(EXACT);
    }
    if t[..q.len()].eq_ignore_ascii_case(q) {
        return Some(PREFIX + BONUS_SPAN * q.len() as u32 / t.len() as u32);
    }
    if t.len() > q.len() {
        for i in 1..=t.len() - q.len() {
            if is_word_start_ascii(t, i) && t[i..i + q.len()].eq_ignore_ascii_case(q) {
                return Some(WORD_PREFIX + BONUS_SPAN * q.len() as u32 / t.len() as u32);
            }
        }
    }

    let mut qi = 0;
    let mut words = 0u32;
    for i in 0..t.len() {
        if !is_word_start_ascii(t, i) {
            continue;
        }
        words += 1;
        if qi < q.len() && t[i].eq_ignore_ascii_case(&q[qi]) {
            qi += 1;
        }
    }
    if qi == q.len() {
        return Some(ACRONYM + BONUS_SPAN * q.len() as u32 / words.max(1));
    }

    if t.windows(q.len()).any(|w| w.eq_ignore_ascii_case(q)) {
        return Some(SUBSTRING + BONUS_SPAN * q.len() as u32 / t.len() as u32);
    }

    let span = last - first + 1;
    let gaps = span - q.len();
    let penalty = (BONUS_SPAN * gaps as u32 / t.len() as u32).min(BONUS_SPAN);
    Some(SUBSEQUENCE + BONUS_SPAN - penalty)
}

fn is_word_start_ascii(t: &[u8], i: usize) -> bool {
    i == 0
        || !t[i - 1].is_ascii_alphanumeric()
        || (t[i - 1].is_ascii_lowercase() && t[i].is_ascii_uppercase())
}

fn score_chars(q: &[char], t: &[char], starts: &[bool]) -> Option<u32> {
    if q.len() > t.len() {
        return None;
    }
    if q.len() == t.len() && q == t {
        return Some(EXACT);
    }
    if t.starts_with(q) {
        return Some(PREFIX + BONUS_SPAN * q.len() as u32 / t.len() as u32);
    }
    if t.len() > q.len() {
        for i in 1..=t.len() - q.len() {
            if starts[i] && t[i..i + q.len()] == *q {
                return Some(WORD_PREFIX + BONUS_SPAN * q.len() as u32 / t.len() as u32);
            }
        }
    }

    let mut qi = 0;
    let mut words = 0u32;
    for (i, &start) in starts.iter().enumerate() {
        if !start {
            continue;
        }
        words += 1;
        if qi < q.len() && t[i] == q[qi] {
            qi += 1;
        }
    }
    if qi == q.len() {
        return Some(ACRONYM + BONUS_SPAN * q.len() as u32 / words.max(1));
    }

    if t.windows(q.len()).any(|w| w == q) {
        return Some(SUBSTRING + BONUS_SPAN * q.len() as u32 / t.len() as u32);
    }

    let mut qi = 0;
    let mut first = 0usize;
    let mut last = 0usize;
    for (i, &c) in t.iter().enumerate() {
        if qi < q.len() && c == q[qi] {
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
    let span = last - first + 1;
    let gaps = span - q.len();
    let penalty = (BONUS_SPAN * gaps as u32 / t.len() as u32).min(BONUS_SPAN);
    Some(SUBSEQUENCE + BONUS_SPAN - penalty)
}

struct Normalized {
    chars: Vec<char>,
    starts: Vec<bool>,
}

fn normalize(s: &str) -> Normalized {
    let mut chars = Vec::with_capacity(s.len());
    let mut starts = Vec::with_capacity(s.len());
    let mut prev_raw: Option<char> = None;
    let mut after_sep = true;
    for raw in s.chars() {
        let Some(folded) = fold_char(raw) else {
            continue;
        };
        let camel = prev_raw.is_some_and(|p| p.is_lowercase() && raw.is_uppercase());
        let start = chars.is_empty() || after_sep || camel;
        chars.push(folded);
        starts.push(start);
        after_sep = !folded.is_alphanumeric();
        prev_raw = Some(raw);
    }
    Normalized { chars, starts }
}

fn fold_char(c: char) -> Option<char> {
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
    fn case_and_diacritics_ignored() {
        assert_eq!(score("cafe", "Café"), Some(EXACT));
        assert_eq!(score("RESUME", "Résumé"), Some(EXACT));
        assert_eq!(score("cafe", "cafe\u{0301}"), Some(EXACT));
        assert_eq!(score("VSC", "Visual Studio Code").unwrap(), score("vsc", "Visual Studio Code").unwrap());
        assert!(score("github", "GitHub Desktop").is_some());
        assert!(score("desktop", "GitHub Desktop").is_some());
    }
}
