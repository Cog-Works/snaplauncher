//! Update check: the latest GitHub release compared with this version.
use crate::config::UpdateChannel;
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;

const RELEASE_URL_PREFIX: &str = "https://github.com/Cog-Works/snaplauncher/releases/";
const ASSET_URL_PREFIX: &str = "https://github.com/Cog-Works/snaplauncher/releases/download/";
const SETUP_PREFIX: &str = "SnapLauncher-Setup-";

/// A published release from GitHub's latest-release endpoint.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Release {
    /// The release's version numbers, from its `v0.4.1` tag.
    pub version: [u32; 3],
    /// The prerelease suffix, such as `beta.1`, when the tag is a prerelease.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prerelease: Option<String>,
    /// The release's web page.
    pub url: String,
    /// Download URL of the verified Windows installer, when the release has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub download_url: Option<String>,
    /// Lower-case SHA-256 hex digest of the installer, when the release has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub digest: Option<String>,
    /// Installer size in bytes, 0 when unknown.
    #[serde(default)]
    pub size: u64,
    /// The release notes, shown as the changelog for this update.
    #[serde(default)]
    pub changelog: String,
}

#[derive(Deserialize)]
struct RawRelease {
    tag_name: Option<String>,
    html_url: Option<String>,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    assets: Vec<RawAsset>,
    body: Option<String>,
}

#[derive(Deserialize)]
struct RawAsset {
    name: Option<String>,
    browser_download_url: Option<String>,
    digest: Option<String>,
    #[serde(default)]
    size: u64,
}

/// Reads GitHub's latest-release JSON, refusing drafts, prereleases and
/// releases outside the launcher's own release pages.
pub fn parse(bytes: &[u8]) -> Option<Release> {
    parse_with_channel(bytes, UpdateChannel::Stable)
}

/// Reads GitHub's latest-release JSON for `channel`: drafts and foreign
/// release pages are always refused, prereleases only for [`UpdateChannel::Beta`].
pub fn parse_with_channel(bytes: &[u8], channel: UpdateChannel) -> Option<Release> {
    let raw: RawRelease = serde_json::from_slice(bytes).ok()?;
    parse_raw(raw, channel)
}

/// Reads GitHub's releases JSON array and picks the newest release allowed by
/// `channel`.
pub fn parse_list(bytes: &[u8], channel: UpdateChannel) -> Option<Release> {
    let raw: Vec<RawRelease> = serde_json::from_slice(bytes).ok()?;
    raw.into_iter()
        .filter_map(|raw| parse_raw(raw, channel))
        .max_by(|a, b| a.compare_version(b))
}

fn parse_raw(raw: RawRelease, channel: UpdateChannel) -> Option<Release> {
    if raw.draft {
        return None;
    }
    let (version, prerelease) = parse_version(raw.tag_name.as_deref()?)?;
    let is_prerelease = raw.prerelease || prerelease.is_some();
    if is_prerelease && channel != UpdateChannel::Beta {
        return None;
    }
    let url = raw.html_url?;
    if !url.starts_with(RELEASE_URL_PREFIX) {
        return None;
    }
    let (download_url, digest, size) = match download(&raw.assets) {
        Some((url, digest, size)) => (Some(url), Some(digest), size),
        None => (None, None, 0),
    };
    Some(Release {
        version,
        prerelease,
        url,
        download_url,
        digest,
        size,
        changelog: raw.body.unwrap_or_default().trim().to_owned(),
    })
}

fn download(assets: &[RawAsset]) -> Option<(String, String, u64)> {
    for asset in assets {
        let Some(name) = asset.name.as_deref() else {
            continue;
        };
        if !name.starts_with(SETUP_PREFIX) || !name.ends_with(".exe") {
            continue;
        }
        let Some(url) = asset.browser_download_url.as_deref() else {
            continue;
        };
        if !url.starts_with(ASSET_URL_PREFIX) {
            continue;
        }
        let Some(digest) = asset.digest.as_deref().and_then(sha256) else {
            continue;
        };
        return Some((url.to_owned(), digest, asset.size));
    }
    None
}

fn sha256(digest: &str) -> Option<String> {
    let lower = digest.to_ascii_lowercase();
    let hex = lower.strip_prefix("sha256:")?;
    if hex.len() == 64 && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        Some(hex.to_owned())
    } else {
        None
    }
}

impl Release {
    /// Whether this release is newer than `current`, such as `0.4.0` or
    /// `0.6.0-beta.1`. Prereleases sort before their final release.
    pub fn is_newer(&self, current: &str) -> bool {
        let Some((version, prerelease)) = parse_version(current) else {
            return false;
        };
        self.compare_to(version, prerelease.as_deref()) == Ordering::Greater
    }

    fn compare_version(&self, other: &Self) -> Ordering {
        self.compare_to(other.version, other.prerelease.as_deref())
    }

    fn compare_to(&self, version: [u32; 3], prerelease: Option<&str>) -> Ordering {
        self.version
            .cmp(&version)
            .then_with(|| match (self.prerelease.as_deref(), prerelease) {
                (None, None) => Ordering::Equal,
                (None, Some(_)) => Ordering::Greater,
                (Some(_), None) => Ordering::Less,
                (Some(a), Some(b)) => compare_prerelease(a, b),
            })
    }
}

fn compare_prerelease(a: &str, b: &str) -> Ordering {
    let mut left = a.split('.');
    let mut right = b.split('.');
    loop {
        match (left.next(), right.next()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(x), Some(y)) => {
                let ordering = match (x.parse::<u64>(), y.parse::<u64>()) {
                    (Ok(x), Ok(y)) => x.cmp(&y),
                    (Ok(_), Err(_)) => Ordering::Less,
                    (Err(_), Ok(_)) => Ordering::Greater,
                    (Err(_), Err(_)) => x.cmp(y),
                };
                if ordering != Ordering::Equal {
                    return ordering;
                }
            }
        }
    }
}

/// Splits `v0.6.0-beta.1` into `([0, 6, 0], Some("beta.1"))`.
fn parse_version(text: &str) -> Option<([u32; 3], Option<String>)> {
    let text = text.trim();
    let text = text.strip_prefix('v').unwrap_or(text);
    let text = text.split('+').next()?;
    let (core, prerelease) = match text.split_once('-') {
        Some((core, prerelease)) => (core, Some(prerelease)),
        None => (text, None),
    };
    let mut parts = core.split('.');
    let version = [
        parts.next()?.parse().ok()?,
        parts.next()?.parse().ok()?,
        parts.next()?.parse().ok()?,
    ];
    if parts.next().is_some() {
        return None;
    }
    let prerelease = match prerelease {
        Some("") => return None,
        Some(prerelease) => Some(prerelease.to_owned()),
        None => None,
    };
    Some((version, prerelease))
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

    #[test]
    fn beta_channel_accepts_prereleases_and_stable_refuses_them() {
        let json = r#"{"tag_name":"v0.6.0-beta.1","html_url":"https://github.com/Cog-Works/snaplauncher/releases/tag/v0.6.0-beta.1","prerelease":true}"#;
        assert!(parse(json.as_bytes()).is_none());
        let beta = parse_with_channel(json.as_bytes(), UpdateChannel::Beta).unwrap();
        assert_eq!(beta.version, [0, 6, 0]);
        assert_eq!(beta.prerelease.as_deref(), Some("beta.1"));
        // A beta tag without the GitHub flag is still only for the beta channel.
        let unflagged = r#"{"tag_name":"v0.6.0-beta.2","html_url":"https://github.com/Cog-Works/snaplauncher/releases/tag/v0.6.0-beta.2"}"#;
        assert!(parse(unflagged.as_bytes()).is_none());
        assert!(parse_with_channel(unflagged.as_bytes(), UpdateChannel::Beta).is_some());
        let draft = r#"{"tag_name":"v0.6.0-beta.3","html_url":"https://github.com/Cog-Works/snaplauncher/releases/tag/v0.6.0-beta.3","draft":true}"#;
        assert!(parse_with_channel(draft.as_bytes(), UpdateChannel::Beta).is_none());
    }

    #[test]
    fn prerelease_ordering_is_numeric_and_before_the_final_release() {
        let beta1 = release_beta("v0.6.0-beta.2");
        let beta2 = release_beta("v0.6.0-beta.10");
        let final_release = release(
            "v0.6.0",
            "https://github.com/Cog-Works/snaplauncher/releases/tag/v0.6.0",
        )
        .unwrap();
        assert!(beta2.is_newer("0.6.0-beta.2"));
        assert!(!beta1.is_newer("0.6.0-beta.10"));
        assert!(final_release.is_newer("0.6.0-beta.10"));
        assert!(!beta1.is_newer("0.6.0"));
        assert!(!final_release.is_newer("0.6.0"));
        // 0.5.9 is older than the 0.6.0 prerelease.
        assert!(beta1.is_newer("0.5.9"));
    }

    fn release_beta(tag: &str) -> Release {
        let json = format!(
            r#"{{"tag_name":"{tag}","html_url":"https://github.com/Cog-Works/snaplauncher/releases/tag/{tag}","prerelease":true}}"#
        );
        parse_with_channel(json.as_bytes(), UpdateChannel::Beta).unwrap()
    }

    #[test]
    fn release_list_picks_the_newest_allowed_release() {
        let url =
            |tag: &str| format!("https://github.com/Cog-Works/snaplauncher/releases/tag/{tag}");
        let list = format!(
            r#"[
                {{"tag_name":"v0.5.0","html_url":"{}"}},
                {{"tag_name":"v0.6.0-beta.2","html_url":"{}","prerelease":true}},
                {{"tag_name":"v0.6.0-beta.10","html_url":"{}","prerelease":true}},
                {{"tag_name":"v0.4.0","html_url":"{}"}},
                {{"tag_name":"v9.9.9","html_url":"https://example.com/v9.9.9"}}
            ]"#,
            url("v0.5.0"),
            url("v0.6.0-beta.2"),
            url("v0.6.0-beta.10"),
            url("v0.4.0"),
        );
        let stable = parse_list(list.as_bytes(), UpdateChannel::Stable).unwrap();
        assert_eq!(stable.version, [0, 5, 0]);
        let beta = parse_list(list.as_bytes(), UpdateChannel::Beta).unwrap();
        assert_eq!(beta.version, [0, 6, 0]);
        assert_eq!(beta.prerelease.as_deref(), Some("beta.10"));
        assert!(parse_list(b"{}", UpdateChannel::Stable).is_none());
    }

    const DIGEST: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    const ASSET_URL: &str = "https://github.com/Cog-Works/snaplauncher/releases/download/v0.4.1/SnapLauncher-Setup-0.4.1.exe";

    fn with_assets(assets: &str) -> Option<Release> {
        let json = format!(r#"{{"tag_name":"v0.4.1","html_url":"{URL}","assets":[{assets}]}}"#);
        parse(json.as_bytes())
    }

    #[test]
    fn setup_asset_is_picked_with_its_digest_and_size() {
        let release = with_assets(&format!(
            r#"{{"name":"other.zip","browser_download_url":"https://example.com/a.zip","digest":"sha256:{DIGEST}","size":5}},
               {{"name":"SnapLauncher-Setup-0.4.1.exe","browser_download_url":"{ASSET_URL}","digest":"SHA256:{}","size":12345}}"#,
            DIGEST.to_ascii_uppercase()
        ))
        .unwrap();
        assert_eq!(release.download_url.as_deref(), Some(ASSET_URL));
        assert_eq!(release.digest.as_deref(), Some(DIGEST));
        assert_eq!(release.size, 12345);
    }

    #[test]
    fn foreign_urls_and_bad_digests_are_ignored() {
        let foreign = with_assets(&format!(
            r#"{{"name":"SnapLauncher-Setup-0.4.1.exe","browser_download_url":"https://example.com/SnapLauncher-Setup-0.4.1.exe","digest":"sha256:{DIGEST}","size":1}}"#
        ))
        .unwrap();
        assert_eq!(foreign.download_url, None);
        assert_eq!(foreign.digest, None);
        assert_eq!(foreign.size, 0);

        let bad = with_assets(
            r#"{"name":"SnapLauncher-Setup-0.4.1.exe","browser_download_url":"https://github.com/Cog-Works/snaplauncher/releases/download/v0.4.1/SnapLauncher-Setup-0.4.1.exe","digest":"sha256:abcd","size":1}"#,
        )
        .unwrap();
        assert_eq!(bad.download_url, None);
        assert_eq!(bad.digest, None);
        assert_eq!(bad.size, 0);

        let missing = with_assets(
            r#"{"name":"SnapLauncher-Setup-0.4.1.msi","browser_download_url":"https://github.com/Cog-Works/snaplauncher/releases/download/v0.4.1/SnapLauncher-Setup-0.4.1.exe","digest":"sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef","size":1}"#,
        )
        .unwrap();
        assert!(missing.download_url.is_none());
    }

    #[test]
    fn cached_releases_without_asset_fields_still_load() {
        let release: Release = serde_json::from_str(
            r#"{"version":[0,4,1],"url":"https://github.com/Cog-Works/snaplauncher/releases/tag/v0.4.1"}"#,
        )
        .unwrap();
        assert_eq!(release.download_url, None);
        assert_eq!(release.digest, None);
        assert_eq!(release.size, 0);
        assert_eq!(release.changelog, "");
    }

    #[test]
    fn release_notes_become_the_changelog() {
        let json = format!(
            r#"{{"tag_name":"v0.4.1","html_url":"{URL}","body":"  - Faster openings\n- New installer  \n"}}"#
        );
        let release = parse(json.as_bytes()).unwrap();
        assert_eq!(release.changelog, "- Faster openings\n- New installer");
    }
}
