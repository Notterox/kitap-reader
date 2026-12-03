<h1 align="center"><img src="assets/icon/kitap.svg" width="64" height="64" alt="" align="middle">&nbsp;Kitap Reader</h1>

<p align="center"><i>A simple and clean reader for ebooks and PDFs.</i></p>

<!-- Page-turn video goes here. -->

## What it does

- Opens EPUB, FB2 and `.fbz`, MOBI and AZW3 (without DRM), PDF, DjVu, HTML and plain text.
- Keyboard navigation: `j`/`k`, `gg`/`G`, `/` to search, marks, a `:` command line.
- Night filters for PDFs and DjVu.
- Page modes for ebooks: continuous scroll, single- and two-page layouts.
- Single executable.

## Download

From the [latest release](../../releases/latest), for 64-bit Windows 10 or 11:

- `kitap-reader-<version>-setup.exe` installs Kitap for your user account (no admin rights), adds it to the Start menu and Explorer's "Open with" menu, and lets you pick the file types it opens on a double-click.
- `kitap-reader.exe` is the same app without an installer: put it anywhere and run it. Pick its file types in Settings › *Library, startup and keys* › *Open these files with Kitap Reader*.

When the app starts it asks GitHub whether a newer version is out and, if so, shows a small notice. **Update** downloads it in the background and **Restart to update** installs it, keeping your settings and reopening your book. Turn the check off in Settings › *Library, startup and keys*.

## Keys

`F1` in the app lists every key. The most used:

| Keys | Action |
|---|---|
| `Space` `Shift+Space`, `j` `k` | next / previous page (or scroll) |
| `Tab` | contents |
| `/` `n` `N` | search, next, previous match |
| `Ctrl+R` | white / dark page |
| `p`, `d` | pages or scrolling, two pages side by side |
| `b`, `o`, `Ctrl+,` | library, open a file, settings |

The full list of keys, commands and mouse actions is in [docs/usage.md](docs/usage.md).

## Build from source

```powershell
cargo build --release
```

Details, tests and developer hooks are in [docs/development.md](docs/development.md).

## Limits

- Windows only for now. The code is mostly portable, but Linux and macOS builds are untested.
- Books with DRM cannot be opened. That covers most books bought from Kindle, Kobo, Google Play or Apple Books, and library loans; Kitap reports the DRM instead of showing scrambled text.
- A book's own fonts, sizes, colours and margins are ignored, so that your settings and the dark page work in every book. Floats, tables and other layout are simplified.

## License

[MIT](LICENSE). The libraries compiled into the exe keep their own licences, mostly MIT and Apache-2.0, with a few under MPL-2.0; egui's built-in fonts are under the SIL Open Font License and the Ubuntu Font Licence.

