//! Integer programmer calculator with bitwise operators and base conversion.

use crate::calc;

const MAX_DEPTH: usize = 128;

/// Evaluates an integer expression, but only when it looks like programmer
/// input: a `0x`/`0b`/`0o` literal, a bitwise operator, or a base conversion.
/// Overflow, division by zero and malformed input are None.
pub fn evaluate(input: &str) -> Option<calc::Answer> {
    let text = input.trim();
    if text.is_empty() {
        return None;
    }
    let tokens = tokenize(text)?;
    let mut parser = Parser {
        tokens: &tokens,
        pos: 0,
        base_literal: false,
        bitwise: false,
    };
    let value = parser.expression(0)?;
    let conversion = conversion_target(&tokens, parser.pos)?;
    if conversion.is_none() && !parser.base_literal && !parser.bitwise {
        return None;
    }
    let formatted = match conversion {
        Some(target) => format_in(value, target),
        None => value.to_string(),
    };
    Some(calc::Answer {
        expression: text.to_owned(),
        display: formatted.clone(),
        copy: formatted,
    })
}

#[derive(Clone, Copy, Debug)]
enum Token<'a> {
    Number(i64, bool),
    Word(&'a str),
    Plus,
    Minus,
    Star,
    Slash,
    Percent,
    Tilde,
    Amp,
    Pipe,
    Caret,
    Shl,
    Shr,
    LParen,
    RParen,
}

fn tokenize(input: &str) -> Option<Vec<Token<'_>>> {
    let mut tokens = Vec::new();
    let bytes = input.as_bytes();
    let mut pos = 0;
    while pos < input.len() {
        let ch = input[pos..].chars().next()?;
        if ch.is_whitespace() {
            pos += ch.len_utf8();
            continue;
        }
        let start = pos;
        if ch.is_ascii_digit() {
            let (value, base_literal, end) = literal(input, start)?;
            tokens.push(Token::Number(value, base_literal));
            pos = end;
            continue;
        }
        if ch.is_ascii_alphabetic() || ch == '_' {
            let mut end = start + ch.len_utf8();
            while end < input.len() {
                let c = input[end..].chars().next()?;
                if c.is_ascii_alphanumeric() || c == '_' {
                    end += c.len_utf8();
                } else {
                    break;
                }
            }
            tokens.push(Token::Word(&input[start..end]));
            pos = end;
            continue;
        }
        let next = bytes.get(pos + 1).copied();
        let (token, len) = match ch {
            '+' => (Token::Plus, ch.len_utf8()),
            '-' | '−' => (Token::Minus, ch.len_utf8()),
            '*' | '×' => (Token::Star, ch.len_utf8()),
            '/' | '÷' => (Token::Slash, ch.len_utf8()),
            '%' => (Token::Percent, ch.len_utf8()),
            '~' => (Token::Tilde, ch.len_utf8()),
            '&' => (Token::Amp, ch.len_utf8()),
            '|' => (Token::Pipe, ch.len_utf8()),
            '^' => (Token::Caret, ch.len_utf8()),
            '(' => (Token::LParen, ch.len_utf8()),
            ')' => (Token::RParen, ch.len_utf8()),
            '<' if next == Some(b'<') => (Token::Shl, 2),
            '>' if next == Some(b'>') => (Token::Shr, 2),
            _ => return None,
        };
        tokens.push(token);
        pos += len;
    }
    Some(tokens)
}

fn literal(input: &str, start: usize) -> Option<(i64, bool, usize)> {
    let bytes = input.as_bytes();
    let radix = match (bytes.get(start + 1).copied(), bytes.get(start).copied()) {
        (Some(b'x') | Some(b'X'), Some(b'0')) => 16,
        (Some(b'b') | Some(b'B'), Some(b'0')) => 2,
        (Some(b'o') | Some(b'O'), Some(b'0')) => 8,
        _ => 10,
    };
    let mut i = if radix == 10 { start } else { start + 2 };
    let mut value = 0i64;
    let mut digits = 0usize;
    while let Some(&b) = bytes.get(i) {
        let Some(digit) = char::from(b).to_digit(radix) else {
            break;
        };
        value = value
            .checked_mul(i64::from(radix))?
            .checked_add(i64::from(digit))?;
        digits += 1;
        i += 1;
    }
    if digits == 0 {
        return None;
    }
    if i < input.len() {
        let next = input[i..].chars().next()?;
        if next.is_alphanumeric() || next == '_' {
            return None;
        }
    }
    Some((value, radix != 10, i))
}

#[derive(Clone, Copy, Debug)]
enum Target {
    Hex,
    Bin,
    Oct,
    Dec,
    Base(u32),
}

struct Parser<'a, 't> {
    tokens: &'t [Token<'a>],
    pos: usize,
    base_literal: bool,
    bitwise: bool,
}

impl<'a, 't> Parser<'a, 't> {
    fn peek(&self) -> Option<Token<'a>> {
        self.tokens.get(self.pos).copied()
    }

    fn expression(&mut self, depth: usize) -> Option<i64> {
        if depth > MAX_DEPTH {
            return None;
        }
        self.or(depth)
    }

    fn or(&mut self, depth: usize) -> Option<i64> {
        let mut left = self.xor(depth)?;
        while matches!(self.peek(), Some(Token::Pipe)) {
            self.pos += 1;
            self.bitwise = true;
            left |= self.xor(depth)?;
        }
        Some(left)
    }

    fn xor(&mut self, depth: usize) -> Option<i64> {
        let mut left = self.and(depth)?;
        while matches!(self.peek(), Some(Token::Caret)) {
            self.pos += 1;
            self.bitwise = true;
            left ^= self.and(depth)?;
        }
        Some(left)
    }

    fn and(&mut self, depth: usize) -> Option<i64> {
        let mut left = self.shift(depth)?;
        while matches!(self.peek(), Some(Token::Amp)) {
            self.pos += 1;
            self.bitwise = true;
            left &= self.shift(depth)?;
        }
        Some(left)
    }

    fn shift(&mut self, depth: usize) -> Option<i64> {
        let mut left = self.add(depth)?;
        loop {
            let count = match self.peek() {
                Some(Token::Shl) => true,
                Some(Token::Shr) => false,
                _ => break,
            };
            self.pos += 1;
            self.bitwise = true;
            let right = self.add(depth)?;
            let shift = u32::try_from(right).ok()?;
            if shift >= i64::BITS {
                return None;
            }
            left = if count {
                left.checked_shl(shift)?
            } else {
                left.checked_shr(shift)?
            };
        }
        Some(left)
    }

    fn add(&mut self, depth: usize) -> Option<i64> {
        let mut left = self.mul(depth)?;
        loop {
            let subtract = match self.peek() {
                Some(Token::Plus) => false,
                Some(Token::Minus) => true,
                _ => break,
            };
            self.pos += 1;
            let right = self.mul(depth)?;
            left = if subtract {
                left.checked_sub(right)?
            } else {
                left.checked_add(right)?
            };
        }
        Some(left)
    }

    fn mul(&mut self, depth: usize) -> Option<i64> {
        let mut left = self.unary(depth)?;
        loop {
            let op = match self.peek() {
                Some(Token::Star) => 0,
                Some(Token::Slash) => 1,
                Some(Token::Percent) => 2,
                _ => break,
            };
            self.pos += 1;
            let right = self.unary(depth)?;
            left = match op {
                0 => left.checked_mul(right)?,
                1 => left.checked_div(right)?,
                _ => left.checked_rem(right)?,
            };
        }
        Some(left)
    }

    fn unary(&mut self, depth: usize) -> Option<i64> {
        if depth > MAX_DEPTH {
            return None;
        }
        match self.peek()? {
            Token::Plus => {
                self.pos += 1;
                self.unary(depth + 1)
            }
            Token::Minus => {
                self.pos += 1;
                self.unary(depth + 1)?.checked_neg()
            }
            Token::Tilde => {
                self.pos += 1;
                self.bitwise = true;
                Some(!self.unary(depth + 1)?)
            }
            _ => self.primary(depth),
        }
    }

    fn primary(&mut self, depth: usize) -> Option<i64> {
        if depth > MAX_DEPTH {
            return None;
        }
        match self.peek()? {
            Token::Number(value, base_literal) => {
                self.pos += 1;
                self.base_literal |= base_literal;
                Some(value)
            }
            Token::LParen => {
                self.pos += 1;
                let value = self.expression(depth + 1)?;
                if !matches!(self.peek(), Some(Token::RParen)) {
                    return None;
                }
                self.pos += 1;
                Some(value)
            }
            _ => None,
        }
    }
}

fn conversion_target<'a>(tokens: &[Token<'a>], pos: usize) -> Option<Option<Target>> {
    let Some(token) = tokens.get(pos) else {
        return Some(None);
    };
    let Token::Word(sep) = token else {
        return None;
    };
    if !(sep.eq_ignore_ascii_case("to")
        || sep.eq_ignore_ascii_case("in")
        || sep.eq_ignore_ascii_case("as"))
    {
        return None;
    }
    let Some(Token::Word(name)) = tokens.get(pos + 1) else {
        return None;
    };
    let target = if name.eq_ignore_ascii_case("hex") {
        Target::Hex
    } else if name.eq_ignore_ascii_case("bin") {
        Target::Bin
    } else if name.eq_ignore_ascii_case("oct") {
        Target::Oct
    } else if name.eq_ignore_ascii_case("dec") {
        Target::Dec
    } else if name.eq_ignore_ascii_case("base") {
        let Some(Token::Number(base, false)) = tokens.get(pos + 2) else {
            return None;
        };
        let base = u32::try_from(*base).ok()?;
        if !(2..=36).contains(&base) {
            return None;
        }
        Target::Base(base)
    } else {
        return None;
    };
    let end = if matches!(target, Target::Base(_)) {
        pos + 3
    } else {
        pos + 2
    };
    (end == tokens.len()).then_some(Some(target))
}

fn format_in(value: i64, target: Target) -> String {
    let (prefix, radix) = match target {
        Target::Hex => ("0x", 16),
        Target::Bin => ("0b", 2),
        Target::Oct => ("0o", 8),
        Target::Dec => ("", 10),
        Target::Base(16) => ("0x", 16),
        Target::Base(2) => ("0b", 2),
        Target::Base(8) => ("0o", 8),
        Target::Base(base) => ("", base),
    };
    let magnitude = value.unsigned_abs();
    let digits = to_radix(magnitude, radix);
    if value < 0 {
        format!("-{prefix}{digits}")
    } else {
        format!("{prefix}{digits}")
    }
}

fn to_radix(mut value: u64, radix: u32) -> String {
    const DIGITS: &[u8; 36] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ";
    if value == 0 {
        return "0".to_owned();
    }
    let mut out = Vec::new();
    while value > 0 {
        out.push(DIGITS[(value % u64::from(radix)) as usize]);
        value /= u64::from(radix);
    }
    out.reverse();
    String::from_utf8(out).unwrap_or_else(|_| "0".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn display(input: &str) -> String {
        evaluate(input)
            .expect("expected a programmer calculation")
            .display
    }

    #[test]
    fn literals_and_operators() {
        assert_eq!(display("0xFF + 1"), "256");
        assert_eq!(display("0x10 | 0b1"), "17");
        assert_eq!(display("0o17"), "15");
        assert_eq!(display("~0"), "-1");
        assert_eq!(display("0xFF & 0b1010"), "10");
        assert_eq!(display("0b1010 ^ 0b0011"), "9");
        assert_eq!(display("1 << 4"), "16");
        assert_eq!(display("0x100 >> 4"), "16");
        assert_eq!(display("-(0x10 + 3)"), "-19");
        assert_eq!(display("0x2A * 2 - 4 / 2"), "82");
        assert_eq!(display("0xA % 3"), "1");
    }

    #[test]
    fn conversions() {
        let hex = evaluate("255 to hex").unwrap();
        assert_eq!(hex.display, "0xFF");
        assert_eq!(hex.copy, "0xFF");
        assert_eq!(hex.expression, "255 to hex");

        assert_eq!(display("0b1010 to dec"), "10");
        assert_eq!(display("0o17 to bin"), "0b1111");
        assert_eq!(display("15 in oct"), "0o17");
        assert_eq!(display("255 as hex"), "0xFF");
        assert_eq!(display("255 to base 16"), "0xFF");
        assert_eq!(display("255 to base 36"), "73");
        assert_eq!(display("-255 to hex"), "-0xFF");
        assert_eq!(display("0xff to HEX"), "0xFF");
    }

    #[test]
    fn plain_arithmetic_is_not_programmer_input() {
        assert!(evaluate("10 / 5").is_none());
        assert!(evaluate("255").is_none());
        assert!(evaluate("1 + 2").is_none());
        assert!(evaluate("(2 + 3) * 4").is_none());
    }

    #[test]
    fn invalid_and_overflow_are_none() {
        for input in [
            "",
            "0x",
            "0b102",
            "0o8",
            "0x7FFFFFFFFFFFFFFF + 1",
            "9223372036854775808",
            "1 / 0 to hex",
            "1 % 0 to hex",
            "1 << 64",
            "1 << -1",
            "255 to base 1",
            "255 to base 37",
            "255 to base",
            "255 hex",
            "0xFF 0x1",
            "0xFF &",
            "0xFF to",
            "0xFF to nope",
            "0xFF (2)",
            "255 to hex extra",
        ] {
            assert!(evaluate(input).is_none(), "{input:?} should be None");
        }
    }
}
