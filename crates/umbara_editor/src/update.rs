//! Asks GitHub whether a newer Umbara release is out (at most every 12 hours, and not at all
//! when Preferences > General says not to); a newer one shows as a pill on the play bar.

use std::time::Duration;

use serde::{Deserialize, Serialize};

/// This editor's version.
pub const CURRENT: &str = env!("CARGO_PKG_VERSION");
/// Redirects to the latest release's page, `…/releases/tag/vX.Y.Z`. The web page rather than
/// the REST API: the API allows 60 anonymous requests an hour per address, which shared ones
/// (offices, VPNs) use up.
const LATEST: &str = "https://github.com/umbara-engine/Umbara/releases/latest";
/// Seconds between two checks.
pub const INTERVAL: u64 = 12 * 3600;

/// A published release.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Release {
    /// Without the leading `v`.
    pub version: String,
    /// Its page.
    pub url: String,
}

/// The latest published release (a request to GitHub: call it off the interface's thread).
pub fn latest() -> Result<Release, String> {
    let resp = ureq::AgentBuilder::new()
        .timeout(Duration::from_secs(10))
        .user_agent(concat!("umbara/", env!("CARGO_PKG_VERSION")))
        .build()
        .head(LATEST)
        .call()
        .map_err(|e| e.to_string())?;
    release_from_url(resp.get_url()).ok_or_else(|| "no release published yet".to_owned())
}

/// The release a `…/releases/tag/<tag>` page is for.
fn release_from_url(url: &str) -> Option<Release> {
    let tag = url
        .split_once("/releases/tag/")?
        .1
        .split(['?', '#'])
        .next()?;
    (!tag.is_empty()).then(|| Release {
        version: tag.trim_start_matches('v').to_owned(),
        url: url.to_owned(),
    })
}

/// Whether version `a` comes after `b` (`1.10.0` > `1.9.2`; pre-release suffixes are ignored).
pub fn newer(a: &str, b: &str) -> bool {
    let parts = |v: &str| -> Vec<u64> {
        v.trim_start_matches('v')
            .split(['-', '+'])
            .next()
            .unwrap_or_default()
            .split('.')
            .map(|n| n.parse().unwrap_or(0))
            .collect()
    };
    let (a, b) = (parts(a), parts(b));
    for i in 0..a.len().max(b.len()) {
        let (x, y) = (
            a.get(i).copied().unwrap_or(0),
            b.get(i).copied().unwrap_or(0),
        );
        if x != y {
            return x > y;
        }
    }
    false
}

/// Seconds since 1970.
pub fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// What the checks found, kept between sessions: the latest release stays known (and its
/// pill shown) until the next check, however many times the editor is opened meanwhile.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct UpdateState {
    /// When GitHub last answered (seconds since 1970; 0: never).
    pub checked: u64,
    /// The latest release it named.
    pub latest: Option<Release>,
    /// A version the user chose not to hear about again.
    pub skipped: String,
}

impl UpdateState {
    /// Whether it's time to ask again (a clock set back counts as time).
    pub fn due(&self, now: u64) -> bool {
        now < self.checked || now - self.checked >= INTERVAL
    }

    /// GitHub's answer at `now`. A failed check (offline…) changes nothing: it's tried again
    /// next start.
    pub fn record(&mut self, now: u64, answer: Result<Release, String>) {
        if let Ok(release) = answer {
            self.checked = now;
            self.latest = Some(release);
        }
    }

    /// The release to tell the user about: newer than `current` and not skipped.
    pub fn available(&self, current: &str) -> Option<&Release> {
        self.latest
            .as_ref()
            .filter(|r| newer(&r.version, current) && r.version != self.skipped)
    }

    /// Stops telling the user about the latest release (until a newer one).
    pub fn skip(&mut self) {
        if let Some(r) = &self.latest {
            self.skipped = r.version.clone();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn release(v: &str) -> Release {
        Release {
            version: v.into(),
            url: format!("https://github.com/umbara-engine/Umbara/releases/tag/v{v}"),
        }
    }

    #[test]
    fn release_pages_name_their_version() {
        assert_eq!(
            release_from_url("https://github.com/umbara-engine/Umbara/releases/tag/v0.2.0"),
            Some(release("0.2.0"))
        );
        assert_eq!(
            release_from_url("https://github.com/umbara-engine/Umbara/releases/tag/v0.2.0?x=1")
                .map(|r| r.version),
            Some("0.2.0".into())
        );
        // No release yet: the redirect lands on the list.
        assert_eq!(
            release_from_url("https://github.com/umbara-engine/Umbara/releases"),
            None
        );
    }

    #[test]
    fn versions_are_ordered_by_number() {
        assert!(newer("0.2.0", "0.1.0"));
        assert!(newer("v1.10.0", "1.9.9"));
        assert!(newer("1.0", "0.9.9"));
        assert!(newer("0.1.1", "0.1"));
        assert!(!newer("0.1.0", "0.1.0"));
        assert!(!newer("0.1.0", "0.1.1"));
        assert!(!newer("1.0.0-rc1", "1.0.0"));
    }

    #[test]
    fn a_newer_release_is_shown_until_skipped_or_installed() {
        let mut s = UpdateState::default();
        assert!(s.due(1_000_000));
        // Offline: nothing changes, and it asks again next time.
        s.record(1_000_000, Err("offline".into()));
        assert!(s.due(1_000_000) && s.latest.is_none());
        s.record(1_000_000, Ok(release("0.2.0")));
        assert!(!s.due(1_000_000 + INTERVAL - 1));
        assert!(s.due(1_000_000 + INTERVAL));
        assert!(s.due(999_999), "a clock set back");
        // Known between checks, for the version it's newer than.
        assert_eq!(s.available("0.1.0"), Some(&release("0.2.0")));
        assert_eq!(s.available("0.2.0"), None);
        assert_eq!(s.available("0.3.0"), None);
        // Skipped, until a newer one comes.
        s.skip();
        assert_eq!(s.available("0.1.0"), None);
        s.record(2_000_000, Ok(release("0.3.0")));
        assert_eq!(s.available("0.1.0"), Some(&release("0.3.0")));
        // Kept between sessions.
        let text = ron::to_string(&s).unwrap_or_default();
        assert_eq!(ron::from_str::<UpdateState>(&text).ok(), Some(s));
    }
}
