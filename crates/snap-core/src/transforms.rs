//! Text transformations, hashing, base64 and the password generator.
use serde_json::Value;

/// Supported inline text transformations.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Transform {
    /// Uppercase everything.
    Upper,
    /// Lowercase everything.
    Lower,
    /// Capitalize each word.
    Title,
    /// Trim leading and trailing whitespace.
    Trim,
    /// Pretty-print JSON.
    JsonPretty,
    /// Percent-encode a URL component.
    UrlEncode,
    /// Decode percent-encoded text.
    UrlDecode,
    /// Base64-encode UTF-8 text.
    Base64Encode,
    /// Decode base64 into UTF-8 text.
    Base64Decode,
    /// SHA-256 hex digest.
    Sha256,
    /// SHA-1 hex digest.
    Sha1,
    /// MD5 hex digest.
    Md5,
}

/// Human-readable name of a transformation, used as its label and keyword.
pub fn name(transform: Transform) -> &'static str {
    match transform {
        Transform::Upper => "Uppercase",
        Transform::Lower => "Lowercase",
        Transform::Title => "Title Case",
        Transform::Trim => "Trim",
        Transform::JsonPretty => "JSON Pretty",
        Transform::UrlEncode => "URL Encode",
        Transform::UrlDecode => "URL Decode",
        Transform::Base64Encode => "Base64 Encode",
        Transform::Base64Decode => "Base64 Decode",
        Transform::Sha256 => "SHA-256",
        Transform::Sha1 => "SHA-1",
        Transform::Md5 => "MD5",
    }
}

/// Prefixes recognised in the launcher search box.
/// Prefixes recognised in the launcher search box.
const PREFIXES: [(&str, Transform); 12] = [
    ("upper:", Transform::Upper),
    ("lower:", Transform::Lower),
    ("title:", Transform::Title),
    ("trim:", Transform::Trim),
    ("json:", Transform::JsonPretty),
    ("urlenc:", Transform::UrlEncode),
    ("urldec:", Transform::UrlDecode),
    ("b64enc:", Transform::Base64Encode),
    ("b64dec:", Transform::Base64Decode),
    ("sha256:", Transform::Sha256),
    ("sha1:", Transform::Sha1),
    ("md5:", Transform::Md5),
];

/// Returns the transform and its input when the query starts with a known prefix.
pub fn parse_prefix(query: &str) -> Option<(Transform, &str)> {
    let lower = query.trim_start().to_ascii_lowercase();
    for (prefix, transform) in PREFIXES {
        if lower.starts_with(prefix) {
            let input = query.trim_start().get(prefix.len()..)?;
            return Some((transform, input));
        }
    }
    None
}

/// Applies a transformation to text.
pub fn apply(transform: Transform, input: &str) -> Result<String, String> {
    match transform {
        Transform::Upper => Ok(input.to_uppercase()),
        Transform::Lower => Ok(input.to_lowercase()),
        Transform::Title => Ok(title_case(input)),
        Transform::Trim => Ok(input.trim().to_owned()),
        Transform::JsonPretty => serde_json::from_str::<Value>(input)
            .map(|value| serde_json::to_string_pretty(&value).unwrap_or_default())
            .map_err(|error| format!("Invalid JSON: {error}")),
        Transform::UrlEncode => Ok(percent_encode(input)),
        Transform::UrlDecode => percent_decode(input),
        Transform::Base64Encode => Ok(base64_encode(input.as_bytes())),
        Transform::Base64Decode => {
            let bytes = base64_decode(input)?;
            String::from_utf8(bytes).map_err(|_| "Base64 is not valid UTF-8 text.".to_owned())
        }
        Transform::Sha256 => Ok(hex(&sha256(input.as_bytes()))),
        Transform::Sha1 => Ok(hex(&sha1(input.as_bytes()))),
        Transform::Md5 => Ok(hex(&md5(input.as_bytes()))),
    }
}

fn title_case(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut start_word = true;
    for ch in input.chars() {
        if ch.is_alphanumeric() {
            if start_word {
                out.extend(ch.to_uppercase());
            } else {
                out.extend(ch.to_lowercase());
            }
            start_word = false;
        } else {
            out.push(ch);
            start_word = true;
        }
    }
    out
}

fn percent_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for byte in input.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(char::from(byte));
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

fn percent_decode(input: &str) -> Result<String, String> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = input
                .get(i + 1..i + 3)
                .ok_or_else(|| "Incomplete percent escape.".to_owned())?;
            let value =
                u8::from_str_radix(hex, 16).map_err(|_| "Invalid percent escape.".to_owned())?;
            out.push(value);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).map_err(|_| "Decoded text is not valid UTF-8.".to_owned())
}

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

fn base64_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0];
        let b1 = chunk.get(1).copied().unwrap_or(0);
        let b2 = chunk.get(2).copied().unwrap_or(0);
        out.push(char::from(B64[usize::from(b0 >> 2)]));
        out.push(char::from(B64[usize::from(((b0 & 0x03) << 4) | (b1 >> 4))]));
        out.push(if chunk.len() > 1 {
            char::from(B64[usize::from(((b1 & 0x0f) << 2) | (b2 >> 6))])
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            char::from(B64[usize::from(b2 & 0x3f)])
        } else {
            '='
        });
    }
    out
}

fn base64_decode(input: &str) -> Result<Vec<u8>, String> {
    let mut clean: Vec<u8> = input.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    if !clean.len().is_multiple_of(4) {
        return Err("Base64 length must be a multiple of 4.".to_owned());
    }
    let mut out = Vec::with_capacity(clean.len() / 4 * 3);
    for chunk in clean.chunks(4) {
        let mut values = [0u8; 4];
        let mut padding = 0;
        for (index, byte) in chunk.iter().copied().enumerate() {
            if byte == b'=' {
                padding += 1;
                values[index] = 0;
            } else {
                values[index] = match byte {
                    b'A'..=b'Z' => byte - b'A',
                    b'a'..=b'z' => byte - b'a' + 26,
                    b'0'..=b'9' => byte - b'0' + 52,
                    b'+' => 62,
                    b'/' => 63,
                    _ => return Err("Invalid base64 character.".to_owned()),
                };
            }
        }
        if padding > 2 {
            return Err("Invalid base64 padding.".to_owned());
        }
        out.push((values[0] << 2) | (values[1] >> 4));
        if padding < 2 {
            out.push((values[1] << 4) | (values[2] >> 2));
        }
        if padding < 1 {
            out.push((values[2] << 6) | values[3]);
        }
    }
    clean.clear();
    Ok(out)
}

fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

/// Pure Rust SHA-256 for local text tools.
pub fn sha256(data: &[u8]) -> [u8; 32] {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    let mut msg = data.to_vec();
    let bit_len = (data.len() as u64) * 8;
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());
    for block in msg.as_chunks::<64>().0 {
        let mut w = [0u32; 64];
        for (i, chunk) in block.as_chunks::<4>().0.iter().enumerate() {
            w[i] = u32::from_be_bytes(*chunk);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
        h[5] = h[5].wrapping_add(f);
        h[6] = h[6].wrapping_add(g);
        h[7] = h[7].wrapping_add(hh);
    }
    let mut out = [0u8; 32];
    for (i, word) in h.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
    }
    out
}

/// Pure Rust SHA-1 for local text tools.
pub fn sha1(data: &[u8]) -> [u8; 20] {
    let mut h: [u32; 5] = [0x67452301, 0xefcdab89, 0x98badcfe, 0x10325476, 0xc3d2e1f0];
    let mut msg = data.to_vec();
    let bit_len = (data.len() as u64) * 8;
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());
    for block in msg.as_chunks::<64>().0 {
        let mut w = [0u32; 80];
        for (i, chunk) in block.as_chunks::<4>().0.iter().enumerate() {
            w[i] = u32::from_be_bytes(*chunk);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }
        let [mut a, mut b, mut c, mut d, mut e] = h;
        for (i, &word) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | ((!b) & d), 0x5a827999),
                20..=39 => (b ^ c ^ d, 0x6ed9eba1),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8f1bbcdc),
                _ => (b ^ c ^ d, 0xca62c1d6),
            };
            let temp = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(word);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = temp;
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
    }
    let mut out = [0u8; 20];
    for (i, word) in h.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
    }
    out
}

/// Pure Rust MD5 for local text tools.
pub fn md5(data: &[u8]) -> [u8; 16] {
    const S: [u32; 64] = [
        7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 5, 9, 14, 20, 5, 9, 14, 20, 5,
        9, 14, 20, 5, 9, 14, 20, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 6, 10,
        15, 21, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21,
    ];
    const K: [u32; 64] = [
        0xd76aa478, 0xe8c7b756, 0x242070db, 0xc1bdceee, 0xf57c0faf, 0x4787c62a, 0xa8304613,
        0xfd469501, 0x698098d8, 0x8b44f7af, 0xffff5bb1, 0x895cd7be, 0x6b901122, 0xfd987193,
        0xa679438e, 0x49b40821, 0xf61e2562, 0xc040b340, 0x265e5a51, 0xe9b6c7aa, 0xd62f105d,
        0x02441453, 0xd8a1e681, 0xe7d3fbc8, 0x21e1cde6, 0xc33707d6, 0xf4d50d87, 0x455a14ed,
        0xa9e3e905, 0xfcefa3f8, 0x676f02d9, 0x8d2a4c8a, 0xfffa3942, 0x8771f681, 0x6d9d6122,
        0xfde5380c, 0xa4beea44, 0x4bdecfa9, 0xf6bb4b60, 0xbebfbc70, 0x289b7ec6, 0xeaa127fa,
        0xd4ef3085, 0x04881d05, 0xd9d4d039, 0xe6db99e5, 0x1fa27cf8, 0xc4ac5665, 0xf4292244,
        0x432aff97, 0xab9423a7, 0xfc93a039, 0x655b59c3, 0x8f0ccc92, 0xffeff47d, 0x85845dd1,
        0x6fa87e4f, 0xfe2ce6e0, 0xa3014314, 0x4e0811a1, 0xf7537e82, 0xbd3af235, 0x2ad7d2bb,
        0xeb86d391,
    ];
    let mut a0: u32 = 0x67452301;
    let mut b0: u32 = 0xefcdab89;
    let mut c0: u32 = 0x98badcfe;
    let mut d0: u32 = 0x10325476;
    let mut msg = data.to_vec();
    let bit_len = (data.len() as u64) * 8;
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_le_bytes());
    for block in msg.as_chunks::<64>().0 {
        let mut m = [0u32; 16];
        for (i, chunk) in block.as_chunks::<4>().0.iter().enumerate() {
            m[i] = u32::from_le_bytes(*chunk);
        }
        let (mut a, mut b, mut c, mut d) = (a0, b0, c0, d0);
        for i in 0..64 {
            let (f, g) = match i {
                0..=15 => ((b & c) | ((!b) & d), i),
                16..=31 => ((d & b) | ((!d) & c), (5 * i + 1) % 16),
                32..=47 => (b ^ c ^ d, (3 * i + 5) % 16),
                _ => (c ^ (b | (!d)), (7 * i) % 16),
            };
            let temp = d;
            d = c;
            c = b;
            b = b.wrapping_add(
                a.wrapping_add(f)
                    .wrapping_add(K[i])
                    .wrapping_add(m[g])
                    .rotate_left(S[i]),
            );
            a = temp;
        }
        a0 = a0.wrapping_add(a);
        b0 = b0.wrapping_add(b);
        c0 = c0.wrapping_add(c);
        d0 = d0.wrapping_add(d);
    }
    let mut out = [0u8; 16];
    out[0..4].copy_from_slice(&a0.to_le_bytes());
    out[4..8].copy_from_slice(&b0.to_le_bytes());
    out[8..12].copy_from_slice(&c0.to_le_bytes());
    out[12..16].copy_from_slice(&d0.to_le_bytes());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transforms_cover_common_cases() {
        assert_eq!(apply(Transform::Upper, "aBc").unwrap(), "ABC");
        assert_eq!(apply(Transform::Lower, "aBc").unwrap(), "abc");
        assert_eq!(
            apply(Transform::Title, "hello world").unwrap(),
            "Hello World"
        );
        assert_eq!(apply(Transform::Trim, "  hi  ").unwrap(), "hi");
        assert_eq!(
            apply(Transform::JsonPretty, "{\"a\":1}").unwrap(),
            "{\n  \"a\": 1\n}"
        );
        assert_eq!(apply(Transform::UrlEncode, "a b&c").unwrap(), "a%20b%26c");
        assert_eq!(apply(Transform::UrlDecode, "a%20b%26c").unwrap(), "a b&c");
        assert_eq!(apply(Transform::Base64Encode, "hello").unwrap(), "aGVsbG8=");
        assert_eq!(apply(Transform::Base64Decode, "aGVsbG8=").unwrap(), "hello");
        assert_eq!(
            apply(Transform::Sha256, "abc").unwrap(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            apply(Transform::Sha1, "abc").unwrap(),
            "a9993e364706816aba3e25717850c26c9cd0d89d"
        );
        assert_eq!(
            apply(Transform::Md5, "abc").unwrap(),
            "900150983cd24fb0d6963f7d28e17f72"
        );
    }

    #[test]
    fn transform_names_are_distinct() {
        let mut names: Vec<&str> = PREFIXES
            .iter()
            .map(|(_, transform)| name(*transform))
            .collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), PREFIXES.len());
        assert_eq!(name(Transform::Sha256), "SHA-256");
        assert_eq!(name(Transform::Base64Encode), "Base64 Encode");
    }

    #[test]
    fn prefix_parsing_is_case_insensitive() {
        assert_eq!(
            parse_prefix("UPPER:hi there"),
            Some((Transform::Upper, "hi there"))
        );
        assert_eq!(parse_prefix("hello"), None);
    }
}
