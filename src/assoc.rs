//! Windows "Open with" registration (per user, no admin rights needed).
//!
//! Windows 10+ does not let programs make themselves the default handler; we add
//! a ProgID and list it under each extension's OpenWithProgids, so the reader
//! shows up in Explorer's "Open with" menu and in Settings > Default apps.

use winreg::RegKey;
use winreg::enums::HKEY_CURRENT_USER;

const PROG_ID: &str = "KitapReader.Document";
/// Registration left by the app under its old name, "Book Reader".
const OLD_PROG_ID: &str = "BookReader.Document";
const OLD_EXE: &str = "book-reader.exe";
const EXTENSIONS: &[&str] = &[".pdf", ".djvu", ".djv", ".epub", ".fb2", ".fbz", ".mobi", ".azw", ".azw3", ".prc", ".txt"];

fn notify_shell() {
    use windows_sys::Win32::UI::Shell::{SHCNE_ASSOCCHANGED, SHCNF_IDLIST, SHChangeNotify};
    unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED as i32, SHCNF_IDLIST, std::ptr::null(), std::ptr::null()) };
}

pub fn register() -> std::io::Result<()> {
    let exe = std::env::current_exe()?;
    let exe = exe.to_string_lossy();
    let exe_name = std::path::Path::new(exe.as_ref())
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "kitap-reader.exe".into());
    let classes = RegKey::predef(HKEY_CURRENT_USER).create_subkey("Software\\Classes")?.0;

    let (prog, _) = classes.create_subkey(PROG_ID)?;
    prog.set_value("", &"Book")?;
    prog.create_subkey("DefaultIcon")?.0.set_value("", &format!("\"{exe}\",0"))?;
    prog.create_subkey("shell\\open\\command")?.0.set_value("", &format!("\"{exe}\" \"%1\""))?;

    let (app, _) = classes.create_subkey(format!("Applications\\{exe_name}"))?;
    app.set_value("FriendlyAppName", &crate::config::APP_NAME)?;
    app.create_subkey("shell\\open\\command")?.0.set_value("", &format!("\"{exe}\" \"%1\""))?;
    let (types, _) = app.create_subkey("SupportedTypes")?;

    for ext in EXTENSIONS {
        let (k, _) = classes.create_subkey(format!("{ext}\\OpenWithProgids"))?;
        k.set_value(PROG_ID, &"")?;
        types.set_value(*ext, &"")?;
    }
    notify_shell();
    Ok(())
}

pub fn unregister() -> std::io::Result<()> {
    let classes = RegKey::predef(HKEY_CURRENT_USER).open_subkey_with_flags("Software\\Classes", winreg::enums::KEY_ALL_ACCESS)?;
    remove(&classes, PROG_ID, std::env::current_exe().ok().and_then(|e| e.file_name().map(|n| n.to_string_lossy().into_owned())));
    remove(&classes, OLD_PROG_ID, Some(OLD_EXE.into()));
    notify_shell();
    Ok(())
}

fn remove(classes: &RegKey, prog_id: &str, exe_name: Option<String>) {
    for ext in EXTENSIONS {
        if let Ok(k) = classes.open_subkey_with_flags(format!("{ext}\\OpenWithProgids"), winreg::enums::KEY_ALL_ACCESS) {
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
    let Ok(classes) = RegKey::predef(HKEY_CURRENT_USER).open_subkey_with_flags("Software\\Classes", winreg::enums::KEY_ALL_ACCESS) else { return };
    if classes.open_subkey(OLD_PROG_ID).is_err() {
        return;
    }
    remove(&classes, OLD_PROG_ID, Some(OLD_EXE.into()));
    if let Err(e) = register() {
        log::warn!("cannot re-register under the new name: {e}");
    }
}
