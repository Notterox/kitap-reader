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
- `KITAP_SCRIPT=":o C:\book.epub;pin;Tab"` runs keys and commands after start-up.
- `KITAP_SCREENSHOT=out.png` saves a screenshot and quits.
- `KITAP_CURL_AT=0.4` freezes page turns at that point of their animation, and
  `KITAP_CURL_DRAG=0.3,0.7` holds the turning corner at that spot (fractions of the page),
  for screenshots of the page curl.

Design notes live in `PRODUCT.md` and `.impeccable/`.
