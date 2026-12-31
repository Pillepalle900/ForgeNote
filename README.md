<p align="center"><img src="assets/logo.png" width="160" alt="ForgeNote"></p>
<h1 align="center">ForgeNote</h1>
<p align="center">Ultraleichte, native Markdown-Notizen für Windows – mit Wikilinks und Graph-Ansicht. Komplett in Rust, ohne Electron und ohne WebView.</p>

![Graph-Ansicht](assets/graph.png)

## Funktionen

- **Vault**: ein normaler Ordner mit `.md`-Dateien. Bestehende Markdown-Ordner lassen sich direkt öffnen.
- **Wikilinks**: `[[Notiz]]`, `[[Notiz.md]]`, `[[Notiz|Alias]]`, `[[Notiz#Abschnitt]]` und `[[Ordner/Notiz]]`.
- **Graph**: Force-Directed-Layout, Farben und Hüllen nach Ordner, Hover hebt verbundene Notizen hervor, Klick öffnet die Notiz.
- **Editor und Vorschau**: speichert automatisch eine Sekunde nach der letzten Eingabe.
- **Umbenennen und Verschieben**: Links in allen anderen Notizen werden automatisch angepasst.
- **Rückverweise**: Die Vorschau zeigt unten, welche Notizen hierher verlinken.
- **Suche**: filtert sofort nach Name und Volltext.
- **Sparsam**: rund 25 MB RAM bei 330 Notizen, rund 0 % CPU im Leerlauf.
- **Lokal**: keine Cloud, kein Konto, keine Telemetrie.

| 3000 Notizen | Vorschau |
|---|---|
| ![Großer Graph](assets/graph-gross.png) | ![Vorschau](assets/vorschau.png) |

## Installation

`ForgeNote-Setup.exe` von der [Release-Seite](https://github.com/Pillepalle900/ForgeNote/releases/latest) laden und ausführen. Es sind keine Administratorrechte nötig.
Die `forgenote.exe` läuft auch einzeln, ohne Installation.

Die Dateien sind nicht signiert. Windows SmartScreen kann deshalb beim ersten Start warnen.

## Bedienung

| Eingabe | Wirkung |
|---|---|
| `Strg+K` / `Strg+F` | Suchen, `Enter` öffnet den ersten Treffer |
| `Strg+N` | Neue Notiz (`Name` oder `Ordner/Name`) |
| `F2` | Offene Notiz umbenennen. `Ordner/Name` verschiebt sie |
| Rechtsklick in der Sidebar | Neue Notiz hier, umbenennen, Link kopieren, im Explorer zeigen, löschen |
| `Strg+E` | Editor / Vorschau |
| `Strg+G` | Graph |
| `Strg+S` | Sofort speichern |
| Mausrad, Ziehen | Im Graphen zoomen und verschieben |
| Doppelklick auf leere Fläche | Ganzen Graphen einpassen |

Ein Klick auf einen Link zu einer fehlenden Notiz legt sie an.

Gelöschtes wandert in den Ordner `.trash` im Vault und lässt sich von dort zurückholen.

Ändert ein anderes Programm dieselbe Datei, während du schreibst, überschreibt ForgeNote sie nicht. Dein Text landet in `Name (Konflikt 1).md`.

## Selbst bauen

Voraussetzung ist eine aktuelle stabile [Rust](https://rustup.rs)-Version.

```powershell
cargo run --release     # bauen und starten
.\build.ps1             # EXE und, mit Inno Setup 6, den Installer
.\build.ps1 test        # Tests
```

Mit der GNU-Toolchain (`x86_64-pc-windows-gnu`) werden `dlltool` und `windres` gebraucht (`winget install BrechtSanders.WinLibs.POSIX.MSVCRT`). `build.ps1` findet sie dann selbst. Veröffentliche nur Builds aus `build.ps1`: Das Skript hält lokale Pfade und damit den Benutzernamen aus der EXE heraus.

## Aufbau

| Datei | Inhalt |
|---|---|
| `src/main.rs` | Start |
| `src/window.rs` | Fenster und Ereignisschleife (winit + egui) |
| `src/raster.rs` | Zeichnet die Oberfläche auf der CPU |
| `src/vault.rs` | Dateien lesen, speichern, umbenennen, Wikilinks parsen |
| `src/graph.rs` | Graph, Physik, Zeichnung |
| `src/preview.rs` | Markdown-Vorschau |
| `src/ui.rs` | Sidebar, Editor, Tabs, Tastenkürzel |

## Wie es funktioniert

- **Wenig RAM**: Ein OpenGL-Fenster lädt den Grafiktreiber, der je nach Hersteller allein rund 60 MB belegt. ForgeNote zeichnet die egui-Oberfläche deshalb selbst auf der CPU, und nur dann, wenn sich etwas ändert.
- **Wikilinks**: Ein regulärer Ausdruck findet `[[…]]` und liest das Ziel bis `|`, `#` oder `]]`. Code-Abschnitte erkennt dasselbe Muster zuerst und überspringt sie.
- **Graph**: Notizen sind Knoten. Jeder Link, dessen Ziel existiert, ist eine Kante. Groß- und Kleinschreibung ist egal.
- **Kräfte**: Alle Knoten stoßen sich ab, Kanten ziehen wie Federn, Notizen eines Ordners halten zusammen, und eine schwache Kraft zieht alles zur Mitte. Ein Quadtree (Barnes-Hut) fasst weit entfernte Knoten zusammen, das macht große Vaults schnell.
- **Ruhe**: Die Dämpfung bremst jede Bewegung, und eine sinkende „Temperatur“ schwächt alle Kräfte. Steht der Graph, wird nichts mehr berechnet.

## Lizenz

[MIT](LICENSE)
