//! Calendar date parsing and arithmetic for the calculator.

use crate::calc::Answer;

const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];
const WEEKDAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];

/// A calendar day, stored as days since 1970-01-01.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Date(i64);

impl Date {
    /// A real calendar day; years 1 to 9999 only.
    pub fn new(year: i32, month: u8, day: u8) -> Option<Self> {
        if !(1..=9999).contains(&year) || !(1..=12).contains(&month) {
            return None;
        }
        let day_in_month = days_in_month(year, month);
        if day == 0 || u32::from(day) > day_in_month {
            return None;
        }
        Some(Self(days_from_civil(year, month, day)))
    }

    /// (year, month, day) in the proleptic Gregorian calendar.
    fn civil(self) -> (i32, u8, u8) {
        let z = self.0 + 719_468;
        let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
        let doe = z - era * 146_097;
        let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
        let y = yoe + era * 400;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let day = doy - (153 * mp + 2) / 5 + 1;
        let month = mp + if mp < 10 { 3 } else { -9 };
        let year = y + i64::from(month <= 2);
        (year as i32, month as u8, day as u8)
    }

    fn weekday(self) -> usize {
        (self.0 + 4).rem_euclid(7) as usize
    }
}

fn days_from_civil(year: i32, month: u8, day: u8) -> i64 {
    let y = i64::from(year) - i64::from(month <= 2);
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let m = i64::from(month);
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + i64::from(day) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn is_leap(year: i32) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

fn days_in_month(year: i32, month: u8) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if is_leap(year) => 29,
        2 => 28,
        _ => 0,
    }
}

/// Evaluates date questions and date arithmetic. `today` anchors relative dates.
pub fn evaluate(input: &str, today: Date) -> Option<Answer> {
    let expression = input.trim();
    if expression.is_empty() {
        return None;
    }
    let words: Vec<String> = expression
        .to_lowercase()
        // "today+45 days". A minus stays put: dates have them inside.
        .replace('+', " + ")
        .split(|c: char| c.is_whitespace() || c == ',')
        .filter(|word| !word.is_empty())
        .map(str::to_owned)
        .collect();
    let mut parser = Parser {
        words: &words,
        pos: 0,
    };
    let outcome = if parser.peek() == Some("how") {
        parser.next();
        if !parser.eat("many") {
            return None;
        }
        day_count(&mut parser, today)?
    } else if parser.peek() == Some("days") {
        day_count(&mut parser, today)?
    } else {
        relative(&mut parser, today)?
    };
    if !parser.done() {
        return None;
    }
    answer(outcome, expression)
}

enum Outcome {
    Days(i64),
    Date(Date),
}

fn answer(outcome: Outcome, expression: &str) -> Option<Answer> {
    match outcome {
        Outcome::Days(count) => {
            let unit = if count == 1 || count == -1 {
                "day"
            } else {
                "days"
            };
            Some(Answer {
                expression: expression.to_owned(),
                display: format!("{count} {unit}"),
                copy: count.to_string(),
            })
        }
        Outcome::Date(date) => {
            let (year, month, day) = date.civil();
            Some(Answer {
                expression: expression.to_owned(),
                display: format!(
                    "{}, {day} {} {year}",
                    WEEKDAYS[date.weekday()],
                    MONTHS[usize::from(month - 1)]
                ),
                copy: format!("{year:04}-{month:02}-{day:02}"),
            })
        }
    }
}

struct Parser<'a> {
    words: &'a [String],
    pos: usize,
}

impl<'a> Parser<'a> {
    fn peek(&self) -> Option<&'a str> {
        self.words.get(self.pos).map(String::as_str)
    }

    fn next(&mut self) -> Option<&'a str> {
        let word = self.peek()?;
        self.pos += 1;
        Some(word)
    }

    fn eat(&mut self, word: &str) -> bool {
        if self.peek() == Some(word) {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    fn done(&self) -> bool {
        self.pos == self.words.len()
    }
}

fn day_count(parser: &mut Parser, today: Date) -> Option<Outcome> {
    if !parser.eat("days") {
        return None;
    }
    let count = match parser.next()? {
        "until" | "till" | "to" => {
            let target = parse_date(parser, today, MissingYear::NextFrom(today))?;
            target.0 - today.0
        }
        "since" => {
            let target = parse_date(parser, today, MissingYear::LastUpTo(today))?;
            today.0 - target.0
        }
        "between" => {
            let start = parse_date(parser, today, MissingYear::ThisYear)?;
            if !parser.eat("and") {
                return None;
            }
            let end = parse_date(parser, today, MissingYear::ThisYear)?;
            end.0 - start.0
        }
        "from" => {
            let start = parse_date(parser, today, MissingYear::ThisYear)?;
            if !parser.eat("to") {
                return None;
            }
            let end = parse_date(parser, today, MissingYear::ThisYear)?;
            end.0 - start.0
        }
        _ => return None,
    };
    Some(Outcome::Days(count))
}

fn relative(parser: &mut Parser, today: Date) -> Option<Outcome> {
    if parser.eat("in") {
        let amount = parse_number(parser.next()?)?;
        let unit = parse_unit(parser.next()?)?;
        return add_unit(today, amount, unit, 1).map(Outcome::Date);
    }
    if let Some(amount) = parser.peek().and_then(parse_number) {
        let next_is_unit = parser
            .words
            .get(parser.pos + 1)
            .is_some_and(|word| parse_unit(word).is_some());
        if next_is_unit {
            parser.next();
            let unit = parse_unit(parser.next()?)?;
            let direction = if parser.eat("ago") {
                -1
            } else if parser.eat("from") {
                if !(parser.eat("now") || parser.eat("today")) {
                    return None;
                }
                1
            } else {
                return None;
            };
            return add_unit(today, amount, unit, direction).map(Outcome::Date);
        }
    }
    arithmetic(parser, today).map(Outcome::Date)
}

fn arithmetic(parser: &mut Parser, today: Date) -> Option<Date> {
    let mut date = parse_date(parser, today, MissingYear::ThisYear)?;
    let mut segments = 0usize;
    while let Some((direction, amount)) = parse_operator(parser) {
        let unit = parse_unit(parser.next()?)?;
        date = add_unit(date, amount, unit, direction)?;
        segments += 1;
    }
    (segments > 0).then_some(date)
}

fn parse_operator(parser: &mut Parser) -> Option<(i64, i64)> {
    let sign = if parser.eat("+") {
        1
    } else if parser.eat("-") {
        -1
    } else {
        let word = parser.peek()?;
        let rest = word.strip_prefix('+').or_else(|| word.strip_prefix('-'))?;
        if rest.is_empty() || !rest.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        parser.next();
        let direction = if word.starts_with('-') { -1 } else { 1 };
        let amount = parse_number(rest)?;
        return Some((direction, amount));
    };
    let amount = parse_number(parser.next()?)?;
    Some((sign, amount))
}

fn parse_number(word: &str) -> Option<i64> {
    if word.is_empty() || !word.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let value: u32 = word.parse().ok()?;
    (value <= 100_000).then_some(i64::from(value))
}

fn parse_unit(word: &str) -> Option<Unit> {
    match word {
        "day" | "days" => Some(Unit::Day),
        "week" | "weeks" => Some(Unit::Week),
        "month" | "months" => Some(Unit::Month),
        "year" | "years" => Some(Unit::Year),
        _ => None,
    }
}

#[derive(Clone, Copy)]
enum Unit {
    Day,
    Week,
    Month,
    Year,
}

#[derive(Clone, Copy)]
enum MissingYear {
    ThisYear,
    NextFrom(Date),
    LastUpTo(Date),
}

fn parse_date(parser: &mut Parser, today: Date, policy: MissingYear) -> Option<Date> {
    let word = parser.next()?;
    match word {
        "today" | "now" => return Some(today),
        "tomorrow" => return add_days(today, 1),
        "yesterday" => return add_days(today, -1),
        _ => {}
    }
    if let Some(date) = parse_iso(word) {
        return Some(date);
    }
    if let Some(month) = month_number(word) {
        let day = parse_day(parser.next()?)?;
        if let Some(year) = parser.peek().and_then(parse_year) {
            parser.next();
            return Date::new(year, month, day);
        }
        return resolve_year(today, month, day, policy);
    }
    let day = parse_day(word)?;
    let month = month_number(parser.next()?)?;
    if let Some(year) = parser.peek().and_then(parse_year) {
        parser.next();
        return Date::new(year, month, day);
    }
    resolve_year(today, month, day, policy)
}

fn parse_iso(word: &str) -> Option<Date> {
    let mut parts = word.split('-');
    let year = parts.next()?;
    let month = parts.next()?;
    let day = parts.next()?;
    if parts.next().is_some() {
        return None;
    }
    if year.len() != 4 || !year.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    if month.is_empty()
        || month.len() > 2
        || !month.bytes().all(|b| b.is_ascii_digit())
        || day.is_empty()
        || day.len() > 2
        || !day.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    Date::new(year.parse().ok()?, month.parse().ok()?, day.parse().ok()?)
}

fn parse_day(word: &str) -> Option<u8> {
    if word.is_empty() || word.len() > 2 || !word.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let day: u8 = word.parse().ok()?;
    (1..=31).contains(&day).then_some(day)
}

fn parse_year(word: &str) -> Option<i32> {
    if word.len() != 4 || !word.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let year: i32 = word.parse().ok()?;
    (1..=9999).contains(&year).then_some(year)
}

fn month_number(word: &str) -> Option<u8> {
    let month = match word {
        "jan" | "january" => 1,
        "feb" | "february" => 2,
        "mar" | "march" => 3,
        "apr" | "april" => 4,
        "may" => 5,
        "jun" | "june" => 6,
        "jul" | "july" => 7,
        "aug" | "august" => 8,
        "sep" | "september" => 9,
        "oct" | "october" => 10,
        "nov" | "november" => 11,
        "dec" | "december" => 12,
        _ => return None,
    };
    Some(month)
}

fn resolve_year(today: Date, month: u8, day: u8, policy: MissingYear) -> Option<Date> {
    let (current_year, _, _) = today.civil();
    match policy {
        MissingYear::ThisYear => Date::new(current_year, month, day),
        MissingYear::NextFrom(today) => (0..=8).find_map(|offset| {
            let candidate = Date::new(current_year + offset, month, day)?;
            (candidate >= today).then_some(candidate)
        }),
        MissingYear::LastUpTo(today) => (0..=8).find_map(|offset| {
            let candidate = Date::new(current_year - offset, month, day)?;
            (candidate <= today).then_some(candidate)
        }),
    }
}

fn add_days(date: Date, days: i64) -> Option<Date> {
    let result = Date(date.0.checked_add(days)?);
    let (year, _, _) = result.civil();
    (1..=9999).contains(&year).then_some(result)
}

fn add_unit(date: Date, amount: i64, unit: Unit, direction: i64) -> Option<Date> {
    let total = amount.checked_mul(direction)?;
    match unit {
        Unit::Day => add_days(date, total),
        Unit::Week => add_days(date, total.checked_mul(7)?),
        Unit::Month => {
            let (year, month, day) = date.civil();
            let months = i64::from(year) * 12 + i64::from(month - 1) + total;
            let new_year = i32::try_from(months.div_euclid(12)).ok()?;
            let new_month = (months.rem_euclid(12) + 1) as u8;
            if !(1..=9999).contains(&new_year) {
                return None;
            }
            let day = day.min(days_in_month(new_year, new_month) as u8);
            Date::new(new_year, new_month, day)
        }
        Unit::Year => {
            let (year, month, day) = date.civil();
            let new_year = i32::try_from(i64::from(year) + total).ok()?;
            if !(1..=9999).contains(&new_year) {
                return None;
            }
            let day = day.min(days_in_month(new_year, month) as u8);
            Date::new(new_year, month, day)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn today() -> Date {
        Date::new(2026, 12, 31).unwrap()
    }

    #[test]
    fn day_counts_until_since_and_between() {
        let answer = evaluate("days until 25 dec", today()).unwrap();
        assert_eq!(answer.display, "359 days");
        assert_eq!(answer.copy, "359");
        assert_eq!(answer.expression, "days until 25 dec");

        assert_eq!(
            evaluate("days since 2026-12-01", today()).unwrap().copy,
            "30"
        );
        assert_eq!(
            evaluate("how many days till 1 jan 2027", today())
                .unwrap()
                .copy,
            "1"
        );
        assert_eq!(
            evaluate("days between 2026-12-01 and 2026-12-31", today())
                .unwrap()
                .copy,
            "30"
        );
        assert_eq!(
            evaluate("days from 2026-12-01 to 2026-12-31", today())
                .unwrap()
                .copy,
            "30"
        );
        assert_eq!(
            evaluate("days until 2026-12-30", today()).unwrap().copy,
            "-1"
        );
    }

    #[test]
    fn date_arithmetic_and_clamping() {
        let answer = evaluate("today + 45 days", today()).unwrap();
        assert_eq!(answer.copy, "2027-02-14");
        assert_eq!(answer.display, "Sun, 14 Feb 2027");
        assert_eq!(
            evaluate("today+45 days", today()).unwrap().copy,
            "2027-02-14"
        );

        let answer = evaluate("31 jan 2027 + 1 month", today()).unwrap();
        assert_eq!(answer.copy, "2027-02-28");
        assert_eq!(answer.display, "Sun, 28 Feb 2027");

        assert_eq!(
            evaluate("29 feb 2028 + 1 year", today()).unwrap().copy,
            "2029-02-28"
        );
        assert_eq!(evaluate("in 2 weeks", today()).unwrap().copy, "2027-01-14");
        assert_eq!(evaluate("3 days ago", today()).unwrap().copy, "2026-12-28");
        assert_eq!(
            evaluate("2 weeks from today", today()).unwrap().copy,
            "2027-01-14"
        );
    }

    #[test]
    fn invalid_dates_and_non_dates_are_rejected() {
        assert!(evaluate("30 feb", today()).is_none());
        assert!(evaluate("10 / 5", today()).is_none());
        assert!(evaluate("today + 100001 days", today()).is_none());
        assert!(evaluate("days until 29 feb", today()).is_some());
    }
}
