# Using Kitap Reader

DjVu scans are shown the same way as PDFs, so wherever this page says PDF, it means DjVu too.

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
`set spacing 1.8`, `set layout pages|scroll`, `set twopages` / `notwopages`,
`set turn curl|slide|none`, `set wheel 3` (mouse wheel scroll speed), `set justify` / `nojustify`,
`set pdf-filter recolor|keep-colors|invert|sepia|grayscale|off`, `set zoom width|page|150`,
`dark`, `white`, `toc`, `library`, `settings`, `register`, `help`, `q`.

## Mouse

In page mode `j`/`k`, arrows, Space and the wheel (one notch, one page) turn pages. A PDF page
taller than the window scrolls first; the next notch at its bottom (or top) turns the page.
In scroll layout the wheel moves about 150 points per notch; *Mouse wheel scroll speed* in
Settings › *Library, startup and keys* (or `:set wheel 2`) changes that.
Ctrl+wheel changes the text size by about one point per notch.

Selecting: drag over text in books and PDFs; double-click selects a word, triple-click a
paragraph (a line in PDFs); right-click the selection to copy or search for it. In PDFs a drag
that starts off the text, or with the middle button, pans instead.

Wheel scrolls, Ctrl+wheel zooms, drag pans PDFs, click the left/right edge of the page to turn
pages and the centre to keep the controls visible. The scrubber in the status bar jumps anywhere
in the book.

## Page turns

Page turns (paged layout) curl like paper by default (`set turn curl|slide|none`, or
Reading settings › Layout › Turn). With the curl, grab a page by its outer edge and drag it
over: the corner follows the mouse; let go past a third of the way (or flick) to turn, or
earlier to let it fall back. The right page's edge turns forward, the left edge turns back,
and the corner lifts a little when the mouse comes near it. Quick turns (holding a key, fast
clicks) send several leaves flying at once and speed them up; turning back while a leaf is still
in the air sends that same leaf back.

## Explorer integration

Settings › *Library, startup and keys* › **Open these files with Kitap Reader** has a box for each
file type (EPUB, FB2, MOBI and AZW, DjVu, PDF, plain text). Ticking one makes Kitap open those files
on a double-click and adds it to Explorer's "Open with" menu and to Windows' Default apps. All of
it is stored under `HKEY_CURRENT_USER`, so no admin rights are needed; `:register` adds only the
"Open with" entries.

Windows does not let an app take over a file type you already picked an app for (PDFs often open in
Edge, for example). The settings show which app opens each type; for those, **Windows default
apps…** opens Kitap's page in Windows Settings, where you choose it yourself. **Remove from
Windows** takes Kitap out of "Open with", Default apps and every file type it claimed.

## Updates

When the app starts it asks GitHub for the latest release of Kitap Reader. If it is newer than the
one you run, a notice appears in the bottom-right corner; it fades out after a few seconds, or
click × to close it. The request carries only the app's name and version. Turn it off with
Settings › *Library, startup and keys* › **Check for updates when the app starts**.

**Update** downloads the new version in the background (× hides the notice, the download goes on)
and checks it against the release's `SHA256SUMS.txt`. **Restart to update** then installs it:

- Installed with the setup: the new setup runs on its own, showing only a progress bar, with the
  choices you made when installing (folder, file types). Kitap opens again when it's done.
- Run as a bare `kitap-reader.exe`: the new exe is downloaded next to it and the two are swapped
  (the old one is kept as `kitap-reader.exe.old` until the next start).
- Elsewhere (a folder Kitap can't write to): the notice links to the download page instead.

Your settings and library stay as they are, and the book you had open is reopened.

## Where things are stored

`%APPDATA%\Kitap Reader\config\`: `settings.toml`, `library.json`, `window.json` (window size,
position and maximized state) and `covers\` (library thumbnails). Data from before the rename
(`%APPDATA%\BookReader`) is moved over on the first start, and an existing "Open with"
registration is switched to the new name.

The app always starts on the library; a book opens straight away only when it was passed to the
app (double-clicked in Explorer, "Open with", or given on the command line).
