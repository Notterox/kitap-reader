//! Windows file associations, per user (no admin rights needed).
//!
//! [`register`] lists Kitap Reader in Explorer's "Open with" menu for every
//! supported extension and in Windows' Default apps (with its own page there).
//! [`set_default`] then makes it the app that opens a file type on a
//! double-click. Windows lets a program do that only while the user has not
//! picked an app for the type themselves; once they have, only they can
//! change it, in Windows' Default apps ([`open_default_apps`]).

use winreg::RegKey;
use winreg::enums::{HKEY_CURRENT_USER, KEY_ALL_ACCESS};

const PROG_ID: &str = "KitapReader.Document";
/// Registration left by the app under its old name, "Book Reader".
const OLD_PROG_ID: &str = "BookReader.Document";
const OLD_EXE: &str = "book-reader.exe";
const CAPABILITIES: &str = "Software\\Kitap Reader\\Capabilities";

/// A kind of file Kitap opens, with its extensions.
pub struct FileType {
    /// Short name for `--default=epub,fb2`.
    pub key: &'static str,
    pub label: &'static str,
    pub exts: &'static [&'static str],
}

pub const FILE_TYPES: &[FileType] = &[
    FileType { key: "epub", label: "EPUB", exts: &[".epub"] },
    FileType { key: "fb2", label: "FB2", exts: &[".fb2", ".fbz"] },
    FileType { key: "mobi", label: "MOBI and AZW", exts: &[".mobi", ".azw", ".azw3", ".prc"] },
    FileType { key: "djvu", label: "DjVu", exts: &[".djvu", ".djv"] },
    FileType { key: "pdf", label: "PDF", exts: &[".pdf"] },
    FileType { key: "txt", label: "Plain text", exts: &[".txt"] },
];

fn all_exts() -> impl Iterator<Item = &'static str> {
    FILE_TYPES.iter().flat_map(|t| t.exts.iter().copied())
}

fn classes() -> std::io::Result<RegKey> {
    Ok(RegKey::predef(HKEY_CURRENT_USER).create_subkey("Software\\Classes")?.0)
}

fn notify_shell() {
    use windows_sys::Win32::UI::Shell::{SHCNE_ASSOCCHANGED, SHCNF_IDLIST, SHChangeNotify};
    unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED as i32, SHCNF_IDLIST, std::ptr::null(), std::ptr::null()) };
}

/// Adds Kitap to "Open with" for all supported files and to Default apps.
/// Does not change which app opens a file type.
pub fn register() -> std::io::Result<()> {
    let exe = std::env::current_exe()?;
    let exe = exe.to_string_lossy();
    let exe_name = std::path::Path::new(exe.as_ref())
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "kitap-reader.exe".into());
    let classes = classes()?;
    let open = format!("\"{exe}\" \"%1\"");

    let (prog, _) = classes.create_subkey(PROG_ID)?;
    prog.set_value("", &"Book")?;
    prog.set_value("FriendlyTypeName", &"Book")?;
    prog.create_subkey("DefaultIcon")?.0.set_value("", &format!("\"{exe}\",0"))?;
    prog.create_subkey("shell\\open\\command")?.0.set_value("", &open)?;
    let (app_info, _) = prog.create_subkey("Application")?;
    app_info.set_value("ApplicationName", &crate::config::APP_NAME)?;
    app_info.set_value("ApplicationIcon", &format!("\"{exe}\",0"))?;

    let (app, _) = classes.create_subkey(format!("Applications\\{exe_name}"))?;
    app.set_value("FriendlyAppName", &crate::config::APP_NAME)?;
    app.create_subkey("shell\\open\\command")?.0.set_value("", &open)?;
    let (types, _) = app.create_subkey("SupportedTypes")?;

    // Capabilities + RegisteredApplications: Kitap gets its own page in
    // Settings > Apps > Default apps, listing these types.
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let (caps, _) = hkcu.create_subkey(CAPABILITIES)?;
    caps.set_value("ApplicationName", &crate::config::APP_NAME)?;
    caps.set_value("ApplicationDescription", &"Reader for books, PDFs and DjVu scans")?;
    let (caps_assoc, _) = caps.create_subkey("FileAssociations")?;
    hkcu.create_subkey("Software\\RegisteredApplications")?.0.set_value(crate::config::APP_NAME, &CAPABILITIES)?;

    for ext in all_exts() {
        classes.create_subkey(format!("{ext}\\OpenWithProgids"))?.0.set_value(PROG_ID, &"")?;
        types.set_value(ext, &"")?;
        caps_assoc.set_value(ext, &PROG_ID)?;
    }
    notify_shell();
    Ok(())
}

/// Makes Kitap the default app for a file type (`on`), or gives the type back
/// to the app Windows used before. Registers first if needed. Kitap only
/// claims an extension nobody else claimed per user; an app the user picked
/// in Windows still wins, see [`status`].
pub fn set_default(t: &FileType, on: bool) -> std::io::Result<()> {
    if on && !is_registered() {
        register()?;
    }
    let classes = classes()?;
    for ext in t.exts {
        let (k, _) = classes.create_subkey(ext)?;
        let current: Option<String> = k.get_value("").ok();
        if on {
            if current.as_deref().is_none_or(|c| c.is_empty() || c == PROG_ID) {
                k.set_value("", &PROG_ID)?;
            }
        } else if current.as_deref() == Some(PROG_ID) {
            k.delete_value("")?;
        }
    }
    notify_shell();
    Ok(())
}

/// Applies `--default=epub,fb2,...`: those types on.
pub fn set_defaults(keys: &str) -> std::io::Result<()> {
    for key in keys.split(',').map(str::trim).filter(|k| !k.is_empty()) {
        match FILE_TYPES.iter().find(|t| t.key.eq_ignore_ascii_case(key)) {
            Some(t) => set_default(t, true)?,
            None => log::warn!("unknown file type {key:?}"),
        }
    }
    Ok(())
}

pub fn is_registered() -> bool {
    classes().is_ok_and(|c| c.open_subkey(PROG_ID).is_ok())
}

/// How a file type opens now.
#[derive(Clone, Debug, PartialEq)]
pub struct Status {
    /// Kitap claimed the type (the checkbox).
    pub wanted: bool,
    /// Double-clicking such a file opens Kitap.
    pub opens_with_kitap: bool,
    /// The app that opens it, when another one does.
    pub other_app: Option<String>,
}

pub fn status(t: &FileType) -> Status {
    let wanted = classes().is_ok_and(|c| {
        c.open_subkey(t.exts[0]).is_ok_and(|k| k.get_value::<String, _>("").is_ok_and(|v| v == PROG_ID))
    });
    let exe = std::env::current_exe().ok().map(|p| p.to_string_lossy().to_lowercase());
    let handler = assoc_query(t.exts[0], windows_sys::Win32::UI::Shell::ASSOCSTR_EXECUTABLE);
    let opens_with_kitap = handler.as_ref().is_some_and(|h| Some(h.to_lowercase()) == exe);
    let other_app = if opens_with_kitap {
        None
    } else {
        assoc_query(t.exts[0], windows_sys::Win32::UI::Shell::ASSOCSTR_FRIENDLYAPPNAME).filter(|n| !n.is_empty())
    };
    Status { wanted, opens_with_kitap, other_app }
}

fn assoc_query(ext: &str, what: windows_sys::Win32::UI::Shell::ASSOCSTR) -> Option<String> {
    use windows_sys::Win32::UI::Shell::{ASSOCF_INIT_IGNOREUNKNOWN, ASSOCF_NOTRUNCATE, AssocQueryStringW};
    let ext: Vec<u16> = ext.encode_utf16().chain([0]).collect();
    let open: Vec<u16> = "open".encode_utf16().chain([0]).collect();
    let mut buf = vec![0u16; 1024];
    let mut len = buf.len() as u32;
    let hr = unsafe {
        AssocQueryStringW(ASSOCF_INIT_IGNOREUNKNOWN | ASSOCF_NOTRUNCATE, what, ext.as_ptr(), open.as_ptr(), buf.as_mut_ptr(), &mut len)
    };
    if hr != 0 {
        return None;
    }
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    Some(String::from_utf16_lossy(&buf[..end]))
}

/// Opens Windows' Default apps, on Kitap's page where Windows supports that.
pub fn open_default_apps() {
    let uri = format!("ms-settings:defaultapps?registeredAppUser={}", crate::config::APP_NAME.replace(' ', "%20"));
    if let Err(e) = std::process::Command::new("explorer.exe").arg(uri).spawn() {
        log::warn!("cannot open Default apps: {e}");
    }
}

/// Removes everything [`register`] and [`set_default`] added.
pub fn unregister() -> std::io::Result<()> {
    let classes = RegKey::predef(HKEY_CURRENT_USER).open_subkey_with_flags("Software\\Classes", KEY_ALL_ACCESS)?;
    for t in FILE_TYPES {
        let _ = set_default(t, false);
    }
    remove(&classes, PROG_ID, std::env::current_exe().ok().and_then(|e| e.file_name().map(|n| n.to_string_lossy().into_owned())));
    remove(&classes, OLD_PROG_ID, Some(OLD_EXE.into()));
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    if let Ok(apps) = hkcu.open_subkey_with_flags("Software\\RegisteredApplications", KEY_ALL_ACCESS) {
        let _ = apps.delete_value(crate::config::APP_NAME);
    }
    let _ = hkcu.delete_subkey_all("Software\\Kitap Reader");
    notify_shell();
    Ok(())
}

fn remove(classes: &RegKey, prog_id: &str, exe_name: Option<String>) {
    for ext in all_exts() {
        if let Ok(k) = classes.open_subkey_with_flags(format!("{ext}\\OpenWithProgids"), KEY_ALL_ACCESS) {
            let _ = k.delete_value(prog_id);
        }
    }
    let _ = classes.delete_subkey_all(prog_id);
    if let Some(name) = exe_name {
        let _ = classes.delete_subkey_all(format!("Applications\\{name}"));
    }
}

/// If the app was registered under its old name, swaps that registration
/// for one under the new name (pointing at this executable).
pub fn migrate() {
    let Ok(classes) = RegKey::predef(HKEY_CURRENT_USER).open_subkey_with_flags("Software\\Classes", KEY_ALL_ACCESS) else { return };
    if classes.open_subkey(OLD_PROG_ID).is_err() {
        return;
    }
    remove(&classes, OLD_PROG_ID, Some(OLD_EXE.into()));
    if let Err(e) = register() {
        log::warn!("cannot re-register under the new name: {e}");
    }
}
