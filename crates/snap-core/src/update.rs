//! Update check: the latest GitHub release compared with this version.
use serde::{Deserialize, Serialize};

const RELEASE_URL_PREFIX: &str = "https://github.com/Cog-Works/snaplauncher/releases/";

/// A published release from GitHub's latest-release endpoint.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Release {
    /// The release's version numbers, from its `v0.4.1` tag.
    pub version: [u32; 3],
    /// The release's web page.
    pub url: String,
}

#[derive(Deserialize)]
struct RawRelease {
    tag_name: Option<String>,
    html_url: Option<String>,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
}

/// Reads GitHub's latest-release JSON, refusing drafts, prereleases and
/// releases outside the launcher's own release pages.
pub fn parse(bytes: &[u8]) -> Option<Release> {
    let raw: RawRelease = serde_json::from_slice(bytes).ok()?;
    if raw.draft || raw.prerelease {
        return None;
    }
    let version = version(raw.tag_name.as_deref()?)?;
    let url = raw.html_url?;
    if !url.starts_with(RELEASE_URL_PREFIX) {
        return None;
    }
    Some(Release { version, url })
}

impl Release {
    /// Whether this release is newer than `current`, such as `0.4.0`.
    pub fn is_newer(&self, current: &str) -> bool {
        version(current).is_some_and(|current| self.version > current)
    }
}

fn version(text: &str) -> Option<[u32; 3]> {
    let text = text.trim();
    let text = text.strip_prefix('v').unwrap_or(text);
    let mut parts = text.split('.');
    let version = [
        parts.next()?.parse().ok()?,
        parts.next()?.parse().ok()?,
        parts.next()?.parse().ok()?,
    ];
    if parts.next().is_some() {
        return None;
    }
    Some(version)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn release(tag: &str, url: &str) -> Option<Release> {
        let json = format!(r#"{{"tag_name":"{tag}","html_url":"{url}"}}"#);
        parse(json.as_bytes())
    }

    const URL: &str = "https://github.com/Cog-Works/snaplauncher/releases/tag/v0.4.1";

    #[test]
    fn version_comparison_is_numeric_per_part() {
        assert!(release("v0.4.1", URL).unwrap().is_newer("0.4.0"));
        assert!(!release("v0.4.0", URL).unwrap().is_newer("0.4.0"));
        assert!(!release("v0.3.9", URL).unwrap().is_newer("0.4.0"));
        assert!(release("v0.10.0", URL).unwrap().is_newer("0.9.0"));
    }

    #[test]
    fn foreign_urls_drafts_and_prereleases_are_refused() {
        assert!(release("v0.4.1", "https://example.com/releases/v0.4.1").is_none());
        assert!(
            release(
                "v0.4.1",
                "http://github.com/Cog-Works/snaplauncher/releases/x"
            )
            .is_none()
        );
        let draft = r#"{"tag_name":"v0.4.1","html_url":"https://github.com/Cog-Works/snaplauncher/releases/tag/v0.4.1","draft":true}"#;
        assert!(parse(draft.as_bytes()).is_none());
        let prerelease = r#"{"tag_name":"v0.4.1","html_url":"https://github.com/Cog-Works/snaplauncher/releases/tag/v0.4.1","prerelease":true}"#;
        assert!(parse(prerelease.as_bytes()).is_none());
        assert!(release("v0.4", URL).is_none());
    }
}
