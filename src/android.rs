//! Android glue: the app handle from `android_main`, the system bars'
//! insets, the soft keyboard, and the Java side (KitapActivity.java): the
//! document picker and books opened from other apps.

use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

use winit::platform::android::activity::AndroidApp;

static APP: OnceLock<AndroidApp> = OnceLock::new();

pub fn set_app(app: &AndroidApp) {
    let _ = APP.set(app.clone());
}

pub fn app() -> Option<&'static AndroidApp> {
    APP.get()
}

/// The window insets KitapActivity reports, in pixels (left, top, right, bottom).
static INSETS: Mutex<Option<[i32; 4]>> = Mutex::new(None);

/// KitapActivity.nativeInsets: the system bars, a cutout or the on-screen
/// keyboard now cover this much of the window's edges (called on the UI thread).
#[unsafe(no_mangle)]
pub extern "system" fn Java_io_github_notterox_kitap_KitapActivity_nativeInsets<'caller>(
    _env: jni::EnvUnowned<'caller>,
    _class: jni::objects::JClass<'caller>,
    left: jni::sys::jint,
    top: jni::sys::jint,
    right: jni::sys::jint,
    bottom: jni::sys::jint,
) {
    let new = Some([left, top, right, bottom]);
    let mut insets = INSETS.lock().unwrap_or_else(|e| e.into_inner());
    if *insets != new {
        *insets = new;
        if let Some(ctx) = CTX.get() {
            ctx.request_repaint();
        }
    }
}

/// The space the status bar, the navigation / gesture bar, cutouts and the
/// on-screen keyboard take at the window's edges, in points.
pub fn safe_area(pixels_per_point: f32) -> Option<egui::SafeAreaInsets> {
    let ppp = pixels_per_point.max(0.1);
    if let Some([l, t, r, b]) = *INSETS.lock().unwrap_or_else(|e| e.into_inner()) {
        let px = |v: i32| v.max(0) as f32 / ppp;
        return Some(egui::SafeAreaInsets(egui::epaint::MarginF32 { left: px(l), top: px(t), right: px(r), bottom: px(b) }));
    }
    // Before the activity has reported insets: what the window's content rect leaves out.
    let app = app()?;
    let window = app.native_window()?;
    let (w, h) = (window.width() as f32, window.height() as f32);
    let r = app.content_rect();
    if w <= 0.0 || h <= 0.0 || r.right <= r.left || r.bottom <= r.top {
        return None;
    }
    let margin = egui::epaint::MarginF32 {
        left: r.left.max(0) as f32 / ppp,
        right: (w - r.right as f32).max(0.0) / ppp,
        top: r.top.max(0) as f32 / ppp,
        bottom: (h - r.bottom as f32).max(0.0) / ppp,
    };
    Some(egui::SafeAreaInsets(margin))
}

/// Shows or hides the on-screen keyboard (for search and the command line).
pub fn soft_keyboard(show: bool) {
    if let Some(app) = app() {
        if show {
            app.show_soft_input(true);
        } else {
            app.hide_soft_input(true);
        }
    }
}

/// Sends the app to the background, as Back does on an app's first screen.
/// (Ending the activity instead would end winit's event loop, which can't
/// be started again in the same process.)
pub fn move_to_background() {
    let Some(app) = app() else { return };
    // SAFETY: the pointers come from the running activity and stay valid while it lives.
    let vm = unsafe { jni::JavaVM::from_raw(app.vm_as_ptr().cast()) };
    let activity = app.activity_as_ptr() as jni::sys::jobject;
    let result: Result<(), jni::errors::Error> = vm.attach_current_thread(|env| {
        let activity = unsafe { jni::objects::JObject::from_raw(env, activity) };
        env.call_method(&activity, jni::jni_str!("moveTaskToBack"), jni::jni_sig!("(Z)Z"), &[jni::JValue::Bool(true)])?;
        Ok(())
    });
    if let Err(e) = result {
        log::warn!("moveTaskToBack failed: {e}");
    }
}

/// Calls a no-argument `void` method of the activity (KitapActivity).
fn call_activity(method: &'static jni::strings::JNIStr) -> bool {
    let Some(app) = app() else { return false };
    // SAFETY: the pointers come from the running activity and stay valid while it lives.
    let vm = unsafe { jni::JavaVM::from_raw(app.vm_as_ptr().cast()) };
    let activity = app.activity_as_ptr() as jni::sys::jobject;
    let result: Result<(), jni::errors::Error> = vm.attach_current_thread(|env| {
        let activity = unsafe { jni::objects::JObject::from_raw(env, activity) };
        env.call_method(&activity, method, jni::jni_sig!("()V"), &[])?;
        Ok(())
    });
    if let Err(e) = &result {
        log::warn!("calling the activity failed: {e}");
    }
    result.is_ok()
}

/// Shows the system's document picker; the chosen book arrives through
/// [`take_opened`]. False if it couldn't be shown.
pub fn pick_book() -> bool {
    call_activity(jni::jni_str!("pickBook"))
}

static OPENED: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());
static CTX: OnceLock<egui::Context> = OnceLock::new();

/// Lets books arriving from Java wake the UI.
pub fn set_context(ctx: &egui::Context) {
    let _ = CTX.set(ctx.clone());
}

/// Books picked or opened from other apps since the last call, copied into
/// the Books folder.
pub fn take_opened() -> Vec<PathBuf> {
    std::mem::take(&mut *OPENED.lock().unwrap_or_else(|e| e.into_inner()))
}

/// KitapActivity.nativeOpened: a book is ready to open (called on a Java thread).
#[unsafe(no_mangle)]
pub extern "system" fn Java_io_github_notterox_kitap_KitapActivity_nativeOpened<'caller>(
    mut env: jni::EnvUnowned<'caller>,
    _class: jni::objects::JClass<'caller>,
    path: jni::objects::JString<'caller>,
) {
    env.with_env(|env| -> jni::errors::Result<()> {
        let path = PathBuf::from(path.try_to_string(env)?);
        log::info!("opened from Android: {}", path.display());
        OPENED.lock().unwrap_or_else(|e| e.into_inner()).push(path);
        if let Some(ctx) = CTX.get() {
            ctx.request_repaint();
        }
        Ok(())
    })
    .resolve::<jni::errors::LogErrorAndDefault>();
}
