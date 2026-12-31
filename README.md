<p align="center"><img src="assets/logo.png" width="160" alt="ForgeNote"></p>
<h1 align="center">ForgeNote</h1>
<p align="center">Ultra-lightweight, native Markdown notes for Windows – with wikilinks and a graph view. Written entirely in Rust, without Electron and without a WebView.</p>

![Graph view](assets/graph.png)

## Features

- **Vault**: a plain folder of `.md` files. Existing Markdown folders can be opened directly.
- **Wikilinks**: `[[Note]]`, `[[Note.md]]`, `[[Note|Alias]]`, `[[Note#Section]]` and `[[Folder/Note]]`.
- **Graph**: force-directed layout, colors and outlines by folder, hovering highlights connected notes, clicking opens the note.
- **Editor and preview**: saves automatically one second after the last keystroke.
- **Rename and move**: links in all other notes are updated automatically.
- **Backlinks**: the preview lists the notes that link here at the bottom.
- **Search**: filters instantly by name and full text.
- **Frugal**: about 25 MB of RAM with 330 notes, about 0 % CPU when idle.
- **Local**: no cloud, no account, no telemetry.

| 3000 notes | Preview |
|---|---|
| ![Large graph](assets/graph-large.png) | ![Preview](assets/preview.png) |

## Installation

Download `ForgeNote-Setup.exe` from the [release page](https://github.com/Pillepalle900/ForgeNote/releases/latest) and run it. No administrator rights are needed.
`forgenote.exe` also runs on its own, without installation.

The files are not signed, so Windows SmartScreen may show a warning on first launch.

## Usage

| Input | Effect |
|---|---|
| `Ctrl+K` / `Ctrl+F` | Search, `Enter` opens the first match |
| `Ctrl+N` | New note (`Name` or `Folder/Name`) |
| `F2` | Rename the open note. `Folder/Name` moves it |
| Right-click in the sidebar | New note here, rename, copy link, show in Explorer, delete |
| `Ctrl+E` | Editor / preview |
| `Ctrl+G` | Graph |
| `Ctrl+S` | Save immediately |
| Mouse wheel, drag | Zoom and pan the graph |
| Double-click on empty space | Fit the whole graph |

Clicking a link to a missing note creates it.

Deleted notes move to the `.trash` folder inside the vault and can be restored from there.

If another program changes the same file while you are typing, ForgeNote does not overwrite it. Your text goes to `Name (Conflict 1).md`.

## Building

You need a current stable version of [Rust](https://rustup.rs).

```powershell
cargo run --release     # build and run
.\build.ps1             # EXE and, with Inno Setup 6, the installer
.\build.ps1 test        # tests
```

The GNU toolchain (`x86_64-pc-windows-gnu`) needs `dlltool` and `windres` (`winget install BrechtSanders.WinLibs.POSIX.MSVCRT`). `build.ps1` then finds them by itself. Only publish builds made with `build.ps1`: the script keeps local paths, and with them your user name, out of the EXE.

## Structure

| File | Contents |
|---|---|
| `src/main.rs` | Entry point |
| `src/window.rs` | Window and event loop (winit + egui) |
| `src/raster.rs` | Draws the interface on the CPU |
| `src/vault.rs` | Read, save and rename files, parse wikilinks |
| `src/graph.rs` | Graph, physics, drawing |
| `src/preview.rs` | Markdown preview |
| `src/ui.rs` | Sidebar, editor, tabs, shortcuts |

## How it works

- **Low RAM**: an OpenGL window loads the graphics driver, which can take around 60 MB on its own depending on the vendor. ForgeNote therefore draws the egui interface itself on the CPU, and only when something changes.
- **Wikilinks**: a regular expression finds `[[…]]` and reads the target up to `|`, `#` or `]]`. The same pattern matches code sections first and skips them.
- **Graph**: notes are nodes. Every link whose target exists is an edge. Letter case does not matter.
- **Forces**: all nodes repel each other, edges pull like springs, notes in the same folder stick together, and a weak force pulls everything to the center. A quadtree (Barnes-Hut) groups distant nodes, which keeps large vaults fast.
- **Rest**: damping slows every movement, and a falling "temperature" weakens all forces. Once the graph has settled, nothing is computed anymore.

## License

[MIT](LICENSE)
