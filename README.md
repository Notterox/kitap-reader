<h1 align="center"><img src="assets/icon/kitap.svg" width="64" height="64" alt="" align="absmiddle">&nbsp;Kitap Reader</h1>

<p align="center"><i>A simple and clean reader for ebooks and PDFs.</i></p>

<p align="center"><img src="docs/media/page-turn.webp" width="840" alt="Pages of Robert Sheckley's Ask a Foolish Question curling over in a two-page spread; one turn carries the white page over into the dark page and the last one back"></p>

## What it does

- Opens EPUB, FB2 and `.fbz`, MOBI and AZW3 (without DRM), PDF, DjVu, HTML and plain text.
- Keyboard navigation: `j`/`k`, `gg`/`G`, `/` to search, marks, a `:` command line.
- Night filters for PDFs and DjVu.
- Page modes for ebooks: continuous scroll, single- and two-page layouts.
- Single executable.

## Download

From the [latest release](../../releases/latest). Currently builds for 64-bit Windows only, checked on Windows 11.
For future versions, app will check for updates and will ask to download and install newer version.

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

