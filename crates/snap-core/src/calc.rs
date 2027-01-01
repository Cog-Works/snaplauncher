//! Inline calculator and unit conversion.

use std::borrow::Cow;
use std::collections::HashMap;
use std::f64::consts::{E, PI};

/// A complete, finite calculation or unit conversion.
#[derive(Clone, Debug, PartialEq)]
pub struct Answer {
    /// The expression as understood, for the row's subtitle.
    pub expression: String,
    /// Grouped for reading: "1,234.5".
    pub display: String,
    /// Bare, for the clipboard: "1234.5".
    pub copy: String,
}

/// None unless `input` is really a calculation: a lone number, a word or a
/// half-typed expression is None, never an error.
///
/// Supports `+ - * / % ^ ( )`, unary minus, "x"/"×"/"÷", "15% of 80", "200 + 10%",
/// sqrt/sin/cos/tan/ln/log/abs/round/floor/ceil, pi, e, 0x/0b literals;
/// "10 km to mi" / "in" / "as" for length, mass, temperature, volume, speed,
/// time and data (KB = 1000, KiB = 1024). Division by zero is None.
pub fn evaluate(input: &str) -> Option<Answer> {
    let text = input.trim();
    let value = value_of(text, None, true)?;
    finish(text, value)
}

/// Like [`evaluate`], also resolving identifiers found in `vars`. A name that
/// is otherwise a unit stays a unit whenever [`evaluate`] itself succeeds.
pub fn evaluate_with_vars(input: &str, vars: &HashMap<String, f64>) -> Option<Answer> {
    let text = input.trim();
    if let Some(answer) = evaluate(text) {
        return Some(answer);
    }
    if text.is_empty() {
        return None;
    }
    let value = value_of(text, Some(vars), true)?;
    finish(text, value)
}

/// Parses `<name> = <expr>`, evaluating `expr` with `vars` and returning the
/// name, its value, and the answer to display and copy.
pub fn assign(input: &str, vars: &HashMap<String, f64>) -> Option<(String, f64, Answer)> {
    let text = input.trim();
    let eq = text.find('=')?;
    if text.as_bytes()[..eq]
        .last()
        .is_some_and(|b| matches!(b, b'<' | b'>' | b'!' | b'='))
        || text[eq + 1..].starts_with('=')
    {
        return None;
    }
    let name = text[..eq].trim();
    if !is_variable_name(name) || is_reserved_name(name) {
        return None;
    }
    let rhs = text[eq + 1..].trim();
    if rhs.is_empty() {
        return None;
    }
    // Units and ordinary arithmetic take precedence over variables, as in
    // evaluate_with_vars; a lone literal is still a valid right-hand side.
    let value = value_of(rhs, None, true).or_else(|| value_of(rhs, Some(vars), false))?;
    let (displayed, copy) = format_number(value)?;
    let answer = Answer {
        expression: text.to_string(),
        display: format!("{name} = {displayed}"),
        copy,
    };
    Some((name.to_string(), value, answer))
}

fn is_variable_name(name: &str) -> bool {
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == '_')
        && chars.all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
}

fn is_reserved_name(name: &str) -> bool {
    const KEYWORDS: &[&str] = &[
        "pi", "e", "to", "in", "as", "of", "sqrt", "sin", "cos", "tan", "ln", "log", "abs",
        "round", "floor", "ceil",
    ];
    KEYWORDS
        .iter()
        .any(|keyword| name.eq_ignore_ascii_case(keyword))
        || parse_unit(name).is_some()
}

fn value_of(
    input: &str,
    vars: Option<&HashMap<String, f64>>,
    require_meaningful: bool,
) -> Option<f64> {
    if input.is_empty() {
        return None;
    }
    let tokens = tokenize_with_vars(input, vars)?;
    match conversion_with_vars(input, &tokens, vars) {
        Conversion::Value(value) => Some(value),
        Conversion::Invalid => None,
        Conversion::NoUnits => arithmetic_with_vars(&tokens, require_meaningful, vars),
    }
}

fn finish(expression: &str, value: f64) -> Option<Answer> {
    let (display, copy) = format_number(value)?;
    Some(Answer {
        expression: expression.to_string(),
        display,
        copy,
    })
}

const MAX_DEPTH: usize = 128;

#[derive(Clone, Copy, Debug)]
enum Val {
    Plain(f64),
    Percent(f64),
}

impl Val {
    fn number(self) -> f64 {
        match self {
            Val::Plain(v) => v,
            Val::Percent(p) => p / 100.0,
        }
    }

    fn negate(self) -> Val {
        match self {
            Val::Plain(v) => Val::Plain(-v),
            Val::Percent(p) => Val::Percent(-p),
        }
    }
}

#[derive(Clone, Copy, Debug)]
enum TokenKind<'a> {
    Number { value: f64, non_decimal: bool },
    Ident(&'a str),
    Plus,
    Minus,
    Star,
    Slash,
    Percent,
    Caret,
    LParen,
    RParen,
}

#[derive(Clone, Debug)]
struct Token<'a> {
    kind: TokenKind<'a>,
    start: usize,
    end: usize,
}

fn tokenize(input: &str) -> Option<Vec<Token<'_>>> {
    tokenize_with_vars(input, None)
}

fn tokenize_with_vars<'a>(
    input: &'a str,
    vars: Option<&HashMap<String, f64>>,
) -> Option<Vec<Token<'a>>> {
    let mut tokens = Vec::new();
    let mut pos = 0;
    while pos < input.len() {
        let ch = input[pos..].chars().next()?;
        if ch.is_whitespace() {
            pos += ch.len_utf8();
            continue;
        }
        let start = pos;
        if ch.is_ascii_digit()
            || (ch == '.'
                && input[pos + ch.len_utf8()..]
                    .chars()
                    .next()
                    .is_some_and(|c| c.is_ascii_digit()))
        {
            let (value, non_decimal, end) = number(input, pos)?;
            if !value.is_finite() {
                return None;
            }
            tokens.push(Token {
                kind: TokenKind::Number { value, non_decimal },
                start,
                end,
            });
            pos = end;
            continue;
        }
        if ch.is_alphabetic() || matches!(ch, '_' | '°' | 'µ' | 'μ' | 'π' | '℃' | '℉' | '²' | '³')
        {
            let mut end = start + ch.len_utf8();
            while end < input.len() {
                let c = input[end..].chars().next()?;
                if c.is_alphanumeric() || matches!(c, '_' | '²' | '³') {
                    end += c.len_utf8();
                } else {
                    break;
                }
            }
            if matches!(ch, 'x' | 'X') {
                let known = vars.is_some_and(|vars| vars.contains_key(&input[start..end]));
                if !known {
                    let next = input[start + 1..].chars().next();
                    if !next.is_some_and(|c| c.is_alphabetic() || c == '_') {
                        tokens.push(Token {
                            kind: TokenKind::Star,
                            start,
                            end: start + 1,
                        });
                        pos += 1;
                        continue;
                    }
                }
            }
            tokens.push(Token {
                kind: TokenKind::Ident(&input[start..end]),
                start,
                end,
            });
            pos = end;
            continue;
        }
        let kind = match ch {
            '+' => TokenKind::Plus,
            '-' | '−' => TokenKind::Minus,
            '*' | '×' => TokenKind::Star,
            '/' | '÷' => TokenKind::Slash,
            '%' => TokenKind::Percent,
            '^' => TokenKind::Caret,
            '(' => TokenKind::LParen,
            ')' => TokenKind::RParen,
            _ => return None,
        };
        let end = start + ch.len_utf8();
        tokens.push(Token { kind, start, end });
        pos = end;
    }
    Some(tokens)
}

fn number(input: &str, start: usize) -> Option<(f64, bool, usize)> {
    let bytes = input.as_bytes();
    if bytes.get(start) == Some(&b'0') {
        let prefix = bytes.get(start + 1).copied();
        let radix = match prefix {
            Some(b'x') | Some(b'X') => 16u32,
            Some(b'b') | Some(b'B') => 2u32,
            _ => 0,
        };
        if radix != 0 {
            let mut i = start + 2;
            let mut digits = 0usize;
            let mut value = 0.0f64;
            while let Some(&b) = bytes.get(i) {
                let digit = if radix == 16 {
                    match b {
                        b'0'..=b'9' => Some((b - b'0') as u32),
                        b'a'..=b'f' => Some((b - b'a' + 10) as u32),
                        b'A'..=b'F' => Some((b - b'A' + 10) as u32),
                        _ => None,
                    }
                } else if b == b'0' || b == b'1' {
                    Some((b - b'0') as u32)
                } else {
                    None
                };
                let Some(digit) = digit else { break };
                value = value * f64::from(radix) + f64::from(digit);
                if !value.is_finite() {
                    return None;
                }
                digits += 1;
                i += 1;
            }
            if digits == 0 {
                return None;
            }
            return Some((value, true, i));
        }
    }

    let mut i = start;
    let mut had_digit = false;
    let mut dot_allowed = true;
    let mut comma_allowed = true;
    let mut integer_digits = 0usize;
    let mut seen_comma = false;
    if bytes.get(i) == Some(&b'.') {
        if !bytes.get(i + 1).is_some_and(u8::is_ascii_digit) {
            return None;
        }
        i += 1;
        dot_allowed = false;
        comma_allowed = false;
    }
    while let Some(&b) = bytes.get(i) {
        if b.is_ascii_digit() {
            had_digit = true;
            if dot_allowed {
                integer_digits += 1;
            }
            i += 1;
        } else if b == b',' && comma_allowed && had_digit {
            let valid = (seen_comma || (1..=3).contains(&integer_digits))
                && bytes.get(i + 1).is_some_and(u8::is_ascii_digit)
                && bytes.get(i + 2).is_some_and(u8::is_ascii_digit)
                && bytes.get(i + 3).is_some_and(u8::is_ascii_digit)
                && !bytes.get(i + 4).is_some_and(u8::is_ascii_digit);
            if !valid {
                return None;
            }
            seen_comma = true;
            i += 4;
        } else if b == b'.' && dot_allowed {
            if !bytes.get(i + 1).is_some_and(u8::is_ascii_digit) {
                return None;
            }
            dot_allowed = false;
            comma_allowed = false;
            i += 1;
        } else {
            break;
        }
    }
    if !had_digit {
        return None;
    }
    let literal = &input[start..i];
    let value = if seen_comma {
        literal.replace(',', "").parse::<f64>().ok()?
    } else {
        literal.parse::<f64>().ok()?
    };
    value.is_finite().then_some((value, false, i))
}

/// A bare arithmetic expression, with no unit conversion; used by currency input.
pub(crate) fn amount(input: &str) -> Option<f64> {
    let tokens = tokenize(input.trim())?;
    arithmetic(&tokens, false)
}

fn arithmetic(tokens: &[Token<'_>], require_meaningful: bool) -> Option<f64> {
    arithmetic_with_vars(tokens, require_meaningful, None)
}

fn arithmetic_with_vars(
    tokens: &[Token<'_>],
    require_meaningful: bool,
    vars: Option<&HashMap<String, f64>>,
) -> Option<f64> {
    if tokens.is_empty() {
        return None;
    }
    let mut parser = Parser {
        tokens,
        vars,
        pos: 0,
        meaningful: false,
    };
    let value = parser.add(0)?;
    if parser.pos != tokens.len() {
        return None;
    }
    if require_meaningful && !parser.meaningful {
        return None;
    }
    let number = value.number();
    number.is_finite().then_some(number)
}

struct Parser<'a, 't> {
    tokens: &'t [Token<'a>],
    vars: Option<&'t HashMap<String, f64>>,
    pos: usize,
    meaningful: bool,
}

#[derive(Clone, Copy)]
enum MulOp {
    Mul,
    Div,
    Rem,
}

impl<'a, 't> Parser<'a, 't> {
    fn peek(&self) -> Option<&TokenKind<'a>> {
        self.tokens.get(self.pos).map(|t| &t.kind)
    }

    fn add(&mut self, depth: usize) -> Option<Val> {
        if depth > MAX_DEPTH {
            return None;
        }
        let mut left = self.mul(depth)?;
        loop {
            let sub = match self.peek() {
                Some(TokenKind::Plus) => false,
                Some(TokenKind::Minus) => true,
                _ => break,
            };
            self.pos += 1;
            self.meaningful = true;
            let right = self.mul(depth)?;
            left = apply_add(left, right, sub)?;
        }
        Some(left)
    }

    fn mul(&mut self, depth: usize) -> Option<Val> {
        if depth > MAX_DEPTH {
            return None;
        }
        let mut left = self.unary(depth)?;
        loop {
            let op = match self.peek() {
                Some(TokenKind::Star) => MulOp::Mul,
                Some(TokenKind::Slash) => MulOp::Div,
                Some(TokenKind::Percent) => MulOp::Rem,
                Some(TokenKind::Ident(word)) if word.eq_ignore_ascii_case("of") => MulOp::Mul,
                _ => break,
            };
            self.pos += 1;
            self.meaningful = true;
            let right = self.unary(depth)?;
            left = apply_mul(left, right, op)?;
        }
        Some(left)
    }

    fn unary(&mut self, depth: usize) -> Option<Val> {
        if depth > MAX_DEPTH {
            return None;
        }
        match self.peek()? {
            TokenKind::Plus => {
                self.pos += 1;
                self.unary(depth + 1)
            }
            TokenKind::Minus => {
                self.pos += 1;
                let value = self.unary(depth + 1)?;
                Some(value.negate())
            }
            _ => self.power(depth),
        }
    }

    fn power(&mut self, depth: usize) -> Option<Val> {
        if depth > MAX_DEPTH {
            return None;
        }
        let base = self.postfix(depth)?;
        if matches!(self.peek(), Some(TokenKind::Caret)) {
            self.pos += 1;
            self.meaningful = true;
            let exponent = self.unary(depth + 1)?;
            let value = base.number().powf(exponent.number());
            return value.is_finite().then_some(Val::Plain(value));
        }
        Some(base)
    }

    fn postfix(&mut self, depth: usize) -> Option<Val> {
        let mut value = self.primary(depth)?;
        while matches!(self.peek(), Some(TokenKind::Percent)) && !self.percent_has_operand() {
            self.pos += 1;
            self.meaningful = true;
            value = match value {
                Val::Plain(v) => Val::Percent(v),
                Val::Percent(p) => Val::Percent(p / 100.0),
            };
        }
        Some(value)
    }

    fn percent_has_operand(&self) -> bool {
        match self.tokens.get(self.pos + 1).map(|t| &t.kind) {
            Some(TokenKind::Number { .. }) | Some(TokenKind::LParen) => true,
            Some(TokenKind::Ident(word)) => !word.eq_ignore_ascii_case("of"),
            _ => false,
        }
    }

    fn primary(&mut self, depth: usize) -> Option<Val> {
        if depth > MAX_DEPTH {
            return None;
        }
        match *self.peek()? {
            TokenKind::Number { value, non_decimal } => {
                self.pos += 1;
                if non_decimal {
                    self.meaningful = true;
                }
                value.is_finite().then_some(Val::Plain(value))
            }
            TokenKind::Ident(name) => {
                if name.eq_ignore_ascii_case("pi") || name == "π" {
                    self.pos += 1;
                    return Some(Val::Plain(PI));
                }
                if name.eq_ignore_ascii_case("e") {
                    self.pos += 1;
                    return Some(Val::Plain(E));
                }
                if let Some(vars) = self.vars
                    && let Some(&value) = vars.get(name)
                {
                    if !value.is_finite() {
                        return None;
                    }
                    self.pos += 1;
                    self.meaningful = true;
                    return Some(Val::Plain(value));
                }
                let function = Function::parse(name)?;
                self.pos += 1;
                self.meaningful = true;
                let arg = if matches!(self.peek(), Some(TokenKind::LParen)) {
                    self.pos += 1;
                    let value = self.add(depth + 1)?;
                    if !matches!(self.peek(), Some(TokenKind::RParen)) {
                        return None;
                    }
                    self.pos += 1;
                    value
                } else {
                    self.unary(depth + 1)?
                };
                let out = function.apply(arg.number())?;
                Some(Val::Plain(out))
            }
            TokenKind::LParen => {
                self.pos += 1;
                let value = self.add(depth + 1)?;
                if !matches!(self.peek(), Some(TokenKind::RParen)) {
                    return None;
                }
                self.pos += 1;
                Some(value)
            }
            _ => None,
        }
    }
}

fn apply_add(left: Val, right: Val, sub: bool) -> Option<Val> {
    let out = match (left, right) {
        (Val::Plain(a), Val::Percent(p)) => {
            let delta = a * p / 100.0;
            if sub { a - delta } else { a + delta }
        }
        _ => {
            let a = left.number();
            let b = right.number();
            if sub { a - b } else { a + b }
        }
    };
    out.is_finite().then_some(Val::Plain(out))
}

fn apply_mul(left: Val, right: Val, op: MulOp) -> Option<Val> {
    let a = left.number();
    let b = right.number();
    let out = match op {
        MulOp::Mul => a * b,
        MulOp::Div => {
            if b == 0.0 {
                return None;
            }
            a / b
        }
        MulOp::Rem => {
            if b == 0.0 {
                return None;
            }
            a % b
        }
    };
    out.is_finite().then_some(Val::Plain(out))
}

#[derive(Clone, Copy)]
enum Function {
    Sqrt,
    Sin,
    Cos,
    Tan,
    Ln,
    Log,
    Abs,
    Round,
    Floor,
    Ceil,
}

impl Function {
    fn parse(name: &str) -> Option<Function> {
        if name.eq_ignore_ascii_case("sqrt") {
            Some(Function::Sqrt)
        } else if name.eq_ignore_ascii_case("sin") {
            Some(Function::Sin)
        } else if name.eq_ignore_ascii_case("cos") {
            Some(Function::Cos)
        } else if name.eq_ignore_ascii_case("tan") {
            Some(Function::Tan)
        } else if name.eq_ignore_ascii_case("ln") {
            Some(Function::Ln)
        } else if name.eq_ignore_ascii_case("log") {
            Some(Function::Log)
        } else if name.eq_ignore_ascii_case("abs") {
            Some(Function::Abs)
        } else if name.eq_ignore_ascii_case("round") {
            Some(Function::Round)
        } else if name.eq_ignore_ascii_case("floor") {
            Some(Function::Floor)
        } else if name.eq_ignore_ascii_case("ceil") {
            Some(Function::Ceil)
        } else {
            None
        }
    }

    fn apply(self, value: f64) -> Option<f64> {
        if !value.is_finite() {
            return None;
        }
        let out = match self {
            Function::Sqrt => value.sqrt(),
            Function::Sin => snap_zero(value.sin()),
            Function::Cos => snap_zero(value.cos()),
            Function::Tan => snap_zero(value.tan()),
            Function::Ln => value.ln(),
            Function::Log => value.log10(),
            Function::Abs => value.abs(),
            Function::Round => value.round(),
            Function::Floor => value.floor(),
            Function::Ceil => value.ceil(),
        };
        out.is_finite().then_some(out)
    }
}

fn snap_zero(value: f64) -> f64 {
    if value.abs() < 1e-12 { 0.0 } else { value }
}

fn format_number(value: f64) -> Option<(String, String)> {
    if !value.is_finite() {
        return None;
    }
    let value = if value == 0.0 { 0.0 } else { value };
    let abs = value.abs();
    if abs != 0.0 && (abs >= 1e12 || abs < 1e-9) {
        let raw = format!("{value:.9e}");
        let text = trim_scientific(&raw);
        return Some((text.clone(), text));
    }
    let decimals = if abs == 0.0 {
        0
    } else {
        let exponent = abs.log10().floor() as i32;
        (14 - exponent).clamp(0, 10) as usize
    };
    let raw = format!("{value:.decimals$}");
    let copy = trim_fraction_zeros(&raw);
    let (sign, body) = match copy.strip_prefix('-') {
        Some(rest) => ("-", rest),
        None => ("", copy),
    };
    if body == "0" {
        return Some(("0".to_string(), "0".to_string()));
    }
    let (integer, fraction) = match body.split_once('.') {
        Some((i, f)) => (i, Some(f)),
        None => (body, None),
    };
    let grouped = group_digits(integer);
    let display = match fraction {
        Some(f) => format!("{sign}{grouped}.{f}"),
        None => format!("{sign}{grouped}"),
    };
    let copy = if sign.is_empty() {
        body.to_string()
    } else {
        format!("{sign}{body}")
    };
    Some((display, copy))
}

fn trim_fraction_zeros(raw: &str) -> &str {
    if !raw.contains('.') {
        return raw;
    }
    let trimmed = raw.trim_end_matches('0');
    trimmed.strip_suffix('.').unwrap_or(trimmed)
}

fn trim_scientific(raw: &str) -> String {
    if let Some((mantissa, exponent)) = raw.split_once('e') {
        let mantissa = trim_fraction_zeros(mantissa);
        format!("{mantissa}e{exponent}")
    } else {
        raw.to_string()
    }
}

pub(crate) fn group_digits(digits: &str) -> String {
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    let first = match digits.len() % 3 {
        0 => 3,
        n => n,
    };
    let mut i = 0;
    while i < digits.len() {
        if i > 0 {
            out.push(',');
        }
        let end = if i == 0 { first } else { i + 3 };
        out.push_str(&digits[i..end]);
        i = end;
    }
    out
}

enum Conversion {
    NoUnits,
    Invalid,
    Value(f64),
}

fn conversion_with_vars(
    input: &str,
    tokens: &[Token<'_>],
    vars: Option<&HashMap<String, f64>>,
) -> Conversion {
    for (idx, token) in tokens.iter().enumerate().rev() {
        let TokenKind::Ident(word) = token.kind else {
            continue;
        };
        if !(word.eq_ignore_ascii_case("to")
            || word.eq_ignore_ascii_case("in")
            || word.eq_ignore_ascii_case("as"))
        {
            continue;
        }
        let Some(target) = parse_unit(&input[token.end..]) else {
            continue;
        };
        for (split, unit) in tokens[..idx].iter().enumerate().skip(1) {
            // A valid unit begins with a name, not a number or operator.
            if !matches!(unit.kind, TokenKind::Ident(_)) {
                continue;
            }
            let Some(source) = parse_unit(&input[unit.start..token.start]) else {
                continue;
            };
            let Some(value) = arithmetic_with_vars(&tokens[..split], false, vars) else {
                continue;
            };
            let Some(result) = convert(value, source, target) else {
                return Conversion::Invalid;
            };
            if result.is_finite() {
                return Conversion::Value(result);
            }
            return Conversion::Invalid;
        }
    }
    Conversion::NoUnits
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Dimension {
    Length,
    Mass,
    Temperature,
    Volume,
    Speed,
    Time,
    Data,
}

#[derive(Clone, Copy)]
enum TempScale {
    Celsius,
    Fahrenheit,
    Kelvin,
}

impl TempScale {
    fn to_celsius(self, value: f64) -> f64 {
        match self {
            TempScale::Celsius => value,
            TempScale::Fahrenheit => (value - 32.0) * 5.0 / 9.0,
            TempScale::Kelvin => value - 273.15,
        }
    }

    fn convert_from_celsius(self, value: f64) -> f64 {
        match self {
            TempScale::Celsius => value,
            TempScale::Fahrenheit => value * 9.0 / 5.0 + 32.0,
            TempScale::Kelvin => value + 273.15,
        }
    }
}

#[derive(Clone, Copy)]
enum Unit {
    Linear(Dimension, f64),
    Temperature(TempScale),
}

impl Unit {
    fn dimension(self) -> Dimension {
        match self {
            Unit::Linear(d, _) => d,
            Unit::Temperature(_) => Dimension::Temperature,
        }
    }
}

fn convert(value: f64, source: Unit, target: Unit) -> Option<f64> {
    if source.dimension() != target.dimension() {
        return None;
    }
    let out = match (source, target) {
        (Unit::Linear(_, a), Unit::Linear(_, b)) => value * a / b,
        (Unit::Temperature(a), Unit::Temperature(b)) => b.convert_from_celsius(a.to_celsius(value)),
        _ => return None,
    };
    out.is_finite().then_some(out)
}

fn parse_unit(raw: &str) -> Option<Unit> {
    if let Some(unit) = parse_data_unit(raw) {
        return Some(unit);
    }
    let s = normalize_unit(raw.trim());
    let unit = match s.as_ref() {
        "mm" | "millimeter" | "millimeters" | "millimetre" | "millimetres" => {
            Unit::Linear(Dimension::Length, 0.001)
        }
        "cm" | "centimeter" | "centimeters" | "centimetre" | "centimetres" => {
            Unit::Linear(Dimension::Length, 0.01)
        }
        "m" | "meter" | "meters" | "metre" | "metres" => Unit::Linear(Dimension::Length, 1.0),
        "km" | "kilometer" | "kilometers" | "kilometre" | "kilometres" => {
            Unit::Linear(Dimension::Length, 1000.0)
        }
        "um" | "micrometer" | "micrometers" | "micrometre" | "micrometres" => {
            Unit::Linear(Dimension::Length, 1e-6)
        }
        "nm" | "nanometer" | "nanometers" | "nanometre" | "nanometres" => {
            Unit::Linear(Dimension::Length, 1e-9)
        }
        "in" | "inch" | "inches" => Unit::Linear(Dimension::Length, 0.0254),
        "ft" | "foot" | "feet" => Unit::Linear(Dimension::Length, 0.3048),
        "yd" | "yard" | "yards" => Unit::Linear(Dimension::Length, 0.9144),
        "mi" | "mile" | "miles" => Unit::Linear(Dimension::Length, 1609.344),
        "nmi" | "nautical mile" | "nautical miles" => Unit::Linear(Dimension::Length, 1852.0),

        "mg" | "milligram" | "milligrams" => Unit::Linear(Dimension::Mass, 1e-6),
        "g" | "gram" | "grams" => Unit::Linear(Dimension::Mass, 0.001),
        "kg" | "kilogram" | "kilograms" => Unit::Linear(Dimension::Mass, 1.0),
        "t" | "tonne" | "tonnes" | "metric ton" | "metric tons" => {
            Unit::Linear(Dimension::Mass, 1000.0)
        }
        "lb" | "lbs" | "pound" | "pounds" => Unit::Linear(Dimension::Mass, 0.45359237),
        "oz" | "ounce" | "ounces" => Unit::Linear(Dimension::Mass, 0.028349523125),
        "st" | "stone" | "stones" => Unit::Linear(Dimension::Mass, 6.35029318),

        "c" | "celsius" | "degc" | "deg c" | "degree c" | "degrees c" | "degree celsius"
        | "degrees celsius" => Unit::Temperature(TempScale::Celsius),
        "f" | "fahrenheit" | "degf" | "deg f" | "degree f" | "degrees f" | "degree fahrenheit"
        | "degrees fahrenheit" => Unit::Temperature(TempScale::Fahrenheit),
        "k" | "kelvin" | "kelvins" => Unit::Temperature(TempScale::Kelvin),

        "l" | "liter" | "liters" | "litre" | "litres" => Unit::Linear(Dimension::Volume, 1.0),
        "ml" | "milliliter" | "milliliters" | "millilitre" | "millilitres" => {
            Unit::Linear(Dimension::Volume, 0.001)
        }
        "cl" | "centiliter" | "centiliters" | "centilitre" | "centilitres" => {
            Unit::Linear(Dimension::Volume, 0.01)
        }
        "dl" | "deciliter" | "deciliters" | "decilitre" | "decilitres" => {
            Unit::Linear(Dimension::Volume, 0.1)
        }
        "m3" | "cubic meter" | "cubic meters" | "cubic metre" | "cubic metres" => {
            Unit::Linear(Dimension::Volume, 1000.0)
        }
        "cm3" | "cc" | "cubic centimeter" | "cubic centimeters" | "cubic centimetre"
        | "cubic centimetres" => Unit::Linear(Dimension::Volume, 0.001),
        "gal" | "gallon" | "gallons" => Unit::Linear(Dimension::Volume, 3.785411784),
        "qt" | "quart" | "quarts" => Unit::Linear(Dimension::Volume, 0.946352946),
        "pt" | "pint" | "pints" => Unit::Linear(Dimension::Volume, 0.473176473),
        "cup" | "cups" => Unit::Linear(Dimension::Volume, 0.2365882365),
        "fl oz" | "floz" | "fluid ounce" | "fluid ounces" => {
            Unit::Linear(Dimension::Volume, 0.0295735295625)
        }
        "tbsp" | "tablespoon" | "tablespoons" => Unit::Linear(Dimension::Volume, 0.01478676478125),
        "tsp" | "teaspoon" | "teaspoons" => Unit::Linear(Dimension::Volume, 0.00492892159375),

        "m/s" | "mps" | "meter per second" | "meters per second" | "metre per second"
        | "metres per second" => Unit::Linear(Dimension::Speed, 1.0),
        "km/h"
        | "kph"
        | "kmh"
        | "kilometer per hour"
        | "kilometers per hour"
        | "kilometre per hour"
        | "kilometres per hour" => Unit::Linear(Dimension::Speed, 1000.0 / 3600.0),
        "mph" | "mile per hour" | "miles per hour" => Unit::Linear(Dimension::Speed, 0.44704),
        "ft/s" | "fps" | "foot per second" | "feet per second" => {
            Unit::Linear(Dimension::Speed, 0.3048)
        }
        "kn" | "kt" | "knot" | "knots" => Unit::Linear(Dimension::Speed, 1852.0 / 3600.0),

        "ns" | "nanosecond" | "nanoseconds" => Unit::Linear(Dimension::Time, 1e-9),
        "us" | "microsecond" | "microseconds" => Unit::Linear(Dimension::Time, 1e-6),
        "ms" | "millisecond" | "milliseconds" => Unit::Linear(Dimension::Time, 0.001),
        "s" | "sec" | "secs" | "second" | "seconds" => Unit::Linear(Dimension::Time, 1.0),
        "min" | "mins" | "minute" | "minutes" => Unit::Linear(Dimension::Time, 60.0),
        "h" | "hr" | "hrs" | "hour" | "hours" => Unit::Linear(Dimension::Time, 3600.0),
        "d" | "day" | "days" => Unit::Linear(Dimension::Time, 86400.0),
        "wk" | "wks" | "week" | "weeks" => Unit::Linear(Dimension::Time, 604800.0),
        "mo" | "month" | "months" => Unit::Linear(Dimension::Time, 2_629_746.0),
        "yr" | "yrs" | "year" | "years" => Unit::Linear(Dimension::Time, 31_557_600.0),

        _ => return None,
    };
    Some(unit)
}

fn normalize_unit(raw: &str) -> Cow<'_, str> {
    if raw
        .bytes()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'/')
    {
        return Cow::Borrowed(raw);
    }
    let mut mapped = String::with_capacity(raw.len());
    let mut space = false;
    for ch in raw.chars() {
        if ch == '°' {
            continue;
        }
        if ch.is_whitespace() {
            space = true;
            continue;
        }
        if space && !mapped.is_empty() && !mapped.ends_with('/') && ch != '/' {
            mapped.push(' ');
        }
        space = false;
        match ch {
            'µ' | 'μ' => mapped.push('u'),
            '²' => mapped.push('2'),
            '³' => mapped.push('3'),
            '℃' => mapped.push('c'),
            '℉' => mapped.push('f'),
            _ => mapped.extend(ch.to_lowercase()),
        }
    }
    if mapped.contains('^') {
        mapped.retain(|c| c != '^');
    }
    Cow::Owned(mapped)
}

fn parse_data_unit(raw: &str) -> Option<Unit> {
    let s = raw.trim();
    if s.is_empty() {
        return None;
    }
    // The longest accepted spelling is a four-letter prefix plus "bytes".
    let mut buf = [0; 9];
    if s.len() > buf.len() || !s.is_ascii() {
        return None;
    }
    let lower = &mut buf[..s.len()];
    lower.copy_from_slice(s.as_bytes());
    lower.make_ascii_lowercase();
    let lower = std::str::from_utf8(lower).ok()?;
    let Some(abbreviation) = lower.strip_suffix('b') else {
        return parse_data_word(lower);
    };
    let last = s.as_bytes().last().copied()?;
    let prefix = &s[..abbreviation.len()];
    let factor = if abbreviation.is_empty() {
        1.0
    } else {
        data_prefix(abbreviation)?
    };
    // Treat lowercase abbreviations like "kb" as bytes, but "b" and "Kb" as bits.
    let bits =
        last == b'b' && (prefix.is_empty() || !prefix.bytes().all(|b| b.is_ascii_lowercase()));
    let scale = if bits { factor / 8.0 } else { factor };
    Some(Unit::Linear(Dimension::Data, scale))
}

fn parse_data_word(lower: &str) -> Option<Unit> {
    let (prefix, bits) = if let Some(rest) = lower.strip_suffix("bytes") {
        (rest, false)
    } else if let Some(rest) = lower.strip_suffix("byte") {
        (rest, false)
    } else if let Some(rest) = lower.strip_suffix("bits") {
        (rest, true)
    } else {
        (lower.strip_suffix("bit")?, true)
    };
    let factor = match prefix {
        "" => 1.0,
        "kilo" | "k" => 1e3,
        "kibi" | "ki" => 1024.0,
        "mega" | "m" => 1e6,
        "mebi" | "mi" => 1_048_576.0,
        "giga" | "g" => 1e9,
        "gibi" | "gi" => 1_073_741_824.0,
        "tera" | "t" => 1e12,
        "tebi" | "ti" => 1_099_511_627_776.0,
        "peta" | "p" => 1e15,
        "pebi" | "pi" => 1_125_899_906_842_624.0,
        "exa" | "e" => 1e18,
        "exbi" | "ei" => 1_152_921_504_606_846_976.0,
        _ => return None,
    };
    let scale = if bits { factor / 8.0 } else { factor };
    Some(Unit::Linear(Dimension::Data, scale))
}

fn data_prefix(prefix: &str) -> Option<f64> {
    let factor = match prefix {
        "k" => 1e3,
        "m" => 1e6,
        "g" => 1e9,
        "t" => 1e12,
        "p" => 1e15,
        "e" => 1e18,
        "ki" => 1024.0,
        "mi" => 1_048_576.0,
        "gi" => 1_073_741_824.0,
        "ti" => 1_099_511_627_776.0,
        "pi" => 1_125_899_906_842_624.0,
        "ei" => 1_152_921_504_606_846_976.0,
        _ => return None,
    };
    Some(factor)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn display(input: &str) -> String {
        evaluate(input).expect("expected a calculation").display
    }

    fn copy(input: &str) -> String {
        evaluate(input).expect("expected a calculation").copy
    }

    fn close(input: &str, expected: f64) {
        let value: f64 = copy(input).parse().expect("numeric result");
        assert!(
            (value - expected).abs() <= expected.abs().max(1.0) * 1e-8,
            "{input}: got {value}, expected {expected}"
        );
    }

    #[test]
    fn precedence_and_associativity() {
        assert_eq!(copy("2 + 3 * 4"), "14");
        assert_eq!(copy("(2 + 3) * 4"), "20");
        assert_eq!(copy("10 - 2 - 3"), "5");
        assert_eq!(copy("8 / 4 / 2"), "1");
        assert_eq!(copy("2^3^2"), "512");
        assert_eq!(copy("-2^2"), "-4");
        assert_eq!(copy("(-2)^2"), "4");
        assert_eq!(copy("2^-2"), "0.25");
        assert_eq!(copy("-2^2 + 8 / 2"), "0");
        assert_eq!(copy("2 * 3 + 4"), "10");
        assert_eq!(copy("2 + 3 % 2"), "3");
        assert_eq!(copy("2 × 3"), "6");
        assert_eq!(copy("8 ÷ 2"), "4");
        assert_eq!(copy("2 x 3"), "6");
        assert_eq!(copy("2x3"), "6");
        assert_eq!(copy("2 + 3 * 4 - 5 / 5"), "13");
    }

    #[test]
    fn percent_forms() {
        assert_eq!(copy("200 + 10%"), "220");
        assert_eq!(copy("200 - 10%"), "180");
        assert_eq!(copy("15% of 80"), "12");
        assert_eq!(copy("200 * 10%"), "20");
        assert_eq!(copy("50%"), "0.5");
        assert_eq!(copy("100 - 25%"), "75");
        assert_eq!(copy("200 + (10%)"), "220");
        assert_eq!(copy("200 + 10% + 10%"), "242");
        assert_eq!(copy("10 % 3"), "1");
        assert_eq!(copy("10 % (3)"), "1");
        assert_eq!(copy("200 + 10 % 3"), "201");
    }

    #[test]
    fn functions_and_constants() {
        assert_eq!(copy("sqrt(16)"), "4");
        assert_eq!(copy("sqrt 9"), "3");
        assert_eq!(copy("sqrt(3^2 + 4^2)"), "5");
        assert_eq!(copy("sin(0)"), "0");
        assert_eq!(copy("sin(pi)"), "0");
        assert_eq!(copy("cos(0)"), "1");
        assert_eq!(copy("cos(pi)"), "-1");
        assert_eq!(copy("tan(0)"), "0");
        assert_eq!(copy("tan(pi/4)"), "1");
        assert_eq!(copy("ln(e)"), "1");
        assert_eq!(copy("log(1000)"), "3");
        assert_eq!(copy("abs(-3.5)"), "3.5");
        assert_eq!(copy("round(2.4)"), "2");
        assert_eq!(copy("round(2.5)"), "3");
        assert_eq!(copy("floor(-1.2)"), "-2");
        assert_eq!(copy("ceil(1.2)"), "2");
        close("2 * pi", 2.0 * PI);
        close("e^2", E * E);
    }

    #[test]
    fn hex_and_binary_literals() {
        assert_eq!(copy("0x10 + 1"), "17");
        assert_eq!(copy("0xFF"), "255");
        assert_eq!(copy("0b1010 * 2"), "20");
        assert_eq!(copy("0B11"), "3");
        assert_eq!(copy("0x1A - 0b101"), "21");
        assert_eq!(copy("0x10 km to m"), "16000");
    }

    #[test]
    fn all_unit_dimensions() {
        assert_eq!(copy("10 km to m"), "10000");
        assert_eq!(copy("1 mi to km"), "1.609344");
        assert_eq!(copy("12 in to ft"), "1");
        assert_eq!(copy("1 m to cm"), "100");
        assert_eq!(copy("1 nmi to m"), "1852");
        assert_eq!(copy("1 kg to g"), "1000");
        assert_eq!(copy("16 oz to lb"), "1");
        assert_eq!(copy("1 lb to g"), "453.59237");
        assert_eq!(copy("1 l to ml"), "1000");
        assert_eq!(copy("1 gal to l"), "3.785411784");
        assert_eq!(copy("1 cup to fl oz"), "8");
        assert_eq!(copy("1 m3 to l"), "1000");
        assert_eq!(copy("1 m^3 to l"), "1000");
        assert_eq!(copy("36 km/h to m/s"), "10");
        assert_eq!(copy("1 m/s to km/h"), "3.6");
        assert_eq!(copy("60 mph to km/h"), "96.56064");
        close("1 knot to m/s", 1852.0 / 3600.0);
        assert_eq!(copy("2 h to min"), "120");
        assert_eq!(copy("1 day to h"), "24");
        assert_eq!(copy("500 ms to s"), "0.5");
        assert_eq!(copy("1 week to days"), "7");
        assert_eq!(copy("1 KB to B"), "1000");
        assert_eq!(copy("1 KiB to B"), "1024");
        assert_eq!(copy("1 MB to KB"), "1000");
        assert_eq!(copy("1 Mb to KB"), "125");
        assert_eq!(copy("1 MB to Mb"), "8");
        assert_eq!(copy("1 GiB to MiB"), "1024");
        assert_eq!(copy("1 kb to bytes"), "1000");
        assert_eq!(copy("1 MB to KiB"), "976.5625");
        assert_eq!(copy("10 in to cm"), "25.4");
        assert_eq!(copy("10 in in cm"), "25.4");
        assert_eq!(copy("1 km in m"), "1000");
        assert_eq!(copy("1000 m as km"), "1");
        assert_eq!(copy("1 KM TO M"), "1000");
    }

    #[test]
    fn grouped_and_fractional_literals_support_compound_and_mixed_case_units() {
        assert_eq!(copy(".5 + 1,000,000.25"), "1000000.75");
        assert_eq!(copy("(3.5 + 0.1) KM / H to m/s"), "1");
        assert_eq!(copy("1 KibiBytes to bits"), "8192");
        assert_eq!(copy("1 MiB to Kib"), "8192");
        assert_eq!(copy("1 m³ to l"), "1000");
    }

    #[test]
    fn temperature_offsets() {
        assert_eq!(copy("0 C to F"), "32");
        assert_eq!(copy("212 F to C"), "100");
        assert_eq!(copy("0 C to K"), "273.15");
        assert_eq!(copy("273.15 K to C"), "0");
        assert_eq!(copy("-40 C to F"), "-40");
        assert_eq!(copy("32 F to K"), "273.15");
        assert_eq!(copy("100 C to K"), "373.15");
        assert_eq!(copy("0 °C to °F"), "32");
    }

    #[test]
    fn formatting_and_separators() {
        assert_eq!(display("0.1 + 0.2"), "0.3");
        assert_eq!(copy("0.1 + 0.2"), "0.3");
        assert_eq!(display("1000 + 234.5"), "1,234.5");
        assert_eq!(copy("1000 + 234.5"), "1234.5");
        assert_eq!(display("1,234.5 + 0.5"), "1,235");
        assert_eq!(copy("1,234.5 + 0.5"), "1235");
        assert_eq!(display("1/3"), "0.3333333333");
        assert_eq!(display("10^20"), "1e20");
        assert_eq!(copy("10^20"), "1e20");
        assert_eq!(display("1/10000000000"), "1e-10");
        let answer = evaluate(" 1 + 2 ").expect("calculation");
        assert_eq!(answer.expression, "1 + 2");
        assert_eq!(answer.display, "3");
        assert_eq!(answer.copy, "3");
        let answer = evaluate("10 km to mi").expect("conversion");
        assert_eq!(answer.expression, "10 km to mi");
        close("10 km to mi", 10000.0 / 1609.344);
    }

    #[test]
    fn none_cases() {
        for input in [
            "",
            "   ",
            "e",
            "pi",
            "PI",
            "code",
            "7zip",
            "3d",
            "in",
            "42",
            "1,234.5",
            "-5",
            "2 +",
            "sqrt(",
            "((1 + 2)",
            "1 + 2)",
            "1/0",
            "1 % 0",
            "0^-1",
            "sqrt(-1)",
            "ln(0)",
            "log(0)",
            "1,23 + 1",
            "1234,567 + 1",
            "1. + 1",
            "10 km",
            "10 km to kg",
            "1 l to m",
            "1 C to kg",
            "1 km to zz",
            "1 km in",
            "to mi",
            "foo(2)",
            "2 @",
            "of",
        ] {
            assert!(evaluate(input).is_none(), "{input:?} should be None");
        }
    }

    #[test]
    fn deep_nesting_is_bounded() {
        let deep = format!("{}1+1{}", "(".repeat(5_000), ")".repeat(5_000));
        assert!(evaluate(&deep).is_none());
        let unary = format!("{}1", "-".repeat(5_000));
        assert!(evaluate(&unary).is_none());
        let flat = format!("{}1", "1+".repeat(2_000));
        assert_eq!(copy(&flat), "2001");
    }

    #[test]
    fn variables_and_assignment() {
        let mut vars = HashMap::new();
        let (name, value, answer) = assign("x = 10", &vars).expect("assignment");
        assert_eq!(name, "x");
        assert_eq!(value, 10.0);
        assert_eq!(answer.expression, "x = 10");
        assert_eq!(answer.display, "x = 10");
        assert_eq!(answer.copy, "10");
        vars.insert(name, value);

        let result = evaluate_with_vars("x * 2 + 5", &vars).expect("variable expression");
        assert_eq!(result.copy, "25");
        assert_eq!(result.display, "25");
        assert!(evaluate_with_vars("y + 1", &vars).is_none());

        let (name, _, answer) = assign("total = 1000 + 234.5", &vars).expect("grouped assignment");
        assert_eq!(name, "total");
        assert_eq!(answer.display, "total = 1,234.5");
        assert_eq!(answer.copy, "1234.5");

        assert!(assign("y = x * 2 + 5", &vars).is_some());
        assert!(assign("2 = 3", &vars).is_none());
        assert!(assign("x == 2", &vars).is_none());
        assert!(assign("km = 5", &vars).is_none());
        assert!(assign("e = 5", &vars).is_none());
        assert!(assign("x = ", &vars).is_none());

        // Existing meanings stay first.
        assert_eq!(copy("10 / 5"), "2");
        assert_eq!(copy("15% of 80"), "12");
        close("10 km to mi", 10000.0 / 1609.344);
    }
}
