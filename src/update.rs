//! Startup check for a newer release on GitHub: one request on a background
//! thread; nothing is sent but the app's name and version in the User-Agent.
//! Turned off in Settings › Library, startup and keys.
//!
//! It reads where `github.com/<repo>/releases/latest` redirects to
//! (`.../releases/tag/v0.2.0`) rather than asking the GitHub API, whose
//! 60-requests-an-hour limit is shared by everyone behind the same address.

use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;

pub const REPO: &str = "Notterox/kitap-reader";

#[derive(Clone, Debug, PartialEq)]
pub struct Release {
    /// Version without the leading `v`, e.g. `0.2.0`.
    pub version: String,
    /// The release page, to download from.
    pub url: String,
}

pub fn current_version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

/// Starts the check; the receiver gets the newer release, if there is one.
/// `KITAP_FAKE_UPDATE=0.9.0` pretends that version was found (for testing
/// the notice without a network).
pub fn check(ctx: egui::Context) -> Receiver<Option<Release>> {
    let (tx, rx) = channel();
    let fake = std::env::var("KITAP_FAKE_UPDATE").ok();
    std::thread::Builder::new()
        .name("update-check".into())
        .spawn(move || {
            let found = match fake {
                Some(v) => Some(Release { url: format!("https://github.com/{REPO}/releases/tag/v{v}"), version: v }),
                None => match latest_release(REPO) {
                    Ok(r) => r,
                    Err(e) => {
                        log::warn!("update check failed: {e}");
                        None
                    }
                },
            };
            let _ = tx.send(found.filter(|r| is_newer(&r.version, current_version())));
            ctx.request_repaint();
        })
        .ok();
    rx
}

fn latest_release(repo: &str) -> Result<Option<Release>, String> {
    use ureq::tls::{RootCerts, TlsConfig, TlsProvider};
    let tls = TlsConfig::builder().provider(TlsProvider::NativeTls).root_certs(RootCerts::PlatformVerifier).build();
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .tls_config(tls)
        .timeout_global(Some(Duration::from_secs(15)))
        .user_agent(format!("kitap-reader/{}", current_version()))
        .http_status_as_error(false)
        .max_redirects(0)
        .build()
        .into();
    let resp = agent.get(format!("https://github.com/{repo}/releases/latest")).call().map_err(|e| e.to_string())?;
    let status = resp.status();
    // No release published yet.
    if status == 404 {
        return Ok(None);
    }
    if !status.is_redirection() {
        return Err(format!("GitHub answered {status}"));
    }
    let location = resp.headers().get("location").and_then(|v| v.to_str().ok()).ok_or("no redirect target")?;
    Ok(release_from_url(location))
}

/// The release a `.../releases/tag/<tag>` address points at; `None` for
/// anything else (GitHub sends `.../releases` when there is no release).
fn release_from_url(url: &str) -> Option<Release> {
    let tag = url.split("/releases/tag/").nth(1)?.split(['?', '#']).next()?;
    let tag = crate::book::percent_decode(tag);
    let version = tag.trim_start_matches(['v', 'V']).to_owned();
    (!version.is_empty()).then(|| Release { version, url: url.to_owned() })
}

/// Compares dotted version numbers (`0.10.0` > `0.9.3`); a pre-release
/// suffix (`1.0.0-beta`) counts as older than the plain version.
pub fn is_newer(candidate: &str, current: &str) -> bool {
    fn parts(v: &str) -> (Vec<u64>, bool) {
        let (nums, pre) = match v.split_once('-') {
            Some((n, _)) => (n, true),
            None => (v, false),
        };
        (nums.split('.').map(|p| p.trim().parse().unwrap_or(0)).collect(), pre)
    }
    let (mut a, a_pre) = parts(candidate);
    let (mut b, b_pre) = parts(current);
    let n = a.len().max(b.len());
    a.resize(n, 0);
    b.resize(n, 0);
    match a.cmp(&b) {
        std::cmp::Ordering::Greater => true,
        std::cmp::Ordering::Less => false,
        std::cmp::Ordering::Equal => b_pre && !a_pre,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions() {
        assert!(is_newer("0.2.0", "0.1.0"));
        assert!(is_newer("0.10.0", "0.9.3"));
        assert!(is_newer("1.0", "0.99.99"));
        assert!(!is_newer("0.1.0", "0.1.0"));
        assert!(!is_newer("0.1.0", "0.2.0"));
        assert!(is_newer("1.0.0", "1.0.0-beta"));
        assert!(!is_newer("1.0.0-beta", "1.0.0"));
    }

    #[test]
    fn release_from_redirect() {
        let url = "https://github.com/x/y/releases/tag/v0.3.1";
        assert_eq!(release_from_url(url), Some(Release { version: "0.3.1".into(), url: url.into() }));
        assert_eq!(release_from_url("https://github.com/x/y/releases"), None);
    }

    /// `KITAP_TEST_UPDATE=owner/repo cargo test live_update_check -- --nocapture`
    /// asks GitHub for that repository's latest release.
    #[test]
    fn live_update_check() {
        let Ok(repo) = std::env::var("KITAP_TEST_UPDATE") else { return };
        println!("{:?}", latest_release(&repo));
    }
}
