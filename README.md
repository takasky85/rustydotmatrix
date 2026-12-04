# RetroImpact (RustyDotMatrix)

Turns raw 1980s dot-matrix printer data into pages that look printed on the real thing, and exports them as PDF, TIFF
or PNG. Rust + [egui](https://github.com/emilk/egui) (eframe), with the dots drawn on the GPU by **wgpu**.

This is the main version of RetroImpact; it grew out of the Python one.

## Download

Windows builds are on the [releases page](https://github.com/takasky85/rustydotmatrix/releases). Unzip and run
`rustydotmatrix.exe`.

## What it does

**Printers:** Epson FX / MX / RX (9-pin ESC/P), Epson LQ (24-pin), IBM Proprinter / Graphics Printer, Star,
Apple ImageWriter, Okidata Okimate (colour), Commodore MPS. The printer is detected automatically, can be chosen per
tab, and **Try next printer** (F8) walks through the other likely ones.

**Viewing**

* Tabs: open several files at once (dialog, drag and drop, or paths on the command line)
* An open window laid out like a file browser: a tree of folders and drives on the left (drives plugged in while it is
  open appear by themselves), a thumbnail view showing the first page of each file or a details list with a preview,
  maximize, and delete (to the Recycle Bin where the drive has one). It lists only files that look like printer data:
  every `.prn` and `.spool`, and others (`.bin`, `.txt`, `.out`, `.raw`, ...) whose contents show it. "Files of type"
  narrows this to `.prn` or widens it to everything. The plain system dialog is one button away
* Recent files, built-in samples, and the last session reopened on start (can be turned off)
* One page or two side by side, continuous scrolling, banner layout (all pages in one row)
* Fit width, fit page, any zoom level, hand tool, zoom-box tool, view rotation
* Interface text and buttons from 80% to 175% (View > Interface size), without changing the size of the pages
* Page thumbnails with an organiser: select, delete, hide and restore pages; blank and garbled pages can be folded away
* Copy a page to the clipboard as an image, reload a file, save the raw printer data
* Opened a junk job? **Delete this file** (toolbar, File menu or Ctrl+Del) asks, deletes it and closes its tab

**The look:** presets, dot size and density, pin shape, ribbon colour, saturation and wear, custom colour-ribbon inks,
head misalignment, jitter, paper impact, paper type and ageing, tractor holes, random seed.

**Export:** PDF, TIFF or PNG of all pages, the current page or a range (`1-3,5`); colour, greyscale or 1-bit;
resolution, JPEG quality or lossless, CCITT Group 4 for 1-bit TIFF, one file per page.

## Print-head playback

**View > Print-head playback** (F9) prints the document in front of you again, from the page you are on to the end:
the carriage sweeps, the head strikes each dot at its moment and the paper feeds, at the printer's real speed or at 2x,
5x, 10x, 25x, 50x or 100x. Follow the head close up, or watch the whole page. The noise is synthesised from the same dot
columns (Windows only for now). Speeds are round figures from the printers' draft speeds.

## Virtual printer

**File > Virtual printer** (Ctrl+Shift+P) lets an emulator or an old computer print straight into the program. Each
job opens in its own tab.

| Input | Use |
| --- | --- |
| TCP port (9100 by default) | raw / JetDirect printing. Only this computer, unless you allow the network |
| Named pipe (Windows) | `\\.\pipe\RetroImpact`, for example for 86Box |
| Watched folder | new files that appear in it are printed |

A job ends when the sender disconnects or goes quiet for a few seconds. A copy of every job is kept in
`RetroImpact Jobs` in your home folder (optional), and existing files are never overwritten.

For 86Box: set the LPT port device to **Named Pipe**, mode Auto, the pipe path above, and cable type **Raw SPP with
handshaking**. Either program can be started first.

Over TCP and the named pipe the virtual printer also answers: the ImageWriter "who are you?" question (`ESC ?`) gets
the identity `IW10C` (changeable), which the Macintosh driver waits for before it prints. It can also send XON when a
sender connects.

## Controls

| Action | Keys |
| --- | --- |
| Open / close tab / quit | Ctrl+O / Ctrl+W / Ctrl+Q |
| Export PDF / TIFF | Ctrl+E / Ctrl+T |
| Virtual printer | Ctrl+Shift+P |
| Print-head playback | F9 (Space pauses, arrows skip, Esc closes) |
| Zoom in / out | Ctrl+= / Ctrl+- (or Ctrl + mouse wheel) |
| Fit width / fit page / 100% | Ctrl+9 / Ctrl+8 / Ctrl+0 |
| Hand tool / zoom-box tool | H / Z |
| Rotate view / reset | Ctrl+] and Ctrl+[ / Ctrl+Backspace |
| Next / previous page | PgDn / PgUp |
| Next / previous tab | Ctrl+Tab / Ctrl+Shift+Tab |
| Thumbnails | F4 |
| Reload / try next printer | F5 / F8 |
| Delete selected pages | Del |
| Copy page image / re-roll random dots | Ctrl+C / Ctrl+R |

## Build

```
cargo run --release
```

On Windows you need Rust with the MSVC toolchain (Visual Studio Build Tools, C++ workload). On Debian/Ubuntu you may
need:

```
sudo apt-get install pkg-config libgtk-3-dev libxkbcommon-dev libwayland-dev libx11-dev libxcb1-dev libvulkan1
```

`cargo test --release` runs the tests, including output parity with the Python version (`tests/golden`).
`ri-render` is a small headless renderer that CI uses to test the GPU path.

GitHub Actions builds the Windows binaries on pushes to `main` and on pull requests; download them from the workflow
run's **Artifacts**.

The program icon, `assets/app.ico`, is generated from the same drawing as the toolbar's printer icon:

```
cargo test --bin rustydotmatrix write_app_ico -- --ignored
```

## Not here yet

Saving the playback as a video, the per-printer preview tab of the Python version, and dragging tabs into a different order.

## Credits

The bundled Liberation and DejaVu fonts are used to draw near-letter-quality characters onto the dot grid; their
licences are in `assets/fonts/FONT-LICENSES.txt`. The 5x7 draft font is original to this project.
