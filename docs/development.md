# Building and development

Kitap Reader is written in Rust with [egui](https://github.com/emilk/egui). PDFs are rendered by
[hayro](https://github.com/LaurenzV/hayro) and DjVu scans by
[djvu-rs](https://github.com/matyushkin/djvu-rs), both written in Rust; EPUB, FB2, MOBI, HTML and
TXT are parsed by the app itself.

## Build

```powershell
cargo build --release
```

The result is a single self-contained `target\release\kitap-reader.exe`:

- Everything, the PDF and DjVu renderers included, is compiled into the exe. Nothing is downloaded or
  unpacked at run time.
- `.cargo/config.toml` links the C runtime statically, so the Visual C++ Redistributable is not
  needed. The exe relies only on DLLs that ship with Windows 10 and later.

## App icon

The icon lives in `assets/icon/kitap.svg`. `python scripts/make_icon.py` (needs `resvg` and
Pillow) renders it into `kitap.ico`, which `build.rs` embeds in the .exe for Explorer and the
taskbar, and `kitap-256.png`, the window icon.

## Tests and dev hooks

`cargo test` runs the parser, key-handling, filter, layout and page-curl tests.
`KITAP_TEST_PDF=<file.pdf> cargo test outline_from_real_pdf -- --nocapture` also prints the outline
hayro reads from a real PDF, and `KITAP_TEST_EPUB="a.epub;b.epub" cargo test epub_css_report -- --nocapture`
shows what each book's CSS styled (italics, small caps, centred and right-aligned blocks), with
the load time. `KITAP_TEST_DJVU="a.djvu;b.djvu" cargo test --release djvu_report -- --nocapture` prints a
DjVu file's pages, outline, text and render times (add `KITAP_TEST_DJVU_OUT=<folder>` to save a
page with its text boxes outlined in red).

- `KITAP_CONFIG_DIR=<folder>` uses another config folder instead of `%APPDATA%\Kitap Reader`.
- `KITAP_SCRIPT=":o C:\book.epub;pin;Tab"` runs keys and commands after start-up
  (`pin` keeps the controls shown, `advanced` opens the "Library, startup and keys" settings).
- `KITAP_SCREENSHOT=out.png` saves a screenshot and quits.
- `KITAP_FAKE_UPDATE=0.9.0` shows the update notice for that version without asking GitHub
  (scripted runs with `KITAP_SCRIPT` skip the real check). `KITAP_TEST_UPDATE=owner/repo cargo test
  live_update_check -- --nocapture` asks GitHub for a repository's latest release.
- `KITAP_FAKE_VERSION=0.1.0` makes the app think it is that version, so it offers the latest real
  release; with `KITAP_AUTO_UPDATE=1` it also clicks Update and Restart to update by itself.
  Try it on a copy of the exe in a scratch folder: a portable copy replaces itself.
  `KITAP_TEST_DOWNLOAD=v0.1.2 cargo test --release live_download -- --nocapture` downloads and
  checks a release's setup and exe; `KITAP_TEST_INSTALLED=<install folder> cargo test
  installed_copy_is_recognised` checks that an installed copy would update through the setup.
- `KITAP_CURL_AT=0.4` freezes page turns at that point of their animation, and
  `KITAP_CURL_DRAG=0.3,0.7` holds the turning corner at that spot (fractions of the page),
  for screenshots of the page curl.


## Releasing

1. Set `version` in `Cargo.toml` and commit.
2. Tag and push: `git tag v0.2.0` and `git push origin v0.2.0`. The tag must match the version.
3. `.github/workflows/release.yml` tests, builds `kitap-reader.exe`, builds the installer from
   `installer/kitap-reader.iss` with Inno Setup, and publishes a GitHub release with the
   installer, the bare exe and `SHA256SUMS.txt`. Running the workflow by hand builds the same files
   as a run artifact without a release.

The installer installs per user by default and runs `kitap-reader.exe --register
--default=epub,fb2,...` for the file types ticked on its Tasks page (EPUB, FB2, MOBI and DjVu are
ticked by default, PDF and plain text are not); the uninstaller runs `--unregister`. The app then
exits without opening a window. `src/assoc.rs` holds the file types and the registry code. The update check in the app
reads the latest release from `Notterox/kitap-reader` (`REPO` in `src/update.rs`). Neither the exe
nor the installer is code-signed, so Windows SmartScreen warns on first run.
