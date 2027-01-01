//! Recent calculator results, kept newest first.

use serde::{Deserialize, Serialize};

/// One accepted calculation in the history.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CalcEntry {
    /// The expression as typed.
    pub expression: String,
    /// Grouped value shown in the answer row.
    pub display: String,
    /// Bare value copied to the clipboard.
    pub copy: String,
    /// Unix seconds when the calculation was accepted.
    pub at: u64,
}

/// Calculator history with its newest entry first.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CalcHistory {
    /// Entries newest first.
    pub entries: Vec<CalcEntry>,
}

impl CalcHistory {
    /// Records a calculation, moving an identical one to the front with a new
    /// timestamp and keeping at most `max` entries.
    pub fn push(&mut self, expression: String, display: String, copy: String, at: u64, max: usize) {
        self.entries.retain(|entry| {
            !(entry.expression == expression && entry.display == display && entry.copy == copy)
        });
        self.entries.insert(
            0,
            CalcEntry {
                expression,
                display,
                copy,
                at,
            },
        );
        self.entries.truncate(max);
    }

    /// Forgets every entry.
    pub fn clear(&mut self) {
        self.entries.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn history() -> CalcHistory {
        let mut history = CalcHistory::default();
        history.push("1 + 1".into(), "2".into(), "2".into(), 10, 3);
        history.push("2 + 2".into(), "4".into(), "4".into(), 20, 3);
        history.push("3 + 3".into(), "6".into(), "6".into(), 30, 3);
        history
    }

    #[test]
    fn push_clears_and_truncates_newest_first() {
        let mut history = history();
        assert_eq!(
            history
                .entries
                .iter()
                .map(|entry| entry.expression.as_str())
                .collect::<Vec<_>>(),
            ["3 + 3", "2 + 2", "1 + 1"]
        );

        history.push("4 + 4".into(), "8".into(), "8".into(), 40, 3);
        assert_eq!(
            history
                .entries
                .iter()
                .map(|entry| entry.expression.as_str())
                .collect::<Vec<_>>(),
            ["4 + 4", "3 + 3", "2 + 2"]
        );

        history.clear();
        assert!(history.entries.is_empty());

        let mut none = CalcHistory::default();
        none.push("1 + 1".into(), "2".into(), "2".into(), 10, 0);
        assert!(none.entries.is_empty());
    }

    #[test]
    fn repeated_calculation_moves_to_front_and_updates_time() {
        let mut history = history();
        history.push("1 + 1".into(), "2".into(), "2".into(), 50, 3);
        assert_eq!(history.entries.len(), 3);
        assert_eq!(history.entries[0].expression, "1 + 1");
        assert_eq!(history.entries[0].at, 50);
        assert_eq!(history.entries[1].expression, "3 + 3");

        // A different copy is a different entry.
        history.push("1 + 1".into(), "2".into(), "2.0".into(), 60, 3);
        assert_eq!(history.entries.len(), 3);
        assert_eq!(history.entries[0].copy, "2.0");
    }

    #[test]
    fn old_history_without_entries_loads() {
        let history: CalcHistory = serde_json::from_str("{}").expect("default history");
        assert!(history.entries.is_empty());
    }
}
