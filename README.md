# Kitap Reader

A quiet, fast desktop reader for books and PDFs, written in Rust with
[egui](https://github.com/emilk/egui). Windows first. (*Kitap* is Turkish for "book".)

- **Formats:** PDF (via PDFium), EPUB 2/3, FB2 and `.fb2.zip`/`.fbz`, MOBI/AZW/AZW3 (no DRM), HTML, TXT
  (UTF-8, UTF-16 and legacy encodings such as windows-1251 are detected).
- **Keyboard first, mouse friendly:** zathura/vim keys, and every action is also a visible control.
  At rest you see only the page; move the mouse to the top edge and the controls fade in as a
  floating island, to the bottom edge for the status line and position scrubber (Ctrl+N keeps the
  status line visible).
- **Covers:** the library shows each book's cover: the EPUB cover image, FB2 coverpage, a
  picture the book opens with, or a PDF's first page (thumbnails cached in the config folder).
- **Remembers your place** in every book. Books you open from inside the app go on the
  library shelf; books opened by double-clicking in Explorer are not added unless you enable
  it (your place is remembered either way).
- **Pages or scrolling:** books open in pages by default and PDFs scroll; switch either with `p`.
  On a wide window you get a two-page spread (books narrow their column a little for it;
  PDFs show the cover alone, then 2–3, 4–5, …). Pages turn with a paper-like curl you can also
  drag with the mouse (or a quick slide, or no animation).
- **Your look:** the window is always dark; the page is white or dark (Ctrl+R).
  Books: any installed font, size, line spacing, column width, justification.
  PDFs: per page-colour filters (recolor with your own ink/paper colours, invert keeping image
  colours, invert, sepia, grayscale) plus brightness and contrast.

## Build

```powershell
powershell -ExecutionPolicy Bypass -File scripts\fetch-pdfium.ps1   # downloads pdfium.dll into vendor\pdfium
cargo run --release -- "C:\path\to\book.epub"
```

The result is a single self-contained `target\release\kitap-reader.exe`: nothing else to ship.
- `build.rs` builds `vendor/pdfium/pdfium.dll` into the exe; on first use it is written once to
  `%LOCALAPPDATA%\Kitap Reader\cache` and loaded from there. A `pdfium.dll` placed next to the
  exe takes precedence (to try a newer PDFium). Built without the DLL, everything but PDF works.
- `.cargo/config.toml` links the C runtime statically, so the Visual C++ Redistributable is not
  needed. The exe relies only on DLLs that ship with Windows 10 and later.

The app icon lives in `assets/icon/kitap.svg`. `python scripts/make_icon.py` (needs `resvg` and
Pillow) renders it into `kitap.ico`, which `build.rs` embeds in the .exe for Explorer and the
taskbar, and `kitap-256.png`, the window icon.

## Keys

| Keys | Action |
|---|---|
| `j` `k` `↓` `↑` | scroll (smooth; counts work: `5j`) |
| `Space` `Shift+Space`, `J` `K`, `Ctrl+F` `Ctrl+B` | next / previous page |
| `Ctrl+D` `Ctrl+U` | half page down / up |
| `gg` `G`, `42G` `:42` | start, end, page 42 (PDF) or 42 % (books) |
| `]]` `[[` | next / previous chapter |
| `Tab` | contents |
| `/` `?` `n` `N` | search forward / backward, next, previous |
| `ma` `'a` `''` | set mark *a*, jump to it, jump back |
| drag, double/triple-click, `Ctrl+C` `y` | select text (word, paragraph or PDF line), copy it |
| `v` / `V`, then `h j k l w b 0 $ { } o`, `y` | visual mode: select with the keyboard (`V` starts with the whole paragraph / line), `y` copies |
| `+` `-` `Ctrl+wheel` | zoom (PDF) or text size (books) |
| `s` `a` `h` `l` | fit width, fit page, scroll sideways (PDF) |
| `Ctrl+R` | white / dark page |
| `p`, `d` | pages or scrolling, two pages side by side |
| `o` `Ctrl+O`, `b`, `Ctrl+,` | open a file, library, settings |
| `Ctrl+N`, `F11`, `F1` | always show status line, full screen, key help |
| `q` | quit |

Commands (`:`): `open [path]`, `set fontsize 20`, `set font Georgia`, `set width 70`,
`set spacing 1.8`, `set layout pages|scroll`, `set twopages` / `notwopages`, `set turn curl|slide|none`, `set justify` / `nojustify`, `set pdf-filter recolor|keep-colors|invert|sepia|grayscale|off`,
`set zoom width|page|150`, `dark`, `white`, `toc`, `library`, `settings`, `register`, `help`, `q`.

In page mode `j`/`k`, arrows, Space and the wheel (one notch, one page) turn pages.
Ctrl+wheel changes the text size by about one point per notch.
Selecting: drag over text in books and PDFs; double-click selects a word, triple-click a
paragraph (a line in PDFs); right-click the selection to copy or search for it. In PDFs a drag
that starts off the text, or with the middle button, pans instead.
Mouse: wheel scrolls, Ctrl+wheel zooms, drag pans PDFs, click the left/right edge of the page
to turn pages and the centre to keep the controls visible. The scrubber in the status bar
jumps anywhere in the book.

Page turns (paged layout) curl like paper by default (`set turn curl|slide|none`, or
Reading settings › Layout › Turn). With the curl, grab a page by its outer edge and drag it
over: the corner follows the mouse; let go past a third of the way (or flick) to turn, or
earlier to let it fall back. The right page's edge turns forward, the left edge turns back,
and the corner lifts a little when the mouse comes near it. Quick turns (holding a key, fast
clicks) send several leaves flying at once and speed them up; turning back while a leaf is still
in the air sends that same leaf back.

## Explorer integration

Settings › *Library, startup and keys* › **Add to Explorer's “Open with” menu** (or `:register`)
registers the reader for the supported extensions under `HKEY_CURRENT_USER` (no admin rights).
Windows then lets you pick it as the default app in *Settings › Apps › Default apps*.

## Where things are stored

`%APPDATA%\Kitap Reader\config\`: `settings.toml`, `library.json`, `window.json` (window size,
position and maximized state) and `covers\` (library thumbnails). Data from before the rename
(`%APPDATA%\BookReader`) is moved over on the first start, and an existing “Open with”
registration is switched to the new name.

The app always starts on the library; a book opens straight away only when it was passed to the
app (double-clicked in Explorer, “Open with”, or given on the command line).
Set `KITAP_CONFIG_DIR` to use another folder (handy for testing).

## Development

`cargo test` runs the parser, key-handling, filter and layout tests.
`KITAP_SCRIPT=":o C:\book.epub;pin;Tab"` runs keys/commands after start-up and
`KITAP_SCREENSHOT=out.png` saves a screenshot and quits.

Design notes live in `PRODUCT.md` and `.impeccable/`.
