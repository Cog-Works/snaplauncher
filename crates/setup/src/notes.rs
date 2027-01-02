//! The release notes shown in the setup window, from the repository changelog.
pub const CHANGELOG: &str = include_str!("../../../CHANGELOG.md");

/// Lines of the `## version` section, without the heading, blank lines or the
/// `- ` bullet markers.
pub fn for_version(changelog: &str, version: &str) -> Vec<String> {
    let mut lines = Vec::new();
    let mut inside = false;
    for raw in changelog.lines() {
        let line = raw.trim_end();
        if let Some(heading) = line.strip_prefix("## ") {
            if inside {
                break;
            }
            let heading = heading.trim();
            let heading = heading.strip_prefix('[').unwrap_or(heading);
            let heading = heading.strip_suffix(']').unwrap_or(heading);
            let heading = heading.strip_prefix('v').unwrap_or(heading);
            if heading == version {
                inside = true;
            }
            continue;
        }
        if !inside {
            continue;
        }
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        lines.push(clean(line.strip_prefix("- ").unwrap_or(line)));
    }
    lines
}

/// Drops the inline Markdown emphasis the changelog uses, keeping the words.
fn clean(text: &str) -> String {
    text.replace("**", "").replace('`', "")
}

/// The notes for the version this setup installs, or a pointer to the release
/// page when the changelog has no section for it.
pub fn current() -> Vec<String> {
    let notes = for_version(CHANGELOG, env!("CARGO_PKG_VERSION"));
    if notes.is_empty() {
        vec!["See the release notes on GitHub.".to_owned()]
    } else {
        notes
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str =
        "# Changelog\n\n## 0.7.0\n\n- One thing.\n- Another thing.\n\n## 0.6.0\n\n- Older.\n";

    #[test]
    fn picks_only_the_wanted_version() {
        assert_eq!(for_version(SAMPLE, "0.6.0"), vec!["Older.".to_owned()]);
        assert_eq!(for_version(SAMPLE, "0.9.9"), Vec::<String>::new());
    }

    #[test]
    fn strips_bullets_and_keeps_wrapped_lines() {
        let changelog = "## 1.2.3\n\n- First.\n  continued.\n- Second.\n";
        assert_eq!(
            for_version(changelog, "1.2.3"),
            vec![
                "First.".to_owned(),
                "continued.".to_owned(),
                "Second.".to_owned()
            ]
        );
    }

    #[test]
    fn the_changelog_has_notes_for_this_version() {
        let notes = for_version(CHANGELOG, env!("CARGO_PKG_VERSION"));
        assert!(
            !notes.is_empty(),
            "CHANGELOG.md needs a section for {}",
            env!("CARGO_PKG_VERSION")
        );
    }
}
