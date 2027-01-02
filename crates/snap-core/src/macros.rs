//! Command chains configured in `config.json`.
use crate::config::{Macro, MacroAction};

/// Finds macros whose name or keywords match a query.
pub fn matches(macro_: &Macro, query: &str) -> bool {
    let query = query.trim().to_lowercase();
    if query.is_empty() {
        return true;
    }
    macro_.name.to_lowercase().contains(&query)
        || macro_
            .keywords
            .iter()
            .any(|keyword| keyword.to_lowercase().contains(&query))
}

/// Finds a macro by its name, ignoring case and surrounding whitespace.
pub fn find<'a>(macros: &'a [Macro], name: &str) -> Option<&'a Macro> {
    let name = name.trim();
    if name.is_empty() {
        return None;
    }
    macros
        .iter()
        .find(|macro_| macro_.name.trim().eq_ignore_ascii_case(name))
}

/// Checks that a macro can run: it has a name, at least one step, and every
/// step that needs a value has one.
pub fn validate(macro_: &Macro) -> Result<(), String> {
    if macro_.name.trim().is_empty() {
        return Err("The macro needs a name.".to_owned());
    }
    if macro_.steps.is_empty() {
        return Err("The macro has no steps.".to_owned());
    }
    for (index, step) in macro_.steps.iter().enumerate() {
        let number = index + 1;
        match step.action {
            MacroAction::Wait => {
                if step.wait_ms == 0 {
                    return Err(format!("Step {number}: a wait needs a duration."));
                }
            }
            MacroAction::Open | MacroAction::Script | MacroAction::Paste => {
                if step.value.trim().is_empty() {
                    return Err(format!("Step {number}: enter a value."));
                }
            }
            MacroAction::Url => {
                let value = step.value.trim();
                if value.is_empty() {
                    return Err(format!("Step {number}: enter a value."));
                }
                let is_url = ["http://", "https://"].iter().any(|prefix| {
                    value
                        .get(..prefix.len())
                        .is_some_and(|head| head.eq_ignore_ascii_case(prefix))
                });
                if !is_url {
                    return Err(format!(
                        "Step {number}: the address must start with http:// or https://."
                    ));
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::MacroStep;

    fn step(action: MacroAction, value: &str) -> MacroStep {
        MacroStep {
            action,
            value: value.to_owned(),
            wait_ms: if action == MacroAction::Wait { 500 } else { 0 },
        }
    }

    fn sample() -> Macro {
        Macro {
            name: "Morning".to_owned(),
            keywords: vec!["work".to_owned()],
            steps: vec![
                step(MacroAction::Open, "C:\\Apps\\mail.exe"),
                step(MacroAction::Url, "https://example.com"),
                step(MacroAction::Wait, ""),
            ],
        }
    }

    #[test]
    fn find_matches_names_ignoring_case() {
        let macros = vec![sample()];
        assert_eq!(
            find(&macros, "  morning ").map(|m| m.name.as_str()),
            Some("Morning")
        );
        assert!(find(&macros, "evening").is_none());
        assert!(find(&macros, " ").is_none());
        assert!(matches(&macros[0], "WORK"));
    }

    #[test]
    fn validate_accepts_good_macros_and_reports_bad_steps() {
        assert_eq!(validate(&sample()), Ok(()));

        let mut unnamed = sample();
        unnamed.name = "  ".to_owned();
        assert!(validate(&unnamed).is_err());

        let mut empty = sample();
        empty.steps.clear();
        assert!(validate(&empty).is_err());

        let mut blank_value = sample();
        blank_value.steps[0].value = " ".to_owned();
        assert!(validate(&blank_value).unwrap_err().contains("Step 1"));

        let mut bad_url = sample();
        bad_url.steps[1].value = "example.com".to_owned();
        assert!(validate(&bad_url).unwrap_err().contains("Step 2"));

        let mut zero_wait = sample();
        zero_wait.steps[2].wait_ms = 0;
        assert!(validate(&zero_wait).unwrap_err().contains("Step 3"));
    }
}
