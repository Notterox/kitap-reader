//! Application shell: library shelf, reader, overlay controls, status / command
//! line, settings sheet and help.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use egui::{
    Align, Align2, Color32, CornerRadius, Frame, Id, Key, Layout, Margin, Order, Rect, RichText, Sense, Shadow, Stroke,
    TextEdit, Vec2, pos2, vec2,
};

use crate::book::{self, Format, TocEntry};
use crate::config::{PageTurn, Settings, ViewLayout, ZoomMode};
use crate::filters::FilterMode;
use crate::fonts::{self, FontManager};
use crate::icons::{self, Icon};
use crate::keys::{Action, KeyState};
use crate::library::{self, BookRecord, Library, Position};
use crate::pdf::{PdfService, PdfView};
use crate::textview::TextView;
use crate::theme;
use crate::window::WindowState;
use crate::config::APP_NAME;

const TITLE_BAR_H: f32 = 40.0;
/// Height of the status line.
const STATUS_H: f32 = 28.0;
/// The status line with touch: room for 44 pt buttons.
const STATUS_TOUCH_H: f32 = 48.0;
/// How long the update notice stays (longer while the mouse is on it).
const UPDATE_NOTICE_SECS: f64 = 15.0;
/// The top controls show while the mouse is this close to the top edge…
const TOP_ZONE: f32 = 110.0;
/// …and the scrubber while it is this close to the bottom edge.
const BOTTOM_ZONE: f32 = 90.0;
/// Darkest end of the fades behind the title bar and status line.
const FADE_DARK: Color32 = Color32::from_rgba_premultiplied(0x11, 0x11, 0x11, 235);
/// Height of the floating controls island (including its top margin).
const ISLAND_H: f32 = 52.0;

enum DocView {
    Pdf(PdfView),
    Text(TextView),
}

struct Doc {
    path: PathBuf,
    title: String,
    author: Option<String>,
    view: DocView,
    saved: Position,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Screen {
    Library,
    Reader,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CmdKind {
    Command,
    SearchForward,
    SearchBackward,
}

struct CmdLine {
    kind: CmdKind,
    text: String,
    focus: bool,
}

struct Message {
    text: String,
    error: bool,
    until: f64,
}

pub struct App {
    settings: Settings,
    saved_settings: Settings,
    settings_changed_at: f64,
    library: Library,
    fonts: FontManager,
    pdf: Option<PdfService>,
    doc: Option<Doc>,
    screen: Screen,
    keys: KeyState,
    cmd: Option<CmdLine>,
    contents_open: bool,
    contents_sel: usize,
    contents_scroll_to: bool,
    settings_open: bool,
    advanced_open: bool,
    /// Scroll the settings sheet to "Library, startup and keys" once.
    advanced_scroll: bool,
    help_open: bool,
    controls_until: f64,
    controls_pinned: bool,
    pointer_over_overlay: bool,
    message: Option<Message>,
    shelf_sel: usize,
    shelf_cols: usize,
    shelf_filter: Option<String>,
    shelf_filter_focus: bool,
    jump_back: Option<Position>,
    last_save: f64,
    /// Current and last saved window geometry.
    window: Option<WindowState>,
    saved_window: Option<WindowState>,
    fullscreen: bool,
    undo_remove: Option<PathBuf>,
    /// Whether the style has the touch sizes (`None` before the first frame).
    touch_style: Option<bool>,
    scrubbing: Option<f32>,
    toolbar_w: f32,
    /// Loaded cover textures (None = no thumbnail yet; retried after a while).
    cover_cache: HashMap<PathBuf, (Option<egui::TextureHandle>, f64)>,
    pointer_blocked_at: Option<f64>,
    decorations_shown: Option<bool>,
    title_shown: String,
    debug: DebugHook,
    /// The startup update check, while it runs.
    update_check: Option<std::sync::mpsc::Receiver<Option<crate::update::Release>>>,
    /// A newer release, and when its notice goes away (unless hovered).
    update: Option<(crate::update::Release, f64)>,
    /// Download of the update, after the user clicked Update.
    update_job: Option<crate::update::Progress>,
    /// How this copy updates itself (looked up when a release is found).
    update_kind: Option<crate::update::Install>,
    /// Stage the notice last showed (0 found, 1 downloading, 2 ready, 3 failed).
    update_phase: u8,
    /// Android: books found in the app's Books folder, while the list is open.
    #[cfg(target_os = "android")]
    book_choices: Option<Vec<PathBuf>>,
    /// Whether we asked Android for the on-screen keyboard.
    #[cfg(target_os = "android")]
    soft_keyboard: bool,
    /// Which app opens each file type (Windows), read when settings show it.
    #[cfg(windows)]
    file_types: Option<Vec<crate::assoc::Status>>,
}

/// Dev aid: `KITAP_SCRIPT` runs keys / commands after start-up, then
/// `KITAP_SCREENSHOT=out.png` saves a screenshot and quits.
/// Script tokens are separated by `;`: a command (`:set fontsize 22`), a search
/// (`/word`), a key name (`Tab`, `F1`, `Esc`, `Enter`, `Ctrl+R`, `Ctrl+,`) or plain vim keys (`5j`, `gg`).
#[derive(Default)]
struct DebugHook {
    script: Option<String>,
    shot: Option<PathBuf>,
    requested: bool,
}

impl DebugHook {
    fn from_env() -> Self {
        Self {
            script: std::env::var("KITAP_SCRIPT").ok(),
            shot: std::env::var_os("KITAP_SCREENSHOT").map(PathBuf::from),
            requested: false,
        }
    }
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>, initial: Option<PathBuf>) -> Self {
        let ctx = &cc.egui_ctx;
        let settings = Settings::load();
        let library = Library::load();
        theme::apply(ctx);
        ctx.options_mut(|o| o.zoom_with_keyboard = false);
        ctx.set_zoom_factor(settings.app.ui_scale.clamp(0.75, 2.0));
        let mut fonts = FontManager::new();
        fonts.install(ctx, &settings.text.font);

        let mut app = Self {
            saved_settings: settings.clone(),
            settings,
            settings_changed_at: 0.0,
            library,
            fonts,
            pdf: None,
            doc: None,
            screen: Screen::Library,
            keys: KeyState::default(),
            cmd: None,
            contents_open: false,
            contents_sel: 0,
            contents_scroll_to: false,
            settings_open: false,
            advanced_open: false,
            advanced_scroll: false,
            help_open: false,
            controls_until: 0.0,
            controls_pinned: false,
            pointer_over_overlay: false,
            message: None,
            shelf_sel: 0,
            shelf_cols: 6,
            shelf_filter: None,
            shelf_filter_focus: false,
            jump_back: None,
            last_save: 0.0,
            window: WindowState::load(),
            saved_window: WindowState::load(),
            fullscreen: false,
            undo_remove: None,
            touch_style: None,
            scrubbing: None,
            toolbar_w: 420.0,
            cover_cache: HashMap::new(),
            pointer_blocked_at: None,
            decorations_shown: None,
            title_shown: String::new(),
            debug: DebugHook::from_env(),
            update_check: None,
            update: None,
            update_job: None,
            update_kind: None,
            update_phase: 0,
            #[cfg(target_os = "android")]
            book_choices: None,
            #[cfg(target_os = "android")]
            soft_keyboard: false,
            #[cfg(windows)]
            file_types: None,
        };
        // Scripted dev runs stay offline unless a fake update is asked for.
        let fake_update = std::env::var_os("KITAP_FAKE_UPDATE").is_some();
        if fake_update || (app.settings.app.check_updates && app.debug.script.is_none()) {
            app.update_check = Some(crate::update::check(ctx.clone()));
        }
        #[cfg(target_os = "android")]
        crate::android::set_context(ctx);
        // Started by double-clicking a file (file association) or from a shell;
        // otherwise the app starts on the library. On Android it returns to the
        // book that was open: the system ends apps in the background unasked.
        #[cfg(target_os = "android")]
        let initial = initial.or_else(|| app.library.reading.clone().filter(|p| p.exists()));
        if let Some(path) = initial {
            app.open(ctx, &path, true);
        }
        app
    }

    // ----- documents ----------------------------------------------------

    fn now(ctx: &egui::Context) -> f64 {
        ctx.input(|i| i.time)
    }

    fn info(&mut self, ctx: &egui::Context, text: impl Into<String>) {
        self.message = Some(Message { text: text.into(), error: false, until: Self::now(ctx) + 4.0 });
    }

    fn error(&mut self, ctx: &egui::Context, text: impl Into<String>) {
        let text = text.into();
        log::warn!("{text}");
        self.message = Some(Message { text, error: true, until: Self::now(ctx) + 8.0 });
    }

    /// Opens a book. `from_explorer`: started via file association / command line,
    /// in which case the book is only shelved if the user enabled that.
    fn open(&mut self, ctx: &egui::Context, path: &Path, from_explorer: bool) {
        let path = library::normalize(path);
        let Some(format) = Format::detect(&path) else {
            self.error(ctx, format!("{} is not a supported book format", file_name(&path)));
            return;
        };
        if !path.exists() {
            self.error(ctx, format!("{} was not found", path.display()));
            return;
        }
        self.close_doc();
        let add = !from_explorer || self.settings.app.add_opened_files;
        let saved = self.library.get(&path).map(|r| r.position).unwrap_or_default();

        let opened = match format {
            Format::Pdf | Format::Djvu => {
                let service = self.pdf.get_or_insert_with(|| PdfService::start(ctx.clone()));
                service.open(&path).map(|(id, info)| {
                    let title = info.title.clone().unwrap_or_else(|| stem(&path));
                    let author = info.author.clone();
                    let mut view = PdfView::new(id, info, self.settings.pdf.zoom, saved);
                    view.set_initial_layout(self.settings.pdf.layout == ViewLayout::Pages);
                    (title, author, DocView::Pdf(view))
                })
            }
            _ => book::load_text_book(&path, format)
                .map(|b| {
                    let title = b.title.clone();
                    let author = b.author.clone();
                    let mut view = TextView::new(b, saved);
                    view.set_initial_layout(self.settings.text.layout == ViewLayout::Pages);
                    (title, author, DocView::Text(view))
                })
                .map_err(|e| format!("cannot open {}: {e:#}", file_name(&path))),
        };
        match opened {
            Ok((title, author, view)) => {
                self.library.opened(&path, &title, author.as_deref(), format.label(), add);
                self.library.save();
                // Cover thumbnail for the library, made in the background once.
                if let Some(out) = crate::covers::cover_path(&path).filter(|p| !p.exists()) {
                    match &view {
                        DocView::Text(v) => {
                            if let Some(data) = v.book.cover.clone() {
                                crate::covers::save_from_bytes(data, out);
                            }
                        }
                        DocView::Pdf(v) => {
                            if let Some(s) = &self.pdf {
                                s.make_cover(v.id, out);
                            }
                        }
                    }
                    self.cover_cache.remove(&path);
                }
                self.doc = Some(Doc { path, title, author, view, saved });
                self.screen = Screen::Reader;
                self.contents_open = false;
                self.jump_back = None;
                self.controls_until = Self::now(ctx) + 2.5;
                self.keys.reset();
            }
            Err(e) => self.error(ctx, e),
        }
    }

    fn close_doc(&mut self) {
        self.save_position();
        if let Some(doc) = self.doc.take() {
            if let (DocView::Pdf(v), Some(s)) = (&doc.view, &self.pdf) {
                s.close(v.id);
            }
        }
        self.library.save();
    }

    fn save_position(&mut self) {
        let Some(doc) = &mut self.doc else { return };
        let (pos, progress, location) = match &doc.view {
            DocView::Pdf(v) => (v.position(), v.progress(), v.location()),
            DocView::Text(v) => (v.position(), v.progress(), v.location()),
        };
        if pos == doc.saved {
            return;
        }
        doc.saved = pos;
        if let Some(rec) = self.library.get_mut(&doc.path) {
            rec.position = pos;
            rec.progress = progress;
            rec.location = location;
        }
    }

    fn reload(&mut self, ctx: &egui::Context) {
        if let Some(doc) = &self.doc {
            let path = doc.path.clone();
            let shelved = self.library.get(&path).is_some_and(|r| r.in_library);
            self.open(ctx, &path, !shelved);
        }
    }

    /// Android: the system's document picker (KitapActivity copies the book
    /// into the app's Books folder, Android/data/<package>/files/Books).
    #[cfg(target_os = "android")]
    fn open_dialog(&mut self, ctx: &egui::Context) {
        // The system's document picker; the book comes back through `android::take_opened`.
        if crate::android::pick_book() {
            return;
        }
        // Without it: the books already in the app's Books folder.
        let dir = std::env::var_os("KITAP_BOOKS_DIR").map(PathBuf::from);
        let mut files: Vec<PathBuf> = dir
            .as_deref()
            .and_then(|d| std::fs::read_dir(d).ok())
            .map(|rd| rd.flatten().map(|e| e.path()).filter(|p| Format::detect(p).is_some()).collect())
            .unwrap_or_default();
        files.sort();
        if files.is_empty() {
            let where_ = dir.map(|d| d.display().to_string()).unwrap_or_default();
            self.error(ctx, format!("No books yet: copy them to {where_}"));
            return;
        }
        self.book_choices = Some(files);
    }

    #[cfg(target_os = "android")]
    fn book_choices_ui(&mut self, ctx: &egui::Context) {
        let Some(files) = self.book_choices.clone() else { return };
        let mut open = true;
        let mut chosen = None;
        egui::Window::new("Open a book").open(&mut open).collapsible(false).resizable(false).anchor(Align2::CENTER_CENTER, Vec2::ZERO).show(ctx, |ui| {
            egui::ScrollArea::vertical().max_height(ctx.content_rect().height() * 0.7).show(ui, |ui| {
                for f in &files {
                    let name = f.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                    if ui.add(egui::Button::new(name).min_size(vec2(ui.available_width(), 44.0))).clicked() {
                        chosen = Some(f.clone());
                    }
                }
            });
        });
        if let Some(f) = chosen {
            self.book_choices = None;
            self.open(ctx, &f, false);
        } else if !open {
            self.book_choices = None;
        }
    }

    #[cfg(not(target_os = "android"))]
    fn open_dialog(&mut self, ctx: &egui::Context) {
        let file = rfd::FileDialog::new()
            .set_title("Open a book")
            .add_filter("Books and documents", Format::EXTENSIONS)
            .add_filter("All files", &["*"])
            .pick_file();
        if let Some(path) = file {
            self.open(ctx, &path, false);
        }
    }

    fn position(&self) -> Option<Position> {
        self.doc.as_ref().map(|d| match &d.view {
            DocView::Pdf(v) => v.position(),
            DocView::Text(v) => v.position(),
        })
    }

    fn set_position(&mut self, pos: Position) {
        if let Some(doc) = &mut self.doc {
            match &mut doc.view {
                DocView::Pdf(v) => v.set_position(pos),
                DocView::Text(v) => v.set_position(pos),
            }
        }
    }

    fn toc(&self) -> &[TocEntry] {
        match self.doc.as_ref().map(|d| &d.view) {
            Some(DocView::Pdf(v)) => &v.info.toc,
            Some(DocView::Text(v)) => &v.book.toc,
            None => &[],
        }
    }

    fn current_toc(&self) -> Option<usize> {
        match self.doc.as_ref().map(|d| &d.view) {
            Some(DocView::Pdf(v)) => v.current_toc(),
            Some(DocView::Text(v)) => v.current_toc(),
            None => None,
        }
    }

    fn jump_to_toc(&mut self, i: usize) {
        let Some(target) = self.toc().get(i).map(|e| e.target) else { return };
        self.jump_back = self.position();
        self.set_position(Position { index: target, frac: 0.0 });
    }

    fn progress(&self) -> f32 {
        match self.doc.as_ref().map(|d| &d.view) {
            Some(DocView::Pdf(v)) => v.progress(),
            Some(DocView::Text(v)) => v.progress(),
            None => 0.0,
        }
    }

    // ----- actions ------------------------------------------------------

    fn open_cmd(&mut self, kind: CmdKind, text: &str) {
        self.cmd = Some(CmdLine { kind, text: text.to_owned(), focus: true });
    }

    fn dispatch(&mut self, ctx: &egui::Context, action: Action, n: usize) {
        // Global actions.
        match action {
            Action::Open => return self.open_dialog(ctx),
            Action::Quit => return ctx.send_viewport_cmd(egui::ViewportCommand::Close),
            Action::Help => {
                self.help_open = !self.help_open;
                return;
            }
            Action::Settings => {
                self.settings_open = !self.settings_open;
                return;
            }
            Action::Fullscreen => {
                self.fullscreen = !self.fullscreen;
                return ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(self.fullscreen));
            }
            Action::ToggleStatusbar => {
                self.settings.app.status_always = !self.settings.app.status_always;
                return;
            }
            Action::TogglePage => {
                self.settings.dark_page = !self.settings.dark_page;
                let what = if self.settings.dark_page { "Dark page" } else { "White page" };
                return self.info(ctx, what);
            }
            Action::CommandLine => return self.open_cmd(CmdKind::Command, ""),
            Action::ToggleTwoPages => {
                self.settings.app.two_pages = !self.settings.app.two_pages;
                let what = if self.settings.app.two_pages { "Two pages when the window is wide" } else { "One page" };
                return self.info(ctx, what);
            }
            Action::ToggleLayout if self.doc.is_some() => {
                let is_pdf = matches!(self.doc.as_ref().map(|d| &d.view), Some(DocView::Pdf(_)));
                let layout = if is_pdf { &mut self.settings.pdf.layout } else { &mut self.settings.text.layout };
                *layout = layout.toggled();
                let msg = format!("{} · {}", if is_pdf { "PDFs" } else { "Books" }, layout.label());
                return self.info(ctx, msg);
            }
            Action::Escape if self.help_open || self.settings_open => {
                self.help_open = false;
                self.settings_open = false;
                return;
            }
            _ => {}
        }
        match self.screen {
            Screen::Library => self.dispatch_library(ctx, action, n),
            Screen::Reader => self.dispatch_reader(ctx, action, n),
        }
    }

    fn dispatch_library(&mut self, ctx: &egui::Context, action: Action, n: usize) {
        let shelf_len = self.shelf_paths().len();
        let cols = self.shelf_cols.max(1);
        // Index 0 is the "reading now" hero; the grid holds 1.. as well, so movement is linear.
        match action {
            Action::ScrollDown => self.shelf_sel = (self.shelf_sel + cols * n).min(shelf_len.saturating_sub(1)),
            Action::ScrollUp => self.shelf_sel = self.shelf_sel.saturating_sub(cols * n),
            Action::ScrollRight => self.shelf_sel = (self.shelf_sel + n).min(shelf_len.saturating_sub(1)),
            Action::ScrollLeft => self.shelf_sel = self.shelf_sel.saturating_sub(n),
            Action::Top => self.shelf_sel = 0,
            Action::Bottom => self.shelf_sel = shelf_len.saturating_sub(1),
            Action::Activate => {
                if let Some(p) = self.shelf_paths().get(self.shelf_sel).cloned() {
                    self.open(ctx, &p, false);
                }
            }
            Action::Remove => {
                if let Some(p) = self.shelf_paths().get(self.shelf_sel).cloned() {
                    self.remove_from_shelf(ctx, &p);
                }
            }
            Action::SearchForward | Action::SearchBackward => {
                self.shelf_filter.get_or_insert_with(String::new);
                self.shelf_filter_focus = true;
            }
            Action::Escape => self.shelf_filter = None,
            Action::Library if self.doc.is_some() => self.screen = Screen::Reader,
            _ => {}
        }
    }

    fn remove_from_shelf(&mut self, ctx: &egui::Context, path: &Path) {
        self.library.remove_from_shelf(path);
        self.library.save();
        self.undo_remove = Some(path.to_path_buf());
        let title = self.library.get(path).map(|r| r.title.clone()).unwrap_or_default();
        let undo = if crate::input::touch_mode(ctx) { "" } else { " · u to undo" };
        self.info(ctx, format!("Removed “{title}” from the library{undo}"));
    }

    fn dispatch_reader(&mut self, ctx: &egui::Context, action: Action, n: usize) {
        if self.doc.is_none() {
            return;
        }
        if self.contents_open {
            let len = self.toc().len();
            match action {
                Action::ScrollDown => {
                    self.contents_sel = (self.contents_sel + n).min(len.saturating_sub(1));
                    self.contents_scroll_to = true;
                    return;
                }
                Action::ScrollUp => {
                    self.contents_sel = self.contents_sel.saturating_sub(n);
                    self.contents_scroll_to = true;
                    return;
                }
                Action::Top => {
                    self.contents_sel = 0;
                    self.contents_scroll_to = true;
                    return;
                }
                Action::Bottom => {
                    self.contents_sel = len.saturating_sub(1);
                    self.contents_scroll_to = true;
                    return;
                }
                Action::Activate | Action::ScrollRight => {
                    self.jump_to_toc(self.contents_sel);
                    self.contents_open = false;
                    return;
                }
                Action::Escape | Action::ToggleContents | Action::ScrollLeft => {
                    self.contents_open = false;
                    return;
                }
                _ => {}
            }
        }
        let step = self.settings.app.scroll_step;
        let before = self.position();
        match action {
            Action::Library => {
                self.save_position();
                self.library.save();
                self.screen = Screen::Library;
                self.shelf_sel = 0;
            }
            Action::ToggleContents => {
                self.contents_open = !self.contents_open;
                self.contents_sel = self.current_toc().unwrap_or(0);
                self.contents_scroll_to = true;
            }
            Action::SearchForward => self.open_cmd(CmdKind::SearchForward, ""),
            Action::SearchBackward => self.open_cmd(CmdKind::SearchBackward, ""),
            Action::SearchNext | Action::SearchPrev => {
                let same = action == Action::SearchNext;
                self.jump_back = before;
                match &mut self.doc.as_mut().unwrap().view {
                    DocView::Pdf(v) => v.step_search(same),
                    DocView::Text(v) => v.step_search(same),
                }
            }
            Action::SetMark(c) => {
                if let (Some(pos), Some(doc)) = (before, &self.doc) {
                    let path = doc.path.clone();
                    if let Some(r) = self.library.get_mut(&path) {
                        r.marks.insert(c, pos);
                    }
                    self.info(ctx, format!("Mark '{c}' set"));
                }
            }
            Action::JumpMark(c) => {
                let mark = self.doc.as_ref().and_then(|d| self.library.get(&d.path)).and_then(|r| r.marks.get(&c).copied());
                match mark {
                    Some(m) => {
                        self.jump_back = before;
                        self.set_position(m);
                    }
                    None => self.error(ctx, format!("Mark '{c}' is not set")),
                }
            }
            Action::JumpBack => {
                if let Some(p) = self.jump_back.take() {
                    self.jump_back = before;
                    self.set_position(p);
                }
            }
            Action::Reload => self.reload(ctx),
            Action::Yank => {
                self.copy_selection(ctx);
                if let Some(doc) = &mut self.doc {
                    match &mut doc.view {
                        DocView::Pdf(v) if v.in_visual() => v.end_visual(),
                        DocView::Text(v) if v.in_visual() => v.end_visual(),
                        _ => {}
                    }
                }
            }
            Action::Visual(line) => match &mut self.doc.as_mut().unwrap().view {
                DocView::Pdf(v) => v.start_visual(line),
                DocView::Text(v) => v.start_visual(line),
            },
            Action::Caret(m) => match &mut self.doc.as_mut().unwrap().view {
                DocView::Pdf(v) => v.move_caret(m, n),
                DocView::Text(v) => v.move_caret(m, n),
            },
            Action::Escape => {
                self.controls_pinned = false;
                self.controls_until = 0.0;
                let doc = self.doc.as_mut().unwrap();
                let had_selection = match &mut doc.view {
                    DocView::Pdf(v) => {
                        let had = v.in_visual() || v.selection.is_some();
                        v.end_visual();
                        had
                    }
                    DocView::Text(v) => {
                        let had = v.in_visual() || v.selection.is_some();
                        v.end_visual();
                        had
                    }
                };
                if had_selection {
                    return;
                }
                match &mut doc.view {
                    DocView::Pdf(v) => v.search = None,
                    DocView::Text(v) => {
                        if v.search.is_some() {
                            v.start_search("", true);
                        }
                    }
                }
            }
            Action::ZoomIn | Action::ZoomOut | Action::ZoomReset
                if matches!(self.doc.as_ref().unwrap().view, DocView::Text(_)) =>
            {
                let t = &mut self.settings.text;
                t.size = match action {
                    Action::ZoomIn => (t.size + n as f32).min(48.0),
                    Action::ZoomOut => (t.size - n as f32).max(10.0),
                    _ => crate::config::TextSettings::default().size,
                };
                self.info(ctx, format!("Text size {:.0} pt", self.settings.text.size));
            }
            _ => {
                let doc = self.doc.as_mut().unwrap();
                let handled = match &mut doc.view {
                    DocView::Pdf(v) => v.handle(action, n, step),
                    DocView::Text(v) => v.handle(action, n, step),
                };
                let far = matches!(
                    action,
                    Action::Top | Action::Bottom | Action::Goto(_) | Action::NextChapter | Action::PrevChapter
                );
                if handled && far {
                    self.jump_back = before;
                }
                if let DocView::Pdf(v) = &doc.view {
                    if matches!(action, Action::FitPage | Action::FitWidth | Action::ZoomIn | Action::ZoomOut | Action::ZoomReset) {
                        self.settings.pdf.zoom = v.zoom;
                    }
                }
            }
        }
    }

    fn run_command(&mut self, ctx: &egui::Context, kind: CmdKind, text: &str) {
        let text = text.trim();
        match kind {
            CmdKind::SearchForward | CmdKind::SearchBackward => {
                let forward = kind == CmdKind::SearchForward;
                let before = self.position();
                if let Some(doc) = &mut self.doc {
                    match &mut doc.view {
                        DocView::Pdf(v) => {
                            if let Some(s) = &self.pdf {
                                v.start_search(text, forward, s);
                            }
                        }
                        DocView::Text(v) => v.start_search(text, forward),
                    }
                    self.jump_back = before;
                }
                return;
            }
            CmdKind::Command => {}
        }
        if text.is_empty() {
            return;
        }
        if let Ok(n) = text.parse::<usize>() {
            return self.dispatch(ctx, Action::Goto(n), 1);
        }
        let (cmd, rest) = text.split_once(char::is_whitespace).map(|(a, b)| (a, b.trim())).unwrap_or((text, ""));
        match cmd {
            "q" | "quit" | "q!" | "wq" => self.dispatch(ctx, Action::Quit, 1),
            "o" | "open" | "e" | "edit" => {
                if rest.is_empty() {
                    self.open_dialog(ctx);
                } else {
                    self.open(ctx, Path::new(rest.trim_matches('"')), false);
                }
            }
            "library" | "lib" => self.dispatch(ctx, Action::Library, 1),
            "settings" | "prefs" => self.settings_open = true,
            "help" | "h" => self.help_open = true,
            "toc" | "contents" | "index" => self.dispatch(ctx, Action::ToggleContents, 1),
            "reload" => self.reload(ctx),
            "fullscreen" => self.dispatch(ctx, Action::Fullscreen, 1),
            "dark" => self.settings.dark_page = true,
            "white" | "light" => self.settings.dark_page = false,
            "register" => self.register_associations(ctx),
            "set" => self.run_set(ctx, rest),
            other => self.error(ctx, format!("Unknown command: {other} (try :help)")),
        }
    }

    fn run_set(&mut self, ctx: &egui::Context, args: &str) {
        let (key, value) = match args.split_once(['=', ' ']) {
            Some((k, v)) => (k.trim(), v.trim()),
            None => (args.trim(), ""),
        };
        let num = value.parse::<f32>().ok();
        let t = &mut self.settings.text;
        match (key, num) {
            ("fontsize" | "size", Some(v)) => t.size = v.clamp(8.0, 72.0),
            ("font", _) if !value.is_empty() => t.font = value.trim_matches('"').to_owned(),
            ("width", Some(v)) => t.width_chars = v.clamp(20.0, 200.0),
            ("spacing" | "linespacing", Some(v)) => t.line_spacing = v.clamp(1.0, 3.0),
            ("indent", Some(v)) => t.indent = v.clamp(0.0, 5.0),
            ("wheel", Some(v)) => self.settings.app.wheel_speed = v.clamp(0.5, 10.0),
            ("justify", _) => t.justify = true,
            ("nojustify", _) => t.justify = false,
            ("dark", _) => self.settings.dark_page = true,
            ("nodark" | "white", _) => self.settings.dark_page = false,
            ("layout", _) => {
                let layout = match value {
                    "pages" | "paged" => Some(ViewLayout::Pages),
                    "scroll" | "scrolling" => Some(ViewLayout::Scroll),
                    _ => None,
                };
                match (layout, self.doc.as_ref().map(|d| matches!(d.view, DocView::Pdf(_)))) {
                    (Some(l), Some(true)) => self.settings.pdf.layout = l,
                    (Some(l), _) => self.settings.text.layout = l,
                    (None, _) => self.error(ctx, "layout: pages or scroll"),
                }
            }
            ("twopages", _) => self.settings.app.two_pages = true,
            ("notwopages", _) => self.settings.app.two_pages = false,
            ("turn" | "pageturn", _) => match value {
                "curl" => self.settings.app.page_turn = PageTurn::Curl,
                "slide" => self.settings.app.page_turn = PageTurn::Slide,
                "none" | "off" | "instant" => self.settings.app.page_turn = PageTurn::Instant,
                _ => self.error(ctx, "turn: curl, slide or none"),
            },
            ("statusbar", _) => self.settings.app.status_always = true,
            ("nostatusbar", _) => self.settings.app.status_always = false,
            ("pdf-filter" | "filter" | "recolor", _) => {
                let mode = if key == "recolor" && value.is_empty() { Some(FilterMode::Recolor) } else { FilterMode::from_command(value) };
                match mode {
                    Some(m) => {
                        if self.settings.dark_page {
                            self.settings.pdf.dark_filter.mode = m;
                        } else {
                            self.settings.pdf.white_filter.mode = m;
                        }
                    }
                    None => self.error(ctx, "pdf-filter: recolor, keep-colors, invert, sepia, grayscale or off"),
                }
            }
            ("zoom", _) => {
                let zoom = match value {
                    "width" => Some(ZoomMode::FitWidth),
                    "page" => Some(ZoomMode::FitPage),
                    v => v.trim_end_matches('%').parse::<f32>().ok().map(|p| ZoomMode::Custom(p / 100.0)),
                };
                if let (Some(z), Some(Doc { view: DocView::Pdf(v), .. })) = (zoom, &mut self.doc) {
                    v.set_zoom(z);
                    self.settings.pdf.zoom = v.zoom;
                }
            }
            _ => self.error(ctx, format!("Unknown setting: {args}")),
        }
    }

    #[cfg(windows)]
    fn register_associations(&mut self, ctx: &egui::Context) {
        match crate::assoc::register() {
            Ok(()) => self.info(ctx, "Added to Explorer's “Open with” menu for books and PDFs"),
            Err(e) => self.error(ctx, format!("Could not register file types: {e}")),
        }
    }

    /// Settings › File types: which files Kitap opens on a double-click.
    #[cfg(windows)]
    fn file_types_ui(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        use crate::assoc::{self, FILE_TYPES};
        let statuses = self.file_types.get_or_insert_with(|| FILE_TYPES.iter().map(assoc::status).collect()).clone();
        ui.add_space(14.0);
        ui.label(RichText::new("Open these files with Kitap Reader").color(theme::TEXT));
        ui.add_space(2.0);
        let mut change = None;
        for (t, st) in FILE_TYPES.iter().zip(&statuses) {
            ui.horizontal(|ui| {
                let mut on = st.wanted || st.opens_with_kitap;
                if ui.checkbox(&mut on, t.label).changed() {
                    change = Some((t, on));
                }
                let note = match (&st.other_app, st.opens_with_kitap) {
                    (_, true) => None,
                    (Some(app), false) if on => Some(format!("Windows still opens them in {app}")),
                    (Some(app), false) => Some(format!("open in {app}")),
                    (None, false) if on => Some("Windows still asks which app to use".to_owned()),
                    (None, false) => None,
                };
                if let Some(note) = note {
                    ui.label(RichText::new(note).small().color(theme::TEXT3));
                }
            });
        }
        if let Some((t, on)) = change {
            match assoc::set_default(t, on) {
                Ok(()) => {
                    let st = assoc::status(t);
                    if on && !st.opens_with_kitap {
                        self.info(ctx, format!("Windows keeps your earlier choice for {} files: pick Kitap Reader in Default apps", t.label));
                    } else if !on && st.opens_with_kitap {
                        self.info(ctx, format!("{} files open with Kitap Reader because it was chosen in Windows: change it in Default apps", t.label));
                    }
                }
                Err(e) => self.error(ctx, format!("Could not change file types: {e}")),
            }
            self.file_types = None;
        }
        let blocked = statuses.iter().any(|s| s.wanted && !s.opens_with_kitap);
        ui.label(
            RichText::new(if blocked {
                "Windows decides for file types you already picked an app for. Choose Kitap Reader there:"
            } else if crate::assoc::is_registered() {
                "Kitap is also in Explorer's “Open with” menu for all of these."
            } else {
                "Ticking a type also adds Kitap to Explorer's “Open with” menu."
            })
            .small()
            .color(theme::TEXT3),
        );
        ui.horizontal(|ui| {
            if ui.button("Windows default apps…").clicked() {
                if !assoc::is_registered() {
                    let _ = assoc::register();
                }
                assoc::open_default_apps();
            }
            if assoc::is_registered() && ui.button("Remove from Windows").on_hover_text("Remove Kitap from “Open with”, Default apps and every file type").clicked() {
                match assoc::unregister() {
                    Ok(()) => self.info(ctx, "Kitap Reader no longer opens any files from Explorer"),
                    Err(e) => self.error(ctx, format!("Could not unregister: {e}")),
                }
                self.file_types = None;
            }
        });
    }

    #[cfg(not(windows))]
    fn register_associations(&mut self, ctx: &egui::Context) {
        self.error(ctx, "File associations are only supported on Windows for now");
    }

    // ----- input --------------------------------------------------------

    fn selected_text(&self) -> Option<String> {
        match self.doc.as_ref().map(|d| &d.view) {
            Some(DocView::Pdf(v)) => v.selected_text(),
            Some(DocView::Text(v)) => v.selected_text(),
            None => None,
        }
    }

    fn copy_selection(&mut self, ctx: &egui::Context) {
        if self.screen != Screen::Reader {
            return;
        }
        match self.selected_text() {
            Some(text) => {
                let words = text.split_whitespace().count();
                ctx.copy_text(text);
                self.info(ctx, if words == 1 { "Copied 1 word".to_string() } else { format!("Copied {words} words") });
            }
            None => self.info(ctx, "Nothing selected · drag over the text to select it"),
        }
    }

    fn handle_keys(&mut self, ctx: &egui::Context) {
        // Android's Back key (and a mouse's back button) works everywhere, even while typing.
        let back = ctx.input_mut(|i| {
            i.consume_key(egui::Modifiers::NONE, Key::BrowserBack) || i.pointer.button_pressed(egui::PointerButton::Extra1)
        });
        if back {
            return self.go_back(ctx);
        }
        if ctx.egui_wants_keyboard_input() || self.cmd.is_some() {
            return;
        }
        self.keys.visual = self.screen == Screen::Reader
            && match self.doc.as_ref().map(|d| &d.view) {
                Some(DocView::Pdf(v)) => v.in_visual(),
                Some(DocView::Text(v)) => v.in_visual(),
                None => false,
            };
        let events = ctx.input(|i| i.events.clone());
        let mut actions = Vec::new();
        for e in events {
            match e {
                egui::Event::Copy => self.copy_selection(ctx),
                egui::Event::Text(t) => {
                    for c in t.chars() {
                        if c == 'u' && self.screen == Screen::Library {
                            if let Some(p) = self.undo_remove.take() {
                                self.library.restore_to_shelf(&p);
                                self.library.save();
                                continue;
                            }
                        }
                        if let Some(a) = self.keys.feed_char(c) {
                            actions.push(a);
                        }
                    }
                }
                egui::Event::Key { key, pressed: true, modifiers, .. } => {
                    if let Some(a) = self.keys.feed_key(key, modifiers) {
                        actions.push(a);
                    }
                }
                _ => {}
            }
        }
        for (a, n) in actions {
            self.dispatch(ctx, a, n);
        }
    }

    /// Back: closes the innermost thing open (a menu, the command line, a
    /// dialog, the contents), then clears a selection or search, then leaves
    /// the book. In the library it clears the filter, and on Android then
    /// sends the app to the background, as Back does on an app's first screen.
    fn go_back(&mut self, ctx: &egui::Context) {
        if egui::Popup::is_any_open(ctx) {
            return egui::Popup::close_all(ctx);
        }
        if self.cmd.take().is_some() {
            return;
        }
        #[cfg(target_os = "android")]
        if self.book_choices.take().is_some() {
            return;
        }
        if self.help_open || self.settings_open || self.advanced_open {
            (self.help_open, self.settings_open, self.advanced_open) = (false, false, false);
            return;
        }
        match self.screen {
            Screen::Reader if self.doc.is_some() => {
                if std::mem::take(&mut self.contents_open) {
                    return;
                }
                let busy = match self.doc.as_ref().map(|d| &d.view) {
                    Some(DocView::Pdf(v)) => v.in_visual() || v.selection.is_some() || v.search.is_some(),
                    Some(DocView::Text(v)) => v.in_visual() || v.selection.is_some() || v.search.is_some(),
                    None => false,
                };
                let action = if busy { Action::Escape } else { Action::Library };
                self.dispatch(ctx, action, 1);
            }
            _ => {
                if self.shelf_filter.take().is_some() {
                    self.shelf_filter_focus = false;
                    return;
                }
                #[cfg(target_os = "android")]
                crate::android::move_to_background();
            }
        }
    }

    fn shelf_paths(&self) -> Vec<PathBuf> {
        let filter = self.shelf_filter.as_deref().unwrap_or("").to_lowercase();
        self.library
            .shelf()
            .into_iter()
            .filter(|b| {
                filter.is_empty()
                    || b.title.to_lowercase().contains(&filter)
                    || b.author.as_deref().unwrap_or("").to_lowercase().contains(&filter)
            })
            .map(|b| b.path.clone())
            .collect()
    }

    // ----- UI: library --------------------------------------------------

    fn library_ui(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let paths = self.shelf_paths();
        self.shelf_sel = self.shelf_sel.min(paths.len().saturating_sub(1));
        let total = self.library.shelf().len();
        // Phones get tighter margins and a smaller "reading now" book.
        let narrow = ui.available_width() < 560.0;
        let side: i8 = if narrow { 20 } else { 40 };

        Frame::NONE.inner_margin(Margin { left: side, right: side - 8, top: 18, bottom: 0 }).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Library").size(20.0).family(fonts::ui_strong()).color(theme::TEXT));
                ui.add_space(6.0);
                let count = if total == 1 { "1 book".to_string() } else { format!("{total} books") };
                ui.label(RichText::new(count).color(theme::TEXT3));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if icons::button(ui, Icon::Settings, "Settings (Ctrl+,)", self.settings_open).clicked() {
                        self.settings_open = !self.settings_open;
                    }
                    if icons::button(ui, Icon::Plus, "Open a file (o)", false).clicked() {
                        self.open_dialog(&ctx);
                    }
                    if icons::button(ui, Icon::Search, "Filter the library (/)", self.shelf_filter.is_some()).clicked() {
                        if self.shelf_filter.is_some() {
                            self.shelf_filter = None;
                        } else {
                            self.shelf_filter = Some(String::new());
                            self.shelf_filter_focus = true;
                        }
                    }
                    if self.doc.is_some() && icons::button(ui, Icon::Back, "Back to the book (b)", false).clicked() {
                        self.screen = Screen::Reader;
                    }
                });
            });
            if let Some(filter) = &mut self.shelf_filter {
                ui.add_space(6.0);
                let r = ui.add(
                    TextEdit::singleline(filter)
                        .hint_text("Filter by title or author")
                        .desired_width(320.0f32.min(ui.available_width()))
                        .margin(vec2(10.0, 6.0)),
                );
                if self.shelf_filter_focus {
                    r.request_focus();
                    self.shelf_filter_focus = false;
                }
                if r.lost_focus() && ui.input(|i| i.key_pressed(Key::Escape)) {
                    self.shelf_filter = None;
                }
                if r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                    if let Some(p) = self.shelf_paths().first().cloned() {
                        self.open(&ctx, &p, false);
                    }
                }
            }
        });

        if total == 0 {
            ui.add_space(ui.available_height() * 0.28);
            ui.vertical_centered(|ui| {
                ui.label(RichText::new("Your library is empty").size(22.0).family(fonts::family(true, false)));
                ui.add_space(6.0);
                ui.label(RichText::new("Open a book or drop a PDF, DjVu, EPUB, FB2, MOBI or TXT file here.").color(theme::TEXT2));
                ui.add_space(16.0);
                if pill_button(ui, "Open a book…", true).clicked() {
                    self.open_dialog(&ctx);
                }
                if !crate::input::touch_mode(&ctx) {
                    ui.add_space(8.0);
                    ui.label(RichText::new("o open · F1 keys").color(theme::TEXT3).small());
                }
            });
            return;
        }

        let records: Vec<BookRecord> = paths.iter().filter_map(|p| self.library.get(p).cloned()).collect();
        let now = Self::now(&ctx);
        let mut covers: HashMap<PathBuf, egui::TextureHandle> = HashMap::new();
        for r in &records {
            let entry = self.cover_cache.get(&r.path);
            let tex = match entry {
                Some((Some(t), _)) => Some(t.clone()),
                Some((None, checked)) if now - checked < 2.0 => None,
                _ => {
                    let t = crate::covers::cover_path(&r.path).filter(|p| p.exists()).and_then(|p| crate::covers::load_texture(&ctx, &p));
                    self.cover_cache.insert(r.path.clone(), (t.clone(), now));
                    t
                }
            };
            if let Some(t) = tex {
                covers.insert(r.path.clone(), t);
            }
        }
        if covers.len() < records.len() {
            ctx.request_repaint_after(Duration::from_secs(2));
        }
        let mut open: Option<PathBuf> = None;
        let mut remove: Option<PathBuf> = None;
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            Frame::NONE.inner_margin(Margin { left: side, right: side, top: 24, bottom: 32 }).show(ui, |ui| {
                // Reading now: the most recent book.
                if let Some(first) = records.first().filter(|_| self.shelf_filter.is_none()) {
                    ui.horizontal(|ui| {
                        let cover = if narrow { vec2(112.0, 168.0) } else { vec2(150.0, 225.0) };
                        let (rect, resp) = ui.allocate_exact_size(cover, Sense::click());
                        paint_cover(ui, rect, first, covers.get(&first.path), self.shelf_sel == 0, resp.hovered());
                        if resp.clicked() {
                            open = Some(first.path.clone());
                        }
                        ui.add_space(if narrow { 18.0 } else { 28.0 });
                        ui.vertical(|ui| {
                            ui.add_space(if narrow { 20.0 } else { 90.0 });
                            let title = RichText::new(&first.title).size(if narrow { 21.0 } else { 28.0 });
                            ui.add(egui::Label::new(title.family(fonts::family(true, false)).color(theme::TEXT)).wrap_mode(egui::TextWrapMode::Wrap));
                            let mut meta = first.author.clone().unwrap_or_default();
                            let opened = format!("opened {}", library::relative_time(first.last_opened));
                            for part in [first.location.as_str(), &format!("{:.0}%", first.progress * 100.0), &opened] {
                                if !part.is_empty() {
                                    if !meta.is_empty() {
                                        meta.push_str(" · ");
                                    }
                                    meta.push_str(part);
                                }
                            }
                            ui.label(RichText::new(meta).color(theme::TEXT2));
                            let (r, _) = ui.allocate_exact_size(vec2(280.0f32.min(ui.available_width()), 6.0), Sense::hover());
                            hairline_progress(ui, r, first.progress, theme::TEXT);
                            ui.add_space(14.0);
                            let label = if first.progress > 0.0 { "Continue reading" } else { "Start reading" };
                            if pill_button(ui, label, true).clicked() {
                                open = Some(first.path.clone());
                            }
                        });
                    });
                    ui.add_space(36.0);
                }

                let gap = 22.0;
                let avail = ui.available_width();
                let cols = (((avail + gap) / (116.0 + gap)).floor() as usize).clamp(1, 12);
                self.shelf_cols = cols;
                let cell_w = (avail - gap * (cols as f32 - 1.0)) / cols as f32;
                let skip = if self.shelf_filter.is_none() { 1 } else { 0 };
                let grid: Vec<(usize, &BookRecord)> = records.iter().enumerate().skip(skip).collect();
                for row in grid.chunks(cols) {
                    ui.horizontal_top(|ui| {
                        ui.spacing_mut().item_spacing.x = gap;
                        for (idx, rec) in row {
                            ui.vertical(|ui| {
                                ui.set_width(cell_w);
                                let (rect, resp) = ui.allocate_exact_size(vec2(cell_w, cell_w * 1.5), Sense::click());
                                paint_cover(ui, rect, rec, covers.get(&rec.path), self.shelf_sel == *idx, resp.hovered());
                                if resp.clicked() {
                                    open = Some(rec.path.clone());
                                }
                                resp.context_menu(|ui| {
                                    if ui.button("Open").clicked() {
                                        open = Some(rec.path.clone());
                                    }
                                    if ui.button("Remove from library").clicked() {
                                        remove = Some(rec.path.clone());
                                    }
                                });
                                let (r, _) = ui.allocate_exact_size(vec2(cell_w, 6.0), Sense::hover());
                                hairline_progress(ui, r, rec.progress, theme::TEXT2);
                                let state = if !rec.path.exists() {
                                    "File not found".to_string()
                                } else if rec.progress >= 0.995 {
                                    format!("{} · finished", rec.format)
                                } else if rec.progress <= 0.0 {
                                    format!("{} · new", rec.format)
                                } else {
                                    format!("{} · {:.0}%", rec.format, rec.progress * 100.0)
                                };
                                ui.label(RichText::new(state).small().color(theme::TEXT3));
                            });
                        }
                    });
                    ui.add_space(18.0);
                }
            });
        });
        if let Some(p) = open {
            self.open(&ctx, &p, false);
        }
        if let Some(p) = remove {
            self.remove_from_shelf(&ctx, &p);
        }
    }

    // ----- UI: reader overlays ------------------------------------------

    /// The reader's controls: back, contents, zoom / text size, search, page colour, settings.
    fn toolbar_row(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, show_title: bool) {
        let Some(doc) = &self.doc else { return };
        let title = doc.title.clone();
        let author = doc.author.clone();
        let is_pdf = matches!(doc.view, DocView::Pdf(_));
        let zoom_label = match &doc.view {
            DocView::Pdf(v) => v.zoom_label(),
            _ => String::new(),
        };
        ui.spacing_mut().item_spacing.x = 2.0;
        // Phones: no title, and the zoom / text size (pinch, or the settings) stay out.
        let narrow = ctx.content_rect().width() < 640.0;
        let show_title = show_title && !narrow;
        if icons::button(ui, Icon::Back, "Library (b)", false).clicked() {
            self.dispatch(ctx, Action::Library, 1);
        }
        if icons::button(ui, Icon::Contents, "Contents (Tab)", self.contents_open).clicked() {
            self.dispatch(ctx, Action::ToggleContents, 1);
        }
        if show_title {
            ui.add_space(10.0);
            let max_title = 360.0;
            ui.scope(|ui| {
                ui.set_max_width(max_title);
                let mut job = egui::text::LayoutJob::default();
                job.append(&title, 0.0, egui::TextFormat::simple(egui::FontId::proportional(14.0), theme::TEXT));
                if let Some(a) = &author {
                    job.append(&format!(" · {a}"), 0.0, egui::TextFormat::simple(egui::FontId::proportional(14.0), theme::TEXT3));
                }
                job.wrap.max_width = max_title;
                job.wrap.max_rows = 1;
                ui.label(job);
            });
        }
        ui.add_space(if narrow { 2.0 } else { 10.0 });
        if !narrow && is_pdf {
            if icons::button(ui, Icon::Minus, "Zoom out (-)", false).clicked() {
                self.dispatch(ctx, Action::ZoomOut, 1);
            }
            ui.label(RichText::new(zoom_label).color(theme::TEXT2));
            if icons::button(ui, Icon::Plus, "Zoom in (+)", false).clicked() {
                self.dispatch(ctx, Action::ZoomIn, 1);
            }
            let active = match &self.doc.as_ref().unwrap().view {
                DocView::Pdf(v) => v.active_zoom(),
                _ => self.settings.pdf.zoom,
            };
            let fit_w = active == ZoomMode::FitWidth;
            if icons::button(ui, Icon::FitWidth, "Fit width (s)", fit_w).clicked() {
                self.dispatch(ctx, Action::FitWidth, 1);
            }
            let fit_p = active == ZoomMode::FitPage;
            if icons::button(ui, Icon::FitPage, "Fit page (a)", fit_p).clicked() {
                self.dispatch(ctx, Action::FitPage, 1);
            }
        } else if !narrow {
            if small_text_button(ui, "A", 13.0, "Smaller text (-)").clicked() {
                self.dispatch(ctx, Action::ZoomOut, 1);
            }
            ui.label(RichText::new(format!("{:.0} pt", self.settings.text.size)).color(theme::TEXT2));
            if small_text_button(ui, "A", 18.0, "Larger text (+)").clicked() {
                self.dispatch(ctx, Action::ZoomIn, 1);
            }
        }
        ui.add_space(6.0);
        let layout = if is_pdf { self.settings.pdf.layout } else { self.settings.text.layout };
        let (icon, tip) = match layout {
            ViewLayout::Pages => (Icon::Pages, "Pages · switch to scrolling (p)"),
            ViewLayout::Scroll => (Icon::Scroll, "Scrolling · switch to pages (p)"),
        };
        if icons::button(ui, icon, tip, false).clicked() {
            self.dispatch(ctx, Action::ToggleLayout, 1);
        }
        if icons::button(ui, Icon::Search, "Search (/)", false).clicked() {
            self.open_cmd(CmdKind::SearchForward, "");
        }
        let page_tip = if self.settings.dark_page { "White page (Ctrl+R)" } else { "Dark page (Ctrl+R)" };
        if icons::button(ui, Icon::Page, page_tip, false).clicked() {
            self.dispatch(ctx, Action::TogglePage, 1);
        }
        if icons::button(ui, Icon::Settings, "Settings (Ctrl+,)", self.settings_open).clicked() {
            self.settings_open = !self.settings_open;
        }
    }

    /// Floating pill toolbar (used with the standard Windows title bar).
    fn toolbar(&mut self, ctx: &egui::Context, opacity: f32) {
        let resp = egui::Area::new(Id::unique("toolbar"))
            .order(Order::Foreground)
            .anchor(Align2::CENTER_TOP, vec2(0.0, 14.0))
            .show(ctx, |ui| {
                ui.set_opacity(opacity);
                overlay_frame(22).inner_margin(Margin::symmetric(6, 4)).show(ui, |ui| {
                    ui.horizontal(|ui| self.toolbar_row(ui, ctx, true));
                });
            });
        self.pointer_over_overlay |= resp.response.contains_pointer();
    }

    /// Our own title bar: drag to move, double-click to maximize, window buttons on
    /// the right; in the reader it also carries the toolbar.
    fn title_bar(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, rect: Rect, reader: bool) {
        let painter = ui.painter().clone();
        if reader {
            // A soft fade keeps the title and window buttons legible over the page.
            // A soft fade keeps the title and window buttons legible over the page.
            vertical_fade(&painter, rect, FADE_DARK, Color32::TRANSPARENT);
        } else {
            painter.rect_filled(rect, 0.0, theme::BG);
        }
        let bar = Rect::from_min_size(rect.min, vec2(rect.width(), TITLE_BAR_H));
        let drag = ui.interact(bar, Id::unique("titlebar-drag"), Sense::click_and_drag());
        let maximized = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
        if drag.double_clicked() {
            ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(!maximized));
        } else if drag.drag_started_by(egui::PointerButton::Primary) {
            ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
            self.block_pointer(ctx);
        }

        // Window buttons.
        let bw = 46.0;
        let mut x = rect.right() - bw;
        for kind in 0..3 {
            let r = Rect::from_min_size(pos2(x, rect.top()), vec2(bw, TITLE_BAR_H));
            let resp = ui.interact(r, Id::unique(("winbtn", kind)), Sense::click());
            let hover_bg = if kind == 0 { Color32::from_rgb(0xC4, 0x2B, 0x1C) } else { Color32::from_gray(0x2A) };
            if resp.hovered() {
                painter.rect_filled(r, 0.0, hover_bg);
            }
            let c = if resp.hovered() || reader { Color32::WHITE } else { theme::TEXT2 };
            let s = Stroke::new(1.0, c);
            let m = r.center();
            match kind {
                0 => {
                    painter.line_segment([m + vec2(-5.0, -5.0), m + vec2(5.0, 5.0)], s);
                    painter.line_segment([m + vec2(5.0, -5.0), m + vec2(-5.0, 5.0)], s);
                    if resp.clicked() {
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                }
                1 => {
                    if maximized {
                        painter.rect_stroke(Rect::from_center_size(m + vec2(-1.5, 1.5), vec2(8.0, 8.0)), 1.0, s, egui::StrokeKind::Middle);
                        painter.line_segment([m + vec2(-2.5, -4.5), m + vec2(5.5, -4.5)], s);
                        painter.line_segment([m + vec2(5.5, -4.5), m + vec2(5.5, 3.5)], s);
                    } else {
                        painter.rect_stroke(Rect::from_center_size(m, vec2(10.0, 10.0)), 1.0, s, egui::StrokeKind::Middle);
                    }
                    if resp.clicked() {
                        ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(!maximized));
                    }
                }
                _ => {
                    painter.line_segment([m + vec2(-5.0, 0.0), m + vec2(5.0, 0.0)], s);
                    if resp.clicked() {
                        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
                    }
                }
            }
            let tip = ["Close", if maximized { "Restore" } else { "Maximize" }, "Minimize"][kind];
            resp.on_hover_text(tip);
            x -= bw;
        }
        let buttons_left = x + bw;

        // Title on the left (not interactive, so it can be dragged).
        let (title, author) = match (&self.doc, reader) {
            (Some(d), true) => (d.title.clone(), d.author.clone()),
            _ => (APP_NAME.to_string(), None),
        };
        let mut job = egui::text::LayoutJob::default();
        // Over the dark fade the text is white; on the solid library bar it stays quiet.
        let (title_c, author_c) = if reader { (Color32::WHITE, theme::TEXT) } else { (theme::TEXT2, theme::TEXT3) };
        job.append(&title, 0.0, egui::TextFormat::simple(egui::FontId::proportional(13.0), title_c));
        if let Some(a) = author {
            job.append(&format!(" · {a}"), 0.0, egui::TextFormat::simple(egui::FontId::proportional(13.0), author_c));
        }
        let title_max = if reader { (rect.width() / 2.0 - self.toolbar_w / 2.0 - 32.0).max(0.0) } else { buttons_left - rect.left() - 32.0 };
        job.wrap.max_width = title_max;
        job.wrap.max_rows = 1;
        let galley = ctx.fonts_mut(|f| f.layout_job(job));
        if title_max > 40.0 {
            painter.galley(pos2(rect.left() + 16.0, bar.center().y - galley.size().y / 2.0), galley, theme::TEXT2);
        }

        if reader {
            // The controls float as an island under the title bar.
            let w = self.toolbar_w.max(100.0);
            // A full pill: 34 px buttons + 4 px padding top and bottom, radius = half the height.
            let island_h = 44.0;
            let mut r = Rect::from_center_size(pos2(rect.center().x, 8.0 + island_h / 2.0), vec2(w, 36.0));
            if r.right() > buttons_left - 12.0 {
                r = r.translate(vec2(buttons_left - 12.0 - r.right(), 0.0));
            }
            let island = Rect::from_min_max(pos2(r.left() - 6.0, 8.0), pos2(r.right() + 6.0, 8.0 + island_h));
            let radius = (island_h / 2.0) as u8;
            let shadow = Shadow { offset: [0, 10], blur: 30, spread: 0, color: Color32::from_black_alpha(130) };
            painter.add(shadow.as_shape(island, CornerRadius::same(radius)));
            painter.rect(island, CornerRadius::same(radius), theme::RAISED, Stroke::new(1.0, theme::HAIRLINE), egui::StrokeKind::Inside);
            let inner = ui.scope_builder(egui::UiBuilder::new().max_rect(r).layout(Layout::left_to_right(Align::Center)), |ui| {
                self.toolbar_row(ui, ctx, false);
            });
            self.toolbar_w = inner.response.rect.width();
            self.pointer_over_overlay |= ui.rect_contains_pointer(island);
        }
        self.pointer_over_overlay |= ui.rect_contains_pointer(bar);
    }

    /// Resize handles along the window edges (the custom title bar removes the native frame).
    /// Windows takes over the mouse while it moves or resizes the window, and the
    /// button release never reaches us; ignore pointer input on the page until a
    /// fresh click, so the next mouse movement isn't taken as a text selection.
    fn block_pointer(&mut self, ctx: &egui::Context) {
        self.pointer_blocked_at = Some(Self::now(ctx));
    }

    fn resize_edges(&mut self, ctx: &egui::Context) {
        let (maximized, fullscreen) = ctx.input(|i| (i.viewport().maximized.unwrap_or(false), i.viewport().fullscreen.unwrap_or(false)));
        if maximized || fullscreen {
            return;
        }
        let Some(p) = ctx.input(|i| i.pointer.hover_pos()) else { return };
        let r = ctx.content_rect();
        let m = 5.0;
        let (l, rt, t, b) = (p.x - r.left() < m, r.right() - p.x < m, p.y - r.top() < m, r.bottom() - p.y < m);
        use egui::{CursorIcon as C, viewport::ResizeDirection as D};
        let dir = match (l, rt, t, b) {
            (true, _, true, _) => Some((D::NorthWest, C::ResizeNorthWest)),
            (_, true, true, _) => Some((D::NorthEast, C::ResizeNorthEast)),
            (true, _, _, true) => Some((D::SouthWest, C::ResizeSouthWest)),
            (_, true, _, true) => Some((D::SouthEast, C::ResizeSouthEast)),
            (true, ..) => Some((D::West, C::ResizeWest)),
            (_, true, ..) => Some((D::East, C::ResizeEast)),
            (_, _, true, _) => Some((D::North, C::ResizeNorth)),
            (_, _, _, true) => Some((D::South, C::ResizeSouth)),
            _ => None,
        };
        if let Some((d, c)) = dir {
            ctx.set_cursor_icon(c);
            if ctx.input(|i| i.pointer.primary_pressed()) {
                ctx.send_viewport_cmd(egui::ViewportCommand::BeginResize(d));
                self.block_pointer(ctx);
            }
        }
    }

    fn contents(&mut self, ctx: &egui::Context) {
        let toc: Vec<TocEntry> = self.toc().to_vec();
        let current = self.current_toc();
        let screen = ctx.content_rect();
        let top = 70.0;
        let height = (screen.height() - top - 62.0).max(120.0);
        let mut jump = None;
        let resp = egui::Area::new(Id::unique("contents"))
            .order(Order::Foreground)
            .fixed_pos(pos2(16.0, top))
            .show(ctx, |ui| {
                overlay_frame(12).inner_margin(Margin::symmetric(8, 12)).show(ui, |ui| {
                    ui.set_width(290.0);
                    ui.set_height(height - 24.0);
                    if toc.is_empty() {
                        ui.label(RichText::new("This book has no table of contents.").color(theme::TEXT2));
                        return;
                    }
                    ui.label(RichText::new(format!("{} entries", toc.len())).small().color(theme::TEXT3));
                    ui.add_space(4.0);
                    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                        for (i, e) in toc.iter().enumerate() {
                            let selected = i == self.contents_sel;
                            let is_current = Some(i) == current;
                            let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 32.0), Sense::click());
                            let bg = if selected {
                                theme::ACTIVE
                            } else if resp.hovered() {
                                theme::RAISED
                            } else {
                                Color32::TRANSPARENT
                            };
                            ui.painter().rect_filled(rect, 6.0, bg);
                            let x = rect.left() + 10.0 + e.level.min(6) as f32 * 14.0;
                            let color = if is_current || selected { Color32::WHITE } else { theme::TEXT2 };
                            let galley = ui.painter().layout(
                                e.title.clone(),
                                egui::FontId::proportional(14.0),
                                color,
                                rect.right() - x - 10.0,
                            );
                            let galley = if galley.rows.len() > 1 {
                                let mut job = egui::text::LayoutJob::simple_singleline(e.title.clone(), egui::FontId::proportional(14.0), color);
                                job.wrap.max_width = rect.right() - x - 10.0;
                                job.wrap.max_rows = 1;
                                ui.fonts_mut(|f| f.layout_job(job))
                            } else {
                                galley
                            };
                            ui.painter().galley(pos2(x, rect.center().y - galley.size().y / 2.0), galley, color);
                            if is_current {
                                ui.painter().circle_filled(pos2(rect.left() + 4.0, rect.center().y), 2.0, Color32::WHITE);
                            }
                            if resp.clicked() {
                                jump = Some(i);
                            }
                            if selected && self.contents_scroll_to {
                                resp.scroll_to_me(Some(Align::Center));
                                self.contents_scroll_to = false;
                            }
                        }
                    });
                });
            });
        self.pointer_over_overlay |= resp.response.contains_pointer();
        if let Some(i) = jump {
            self.contents_sel = i;
            self.jump_to_toc(i);
        }
    }

    /// `overlay`: drawn over the page on a dark fade (reader), so text is white.
    fn status_bar(&mut self, ui: &mut egui::Ui, controls: f32, overlay: bool) {
        let ctx = ui.ctx().clone();
        let now = Self::now(&ctx);
        let rect = ui.max_rect();
        if !overlay {
            ui.painter().rect_filled(rect, 0.0, theme::BG);
            ui.painter().line_segment([rect.left_top(), rect.right_top()], Stroke::new(1.0, Color32::from_gray(0x1E)));
        }

        // Command line takes over the bar.
        if let Some(cmd) = &mut self.cmd {
            let mut run = None;
            let mut cancel = false;
            ui.horizontal_centered(|ui| {
                ui.add_space(12.0);
                let prefix = match cmd.kind {
                    CmdKind::Command => ":",
                    CmdKind::SearchForward => "/",
                    CmdKind::SearchBackward => "?",
                };
                ui.label(RichText::new(prefix).color(theme::TEXT2).size(13.0));
                let r = ui.add(
                    TextEdit::singleline(&mut cmd.text)
                        .frame(Frame::NONE)
                        .desired_width(ui.available_width() - 12.0)
                        .font(egui::FontId::proportional(13.0))
                        .text_color(theme::TEXT),
                );
                if cmd.focus {
                    r.request_focus();
                    cmd.focus = false;
                }
                if r.lost_focus() {
                    if ui.input(|i| i.key_pressed(Key::Enter)) {
                        run = Some((cmd.kind, cmd.text.clone()));
                    } else {
                        cancel = true;
                    }
                }
            });
            if let Some((kind, text)) = run {
                self.cmd = None;
                self.run_command(&ctx, kind, &text);
            } else if cancel {
                self.cmd = None;
            }
            return;
        }

        let selection = match self.doc.as_ref().map(|d| &d.view) {
            Some(DocView::Pdf(v)) if self.screen == Screen::Reader => v.selection_summary(crate::input::touch_mode(&ctx)),
            Some(DocView::Text(v)) if self.screen == Screen::Reader => v.selection_summary(crate::input::touch_mode(&ctx)),
            _ => None,
        };
        let msg = self.message.as_ref().filter(|m| m.until > now).map(|m| (m.text.clone(), m.error)).or(selection.map(|s| (s, false)));
        if let Some(m) = &self.message {
            ui.ctx().request_repaint_after(Duration::from_secs_f64((m.until - now).max(0.05)));
        }
        let pending = self.keys.pending_display();

        let (left, right) = match (&self.doc, self.screen) {
            (Some(doc), Screen::Reader) => {
                let (loc, right) = match &doc.view {
                    DocView::Pdf(v) => (
                        v.search_status().unwrap_or_else(|| self.current_toc().map(|i| v.info.toc[i].title.clone()).unwrap_or_default()),
                        match v.shown_pages() {
                            Some((a, b)) if b > a => format!("p. {}–{} of {}   {:.0}%", a + 1, b + 1, v.page_count(), v.progress() * 100.0),
                            _ => format!("p. {} of {}   {:.0}%", v.current_page + 1, v.page_count(), v.progress() * 100.0),
                        },
                    ),
                    DocView::Text(v) => {
                        let (ch, book) = v.minutes_left(self.settings.text.words_per_minute);
                        let mut r = String::new();
                        if let Some((p, count, two)) = v.page_info() {
                            if two && p < count {
                                r.push_str(&format!("pages {}–{} of {}   ", p, p + 1, count));
                            } else {
                                r.push_str(&format!("page {p} of {count}   "));
                            }
                        }
                        if let Some(ch) = ch {
                            r.push_str(&format!("{} left in chapter   ", fmt_minutes(ch)));
                        } else {
                            r.push_str(&format!("{} left   ", fmt_minutes(book)));
                        }
                        r.push_str(&format!("{:.0}%", v.progress() * 100.0));
                        (v.search_status().unwrap_or_else(|| v.location()), r)
                    }
                };
                let left = if loc.is_empty() { doc.title.clone() } else { format!("{}   {}", doc.title, loc) };
                (left, right)
            }
            _ => ("Library".to_string(), "Enter read · / filter · o open · x remove · F1 keys".to_string()),
        };

        let show_scrubber = controls > 0.01 && self.screen == Screen::Reader && self.doc.is_some();
        ui.horizontal_centered(|ui| {
            ui.add_space(14.0);
            let left_text = match &msg {
                Some((t, _)) => t.clone(),
                None => left,
            };
            let left_color = match &msg {
                Some((_, true)) => theme::ERROR,
                Some((_, false)) => theme::TEXT,
                None if overlay => Color32::WHITE,
                None => theme::TEXT3,
            };
            let left_w = if show_scrubber { 220.0 } else { ui.available_width() * 0.62 };
            ui.scope(|ui| {
                ui.set_max_width(left_w);
                let mut job = egui::text::LayoutJob::single_section(left_text, egui::TextFormat::simple(egui::FontId::proportional(12.0), left_color));
                job.wrap.max_width = left_w;
                job.wrap.max_rows = 1;
                ui.label(job);
            });
            // Touch has no n / N: buttons step through the matches.
            let searching = match self.doc.as_ref().map(|d| &d.view) {
                Some(DocView::Pdf(v)) => v.search_status().is_some(),
                Some(DocView::Text(v)) => v.search_status().is_some(),
                None => false,
            };
            if searching && self.screen == Screen::Reader && crate::input::touch_mode(&ctx) {
                ui.spacing_mut().item_spacing.x = 0.0;
                if icons::button(ui, Icon::Up, "Previous match", false).clicked() {
                    self.dispatch(&ctx, Action::SearchPrev, 1);
                }
                if icons::button(ui, Icon::Down, "Next match", false).clicked() {
                    self.dispatch(&ctx, Action::SearchNext, 1);
                }
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add_space(14.0);
                ui.label(RichText::new(right).size(12.0).color(if overlay { theme::TEXT } else { theme::TEXT2 }));
                if !pending.is_empty() {
                    ui.add_space(12.0);
                    ui.label(RichText::new(&pending).size(12.0).color(theme::TEXT));
                }
                if show_scrubber {
                    ui.add_space(16.0);
                    let w = ui.available_width() - 16.0;
                    if w > 60.0 {
                        let touch = crate::input::touch_mode(ui.ctx());
                        let (r, resp) = ui.allocate_exact_size(vec2(w, if touch { 40.0 } else { 20.0 }), Sense::click_and_drag());
                        let progress = self.scrubbing.unwrap_or_else(|| self.progress());
                        let mut painter = ui.painter().clone();
                        painter.set_opacity(controls);
                        let y = r.center().y;
                        painter.line_segment([pos2(r.left(), y), pos2(r.right(), y)], Stroke::new(2.0, if overlay { Color32::from_white_alpha(70) } else { theme::TRACK }));
                        let x = r.left() + r.width() * progress;
                        painter.line_segment([pos2(r.left(), y), pos2(x, y)], Stroke::new(2.0, theme::TEXT));
                        let knob = if resp.hovered() || resp.dragged() { 7.0 } else { 6.0 } + if touch { 3.0 } else { 0.0 };
                        painter.circle_filled(pos2(x, y), knob, theme::TEXT);
                        if let Some(p) = resp.interact_pointer_pos() {
                            let f = ((p.x - r.left()) / r.width()).clamp(0.0, 1.0);
                            if resp.dragged() || resp.drag_started() {
                                self.scrubbing = Some(f);
                            }
                            if resp.clicked() || resp.drag_stopped() {
                                self.scrubbing = None;
                                self.jump_back = self.position();
                                if let Some(doc) = &mut self.doc {
                                    match &mut doc.view {
                                        DocView::Pdf(v) => v.seek_fraction(f),
                                        DocView::Text(v) => v.seek_fraction(f),
                                    }
                                }
                            }
                        }
                        if let Some(f) = self.scrubbing {
                            resp.on_hover_text_at_pointer(format!("{:.0}%", f * 100.0));
                        }
                        self.pointer_over_overlay |= ui.rect_contains_pointer(r);
                    }
                }
            });
        });
    }

    // ----- UI: settings sheet -------------------------------------------

    fn settings_sheet(&mut self, ctx: &egui::Context) {
        let screen = ctx.content_rect();
        let top = if self.settings.app.custom_title_bar { TITLE_BAR_H + 8.0 } else { 12.0 };
        let height = (screen.height() - top - 12.0).max(200.0);
        let mut open = true;
        let resp = egui::Area::new(Id::unique("settings"))
            .order(Order::Foreground)
            .anchor(Align2::RIGHT_TOP, vec2(-12.0, top))
            .show(ctx, |ui| {
                overlay_frame(14).fill(theme::SURFACE).inner_margin(Margin::symmetric(20, 18)).show(ui, |ui| {
                    ui.set_width(360.0f32.min(screen.width() - 24.0 - 40.0));
                    ui.set_height(height - 36.0);
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Reading settings").size(17.0).family(fonts::ui_strong()));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if icons::button(ui, Icon::Close, "Close (Esc)", false).clicked() {
                                open = false;
                            }
                        });
                    });
                    ui.add_space(8.0);
                    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                        self.settings_contents(ui);
                    });
                });
            });
        self.pointer_over_overlay |= resp.response.contains_pointer();
        if !open {
            self.settings_open = false;
        }
    }

    fn settings_contents(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        section_label(ui, "Page");
        ui.columns(2, |cols| {
            let s = &mut self.settings;
            if page_choice(&mut cols[0], "White", s.text.white_bg, s.text.white_fg, !s.dark_page).clicked() {
                s.dark_page = false;
            }
            if page_choice(&mut cols[1], "Dark", s.text.dark_bg, s.text.dark_fg, s.dark_page).clicked() {
                s.dark_page = true;
            }
        });
        let note = if crate::input::touch_mode(ui.ctx()) { "The app around the page stays dark" } else { "Ctrl+R switches · the window stays dark" };
        ui.label(RichText::new(note).small().color(theme::TEXT3));
        ui.add_space(18.0);

        section_label(ui, "Text");
        let families: Vec<String> = self.fonts.families().to_vec();
        ui.horizontal(|ui| {
            let current = if self.settings.text.font.is_empty() { "Default".to_string() } else { self.settings.text.font.clone() };
            egui::ComboBox::from_id_salt("font")
                .selected_text(current)
                .width(190.0)
                .height(360.0)
                .show_ui(ui, |ui| {
                    for f in &families {
                        ui.selectable_value(&mut self.settings.text.font, f.clone(), f);
                    }
                });
            ui.add_space(6.0);
            if small_text_button(ui, "A", 13.0, "Smaller (-)").clicked() {
                self.settings.text.size = (self.settings.text.size - 1.0).max(10.0);
            }
            ui.label(RichText::new(format!("{:.0} pt", self.settings.text.size)).color(theme::TEXT));
            if small_text_button(ui, "A", 18.0, "Larger (+)").clicked() {
                self.settings.text.size = (self.settings.text.size + 1.0).min(48.0);
            }
        });
        ui.add_space(6.0);
        for size in [14.0, 20.0, 28.0] {
            let sample = ["It is a truth universally acknowledged", "It is a truth universally", "It is a truth"][(size as usize - 14) / 7];
            ui.label(RichText::new(sample).size(size).family(fonts::family(false, false)).color(theme::TEXT2));
        }
        ui.add_space(8.0);
        let t = &mut self.settings.text;
        segmented(ui, "line spacing", &mut t.line_spacing, &[("Compact", 1.35), ("Normal", 1.6), ("Relaxed", 1.85)]);
        ui.add_space(4.0);
        segmented(ui, "width", &mut t.width_chars, &[("Narrow", 55.0), ("Medium", 66.0), ("Wide", 80.0)]);
        ui.add_space(4.0);
        ui.checkbox(&mut t.justify, "Justify text");
        let edges = if crate::input::touch_mode(ui.ctx()) { "Tap page edges to turn pages" } else { "Click page edges to turn pages" };
        ui.checkbox(&mut t.click_to_turn, edges);
        ui.add_space(18.0);

        section_label(ui, "Layout");
        ui.horizontal(|ui| {
            ui.label(RichText::new("Books").color(theme::TEXT2));
            ui.add_space(8.0);
            layout_choice(ui, "books-layout", &mut self.settings.text.layout);
        });
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.label(RichText::new("PDFs  ").color(theme::TEXT2));
            ui.add_space(8.0);
            layout_choice(ui, "pdf-layout", &mut self.settings.pdf.layout);
        });
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.label(RichText::new("Turn  ").color(theme::TEXT2));
            ui.add_space(8.0);
            turn_choice(ui, &mut self.settings.app.page_turn);
        });
        ui.add_space(4.0);
        ui.checkbox(&mut self.settings.app.two_pages, "Two pages side by side when the window is wide (d)");
        ui.add_space(18.0);

        let dark = self.settings.dark_page;
        section_label(ui, if dark { "PDF on a dark page" } else { "PDF on a white page" });
        let filter = if dark { &mut self.settings.pdf.dark_filter } else { &mut self.settings.pdf.white_filter };
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
            for mode in FilterMode::ALL {
                if chip(ui, mode.label(), filter.mode == mode).clicked() {
                    filter.mode = mode;
                }
            }
        });
        ui.add_space(6.0);
        ui.label(RichText::new("Brightness").color(theme::TEXT2));
        ui.add(egui::Slider::new(&mut filter.brightness, -0.5..=0.5).show_value(false));
        ui.label(RichText::new("Contrast").color(theme::TEXT2));
        ui.add(egui::Slider::new(&mut filter.contrast, 0.5..=2.0).show_value(false));
        if filter.mode == FilterMode::Recolor {
            ui.horizontal(|ui| {
                ui.color_edit_button_srgb(&mut filter.ink);
                ui.label("Ink");
                ui.add_space(12.0);
                ui.color_edit_button_srgb(&mut filter.paper);
                ui.label("Paper");
            });
        }
        ui.add_space(18.0);

        let header = if self.advanced_open { "Library, startup and keys  ▾" } else { "Library, startup and keys  ›" };
        let header_resp = ui.add(egui::Button::new(header).min_size(vec2(ui.available_width(), 34.0)));
        if header_resp.clicked() {
            self.advanced_open = !self.advanced_open;
            self.advanced_scroll = self.advanced_open;
            #[cfg(windows)]
            {
                self.file_types = None;
            }
        }
        // Just opened: bring the section into view (it starts below the fold).
        if std::mem::take(&mut self.advanced_scroll) {
            header_resp.scroll_to_me(Some(Align::TOP));
        }
        if self.advanced_open {
            ui.add_space(8.0);
            let touch = crate::input::touch_mode(&ctx);
            let a = &mut self.settings.app;
            // Android has no Explorer, mouse wheel, title bar or self-update.
            let desktop = cfg!(not(target_os = "android"));
            if desktop {
                ui.checkbox(&mut a.add_opened_files, "Add books opened from Explorer to the library");
                ui.label(RichText::new("Your place in every book is remembered either way.").small().color(theme::TEXT3));
            }
            let status = if touch { "Always show the status line while reading" } else { "Always show the status line while reading (Ctrl+N)" };
            ui.checkbox(&mut a.status_always, status);
            if !touch {
                ui.checkbox(&mut a.smooth_scroll, "Smooth scrolling for keys");
            }
            if desktop {
            ui.horizontal(|ui| {
                ui.label("Mouse wheel scroll speed");
                egui::ComboBox::from_id_salt("wheel-speed").selected_text(format!("{}×", a.wheel_speed)).show_ui(ui, |ui| {
                    for s in [1.0, 2.0, 3.0, 4.0, 5.0] {
                        let label = if s == 3.0 { "3× (default)".to_owned() } else { format!("{s}×") };
                        ui.selectable_value(&mut a.wheel_speed, s, label);
                    }
                });
            });
            ui.checkbox(&mut a.custom_title_bar, "Dark custom title bar");
            ui.checkbox(&mut a.check_updates, "Check for updates when the app starts");
            }
            ui.horizontal(|ui| {
                ui.label("Interface size");
                egui::ComboBox::from_id_salt("ui-scale").selected_text(format!("{:.0}%", a.ui_scale * 100.0)).show_ui(ui, |ui| {
                    for s in [0.9, 1.0, 1.1, 1.25, 1.5, 1.75] {
                        ui.selectable_value(&mut a.ui_scale, s, format!("{:.0}%", s * 100.0));
                    }
                });
            });
            ui.horizontal(|ui| {
                ui.label("Reading speed");
                ui.add(egui::DragValue::new(&mut self.settings.text.words_per_minute).range(80.0..=1000.0).suffix(" wpm"));
            });
            ui.add_space(8.0);
            if !touch && ui.button("Keyboard shortcuts (F1)").clicked() {
                self.help_open = true;
            }
            #[cfg(windows)]
            self.file_types_ui(ui, &ctx);
            let _ = &ctx;
        }
    }

    /// A small card in the bottom-right corner. "Version X is out" fades out
    /// on its own (it stays while the mouse is on it); after **Update** it
    /// shows the download, then **Restart to update**. × hides it until the
    /// next start; a download keeps going and the card comes back when it is
    /// ready.
    fn update_notice(&mut self, ctx: &egui::Context, now: f64, bottom_gap: f32) {
        use crate::update::{self, Download, Install};
        let Some((release, until)) = self.update.clone() else { return };
        let job = self.update_job.as_ref().map(|p| p.lock().map(|d| d.clone()).unwrap_or(Download::Failed("lost track of the download".into())));
        let phase = match &job {
            None => 0,
            Some(Download::Running { .. }) => 1,
            Some(Download::Ready(_)) => 2,
            Some(Download::Failed(_)) => 3,
        };
        let mut until = until;
        if phase != self.update_phase {
            self.update_phase = phase;
            // Finished (or failed) while hidden: show it again.
            if phase >= 2 {
                until = f64::INFINITY;
            }
        }
        let visible = ctx.animate_bool_with_time(Id::unique("update-notice"), now < until, 0.35);
        if visible <= 0.0 && now >= until && phase != 1 {
            if phase == 0 {
                self.update = None;
            } else if let Some(u) = &mut self.update {
                u.1 = until;
            }
            return;
        }
        if phase == 1 {
            ctx.request_repaint_after(Duration::from_millis(100));
        } else if now < until && until.is_finite() {
            ctx.request_repaint_after(Duration::from_secs_f64(until - now + 0.05));
        }
        let kind = self.update_kind.get_or_insert_with(update::install_kind).clone();
        let card = Color32::from_rgb(0x1F, 0x1F, 0x1F);
        let primary = |ui: &mut egui::Ui, text: &str| filled_pill(ui, text, fonts::ui_strong(), 30.0, [theme::TEXT, Color32::from_rgb(0xF6, 0xF5, 0xF3)], theme::BG, card);
        enum Act {
            None,
            Close,
            Start,
            Restart(std::path::PathBuf),
            Page,
        }
        let mut act = Act::None;
        let mut hovered = false;
        egui::Area::new(Id::unique("update-notice-area"))
            .order(Order::Foreground)
            .anchor(egui::Align2::RIGHT_BOTTOM, vec2(-16.0, -bottom_gap))
            .constrain_to(ctx.content_rect())
            .show(ctx, |ui| {
                ui.set_opacity(visible);
                let r = overlay_frame(12).inner_margin(Margin { left: 16, right: 8, top: 10, bottom: 10 }).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 2.0;
                            let (title, detail) = match &job {
                                None => (format!("{APP_NAME} {} is out", release.version), format!("You have {}", update::current_version())),
                                Some(Download::Running { got, total }) => {
                                    let mb = |b: u64| b as f64 / 1_048_576.0;
                                    let detail = match total {
                                        _ if *got == 0 => "Starting…".to_owned(),
                                        Some(t) => format!("{:.1} of {:.1} MB", mb(*got), mb(*t)),
                                        None => format!("{:.1} MB", mb(*got)),
                                    };
                                    (format!("Downloading {APP_NAME} {}", release.version), detail)
                                }
                                Some(Download::Ready(_)) => (format!("{APP_NAME} {} is ready", release.version), "Kitap restarts to finish the update".to_owned()),
                                Some(Download::Failed(e)) => ("Couldn't update".to_owned(), e.chars().take(70).collect()),
                            };
                            ui.label(RichText::new(title).color(theme::TEXT));
                            ui.label(RichText::new(detail).small().color(theme::TEXT3));
                            if let Some(Download::Running { got, total: Some(t) }) = &job {
                                let frac = (*got as f32 / (*t).max(1) as f32).clamp(0.0, 1.0);
                                ui.add(egui::ProgressBar::new(frac).desired_width(190.0).desired_height(4.0).fill(theme::TEXT2));
                            }
                        });
                        ui.add_space(12.0);
                        match &job {
                            None if kind == Install::Manual => {
                                if primary(ui, "Download").on_hover_text(&release.url).clicked() {
                                    act = Act::Page;
                                }
                            }
                            None => {
                                if primary(ui, "Update").on_hover_text("Download and install it; Kitap asks before restarting").clicked() {
                                    act = Act::Start;
                                }
                            }
                            Some(Download::Running { .. }) => {}
                            Some(Download::Ready(path)) => {
                                if primary(ui, "Restart to update").clicked() {
                                    act = Act::Restart(path.clone());
                                }
                            }
                            Some(Download::Failed(_)) => {
                                if primary(ui, "Download page").on_hover_text(&release.url).clicked() {
                                    act = Act::Page;
                                }
                            }
                        }
                        let tip = if phase == 1 { "Hide (the download goes on)" } else { "Close" };
                        if small_text_button(ui, "×", 18.0, tip).clicked() {
                            act = Act::Close;
                        }
                    });
                    if job.is_none() && ui.add(egui::Label::new(RichText::new("What's new").small().color(theme::TEXT2).underline()).sense(Sense::click())).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                        act = Act::Page;
                    }
                });
                hovered = r.response.contains_pointer() || ui.rect_contains_pointer(r.response.rect);
            });
        // Dev hook: KITAP_AUTO_UPDATE=1 clicks Update, then Restart to update.
        if matches!(act, Act::None) && std::env::var_os("KITAP_AUTO_UPDATE").is_some() {
            act = match &job {
                None if kind != Install::Manual => Act::Start,
                Some(Download::Ready(path)) => Act::Restart(path.clone()),
                _ => Act::None,
            };
        }
        match act {
            Act::None => {
                if hovered && now < until && until.is_finite() {
                    // Keep it while the mouse is on it.
                    until = until.max(now + 3.0);
                }
            }
            Act::Close => until = now.min(until),
            Act::Page => {
                ctx.open_url(egui::OpenUrl::new_tab(&release.url));
                until = now.min(until);
            }
            Act::Start => {
                self.update_job = Some(update::download(&release, &kind, ctx.clone()));
                until = f64::INFINITY;
            }
            Act::Restart(path) => {
                // Save everything first: a portable copy starts the new exe
                // right away.
                self.save_window();
                self.save_position();
                self.library.save();
                self.settings.save();
                self.saved_settings = self.settings.clone();
                update::save_resume(self.doc.as_ref().map(|d| d.path.as_path()));
                match update::apply(&kind, &path) {
                    Ok(()) => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
                    Err(e) => {
                        update::save_resume(None);
                        self.update_job = Some(std::sync::Arc::new(std::sync::Mutex::new(Download::Failed(e))));
                    }
                }
            }
        }
        if let Some(u) = &mut self.update {
            u.1 = until;
        }
    }

    fn help(&mut self, ctx: &egui::Context) {
        let mut open = true;
        egui::Area::new(Id::unique("help"))
            .order(Order::Foreground)
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .show(ctx, |ui| {
                overlay_frame(14).fill(theme::SURFACE).inner_margin(Margin::symmetric(26, 20)).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Keyboard").size(17.0).family(fonts::ui_strong()));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if icons::button(ui, Icon::Close, "Close (Esc)", false).clicked() {
                                open = false;
                            }
                        });
                    });
                    ui.add_space(8.0);
                    ui.columns(2, |cols| {
                        help_table(&mut cols[0], &[
                            ("j k  ↓ ↑", "scroll"),
                            ("Space  Shift+Space", "next / previous page"),
                            ("J K  Ctrl+F Ctrl+B", "next / previous page"),
                            ("Ctrl+D  Ctrl+U", "half page down / up"),
                            ("gg  G", "start / end"),
                            ("42G  :42", "page 42 (PDF) · 42 % (books)"),
                            ("]]  [[", "next / previous chapter"),
                            ("Tab", "contents"),
                            ("/  ?  n  N", "search, next, previous"),
                            ("ma  'a  ''", "set mark, jump to mark, jump back"),
                            ("drag  Ctrl+C  y", "select text, copy it"),
                            ("v  V  then hjkl w b 0 $", "select with the keyboard, y copies"),
                        ]);
                        help_table(&mut cols[1], &[
                            ("+  -  Ctrl+wheel", "zoom (PDF) · text size (books)"),
                            ("s  a", "fit width / fit page (PDF)"),
                            ("h l", "scroll sideways (PDF)"),
                            ("Ctrl+R", "white / dark page"),
                            ("p  d", "pages or scrolling · two pages"),
                            ("o  Ctrl+O", "open a file"),
                            ("b", "library"),
                            ("Ctrl+,", "settings"),
                            ("Ctrl+N  F11", "status bar · full screen"),
                            (":set fontsize 20", "commands: set, open, dark, white, zoom"),
                            ("q  Esc", "quit · close panels"),
                        ]);
                    });
                    ui.add_space(6.0);
                    ui.label(RichText::new("Move the mouse to the top or bottom edge for the controls; click the page centre to keep them.").small().color(theme::TEXT3));
                });
            });
        if !open {
            self.help_open = false;
        }
    }

    fn persist(&mut self, ctx: &egui::Context) {
        let now = Self::now(ctx);
        if self.settings != self.saved_settings {
            if self.settings.app.ui_scale != self.saved_settings.app.ui_scale {
                ctx.set_zoom_factor(self.settings.app.ui_scale.clamp(0.75, 2.0));
            }
            if self.settings_changed_at == 0.0 {
                self.settings_changed_at = now;
            }
            if now - self.settings_changed_at > 0.8 {
                self.settings.save();
                self.saved_settings = self.settings.clone();
                self.settings_changed_at = 0.0;
            } else {
                ctx.request_repaint_after(Duration::from_millis(900));
            }
        }
        let reading = self.doc.as_ref().filter(|_| self.screen == Screen::Reader).map(|d| d.path.clone());
        self.library.set_reading(reading.as_deref());
        if let Some(w) = WindowState::capture(ctx, self.window) {
            self.window = Some(w);
        }
        // Save at most every 3 s, and at once when the window loses focus
        // (on Android that is the app going to the background, where the
        // system may end it without `on_exit`). Something left to save
        // schedules one more frame, so it isn't lost if no input comes.
        let lost_focus = ctx.input(|i| i.raw.events.iter().any(|e| matches!(e, egui::Event::WindowFocused(false))));
        if lost_focus || now - self.last_save > 3.0 {
            self.last_save = now;
            self.save_position();
            self.library.save();
            self.save_window();
        } else if self.unsaved() {
            ctx.request_repaint_after(Duration::from_secs_f64(3.05 - (now - self.last_save)));
        }
    }

    fn unsaved(&self) -> bool {
        let position_moved = self.doc.as_ref().is_some_and(|doc| {
            let pos = match &doc.view {
                DocView::Pdf(v) => v.position(),
                DocView::Text(v) => v.position(),
            };
            pos != doc.saved
        });
        position_moved || self.library.is_dirty() || self.window != self.saved_window
    }

    fn save_window(&mut self) {
        if self.window != self.saved_window {
            if let Some(w) = self.window {
                w.save();
            }
            self.saved_window = self.window;
        }
    }
}

impl App {
    fn run_debug_hook(&mut self, ctx: &egui::Context) {
        let now = Self::now(ctx);
        if now > 0.6 {
            if let Some(script) = self.debug.script.take() {
                for token in script.split(';').map(str::trim).filter(|t| !t.is_empty()) {
                    let m = egui::Modifiers::default();
                    let ctrl = egui::Modifiers { ctrl: true, ..Default::default() };
                    let key = match token {
                        "Tab" => Some((Key::Tab, m)),
                        "F1" => Some((Key::F1, m)),
                        "Esc" => Some((Key::Escape, m)),
                        "Enter" => Some((Key::Enter, m)),
                        "Space" => Some((Key::Space, m)),
                        "Ctrl+R" => Some((Key::R, ctrl)),
                        "Ctrl+," => Some((Key::Comma, ctrl)),
                        "Ctrl+D" => Some((Key::D, ctrl)),
                        _ => None,
                    };
                    if let Some((k, m)) = key {
                        if let Some((a, n)) = self.keys.feed_key(k, m) {
                            self.dispatch(ctx, a, n);
                        }
                    } else if token == "select" {
                        match self.doc.as_mut().map(|d| &mut d.view) {
                            Some(DocView::Pdf(v)) => v.debug_select_first(),
                            Some(DocView::Text(v)) => v.debug_select_first(),
                            None => {}
                        }
                    } else if token == "pin" {
                        self.controls_pinned = true;
                    } else if token == "advanced" {
                        self.advanced_open = true;
                        self.advanced_scroll = true;
                    } else if let Some(cmd) = token.strip_prefix(':') {
                        self.run_command(ctx, CmdKind::Command, cmd);
                    } else if let Some(q) = token.strip_prefix('/') {
                        self.run_command(ctx, CmdKind::SearchForward, q);
                    } else {
                        for c in token.chars() {
                            self.keys.visual = match self.doc.as_ref().map(|d| &d.view) {
                                Some(DocView::Pdf(v)) => v.in_visual(),
                                Some(DocView::Text(v)) => v.in_visual(),
                                None => false,
                            };
                            if let Some((a, n)) = self.keys.feed_char(c) {
                                self.dispatch(ctx, a, n);
                            }
                        }
                    }
                }
            }
        }
        let Some(path) = self.debug.shot.clone() else { return };
        ctx.request_repaint_after(Duration::from_millis(100));
        if now > 2.5 && !self.debug.requested {
            self.debug.requested = true;
            let ctx2 = ctx.clone();
            let cb = egui::ScreenshotCallback::new(move |img: Arc<egui::ColorImage>| {
                let [w, h] = img.resolution();
                let bytes: Vec<u8> = img.pixels().iter().flat_map(|c| c.to_array()).collect();
                if let Err(e) = image::save_buffer(&path, &bytes, w as u32, h as u32, image::ColorType::Rgba8) {
                    log::error!("screenshot: {e}");
                }
                ctx2.send_viewport_cmd(egui::ViewportCommand::Close);
                ctx2.request_repaint();
            });
            ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(cb));
        }
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        // On Android the status bar and the gesture bar sit over the window's
        // edges; egui's root ui spans the whole window, so lay the app out in
        // the part they leave free and fill the rest with the app's background.
        #[cfg(target_os = "android")]
        {
            let content = ui.ctx().content_rect();
            if content != ui.max_rect() {
                ui.painter().rect_filled(ui.max_rect(), 0.0, theme::BG);
                ui.scope_builder(egui::UiBuilder::new().max_rect(content), |ui| self.app_ui(ui));
                return;
            }
        }
        self.app_ui(ui);
    }

    /// Android: keep the UI inside the system bars (egui's content rect
    /// leaves out the safe-area insets).
    #[cfg(target_os = "android")]
    fn raw_input_hook(&mut self, ctx: &egui::Context, raw_input: &mut egui::RawInput) {
        if let Some(insets) = crate::android::safe_area(ctx.pixels_per_point()) {
            raw_input.safe_area_insets = Some(insets);
        }
    }

    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        let c = theme::BG;
        [c.r() as f32 / 255.0, c.g() as f32 / 255.0, c.b() as f32 / 255.0, 1.0]
    }

    fn on_exit(&mut self) {
        self.save_window();
        self.save_position();
        self.library.save();
        if self.settings != self.saved_settings {
            self.settings.save();
        }
    }
}

impl App {
    fn app_ui(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let touch = crate::input::update_touch_mode(&ctx);
        if self.touch_style != Some(touch) {
            theme::set_touch(&ctx, touch);
            self.touch_style = Some(touch);
        }
        self.fonts.install(&ctx, &self.settings.text.font);
        self.run_debug_hook(&ctx);
        let now = Self::now(&ctx);

        // Update check result: a quiet notice in the corner.
        if let Some(rx) = &self.update_check {
            match rx.try_recv() {
                Ok(found) => {
                    self.update = found.map(|r| (r, now + UPDATE_NOTICE_SECS));
                    self.update_check = None;
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => self.update_check = None,
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
            }
        }

        // PDF worker results.
        if let Some(service) = &self.pdf {
            for resp in service.poll() {
                if let Some(Doc { view: DocView::Pdf(v), .. }) = &mut self.doc {
                    if resp.doc_id() == v.id {
                        v.on_response(resp, &ctx);
                    }
                }
            }
        }
        if let Some(Doc { view: DocView::Pdf(v), .. }) = &mut self.doc {
            if let Some(e) = v.errors.pop() {
                v.errors.clear();
                self.error(&ctx, e);
            }
        }

        // Files dropped on the window.
        let dropped: Vec<PathBuf> = ctx.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).filter(|p| !p.as_os_str().is_empty()).collect());
        if let Some(p) = dropped.into_iter().next() {
            self.open(&ctx, &p, false);
        }

        // Books picked in the system's picker or opened from another app.
        #[cfg(target_os = "android")]
        for p in crate::android::take_opened() {
            self.open(&ctx, &p, false);
        }

        self.handle_keys(&ctx);

        // Window title.
        let title = match (&self.doc, self.screen) {
            (Some(d), Screen::Reader) => format!("{} — {APP_NAME}", d.title),
            _ => APP_NAME.to_string(),
        };
        if title != self.title_shown {
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
            self.title_shown = title;
        }

        // Overlay controls: the top ones appear when the mouse is near the top edge,
        // the bottom ones near the bottom edge (or when pinned / in use).
        let moved = ctx.input(|i| i.pointer.delta() != Vec2::ZERO);
        let reading = self.screen == Screen::Reader && self.doc.is_some();
        let screen = ctx.content_rect();
        let pointer = ctx.input(|i| i.pointer.hover_pos());
        let near_top = pointer.is_some_and(|p| p.y < screen.top() + TOP_ZONE);
        let near_bottom = pointer.is_some_and(|p| p.y > screen.bottom() - BOTTOM_ZONE);
        let just_opened = now < self.controls_until;
        let want_top = reading
            && (near_top || just_opened || self.controls_pinned || self.contents_open || self.settings_open || self.cmd.is_some());
        let want_bottom = reading && (near_bottom || just_opened || self.controls_pinned || self.scrubbing.is_some());
        if just_opened {
            ctx.request_repaint_after(Duration::from_secs_f64(self.controls_until - now + 0.05));
        }
        let top_ctl = ctx.animate_bool_with_time(Id::unique("controls-top"), want_top, 0.18);
        let bottom_ctl = ctx.animate_bool_with_time(Id::unique("controls-bottom"), want_bottom, 0.18);
        let want_controls = want_top || want_bottom;
        self.pointer_over_overlay = false;

        // Window frame: our own title bar replaces the Windows one.
        let want_decorations = !self.settings.app.custom_title_bar;
        if self.decorations_shown != Some(want_decorations) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Decorations(want_decorations));
            self.decorations_shown = Some(want_decorations);
        }
        if self.settings.app.custom_title_bar && self.screen == Screen::Library {
            egui::Panel::top("titlebar")
                .exact_size(TITLE_BAR_H)
                .frame(Frame::NONE)
                .show_separator_line(false)
                .resizable(false)
                .show(ui, |ui| {
                    let rect = ui.max_rect();
                    self.title_bar(ui, &ctx, rect, false);
                });
        }

        let has_selection = match self.doc.as_ref().map(|d| &d.view) {
            Some(DocView::Pdf(v)) => v.selection.is_some() || v.in_visual(),
            Some(DocView::Text(v)) => v.selection.is_some() || v.in_visual(),
            None => false,
        };
        let message_active = self.message.as_ref().is_some_and(|m| m.until > now);
        let want_status = self.settings.app.status_always || want_bottom || self.cmd.is_some() || message_active || has_selection;
        let status_shown = ctx.animate_bool_with_time(Id::unique("status-shown"), want_status, 0.18);
        // The library's status line is keyboard hints, so touch shows it only for messages.
        let show_status = self.screen == Screen::Library && (!touch || self.cmd.is_some() || message_active);
        // In the library the status bar is a solid strip; while reading it floats over the page.
        if show_status && !reading {
            egui::Panel::bottom("status")
                .exact_size(28.0)
                .frame(Frame::NONE.fill(theme::BG))
                .show_separator_line(false)
                .resizable(false)
                .show(ui, |ui| self.status_bar(ui, 0.0, false));
        }

        if let Some(t) = self.pointer_blocked_at {
            let (pressed, down) = ctx.input(|i| (i.pointer.primary_pressed(), i.pointer.primary_down()));
            if now - t > 0.1 && (pressed || !down) {
                self.pointer_blocked_at = None;
            }
        }
        let pointer_ok = self.pointer_blocked_at.is_none();
        if let Some(doc) = &mut self.doc {
            match &mut doc.view {
                DocView::Pdf(v) => v.input_enabled = pointer_ok,
                DocView::Text(v) => v.input_enabled = pointer_ok,
            }
        }

        egui::CentralPanel::no_frame().frame(Frame::NONE.fill(theme::BG)).show(ui, |ui| match self.screen {
            Screen::Library => self.library_ui(ui),
            Screen::Reader => {
                let settings = self.settings.clone();
                let has_italic = self.fonts.has_italic;
                let bold_axis = self.fonts.bold_axis;
                let mut toggle = false;
                let mut font_delta = 0.0;
                let mut search: Option<String> = None;
                match self.doc.as_mut().map(|d| &mut d.view) {
                    Some(DocView::Pdf(v)) => {
                        if let Some(service) = &self.pdf {
                            let ev = v.ui(ui, service, &settings);
                            toggle = ev.toggle_controls;
                            search = ev.search;
                        }
                    }
                    Some(DocView::Text(v)) => {
                        let ev = v.ui(ui, &settings, has_italic, bold_axis);
                        toggle = ev.toggle_controls;
                        font_delta = ev.font_delta;
                        search = ev.search;
                    }
                    None => self.screen = Screen::Library,
                }
                if let Some(q) = search {
                    self.run_command(&ctx, CmdKind::SearchForward, &q);
                }
                if toggle {
                    if self.contents_open || self.settings_open {
                        self.contents_open = false;
                        self.settings_open = false;
                    } else {
                        self.controls_pinned = !(want_controls || self.controls_pinned);
                        if !self.controls_pinned {
                            self.controls_until = 0.0;
                        }
                    }
                }
                if font_delta != 0.0 {
                    self.settings.text.size = (self.settings.text.size + font_delta).clamp(10.0, 48.0);
                }
            }
        });

        if status_shown > 0.01 && reading {
            // Status line over the page on a dark fade (mirrors the top).
            let screen = ctx.content_rect();
            let status_h = if crate::input::touch_mode(&ctx) { STATUS_TOUCH_H } else { STATUS_H };
            let h = status_h + 28.0;
            let area = Rect::from_min_max(pos2(screen.left(), screen.bottom() - h), screen.right_bottom());
            egui::Area::new(Id::unique("status-overlay"))
                .order(Order::Foreground)
                .fixed_pos(area.min)
                .constrain(false)
                .show(&ctx, |ui| {
                    ui.allocate_rect(area, Sense::hover());
                    ui.set_opacity(status_shown);
                    let band = Rect::from_min_max(pos2(area.left(), area.bottom() - status_h), area.max);
                    vertical_fade(ui.painter(), area, Color32::TRANSPARENT, FADE_DARK);
                    ui.scope_builder(egui::UiBuilder::new().max_rect(band).layout(Layout::left_to_right(Align::Center)), |ui| {
                        self.status_bar(ui, bottom_ctl, true);
                    });
                });
        }

        if reading && top_ctl > 0.01 {
            if self.settings.app.custom_title_bar {
                let w = ctx.content_rect().width();
                egui::Area::new(Id::unique("titlebar-overlay"))
                    .order(Order::Foreground)
                    .fixed_pos(pos2(0.0, 0.0))
                    .constrain(false)
                    .show(&ctx, |ui| {
                        ui.set_opacity(top_ctl);
                        let rect = Rect::from_min_size(pos2(0.0, 0.0), vec2(w, ISLAND_H + 16.0));
                        ui.allocate_rect(rect, Sense::hover());
                        self.title_bar(ui, &ctx, rect, true);
                    });
            } else {
                self.toolbar(&ctx, top_ctl);
            }
        }
        if reading && self.contents_open {
            self.contents(&ctx);
        }
        if self.settings_open {
            self.settings_sheet(&ctx);
        }
        #[cfg(target_os = "android")]
        self.book_choices_ui(&ctx);
        if self.help_open {
            self.help(&ctx);
        }
        // Hide the mouse cursor while reading with the controls hidden.
        if reading && top_ctl == 0.0 && bottom_ctl == 0.0 && !moved {
            ctx.set_cursor_icon(egui::CursorIcon::None);
        }

        if self.update.is_some() {
            self.update_notice(&ctx, now, if reading { STATUS_H + 16.0 } else { 28.0 + 16.0 });
        }

        if self.settings.app.custom_title_bar {
            self.resize_edges(&ctx);
        }
        // Android shows the on-screen keyboard only when asked: while a text field has focus.
        #[cfg(target_os = "android")]
        {
            let typing = ctx.egui_wants_keyboard_input();
            if typing != self.soft_keyboard {
                crate::android::soft_keyboard(typing);
                self.soft_keyboard = typing;
            }
        }
        self.persist(&ctx);
    }
}

// ----- small widgets & helpers ------------------------------------------

fn vertical_fade(painter: &egui::Painter, rect: Rect, top: Color32, bottom: Color32) {
    let mut mesh = egui::Mesh::default();
    mesh.colored_vertex(rect.left_top(), top);
    mesh.colored_vertex(rect.right_top(), top);
    mesh.colored_vertex(rect.right_bottom(), bottom);
    mesh.colored_vertex(rect.left_bottom(), bottom);
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(0, 2, 3);
    painter.add(mesh);
}

fn overlay_frame(radius: u8) -> Frame {
    Frame::NONE
        .fill(Color32::from_rgb(0x1F, 0x1F, 0x1F))
        .stroke(Stroke::new(1.0, theme::HAIRLINE))
        .corner_radius(CornerRadius::same(radius))
        .shadow(Shadow { offset: [0, 10], blur: 30, spread: 0, color: Color32::from_black_alpha(130) })
}

fn pill_button(ui: &mut egui::Ui, text: &str, primary: bool) -> egui::Response {
    let (fill, hover, color) = if primary {
        (theme::TEXT, Color32::from_rgb(0xF6, 0xF5, 0xF3), theme::BG)
    } else {
        (theme::RAISED, theme::ACTIVE, theme::TEXT)
    };
    let height = if crate::input::touch_mode(ui.ctx()) { 46.0 } else { 38.0 };
    filled_pill(ui, text, fonts::ui_strong(), height, [fill, hover], color, theme::BG)
}

/// A clickable pill painted with [`paint::rounded_rect`] (smooth edges for
/// light fills on the dark UI). `fills` = [normal, hovered]; `bg` is the
/// colour behind the pill.
fn filled_pill(ui: &mut egui::Ui, text: &str, family: egui::FontFamily, height: f32, fills: [Color32; 2], color: Color32, bg: Color32) -> egui::Response {
    let size = ui.style().text_styles.get(&egui::TextStyle::Button).map_or(14.0, |f| f.size);
    let galley = ui.painter().layout_no_wrap(text.to_owned(), egui::FontId::new(size, family), color);
    let pad = ui.spacing().button_padding;
    let desired = vec2(galley.size().x + 2.0 * pad.x, height.max(galley.size().y + 2.0 * pad.y));
    let (rect, response) = ui.allocate_exact_size(desired, Sense::click());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), text));
    if ui.is_rect_visible(rect) {
        let mut fill = if response.hovered() || response.has_focus() { fills[1] } else { fills[0] };
        if response.is_pointer_button_down_on() {
            fill = fills[0].gamma_multiply(0.92);
        }
        crate::paint::rounded_rect(ui.painter(), rect, rect.height() / 2.0, fill, bg);
        let pos = rect.center() - galley.size() / 2.0;
        ui.painter().galley(pos, galley, color);
    }
    response
}

fn small_text_button(ui: &mut egui::Ui, text: &str, size: f32, tip: &str) -> egui::Response {
    let min = if crate::input::touch_mode(ui.ctx()) { vec2(40.0, 44.0) } else { vec2(30.0, 34.0) };
    ui.add(egui::Button::new(RichText::new(text).size(size).family(fonts::family(false, false))).frame(false).min_size(min))
        .on_hover_text(tip)
}

/// Filter chip in the settings sheet (drawn on `theme::SURFACE`).
fn chip(ui: &mut egui::Ui, text: &str, on: bool) -> egui::Response {
    if on {
        let fill = theme::TEXT;
        return filled_pill(ui, text, egui::FontFamily::Proportional, 30.0, [fill, fill], theme::BG, theme::SURFACE);
    }
    ui.add(
        egui::Button::new(RichText::new(text).color(theme::TEXT))
            .fill(Color32::TRANSPARENT)
            .stroke(Stroke::new(1.0, Color32::from_gray(0x3A)))
            .corner_radius(CornerRadius::same(15))
            .min_size(vec2(0.0, 30.0)),
    )
}

fn segmented(ui: &mut egui::Ui, id: &str, value: &mut f32, options: &[(&str, f32)]) {
    let width = ui.available_width();
    Frame::NONE.fill(theme::RAISED).corner_radius(CornerRadius::same(8)).inner_margin(Margin::same(3)).show(ui, |ui| {
        ui.push_id(id, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                let w = (width - 6.0 - 4.0 * (options.len() as f32 - 1.0)) / options.len() as f32;
                for (label, v) in options {
                    let on = (*value - v).abs() < 0.01;
                    let b = egui::Button::new(RichText::new(*label).color(if on { Color32::WHITE } else { theme::TEXT2 }))
                        .fill(if on { theme::ACTIVE } else { Color32::TRANSPARENT })
                        .stroke(Stroke::NONE)
                        .corner_radius(CornerRadius::same(6))
                        .min_size(vec2(w, 28.0));
                    if ui.add(b).clicked() {
                        *value = *v;
                    }
                }
            });
        });
    });
}

fn turn_choice(ui: &mut egui::Ui, value: &mut PageTurn) {
    Frame::NONE.fill(theme::RAISED).corner_radius(CornerRadius::same(8)).inner_margin(Margin::same(3)).show(ui, |ui| {
        ui.push_id("page-turn", |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                for v in PageTurn::ALL {
                    let on = *value == v;
                    let b = egui::Button::new(RichText::new(v.label()).color(if on { Color32::WHITE } else { theme::TEXT2 }))
                        .fill(if on { theme::ACTIVE } else { Color32::TRANSPARENT })
                        .stroke(Stroke::NONE)
                        .corner_radius(CornerRadius::same(6))
                        .min_size(vec2(72.0, 28.0));
                    if ui.add(b).clicked() {
                        *value = v;
                    }
                }
            });
        });
    });
}

fn layout_choice(ui: &mut egui::Ui, id: &str, value: &mut ViewLayout) {
    Frame::NONE.fill(theme::RAISED).corner_radius(CornerRadius::same(8)).inner_margin(Margin::same(3)).show(ui, |ui| {
        ui.push_id(id, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                for v in [ViewLayout::Scroll, ViewLayout::Pages] {
                    let on = *value == v;
                    let b = egui::Button::new(RichText::new(v.label()).color(if on { Color32::WHITE } else { theme::TEXT2 }))
                        .fill(if on { theme::ACTIVE } else { Color32::TRANSPARENT })
                        .stroke(Stroke::NONE)
                        .corner_radius(CornerRadius::same(6))
                        .min_size(vec2(110.0, 28.0));
                    if ui.add(b).clicked() {
                        *value = v;
                    }
                }
            });
        });
    });
}

fn page_choice(ui: &mut egui::Ui, label: &str, bg: [u8; 3], fg: [u8; 3], on: bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 64.0), Sense::click());
    let (width, border) = if on { (2.0, theme::TEXT) } else { (1.0, Color32::from_gray(0x33)) };
    crate::paint::bordered_rect(ui.painter(), rect, 10.0, width, border, theme::rgb(bg), theme::SURFACE);
    let fg = theme::rgb(fg);
    let c = rect.center();
    ui.painter().text(pos2(c.x - 10.0, c.y), Align2::RIGHT_CENTER, "Aa", egui::FontId::new(22.0, fonts::family(false, false)), fg);
    ui.painter().text(pos2(c.x - 2.0, c.y), Align2::LEFT_CENTER, label, egui::FontId::proportional(14.0), fg);
    resp
}

fn section_label(ui: &mut egui::Ui, text: &str) {
    ui.label(RichText::new(text).size(12.0).family(fonts::ui_strong()).color(theme::TEXT2));
    ui.add_space(6.0);
}

fn help_table(ui: &mut egui::Ui, rows: &[(&str, &str)]) {
    egui::Grid::new(ui.next_auto_id()).num_columns(2).spacing(vec2(16.0, 7.0)).show(ui, |ui| {
        for (k, d) in rows {
            ui.label(RichText::new(*k).color(theme::TEXT).family(fonts::ui_strong()));
            ui.label(RichText::new(*d).color(theme::TEXT2));
            ui.end_row();
        }
    });
}

fn hairline_progress(ui: &egui::Ui, rect: Rect, progress: f32, color: Color32) {
    let y = rect.center().y;
    ui.painter().line_segment([pos2(rect.left(), y), pos2(rect.right(), y)], Stroke::new(2.0, theme::HAIRLINE));
    if progress > 0.0 {
        let x = rect.left() + rect.width() * progress.clamp(0.0, 1.0);
        ui.painter().line_segment([pos2(rect.left(), y), pos2(x, y)], Stroke::new(2.0, color));
    }
}

const COVER_COLORS: [[u8; 3]; 9] = [
    [0x2C, 0x44, 0x59],
    [0x24, 0x40, 0x3E],
    [0x5A, 0x32, 0x29],
    [0x2E, 0x30, 0x34],
    [0x7D, 0x73, 0x5B],
    [0x36, 0x34, 0x50],
    [0x46, 0x55, 0x3A],
    [0x4A, 0x48, 0x44],
    [0x6B, 0x44, 0x34],
];

/// Typographic cover: a muted colour picked from the title, title and author set on it.
fn paint_cover(ui: &egui::Ui, rect: Rect, rec: &BookRecord, tex: Option<&egui::TextureHandle>, selected: bool, hovered: bool) {
    let hash = rec.title.bytes().fold(5381u32, |h, b| h.wrapping_mul(33) ^ b as u32);
    let bg = theme::rgb(COVER_COLORS[hash as usize % COVER_COLORS.len()]);
    let p = ui.painter();
    if selected || hovered {
        // Outline ring with a gap, painted smooth (see `paint`).
        let c = if selected { theme::TEXT } else { Color32::from_gray(0x77) };
        crate::paint::bordered_rect(p, rect.expand(6.0), 8.0, 2.0, c, Color32::TRANSPARENT, theme::BG);
    }
    p.rect_filled(rect.translate(vec2(0.0, 6.0)).expand(2.0), 6.0, Color32::from_black_alpha(70));
    let missing = !rec.path.exists();
    if let Some(tex) = tex {
        // Real cover: fill the slot, cropping the image's longer side.
        let img = tex.resolution_vec2();
        let (ia, ra) = (img.x / img.y.max(1.0), rect.width() / rect.height().max(1.0));
        let uv = if ia > ra {
            let w = ra / ia;
            Rect::from_min_max(pos2((1.0 - w) / 2.0, 0.0), pos2((1.0 + w) / 2.0, 1.0))
        } else {
            let h = ia / ra;
            Rect::from_min_max(pos2(0.0, (1.0 - h) / 2.0), pos2(1.0, (1.0 + h) / 2.0))
        };
        let tint = if missing { Color32::from_gray(110) } else { Color32::WHITE };
        egui::Image::new((tex.id(), img)).uv(uv).tint(tint).corner_radius(4).paint_at(ui, rect);
        return;
    }
    p.rect_filled(rect, 4.0, if missing { bg.gamma_multiply(0.45) } else { bg });
    let fg = Color32::from_rgb(0xEE, 0xEC, 0xE7);
    let pad = rect.width() * 0.09;
    let title_size = (rect.width() * 0.115).clamp(11.0, 22.0);
    let galley = p.layout(rec.title.clone(), egui::FontId::new(title_size, fonts::family(true, false)), fg, rect.width() - 2.0 * pad);
    p.with_clip_rect(rect).galley(rect.min + vec2(pad, pad), galley, fg);
    if let Some(author) = &rec.author {
        let a = p.layout(author.clone(), egui::FontId::proportional((title_size * 0.62).max(10.0)), fg.gamma_multiply(0.8), rect.width() - 2.0 * pad);
        let pos = pos2(rect.left() + pad, rect.bottom() - pad - a.size().y);
        p.with_clip_rect(rect).galley(pos, a, fg);
    }
    let format = p.layout_no_wrap(rec.format.clone(), egui::FontId::proportional(9.5), fg.gamma_multiply(0.6));
    let _ = format;
}

fn fmt_minutes(m: f32) -> String {
    let m = m.round() as u32;
    if m < 1 {
        "under a minute".into()
    } else if m < 60 {
        format!("{m} min")
    } else {
        format!("{} h {} min", m / 60, m % 60)
    }
}

fn file_name(p: &Path) -> String {
    p.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
}

fn stem(p: &Path) -> String {
    p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
}
