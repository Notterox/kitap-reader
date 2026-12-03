//! Startup check for a newer release on GitHub: one request on a background
//! thread; nothing is sent but the app's name and version in the User-Agent.
//! Turned off in Settings › Library, startup and keys.
//!
//! It reads where `github.com/<repo>/releases/latest` redirects to
//! (`.../releases/tag/v0.2.0`) rather than asking the GitHub API, whose
//! 60-requests-an-hour limit is shared by everyone behind the same address.

use std::sync::mpsc::{Receiver, channel};
#[cfg(not(target_os = "android"))]
use std::time::Duration;

pub const REPO: &str = "Notterox/kitap-reader";

#[derive(Clone, Debug, PartialEq)]
pub struct Release {
    /// Version without the leading `v`, e.g. `0.2.0`.
    pub version: String,
    /// The git tag, e.g. `v0.2.0`; release files are under it.
    pub tag: String,
    /// The release page.
    pub url: String,
}

/// This build's version. `KITAP_FAKE_VERSION=0.1.0` pretends to be older,
/// to try updating to the latest real release.
pub fn current_version() -> &'static str {
    static V: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    V.get_or_init(|| std::env::var("KITAP_FAKE_VERSION").unwrap_or_else(|_| env!("CARGO_PKG_VERSION").to_owned()))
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
                Some(v) => Some(Release { url: format!("https://github.com/{REPO}/releases/tag/v{v}"), tag: format!("v{v}"), version: v }),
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

/// HTTPS through Windows' own TLS and certificate store.
#[cfg(not(target_os = "android"))]
fn agent(redirects: u32, timeout: Duration) -> ureq::Agent {
    use ureq::tls::{RootCerts, TlsConfig, TlsProvider};
    let tls = TlsConfig::builder().provider(TlsProvider::NativeTls).root_certs(RootCerts::PlatformVerifier).build();
    ureq::Agent::config_builder()
        .tls_config(tls)
        .timeout_global(Some(timeout))
        .user_agent(format!("kitap-reader/{}", current_version()))
        .http_status_as_error(false)
        .max_redirects(redirects)
        .build()
        .into()
}

/// Android apps are updated by the store (or by installing a newer APK).
#[cfg(target_os = "android")]
fn latest_release(_repo: &str) -> Result<Option<Release>, String> {
    Ok(None)
}

#[cfg(not(target_os = "android"))]
fn latest_release(repo: &str) -> Result<Option<Release>, String> {
    let agent = agent(0, Duration::from_secs(15));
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
    (!version.is_empty()).then(|| Release { version, tag: tag.clone(), url: url.to_owned() })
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

// ----- installing an update ------------------------------------------------

/// How this copy of Kitap can be replaced by a newer one.
#[derive(Clone, Debug, PartialEq)]
pub enum Install {
    /// Installed by the setup: run the new setup silently.
    Setup,
    /// A bare `kitap-reader.exe` in a folder Kitap can write to: download the
    /// new exe next to it and swap them.
    Portable { exe: std::path::PathBuf },
    /// Neither: send the user to the release page.
    Manual,
}

/// The installer's AppId, as Windows records it under Uninstall.
#[cfg(windows)]
const UNINSTALL_KEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\{8B3DC381-E8A2-4F7F-9BC2-0931C010ED8F}_is1";

pub fn install_kind() -> Install {
    match std::env::current_exe() {
        Ok(exe) => install_kind_for(exe),
        Err(_) => Install::Manual,
    }
}

fn install_kind_for(exe: std::path::PathBuf) -> Install {
    let Some(dir) = exe.parent() else { return Install::Manual };
    #[cfg(windows)]
    {
        use winreg::RegKey;
        use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};
        let norm = |p: &std::path::Path| p.to_string_lossy().trim_end_matches(['\\', '/']).to_lowercase();
        for hive in [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE] {
            let location: Option<String> = RegKey::predef(hive).open_subkey(UNINSTALL_KEY).ok().and_then(|k| k.get_value("InstallLocation").ok());
            if location.is_some_and(|l| norm(std::path::Path::new(&l)) == norm(dir)) {
                return Install::Setup;
            }
        }
    }
    let probe = dir.join(".kitap-write-test");
    let writable = std::fs::write(&probe, b"").is_ok();
    let _ = std::fs::remove_file(&probe);
    if writable { Install::Portable { exe } } else { Install::Manual }
}

/// Where a download in progress stands.
#[derive(Clone, Debug, PartialEq)]
pub enum Download {
    Running { got: u64, total: Option<u64> },
    /// Downloaded and checked: the file to install.
    Ready(std::path::PathBuf),
    Failed(String),
}

pub type Progress = std::sync::Arc<std::sync::Mutex<Download>>;

/// The release file this kind of install needs.
fn asset_name(release: &Release, kind: &Install) -> Option<String> {
    match kind {
        Install::Setup => Some(format!("kitap-reader-{}-setup.exe", release.version)),
        Install::Portable { .. } => Some("kitap-reader.exe".to_owned()),
        Install::Manual => None,
    }
}

fn asset_url(release: &Release, name: &str) -> String {
    format!("https://github.com/{REPO}/releases/download/{}/{name}", release.tag)
}

/// Where the download goes: the cache for a setup; next to the exe for a
/// portable copy (so the swap is a rename on the same drive).
fn download_path(release: &Release, kind: &Install) -> Option<std::path::PathBuf> {
    match kind {
        Install::Setup => {
            let dir = directories::ProjectDirs::from("", "", crate::config::APP_NAME)?.cache_dir().join("updates");
            Some(dir.join(asset_name(release, kind)?))
        }
        Install::Portable { exe } => Some(exe.with_file_name(format!("kitap-reader-{}.exe.new", release.version))),
        Install::Manual => None,
    }
}

/// Downloads the release file on a background thread and checks it against
/// the release's SHA256SUMS.txt. A file already downloaded and intact is
/// used as it is.
pub fn download(release: &Release, kind: &Install, ctx: egui::Context) -> Progress {
    let progress: Progress = std::sync::Arc::new(std::sync::Mutex::new(Download::Running { got: 0, total: None }));
    let (Some(name), Some(path)) = (asset_name(release, kind), download_path(release, kind)) else {
        *progress.lock().unwrap() = Download::Failed("this copy of Kitap can't update itself".into());
        return progress;
    };
    let (release, out) = (release.clone(), progress.clone());
    std::thread::Builder::new()
        .name("update-download".into())
        .spawn(move || {
            let result = fetch_checked(&release, &name, &path, &out, &ctx);
            *out.lock().unwrap() = match result {
                Ok(()) => Download::Ready(path),
                Err(e) => {
                    log::warn!("update download failed: {e}");
                    Download::Failed(e)
                }
            };
            ctx.request_repaint();
        })
        .ok();
    progress
}

#[cfg(target_os = "android")]
fn fetch_checked(_: &Release, _: &str, _: &std::path::Path, _: &Progress, _: &egui::Context) -> Result<(), String> {
    Err("updates come from the app store on Android".into())
}

#[cfg(not(target_os = "android"))]
fn fetch_checked(release: &Release, name: &str, path: &std::path::Path, progress: &Progress, ctx: &egui::Context) -> Result<(), String> {
    use std::io::{Read, Write};
    let agent = agent(10, Duration::from_secs(600));
    // The expected hash first: SHA256SUMS.txt lists "<hash>  <file>".
    let mut sums = agent.get(asset_url(release, "SHA256SUMS.txt")).call().map_err(|e| e.to_string())?;
    if !sums.status().is_success() {
        return Err(format!("checksums: GitHub answered {}", sums.status()));
    }
    let sums = sums.body_mut().with_config().limit(1 << 16).read_to_string().map_err(|e| e.to_string())?;
    let expected = expected_hash(&sums, name).ok_or_else(|| format!("{name} is not in SHA256SUMS.txt"))?;

    if path.exists() && sha256_file(path).is_ok_and(|h| h == expected) {
        return Ok(());
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let mut resp = agent.get(asset_url(release, name)).call().map_err(|e| e.to_string())?;
    if !resp.status().is_success() {
        return Err(format!("download: GitHub answered {}", resp.status()));
    }
    let total = resp.headers().get("content-length").and_then(|v| v.to_str().ok()).and_then(|v| v.parse::<u64>().ok());
    let part = path.with_extension("part");
    let mut file = std::fs::File::create(&part).map_err(|e| e.to_string())?;
    let mut reader = resp.body_mut().with_config().limit(512 << 20).reader();
    let mut buf = vec![0u8; 64 * 1024];
    let mut got = 0u64;
    let mut last_paint = std::time::Instant::now();
    loop {
        let n = reader.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        file.write_all(&buf[..n]).map_err(|e| e.to_string())?;
        got += n as u64;
        *progress.lock().unwrap() = Download::Running { got, total };
        if last_paint.elapsed() > Duration::from_millis(100) {
            ctx.request_repaint();
            last_paint = std::time::Instant::now();
        }
    }
    file.sync_all().map_err(|e| e.to_string())?;
    drop(file);
    let actual = sha256_file(&part).map_err(|e| e.to_string())?;
    if actual != expected {
        let _ = std::fs::remove_file(&part);
        return Err("the download is damaged (checksum mismatch)".into());
    }
    let _ = std::fs::remove_file(path);
    std::fs::rename(&part, path).map_err(|e| e.to_string())
}

fn expected_hash(sums: &str, name: &str) -> Option<String> {
    sums.lines().find_map(|l| {
        let (hash, file) = l.trim().split_once(char::is_whitespace)?;
        (file.trim().trim_start_matches('*') == name).then(|| hash.to_ascii_lowercase())
    })
}

#[cfg(not(target_os = "android"))]
fn sha256_file(path: &std::path::Path) -> std::io::Result<String> {
    use sha2::{Digest, Sha256};
    use std::io::Read;
    let mut f = std::fs::File::open(path)?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// Starts installing the downloaded update. The caller then closes the app:
/// the setup waits for it and opens the new version when done; a portable
/// copy is swapped and the new exe started right away.
pub fn apply(kind: &Install, file: &std::path::Path) -> Result<(), String> {
    match kind {
        Install::Setup => {
            // /SILENT shows the setup's progress bar but asks nothing; the
            // previous choices (folder, file types) are kept; /update makes
            // it start Kitap again afterwards.
            std::process::Command::new(file)
                .args(["/SILENT", "/SUPPRESSMSGBOXES", "/NORESTART", "/CLOSEAPPLICATIONS", "/update=1"])
                .spawn()
                .map(|_| ())
                .map_err(|e| format!("cannot start the setup: {e}"))
        }
        Install::Portable { exe } => {
            // Windows lets a running exe be renamed, not overwritten.
            let old = old_exe(exe);
            let _ = std::fs::remove_file(&old);
            std::fs::rename(exe, &old).map_err(|e| format!("cannot move the old version aside: {e}"))?;
            if let Err(e) = std::fs::rename(file, exe) {
                let _ = std::fs::rename(&old, exe);
                return Err(format!("cannot put the new version in place: {e}"));
            }
            std::process::Command::new(exe).spawn().map(|_| ()).map_err(|e| format!("cannot start the new version: {e}"))
        }
        Install::Manual => Err("this copy of Kitap can't update itself".into()),
    }
}

fn old_exe(exe: &std::path::Path) -> std::path::PathBuf {
    exe.with_extension("exe.old")
}

/// At startup: removes what a finished update left behind (the previous
/// portable exe, downloaded setups for this version or older).
pub fn clean_up() {
    if let Ok(exe) = std::env::current_exe() {
        let _ = std::fs::remove_file(old_exe(&exe));
    }
    let Some(dir) = directories::ProjectDirs::from("", "", crate::config::APP_NAME).map(|d| d.cache_dir().join("updates")) else { return };
    let Ok(entries) = std::fs::read_dir(&dir) else { return };
    for e in entries.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let version = name.strip_prefix("kitap-reader-").and_then(|r| r.split("-setup").next()).unwrap_or("");
        if !is_newer(version, current_version()) {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

/// Remembers the open book across an update, so the new version reopens it.
fn resume_file() -> Option<std::path::PathBuf> {
    crate::config::config_dir().map(|d| d.join("resume-after-update.txt"))
}

pub fn save_resume(book: Option<&std::path::Path>) {
    if let (Some(f), Some(book)) = (resume_file(), book) {
        let _ = std::fs::write(f, book.to_string_lossy().as_bytes());
    }
}

/// The book to reopen after an update (read once).
pub fn take_resume() -> Option<std::path::PathBuf> {
    let f = resume_file()?;
    let path = std::fs::read_to_string(&f).ok()?;
    let _ = std::fs::remove_file(&f);
    let path = std::path::PathBuf::from(path.trim());
    path.exists().then_some(path)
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
    fn checksums() {
        let sums = "ABC123  kitap-reader-0.2.0-setup.exe\r\ndef456  kitap-reader.exe\n";
        assert_eq!(expected_hash(sums, "kitap-reader.exe").as_deref(), Some("def456"));
        assert_eq!(expected_hash(sums, "kitap-reader-0.2.0-setup.exe").as_deref(), Some("abc123"));
        assert_eq!(expected_hash(sums, "other.exe"), None);
        let dir = std::env::temp_dir().join(format!("kitap-sha-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a"), b"abc").unwrap();
        assert_eq!(sha256_file(&dir.join("a")).unwrap(), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn release_from_redirect() {
        let url = "https://github.com/x/y/releases/tag/v0.3.1";
        assert_eq!(release_from_url(url), Some(Release { version: "0.3.1".into(), tag: "v0.3.1".into(), url: url.into() }));
        assert_eq!(release_from_url("https://github.com/x/y/releases"), None);
    }

    /// `KITAP_TEST_INSTALLED=<folder of an installed Kitap>` checks that the
    /// setup's install is recognised.
    #[test]
    fn installed_copy_is_recognised() {
        let Ok(dir) = std::env::var("KITAP_TEST_INSTALLED") else { return };
        let kind = install_kind_for(std::path::Path::new(&dir).join("kitap-reader.exe"));
        assert_eq!(kind, Install::Setup);
        let tmp = std::env::temp_dir().join("kitap-reader.exe");
        assert!(matches!(install_kind_for(tmp), Install::Portable { .. }));
    }

    /// `KITAP_TEST_DOWNLOAD=v0.1.2 cargo test live_download -- --nocapture`
    /// downloads that release's setup and exe the way an update would, and
    /// checks them against its SHA256SUMS.txt.
    #[test]
    fn live_download() {
        let Ok(tag) = std::env::var("KITAP_TEST_DOWNLOAD") else { return };
        let release = release_from_url(&format!("https://github.com/{REPO}/releases/tag/{tag}")).unwrap();
        let dir = std::env::temp_dir().join(format!("kitap-dl-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let ctx = egui::Context::default();
        for kind in [Install::Setup, Install::Portable { exe: dir.join("kitap-reader.exe") }] {
            let p = download(&release, &kind, ctx.clone());
            let t = std::time::Instant::now();
            let state = loop {
                let s = p.lock().unwrap().clone();
                if !matches!(s, Download::Running { .. }) {
                    break s;
                }
                std::thread::sleep(Duration::from_millis(200));
            };
            println!("{kind:?}: {state:?} in {:.1} s", t.elapsed().as_secs_f32());
            let Download::Ready(path) = state else { panic!("download failed") };
            println!("  {} bytes", std::fs::metadata(&path).unwrap().len());
            // Second time: the file is already there and intact.
            let p = download(&release, &kind, ctx.clone());
            let t = std::time::Instant::now();
            while matches!(*p.lock().unwrap(), Download::Running { .. }) {
                std::thread::sleep(Duration::from_millis(50));
            }
            println!("  again: {:?} in {:.1} s", p.lock().unwrap(), t.elapsed().as_secs_f32());
            if kind == Install::Setup {
                std::fs::remove_file(&path).ok();
            }
        }
        std::fs::remove_dir_all(&dir).ok();
    }

    /// `KITAP_TEST_UPDATE=owner/repo cargo test live_update_check -- --nocapture`
    /// asks GitHub for that repository's latest release.
    #[test]
    fn live_update_check() {
        let Ok(repo) = std::env::var("KITAP_TEST_UPDATE") else { return };
        println!("{:?}", latest_release(&repo));
    }
}
