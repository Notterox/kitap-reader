//! Startup check for a newer release on GitHub. One request to the GitHub API
//! on a background thread; nothing is sent but the app's name and version in
//! the User-Agent. Turned off in Settings › Library, startup and keys.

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
                        log::info!("update check failed: {e}");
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
        .build()
        .into();
    let mut resp = agent
        .get(format!("https://api.github.com/repos/{repo}/releases/latest"))
        .header("Accept", "application/vnd.github+json")
        .call()
        .map_err(|e| e.to_string())?;
    // No release published yet.
    if resp.status() == 404 {
        return Ok(None);
    }
    if !resp.status().is_success() {
        return Err(format!("GitHub answered {}", resp.status()));
    }
    let body = resp.body_mut().with_config().limit(1 << 20).read_to_string().map_err(|e| e.to_string())?;
    parse_release(&body)
}

fn parse_release(json: &str) -> Result<Option<Release>, String> {
    let v: serde_json::Value = serde_json::from_str(json).map_err(|e| e.to_string())?;
    if v["draft"].as_bool() == Some(true) || v["prerelease"].as_bool() == Some(true) {
        return Ok(None);
    }
    let Some(tag) = v["tag_name"].as_str() else { return Ok(None) };
    let url = v["html_url"].as_str().map(str::to_owned).unwrap_or_else(|| format!("https://github.com/{REPO}/releases/latest"));
    Ok(Some(Release { version: tag.trim_start_matches(['v', 'V']).to_owned(), url }))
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
    fn parses_github_release() {
        let r = parse_release(r#"{"tag_name":"v0.3.1","html_url":"https://github.com/x/y/releases/tag/v0.3.1","draft":false,"prerelease":false}"#).unwrap();
        assert_eq!(r, Some(Release { version: "0.3.1".into(), url: "https://github.com/x/y/releases/tag/v0.3.1".into() }));
        assert_eq!(parse_release(r#"{"tag_name":"v9","prerelease":true}"#).unwrap(), None);
    }

    /// `KITAP_TEST_UPDATE=owner/repo cargo test live_update_check -- --nocapture`
    /// asks GitHub for that repository's latest release.
    #[test]
    fn live_update_check() {
        let Ok(repo) = std::env::var("KITAP_TEST_UPDATE") else { return };
        println!("{:?}", latest_release(&repo));
    }
}
