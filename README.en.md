# MWDC — My Work Disk Control

![Platform](https://img.shields.io/badge/platform-Windows%2010%20%2F%2011%20x64-0078D6)
![License](https://img.shields.io/badge/license-free%20to%20use-2ea043)
![Size](https://img.shields.io/badge/single%20exe-22%20MB-6e7681)
![Offline](https://img.shields.io/badge/offline-no%20telemetry-8250df)
![Stack](https://img.shields.io/badge/Rust%20%2B%20GPUI-native%20UI-dea584?logo=rust&logoColor=white)

**A local file indexer and organizer for Windows.** Build an index of the whole machine once, then find
files by **name**, by **time**, or by **a sentence inside the document**.

- Search file names *and* the text inside **Word / Excel / PowerPoint / PDF / scanned documents**
  (scans and screenshots go through offline OCR)
- Remember "the one I edited last week" but not its name? Files are grouped by
  今天 / 昨天 / 本周内 / 本月内 / 更早 (today / yesterday / this week / this month / older), newest first
- Dozens of `v1` `v2` "- copy" copies lying around? They are grouped by content hash, so you can see
  which ones are byte-identical duplicates and which are real revisions
- Files that WeChat / QQ / Thunder bury in randomly-named receive folders can be mounted as a
  "software source" and searched like everything else

Written in Rust with GPUI 0.3 for a fully self-drawn interface: no WebView, no web frontend,
no .NET / VC++ runtime / WebView2 required. The release artifact is a single `.exe`.

**Free to use: unlimited machines, no license key, no account. The program never connects to the
network, never uploads anything, and has no telemetry.**

[中文](README.md) · English

## Download

| File | What it is | Who it's for |
| --- | --- | --- |
| **[MWDC-Setup.exe](https://github.com/Tommy19860624/mwdc/releases/latest/download/MWDC-Setup.exe)** | Installer, about 8 MB | **Recommended.** Start-menu / desktop shortcuts, proper uninstall entry in Settings → Apps |
| [MWDC.exe](https://github.com/Tommy19860624/mwdc/releases/latest/download/MWDC.exe) | Portable single exe, about 22 MB | No install. Copy anywhere or onto a USB stick and run |

> Both links keep the same file name and **always point at the latest release**.
> Older versions and per-version notes are on the [Releases](https://github.com/Tommy19860624/mwdc/releases) page.

Neither file needs .NET, the VC++ runtime, or WebView2 — just double-click.

The installer places the app in `%LOCALAPPDATA%\Programs\MWDC` (per-user, **no UAC prompt**),
creates shortcuts, and registers an uninstall entry under `HKCU`. Silent install: `/VERYSILENT`,
uninstall: `unins000.exe`, silent uninstall: `unins000.exe /VERYSILENT`.

**SmartScreen will warn once on first run** (no code-signing certificate): click *More info* →
*Run anyway*. It won't ask again.

## Screenshots

Both use demo files — real work folders would contain confidential material, so they are not published.

<img src="assets/help/help-overview.png" width="880" alt="Content area: files grouped by today / yesterday / this week, each card with a type icon, size and modified time">

<img src="assets/help/help-paths.png" width="880" alt="Left: scanned roots and folder tree. Right: files in the current folder.">

## How it compares

| What you are looking for | Name-only search tools | Windows built-in search | MWDC |
| --- | --- | --- | --- |
| A few characters of a file name | ✅ fast | ⚠️ slow, misses a lot | ✅ whole index, milliseconds |
| A sentence written *inside* a docx / xlsx / pptx / pdf | ❌ | ⚠️ partial | ✅ full-text index + snippet |
| Text inside scans and screenshots | ❌ | ❌ | ✅ offline OCR (opt-in) |
| "That file I edited last week", name forgotten | ❌ | ⚠️ | ✅ grouped by date |
| Six copies of the same file — which are real duplicates | ❌ | ❌ | ✅ grouped by content hash |
| Where WeChat / QQ saved the file someone sent you | ❌ | ❌ | ✅ mount as a source, then search |

**Good fit for**: people whose files are scattered across dozens of folders and who keep asking
"where is that file from six months ago"; mixed document types (Office + PDF + scans);
machines on an intranet or in restricted environments where nothing may leave the box.

**Not a fit for**: macOS / Linux users (Windows only); anyone wanting cloud sync or cross-device
search; people looking for a note-taking knowledge base — MWDC only manages files actually on disk.

## How search works

There is exactly one entry point: **the search box in the title bar**.

1. Press `Ctrl+F1` anywhere (even while MWDC sits in the tray). The window comes forward and the
   caret is already in the search box.
2. Type a few characters, then press `Enter`, or click **文件搜索 (Files)** / **全文搜索 (Full text)**
   to pick which column you want to see first.
3. The result page is **two columns**: left = name hits (file name + containing folder),
   right = content hits (file name + the matching snippet, keyword highlighted). Both fill at once,
   each scrolls independently.
4. Click a row to open the file. The result page stays open so you can open several in a row.
   The ⓘ button at the end of a content hit opens the **hit context**: the matching paragraph
   with three paragraphs before and after, straight from the index, plus "reveal in Explorer"
   and "open file".

Typing never hijacks the page you are on — only `Enter` or one of the two buttons switches to results.

## What can be full-text indexed

| Category | Extensions |
| --- | --- |
| Plain text | `txt` `md` `csv` `log` `json` `xml` `htm` `html` `yml` `yaml` `ini` `sql` |
| Office Open XML | `docx` `xlsx` `pptx` (paragraphs, table cells, slide text) |
| PDF | `pdf` — text and scanned PDFs via the built-in Windows renderer + OCR, up to 20 pages per file |
| Images (opt-in) | `jpg` `png` `bmp` `gif` `webp` `tif` — Settings → System & Performance → image OCR |

Legacy binary Office formats (`.doc` / `.xls` / `.ppt`), `rtf` and `wps` are **not** extracted —
name-only search for those. Each document contributes at most its first 60,000 characters.

## Privacy

- The index is a local SQLite file. No network access, no uploads, no telemetry.
- It reads names, sizes, timestamps, and (if full-text is enabled) the first 60k characters of documents
  in the folders **you** add. It does not open browsers' data or chat history.
- Delete the index and every file on disk is still there — MWDC never moves, renames or deletes
  anything on disk by itself.

## Keyboard

| Key | Action | Scope |
| --- | --- | --- |
| `Ctrl+F1` | Bring MWDC forward and focus the search box | Global (works from the tray) |
| `Ctrl+F` | Focus the search box | In app |
| `F5` | Rescan current scope | In app |
| `Ctrl+,` | Open settings | In app |
| `Space` | Preview selected file(s) | File list |
| `↑` `↓` | Move selection in the two result columns | Result page |
| `Enter` | Open selection / submit search | Search box / list |

## Limitations

- Windows 10 / 11 x64 only. The UI layer depends on GPUI 0.3 and DirectX, so it is not cross-platform.
- The index does not follow files across folders: moves and renames are corrected on the next scan
  (in-place changes are caught by the file system watcher).
- Full-text extraction covers the formats listed above only; scanned-document accuracy depends on
  image quality.
- Image OCR is off by default because it is CPU-intensive.
- Newly added extensions only take effect for the next scan.

## Build from source

```powershell
# Rust 1.85+ and the MSVC toolchain are required
cargo build --release
# output: target\release\mwdc.exe
```

The installer is produced by `.\build-setup.ps1`, which reads the version from
`Cargo.toml` and compiles MWDC.iss using Inno Setup 6.7.4 with the Chinese Simplified language file, so the installer, the file properties and the
window title all report the same version.

Versioning: every fix bumps the last digit (4.0.0 → 4.0.1 → 4.0.2 …); the exe and the installer always
ship with the same number.

## License

**Free to use** — personally or inside any organization, unlimited machines, no license key,
no account. Passing a copy to a colleague, promoting it internally, writing about it or making
videos about it: all fine, no need to ask.

**Two things need written permission** (permission is free of charge, but it must exist on paper —
email ym_aspnet@outlook.com):

- **Commercial use**: reselling, paid services built on it, embedding it in a commercial product,
  or shipping it as part of a client deliverable.
- **Rebranding / redistribution**: publishing modified builds, repackaging, renaming, re-releasing,
  or distributing it on mirrors and app stores.

The source is published so people can **read what it actually does** (intranet and restricted
environments usually require a code review before installation). It is *not* an open-source license:
you may read, learn, file issues and send pull requests, but copyright notices and attribution must
stay intact. Full terms in [LICENSE](LICENSE).

---

Author: Yangming · Contributors: 朝花夕拾, 活着

Changelog: [CHANGELOG.md](CHANGELOG.md) · Issues: [open one](https://github.com/Tommy19860624/mwdc/issues)

If it saves you time, a ⭐ in the top-right corner is the best thank-you.
