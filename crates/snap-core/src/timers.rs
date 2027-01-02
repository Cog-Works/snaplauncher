//! Countdown timers and reminders.
use serde::{Deserialize, Serialize};

/// An active countdown timer or reminder.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Timer {
    /// Stable identifier.
    pub id: u64,
    /// Message shown when it fires.
    pub label: String,
    /// Unix seconds when it fires.
    pub due_at: u64,
    /// Whether it was created as a reminder rather than a plain timer.
    pub reminder: bool,
}

/// Active timers and reminders with monotonically increasing ids.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Timers {
    /// Active timers.
    pub timers: Vec<Timer>,
    next_id: u64,
}

impl Timers {
    /// An empty store.
    pub fn new() -> Self {
        Self::default()
    }

    /// Active timers in insertion order.
    pub fn list(&self) -> &[Timer] {
        &self.timers
    }

    /// The id the next added timer will receive.
    pub fn next_id(&self) -> u64 {
        let highest = self.timers.iter().map(|timer| timer.id).max().unwrap_or(0);
        self.next_id.max(highest) + 1
    }

    /// Add a timer that fires `seconds` after `now`. A blank label becomes
    /// `Timer` or `Reminder`. Zero seconds is ignored.
    pub fn add(&mut self, label: &str, seconds: u64, now: u64, reminder: bool) -> Option<u64> {
        if seconds == 0 {
            return None;
        }
        let id = self.next_id();
        self.next_id = id;
        let label = label.trim();
        let label = if label.is_empty() {
            if reminder { "Reminder" } else { "Timer" }.to_owned()
        } else {
            label.to_owned()
        };
        self.timers.push(Timer {
            id,
            label,
            due_at: now.saturating_add(seconds),
            reminder,
        });
        Some(id)
    }

    /// Remove the timer with `id`. True when a timer was removed.
    pub fn cancel(&mut self, id: u64) -> bool {
        let len = self.timers.len();
        self.timers.retain(|timer| timer.id != id);
        self.timers.len() != len
    }

    /// Remove and return timers due at or before `now`, earliest first.
    pub fn take_due(&mut self, now: u64) -> Vec<Timer> {
        let mut due = Vec::new();
        let mut keep = Vec::with_capacity(self.timers.len());
        for timer in self.timers.drain(..) {
            if timer.due_at <= now {
                due.push(timer);
            } else {
                keep.push(timer);
            }
        }
        self.timers = keep;
        due.sort_by_key(|timer| timer.due_at);
        due
    }
}

/// Parses durations such as `90s`, `5m`, `2h`, `1h30m` or `1d` into seconds.
pub fn parse_duration(text: &str) -> Option<u64> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    if let Ok(seconds) = text.parse::<u64>() {
        return (seconds > 0).then_some(seconds);
    }
    let mut total = 0u64;
    let mut number = 0u64;
    let mut saw_digit = false;
    let mut saw_unit = false;
    for ch in text.chars() {
        if let Some(digit) = ch.to_digit(10) {
            number = number.checked_mul(10)?.checked_add(u64::from(digit))?;
            saw_digit = true;
            continue;
        }
        if !saw_digit {
            return None;
        }
        let multiplier = match ch.to_ascii_lowercase() {
            's' => 1,
            'm' => 60,
            'h' => 3_600,
            'd' => 86_400,
            _ => return None,
        };
        total = total.checked_add(number.checked_mul(multiplier)?)?;
        number = 0;
        saw_digit = false;
        saw_unit = true;
    }
    if saw_digit {
        // Bare numbers in compound form are not accepted, but a single
        // number was handled above; here a trailing number without a unit is.
        return None;
    }
    (saw_unit && total > 0).then_some(total)
}

/// Formats seconds as a compact countdown, such as `1h 05m`.
pub fn format_remaining(seconds: u64) -> String {
    let hours = seconds / 3_600;
    let minutes = (seconds % 3_600) / 60;
    let secs = seconds % 60;
    if hours > 0 {
        format!("{hours}h {minutes:02}m {secs:02}s")
    } else if minutes > 0 {
        format!("{minutes}m {secs:02}s")
    } else {
        format!("{secs}s")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations_parse() {
        assert_eq!(parse_duration("90"), Some(90));
        assert_eq!(parse_duration("90s"), Some(90));
        assert_eq!(parse_duration("5m"), Some(300));
        assert_eq!(parse_duration("1h30m"), Some(5_400));
        assert_eq!(parse_duration("2d"), Some(172_800));
        assert_eq!(parse_duration("5x"), None);
        assert_eq!(parse_duration("0"), None);
        assert_eq!(parse_duration(""), None);
    }

    #[test]
    fn remaining_formats() {
        assert_eq!(format_remaining(65), "1m 05s");
        assert_eq!(format_remaining(3_661), "1h 01m 01s");
        assert_eq!(format_remaining(9), "9s");
    }

    #[test]
    fn timer_store_adds_cancels_and_takes_due() {
        let mut timers = Timers::default();
        assert_eq!(timers.add("x", 0, 100, false), None);
        let tea = timers.add("  tea  ", 60, 100, false).unwrap();
        let call = timers.add("", 10, 100, true).unwrap();
        assert_eq!(timers.list().len(), 2);
        assert_eq!(timers.list()[0].label, "tea");
        assert_eq!(timers.list()[1].label, "Reminder");
        assert_eq!(timers.list()[0].due_at, 160);

        let due = timers.take_due(110);
        assert_eq!(due.len(), 1);
        assert_eq!(due[0].id, call);
        assert_eq!(timers.list().len(), 1);

        assert!(timers.cancel(tea));
        assert!(!timers.cancel(tea));
        assert!(timers.list().is_empty());
    }

    #[test]
    fn timer_store_from_old_json_continues_ids() {
        let mut timers: Timers = serde_json::from_str(
            r#"{"timers":[{"id":4,"label":"old","due_at":10,"reminder":false}]}"#,
        )
        .unwrap();
        assert_eq!(timers.add("new", 5, 0, false), Some(5));
    }
}
