//! Currency conversion: parsing a conversion and answering it from daily rates.
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

use crate::calc;

/// Currency codes frankfurter.dev reports against the US dollar.
pub const CODES: &[&str] = &[
    "AUD", "BRL", "CAD", "CHF", "CNY", "CZK", "DKK", "EUR", "GBP", "HKD", "HUF", "IDR", "ILS",
    "INR", "ISK", "JPY", "KRW", "MXN", "MYR", "NOK", "NZD", "PHP", "PLN", "RON", "SEK", "SGD",
    "THB", "TRY", "USD", "ZAR",
];

/// CoinGecko coin ids for the crypto codes accepted in conversions.
pub const CRYPTO_IDS: &[(&str, &str)] = &[
    ("BTC", "bitcoin"),
    ("ETH", "ethereum"),
    ("SOL", "solana"),
    ("XRP", "ripple"),
    ("DOGE", "dogecoin"),
    ("ADA", "cardano"),
    ("DOT", "polkadot"),
    ("LTC", "litecoin"),
    ("LINK", "chainlink"),
    ("USDT", "tether"),
    ("USDC", "usd-coin"),
];

/// A parsed currency conversion request.
#[derive(Clone, Debug, PartialEq)]
pub struct Conversion {
    /// How much of `from` to convert.
    pub amount: f64,
    /// Upper-case code of the source currency.
    pub from: String,
    /// Upper-case code of the target currency.
    pub to: String,
    /// Requested historical rate day, `YYYY-MM-DD`, when one was given.
    pub date: Option<String>,
}

/// Exchange rates per one US dollar, with the day they were published.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Rates {
    /// Publication day, `YYYY-MM-DD`.
    pub date: String,
    /// Unix seconds when the rates were fetched.
    pub fetched_at: u64,
    /// Currency codes to units per US dollar.
    pub rates: HashMap<String, f64>,
}

impl Rates {
    /// Reads frankfurter.dev's latest-rates JSON. Adds USD = 1 and refuses
    /// non-finite or non-positive rates.
    pub fn parse(bytes: &[u8], now: u64) -> Option<Self> {
        #[derive(Deserialize)]
        struct Raw {
            date: String,
            rates: HashMap<String, f64>,
        }
        let raw: Raw = serde_json::from_slice(bytes).ok()?;
        let mut rates = raw.rates;
        if rates.values().any(|rate| !rate.is_finite() || *rate <= 0.0) {
            return None;
        }
        rates.insert("USD".to_owned(), 1.0);
        Some(Self {
            date: raw.date,
            fetched_at: now,
            rates,
        })
    }

    /// Merges CoinGecko's `{ "bitcoin": { "usd": 49040 } }` prices into the
    /// rates as units per US dollar. Returns whether any crypto rate was added;
    /// malformed input leaves the rates unchanged.
    pub fn merge_crypto(&mut self, bytes: &[u8], now: u64) -> bool {
        #[derive(Deserialize)]
        struct Coin {
            usd: f64,
        }
        let Ok(prices) = serde_json::from_slice::<HashMap<String, Coin>>(bytes) else {
            return false;
        };
        let mut inserted = false;
        for (code, coin_id) in CRYPTO_IDS {
            let Some(coin) = prices.get(*coin_id) else {
                continue;
            };
            let usd = coin.usd;
            if !usd.is_finite() || usd <= 0.0 {
                continue;
            }
            let rate = 1.0 / usd;
            if !rate.is_finite() || rate <= 0.0 || rate > 1e12 {
                continue;
            }
            self.rates.insert((*code).to_owned(), rate);
            inserted = true;
        }
        if inserted {
            self.fetched_at = now;
        }
        inserted
    }
}

/// Parses `<amount> CODE to|in|as CODE` or a currency symbol before the
/// amount. The amount may be any arithmetic the calculator understands.
pub fn parse(input: &str) -> Option<Conversion> {
    let text = input.trim();
    let (text, date) = strip_date(text)?;
    let first = text.chars().next()?;
    let fixed_from = match first {
        '$' => Some("USD"),
        '€' => Some("EUR"),
        '£' => Some("GBP"),
        '¥' => Some("JPY"),
        '₹' => Some("INR"),
        _ => None,
    };
    let text = match fixed_from {
        Some(_) => &text[first.len_utf8()..],
        None => text,
    };
    let text = text.trim_start();
    let (before_to, to_word) = split_last_word(text)?;
    let (before_sep, separator) = split_last_word(before_to)?;
    if !separator.eq_ignore_ascii_case("to")
        && !separator.eq_ignore_ascii_case("in")
        && !separator.eq_ignore_ascii_case("as")
    {
        return None;
    }
    let to = code(to_word)?;
    let (amount_text, from) = if let Some(from) = fixed_from {
        (before_sep, from.to_owned())
    } else {
        let (amount_text, from_word) = split_last_word(before_sep)?;
        (amount_text, code(from_word)?)
    };
    let amount = calc::amount(amount_text)?;
    Some(Conversion {
        amount,
        from,
        to,
        date,
    })
}

fn strip_date(text: &str) -> Option<(&str, Option<String>)> {
    let Some((before_last, last)) = split_last_word(text) else {
        return Some((text, None));
    };
    let Some((before_on, word)) = split_last_word(before_last) else {
        return Some((text, None));
    };
    if !word.eq_ignore_ascii_case("on") {
        return Some((text, None));
    }
    let date = parse_date(last)?;
    Some((before_on, Some(date)))
}

fn parse_date(word: &str) -> Option<String> {
    let bytes = word.as_bytes();
    if bytes.len() != 10
        || bytes[4] != b'-'
        || bytes[7] != b'-'
        || !bytes
            .iter()
            .enumerate()
            .all(|(i, b)| i == 4 || i == 7 || b.is_ascii_digit())
    {
        return None;
    }
    let year = word[0..4].parse::<i32>().ok()?;
    let month = word[5..7].parse::<u8>().ok()?;
    let day = word[8..10].parse::<u8>().ok()?;
    crate::dates::Date::new(year, month, day)?;
    Some(word.to_owned())
}

/// Formats a conversion using rates per US dollar, without rounding the
/// displayed currency to fewer places than it uses.
pub fn answer(conversion: &Conversion, rates: &Rates) -> Option<calc::Answer> {
    let from_rate = *rates.rates.get(&conversion.from)?;
    let to_rate = *rates.rates.get(&conversion.to)?;
    let value = conversion.amount / from_rate * to_rate;
    if !value.is_finite() {
        return None;
    }
    let value = if value == 0.0 { 0.0 } else { value };
    let raw = if is_crypto(&conversion.to) {
        format_crypto(value)
    } else if matches!(conversion.to.as_str(), "JPY" | "KRW" | "IDR") {
        format!("{value:.0}")
    } else {
        format!("{value:.2}")
    };
    let display = format!("{} {}", group_number(&raw), conversion.to);
    let expression = format!(
        "{} {} · rate of {}",
        format_amount(conversion.amount),
        conversion.from,
        date_label(&rates.date)
    );
    Some(calc::Answer {
        expression,
        display,
        copy: raw,
    })
}

fn split_last_word(text: &str) -> Option<(&str, &str)> {
    let text = text.trim_end();
    let (index, _) = text
        .char_indices()
        .rev()
        .find(|(_, ch)| ch.is_whitespace())?;
    Some((text[..index].trim_end(), text[index..].trim_start()))
}

fn code(word: &str) -> Option<String> {
    let upper = word.to_ascii_uppercase();
    let known =
        CODES.contains(&upper.as_str()) || CRYPTO_IDS.iter().any(|(coin, _)| *coin == upper);
    known.then_some(upper)
}

fn is_crypto(code: &str) -> bool {
    CRYPTO_IDS.iter().any(|(coin, _)| *coin == code)
}

fn format_crypto(value: f64) -> String {
    let raw = format!("{value:.8}");
    let trimmed = raw.trim_end_matches('0');
    let trimmed = trimmed.strip_suffix('.').unwrap_or(trimmed);
    if trimmed.contains('.') {
        trimmed.to_owned()
    } else {
        format!("{trimmed}.00")
    }
}

fn group_number(raw: &str) -> String {
    let (sign, body) = match raw.strip_prefix('-') {
        Some(body) => ("-", body),
        None => ("", raw),
    };
    match body.split_once('.') {
        Some((integer, fraction)) => format!("{sign}{}.{fraction}", calc::group_digits(integer)),
        None => format!("{sign}{}", calc::group_digits(body)),
    }
}

fn format_amount(amount: f64) -> String {
    let raw = format!("{amount:.10}");
    let trimmed = raw.trim_end_matches('0').trim_end_matches('.');
    if trimmed.is_empty() || trimmed == "-0" {
        "0".to_owned()
    } else {
        trimmed.to_owned()
    }
}

fn date_label(date: &str) -> String {
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let mut parts = date.split('-');
    let (Some(year), Some(month), Some(day), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return date.to_owned();
    };
    let (Ok(year), Ok(month), Ok(day)) = (
        year.parse::<u32>(),
        month.parse::<usize>(),
        day.parse::<u32>(),
    ) else {
        return date.to_owned();
    };
    let Some(name) = month.checked_sub(1).and_then(|index| MONTHS.get(index)) else {
        return date.to_owned();
    };
    format!("{day} {name} {year}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rates(json: &str) -> Rates {
        Rates::parse(json.as_bytes(), 10).unwrap()
    }

    fn sample() -> Rates {
        rates(r#"{"date":"2026-12-30","rates":{"INR":93.68,"JPY":150,"EUR":0.9}}"#)
    }

    #[test]
    fn dollars_to_rupees_formats_the_amount_and_rate_date() {
        let conversion = parse("50 usd to inr").unwrap();
        assert_eq!(conversion.from, "USD");
        assert_eq!(conversion.to, "INR");
        let result = answer(&conversion, &sample()).unwrap();
        assert_eq!(result.copy, "4684.00");
        assert_eq!(result.display, "4,684.00 INR");
        assert_eq!(result.expression, "50 USD · rate of 30 Dec 2026");

        let symbol = parse("$50 in inr").unwrap();
        assert_eq!(symbol, conversion);
        assert_eq!(answer(&symbol, &sample()).unwrap(), result);
    }

    #[test]
    fn arithmetic_amounts_and_symbols_are_understood() {
        let conversion = parse("10 + 5 usd to inr").unwrap();
        assert_eq!(conversion.amount, 15.0);
        assert_eq!(answer(&conversion, &sample()).unwrap().copy, "1405.20");

        let conversion = parse("€10 as usd").unwrap();
        assert_eq!(conversion.from, "EUR");
        assert_eq!(conversion.to, "USD");
        let result = answer(&conversion, &sample()).unwrap();
        assert_eq!(result.copy, "11.11");
    }

    #[test]
    fn unknown_codes_and_other_units_are_not_currency() {
        assert!(parse("50 usd to xyz").is_none());
        assert!(parse("10 km to mi").is_none());
        assert!(calc::evaluate("10 km to mi").is_some());
        assert!(parse("50 usd").is_none());
    }

    #[test]
    fn zero_decimal_currencies_have_no_fraction() {
        let conversion = parse("50 usd to jpy").unwrap();
        let result = answer(&conversion, &sample()).unwrap();
        assert_eq!(result.copy, "7500");
        assert_eq!(result.display, "7,500 JPY");
    }

    #[test]
    fn rates_refuse_bad_values_and_add_the_dollar() {
        let parsed = sample();
        assert_eq!(parsed.rates.get("USD"), Some(&1.0));
        assert_eq!(parsed.fetched_at, 10);
        assert!(Rates::parse(br#"{"date":"2026-12-30","rates":{"EUR":0}}"#, 1).is_none());
        assert!(Rates::parse(br#"{"date":"2026-12-30","rates":{"EUR":-1.5}}"#, 1).is_none());
        assert!(Rates::parse(br#"not json"#, 1).is_none());
    }

    #[test]
    fn crypto_conversions_format_from_merged_prices() {
        let mut rates = sample();
        assert!(rates.merge_crypto(
            br#"{"bitcoin":{"usd":49040},"ethereum":{"usd":2450},"dogecoin":{"usd":0}}"#,
            20
        ));
        assert_eq!(rates.fetched_at, 20);
        let btc = parse("50 usd to btc").unwrap();
        let result = answer(&btc, &rates).unwrap();
        assert_eq!(result.display, "0.00101958 BTC");
        assert_eq!(result.copy, "0.00101958");
        assert_eq!(result.expression, "50 USD · rate of 30 Dec 2026");

        let usd = parse("1 btc to usd").unwrap();
        let result = answer(&usd, &rates).unwrap();
        assert_eq!(result.display, "49,040.00 USD");
        assert_eq!(result.copy, "49040.00");

        let one = parse("49040 usd to btc").unwrap();
        let result = answer(&one, &rates).unwrap();
        assert_eq!(result.display, "1.00 BTC");
        assert_eq!(result.copy, "1.00");
    }

    #[test]
    fn crypto_merge_refuses_wrong_shape_and_leaves_rates() {
        let mut rates = sample();
        let before = rates.clone();
        assert!(!rates.merge_crypto(br#"not json"#, 99));
        assert!(!rates.merge_crypto(br#"{"bitcoin":49040}"#, 99));
        assert!(!rates.merge_crypto(br#"{"unknown":{"usd":5}}"#, 99));
        assert!(!rates.merge_crypto(br#"{"bitcoin":{"usd":-1}}"#, 99));
        assert!(!rates.merge_crypto(br#"{"bitcoin":{"usd":1e-30}}"#, 99));
        assert_eq!(rates, before);
    }

    #[test]
    fn historical_date_is_parsed_and_the_answer_labels_the_rates_date() {
        let conversion = parse("50 usd to btc on 2024-01-02").unwrap();
        assert_eq!(conversion.from, "USD");
        assert_eq!(conversion.to, "BTC");
        assert_eq!(conversion.amount, 50.0);
        assert_eq!(conversion.date.as_deref(), Some("2024-01-02"));
        let mut rates = sample();
        assert!(rates.merge_crypto(br#"{"bitcoin":{"usd":49040}}"#, 20));
        let result = answer(&conversion, &rates).unwrap();
        assert_eq!(result.expression, "50 USD · rate of 30 Dec 2026");

        assert!(parse("$50 in inr on 2024-01-02").unwrap().date.is_some());
        assert!(parse("50 usd to inr on 2024-02-30").is_none());
        assert!(parse("50 usd to inr on 2024-1-2").is_none());
        assert!(parse("50 usd to inr on fixture").is_none());
    }
}
