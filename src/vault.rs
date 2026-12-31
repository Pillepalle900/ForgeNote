//! Vault: `.md`-Dateien einlesen, sicher speichern, neue Notizen anlegen und Wikilinks parsen.
use std::{
    collections::HashMap,
    fs,
    io::{self, ErrorKind, Write},
    path::{Path, PathBuf},
    sync::{Arc, LazyLock},
    time::SystemTime,
};

use regex::Regex;
use walkdir::WalkDir;

#[derive(Clone)]
pub struct Note {
    /// Pfad relativ zum Vault, immer mit `/`, z. B. `Projekte/Idee.md`.
    pub rel: String,
    pub text: Arc<str>,
    pub links: Vec<String>,
    mtime: Option<SystemTime>,
}

impl Note {
    pub fn new(rel: String, text: &str, mtime: Option<SystemTime>) -> Self {
        Self { rel, links: parse_links(text), text: text.into(), mtime }
    }
    pub fn name(&self) -> &str {
        stem(&self.rel)
    }
    pub fn folder(&self) -> &str {
        self.rel.rsplit_once('/').map_or("", |(folder, _)| folder)
    }
}

/// `Projekte/Idee.md` -> `Idee`
pub fn stem(rel: &str) -> &str {
    strip_md(rel.rsplit('/').next().unwrap_or(rel))
}

fn strip_md(s: &str) -> &str {
    match s.len().checked_sub(3).and_then(|i| s.split_at_checked(i)) {
        Some((head, ext)) if ext.eq_ignore_ascii_case(".md") => head,
        _ => s,
    }
}

/// Codeblöcke und Inline-Code stehen als erste Alternativen ohne Gruppe im Muster:
/// sie werden "verbraucht", damit `[[...]]` darin nicht als Link zählt.
static LINK: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?s:```.*?(?:```|\z))|`[^`\n]*`|\[\[([^\[\]|#\r\n]+)[^\[\]\r\n]*\]\]").expect("festes Muster")
});

/// Ziele aller `[[Notiz]]`, `[[Notiz.md]]`, `[[Notiz|Alias]]` und `[[Notiz#Abschnitt]]`.
pub fn parse_links(text: &str) -> Vec<String> {
    let mut links: Vec<String> = LINK
        .captures_iter(text)
        .filter_map(|c| c.get(1))
        // In Tabellen schreibt man `[[Notiz\|Alias]]`.
        .map(|m| strip_md(m.as_str().trim_end_matches('\\').trim()).to_owned())
        .collect();
    links.sort();
    links.dedup();
    links
}

/// Findet zu einem Linkziel die Notiz (Groß-/Kleinschreibung egal).
#[derive(Default)]
pub struct Index(HashMap<String, Vec<usize>>);

impl Index {
    pub fn new(notes: &[Note]) -> Self {
        let mut map: HashMap<String, Vec<usize>> = HashMap::new();
        for (i, note) in notes.iter().enumerate() {
            map.entry(note.name().to_lowercase()).or_default().push(i);
        }
        Self(map)
    }

    /// Bei gleichnamigen Notizen gewinnt der Ordner der verlinkenden Notiz, dann der kürzeste Pfad.
    pub fn resolve(&self, notes: &[Note], from_folder: &str, target: &str) -> Option<usize> {
        let target = strip_md(target.trim().trim_start_matches('/')).to_lowercase();
        let suffix = format!("/{target}.md");
        self.0
            .get(stem(&target))?
            .iter()
            .copied()
            .filter(|&i| format!("/{}", notes[i].rel.to_lowercase()).ends_with(&suffix))
            .min_by_key(|&i| (notes[i].folder() != from_folder, notes[i].rel.len()))
    }
}

pub struct Scan {
    pub notes: Vec<Note>,
    pub errors: Vec<String>,
}

/// Liest den Vault rekursiv. Unveränderte Dateien (gleiche Änderungszeit) kommen aus `old`.
pub fn scan(root: &Path, old: &[Note]) -> io::Result<Scan> {
    fs::read_dir(root)?;
    let old: HashMap<&str, &Note> = old.iter().map(|n| (n.rel.as_str(), n)).collect();
    let (mut notes, mut errors) = (Vec::new(), Vec::new());
    let visible = |e: &walkdir::DirEntry| e.depth() == 0 || !e.file_name().to_string_lossy().starts_with('.');
    for entry in WalkDir::new(root).into_iter().filter_entry(visible) {
        let entry = match entry {
            Ok(entry) => entry,
            Err(e) => {
                errors.push(e.to_string());
                continue;
            }
        };
        let is_md = entry.path().extension().is_some_and(|x| x.eq_ignore_ascii_case("md"));
        if !entry.file_type().is_file() || !is_md {
            continue;
        }
        let Ok(rel) = entry.path().strip_prefix(root) else { continue };
        let rel = rel.to_string_lossy().replace('\\', "/");
        let mtime = entry.metadata().ok().and_then(|m| m.modified().ok());
        match old.get(rel.as_str()) {
            Some(note) if mtime.is_some() && note.mtime == mtime => notes.push((*note).clone()),
            _ => match read(root, &rel) {
                Ok((text, _)) => notes.push(Note::new(rel, &text, mtime)),
                Err(e) => errors.push(format!("{rel}: {e}")),
            },
        }
    }
    // Ordner vor Dateien, sonst alphabetisch.
    notes.sort_by_cached_key(|n| {
        let depth = n.rel.matches('/').count();
        n.rel.split('/').enumerate().map(|(i, part)| (i == depth, part.to_lowercase())).collect::<Vec<_>>()
    });
    Ok(Scan { notes, errors })
}

/// Text mit `\n`-Zeilenenden und ob die Datei `\r\n` benutzt.
pub fn read(root: &Path, rel: &str) -> io::Result<(String, bool)> {
    let raw = fs::read_to_string(root.join(rel))?;
    let crlf = raw.contains("\r\n");
    Ok((if crlf { raw.replace("\r\n", "\n") } else { raw }, crlf))
}

/// Die im Editor offene Notiz. `base` ist der Stand auf der Platte, `buf` der bearbeitete Text.
pub struct Open {
    pub rel: String,
    pub base: String,
    pub buf: String,
    pub crlf: bool,
}

impl Open {
    pub fn load(root: &Path, rel: &str) -> io::Result<Self> {
        let (text, crlf) = read(root, rel)?;
        Ok(Self { rel: rel.to_owned(), base: text.clone(), buf: text, crlf })
    }

    pub fn dirty(&self) -> bool {
        self.buf != self.base
    }

    /// Speichert. Hat ein anderes Programm die Datei inzwischen geändert, wird sie nicht
    /// überschrieben: der eigene Text landet in einer Konfliktkopie (dann `Ok(true)`).
    pub fn save(&mut self, root: &Path) -> io::Result<bool> {
        let foreign = match read(root, &self.rel) {
            Ok((disk, _)) => disk != self.base && disk != self.buf,
            Err(e) if e.kind() == ErrorKind::NotFound => false,
            Err(e) if e.kind() == ErrorKind::InvalidData => true,
            Err(e) => return Err(e),
        };
        let mut rel = self.rel.clone();
        let mut n = 1;
        while foreign && (n == 1 || root.join(&rel).exists()) {
            rel = format!("{} (Konflikt {n}).md", strip_md(&self.rel));
            n += 1;
        }
        let text = if self.crlf { self.buf.replace('\n', "\r\n") } else { self.buf.clone() };
        write_atomic(&root.join(&rel), &text)?;
        self.rel = rel;
        self.base.clone_from(&self.buf);
        Ok(foreign)
    }
}

/// Erst in eine Nebendatei schreiben, dann umbenennen: ein Absturz hinterlässt nie eine halbe Notiz.
fn write_atomic(path: &Path, text: &str) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("md.forgenote-tmp");
    let result = fs::File::create(&tmp)
        .and_then(|mut f| f.write_all(text.as_bytes()).and_then(|()| f.sync_all()))
        .and_then(|()| fs::rename(&tmp, path));
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

/// Prüft einen eingegebenen Namen (`Name` oder `Ordner/Name`) und liefert ihn ohne `.md`.
fn valid_name(name: &str) -> io::Result<&str> {
    let name = strip_md(name.trim());
    let invalid = |part: &str| {
        let device = part.split('.').next().unwrap_or("").trim_end().to_ascii_uppercase();
        part.is_empty()
            || part.starts_with(['.', ' '])
            || part.ends_with(['.', ' '])
            || part.contains(|c: char| c.is_control() || r#"<>:"\|?*[]#^"#.contains(c))
            || matches!(device.as_str(), "CON" | "PRN" | "AUX" | "NUL")
            || (device.len() == 4 && (device.starts_with("COM") || device.starts_with("LPT")) && device.ends_with(|c: char| c.is_ascii_digit()))
    };
    if name.split('/').any(invalid) {
        return Err(io::Error::new(ErrorKind::InvalidInput, "Ungültiger Name"));
    }
    Ok(name)
}

/// Legt eine leere Notiz an. Existiert sie schon, bleibt sie unverändert.
pub fn create(root: &Path, name: &str) -> io::Result<String> {
    let rel = format!("{}.md", valid_name(name)?);
    let path = root.join(&rel);
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    match fs::File::create_new(&path) {
        Err(e) if e.kind() != ErrorKind::AlreadyExists => Err(e),
        _ => Ok(rel),
    }
}

pub struct Moved {
    /// Neuer Pfad der Notiz oder des Ordners.
    pub to: String,
    /// Dateien, deren Links angepasst wurden.
    pub relinked: usize,
    pub errors: Vec<String>,
}

/// Benennt eine Notiz (`….md`) oder einen Ordner um oder verschiebt ihn und passt alle Links darauf an.
pub fn rename(root: &Path, notes: &[Note], from: &str, name: &str) -> io::Result<Moved> {
    let is_note = notes.iter().any(|n| n.rel == from);
    let name = valid_name(name)?;
    let to = if is_note { format!("{name}.md") } else { name.to_owned() };
    let (source, target) = (root.join(from), root.join(&to));
    // Nur die Schreibweise zu ändern ist erlaubt, eine andere Datei zu ersetzen nicht.
    if target.exists() && from.to_lowercase() != to.to_lowercase() {
        return Err(io::Error::new(ErrorKind::AlreadyExists, format!("„{name}“ gibt es schon")));
    }
    if let Some(dir) = target.parent() {
        fs::create_dir_all(dir)?;
    }
    fs::rename(source, &target)?;

    let moved: Vec<Note> = notes
        .iter()
        .map(|note| {
            let mut note = note.clone();
            if let Some(rest) = note.rel.strip_prefix(from).filter(|rest| rest.is_empty() || (!is_note && rest.starts_with('/'))) {
                note.rel = format!("{to}{rest}");
            }
            note
        })
        .collect();
    let (before, after) = (Index::new(notes), Index::new(&moved));
    let mut result = Moved { to, relinked: 0, errors: Vec::new() };
    for (old, new) in notes.iter().zip(&moved) {
        let changes: HashMap<&str, String> = old
            .links
            .iter()
            .filter_map(|link| {
                let goal = before.resolve(notes, old.folder(), link)?;
                let finds = |link: &str| after.resolve(&moved, new.folder(), link) == Some(goal);
                // Der kurze Name reicht, solange er eindeutig zum Ziel führt.
                let short = moved[goal].name();
                (!finds(link)).then(|| (link.as_str(), if finds(short) { short } else { strip_md(&moved[goal].rel) }.to_owned()))
            })
            .collect();
        if changes.is_empty() {
            continue;
        }
        let written = read(root, &new.rel).and_then(|(text, crlf)| {
            let text = replace_links(&text, &changes);
            write_atomic(&root.join(&new.rel), &if crlf { text.replace('\n', "\r\n") } else { text })
        });
        match written {
            Ok(()) => result.relinked += 1,
            Err(e) => result.errors.push(format!("{}: {e}", new.rel)),
        }
    }
    Ok(result)
}

/// Tauscht nur das Ziel aus; Alias und Abschnitt bleiben stehen.
fn replace_links(text: &str, changes: &HashMap<&str, String>) -> String {
    let mut out = String::with_capacity(text.len());
    let mut done = 0;
    for group in LINK.captures_iter(text).filter_map(|c| c.get(1)) {
        let target = group.as_str().trim_end_matches('\\');
        if let Some(new) = changes.get(strip_md(target.trim())) {
            out.push_str(&text[done..group.start()]);
            out.push_str(new);
            done = group.start() + target.len();
        }
    }
    out.push_str(&text[done..]);
    out
}

/// Löscht nie endgültig: Notiz oder Ordner wandert in den versteckten Ordner `.trash` im Vault.
pub fn trash(root: &Path, rel: &str) -> io::Result<()> {
    let name = rel.rsplit('/').next().unwrap_or(rel);
    let trash = root.join(".trash");
    fs::create_dir_all(&trash)?;
    let free = (0..).map(|n| if n == 0 { trash.join(name) } else { trash.join(format!("{n} {name}")) }).find(|p| !p.exists());
    fs::rename(root.join(rel), free.unwrap_or(trash))
}

fn config_file() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("APPDATA")?).join("ForgeNote").join("vault.txt"))
}

pub fn last_vault() -> Option<PathBuf> {
    let path = PathBuf::from(fs::read_to_string(config_file()?).ok()?.trim());
    path.is_dir().then_some(path)
}

pub fn remember_vault(root: &Path) -> io::Result<()> {
    let file = config_file().ok_or_else(|| io::Error::new(ErrorKind::NotFound, "APPDATA fehlt"))?;
    write_atomic(&file, &root.to_string_lossy())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("forgenote-test-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn links() {
        let text = "[[A]] [[B.md|x]] ![[C#Teil]] [[Ordner/D]] [[E\\|y]] [[A]]\n`[[nein]]`\n```\n[[nein]]\n```\n[[#nur]] [[offen [[Ü v1.2]]";
        assert_eq!(parse_links(text), ["A", "B", "C", "E", "Ordner/D", "Ü v1.2"]);
    }

    #[test]
    fn resolving() {
        let note = |rel: &str| Note::new(rel.into(), "", None);
        let notes = [note("tief/unten/Ziel.md"), note("x/Ziel.md"), note("y/Ziel.md")];
        let index = Index::new(&notes);
        assert_eq!(index.resolve(&notes, "", "ziel"), Some(1));
        assert_eq!(index.resolve(&notes, "y", "Ziel.md"), Some(2));
        assert_eq!(index.resolve(&notes, "y", "unten/Ziel"), Some(0));
        assert_eq!(index.resolve(&notes, "y", "nten/Ziel"), None);
        assert_eq!(index.resolve(&notes, "", "fehlt"), None);
    }

    #[test]
    fn save_keeps_line_endings_and_foreign_changes() {
        let root = temp("save");
        fs::write(root.join("a.md"), "eins\r\nzwei").unwrap();
        let mut open = Open::load(&root, "a.md").unwrap();
        open.buf.push_str("\ndrei");
        assert!(!open.save(&root).unwrap());
        assert_eq!(fs::read_to_string(root.join("a.md")).unwrap(), "eins\r\nzwei\r\ndrei");

        fs::write(root.join("a.md"), "fremd").unwrap();
        open.buf.push('!');
        assert!(open.save(&root).unwrap());
        assert_eq!(fs::read_to_string(root.join("a.md")).unwrap(), "fremd");
        assert_eq!(open.rel, "a (Konflikt 1).md");
        assert!(root.join(&open.rel).exists() && !open.dirty());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn rename_updates_links() {
        let root = temp("rename");
        for (rel, text) in [
            ("a/Ziel.md", "[[Start]]"),
            ("b/Ziel.md", ""),
            ("Start.md", "[[a/Ziel#Teil|Alias]] ![[a/Ziel]]\r\n`[[a/Ziel]]` [[a/Ziel\\|x]] [[fehlt]]"),
            ("a/Nah.md", "[[Ziel]]"),
        ] {
            fs::create_dir_all(root.join(rel).parent().unwrap()).unwrap();
            fs::write(root.join(rel), text).unwrap();
        }
        let text = |rel: &str| fs::read_to_string(root.join(rel)).unwrap();
        let notes = || scan(&root, &[]).unwrap().notes;

        let moved = rename(&root, &notes(), "a/Ziel.md", "a/Neu").unwrap();
        assert_eq!((moved.to.as_str(), moved.relinked, moved.errors.len()), ("a/Neu.md", 2, 0));
        assert_eq!(text("Start.md"), "[[Neu#Teil|Alias]] ![[Neu]]\r\n`[[a/Ziel]]` [[Neu\\|x]] [[fehlt]]");
        assert_eq!(text("a/Nah.md"), "[[Neu]]");

        // Gleicher Name in zwei Ordnern: der Link bekommt den vollen Pfad.
        rename(&root, &notes(), "a/Neu.md", "tief/drin/Ziel").unwrap();
        assert_eq!(text("a/Nah.md"), "[[tief/drin/Ziel]]");
        rename(&root, &notes(), "tief/drin", "tief/unten").unwrap();
        assert_eq!(text("a/Nah.md"), "[[tief/unten/Ziel]]");

        assert!(rename(&root, &notes(), "Start.md", "b/Ziel").is_err());
        assert!(rename(&root, &notes(), "Start.md", "../raus").is_err());
        assert_eq!(rename(&root, &notes(), "Start.md", "START").unwrap().relinked, 0);

        trash(&root, "b/Ziel.md").unwrap();
        trash(&root, "tief/unten/Ziel.md").unwrap();
        trash(&root, "a").unwrap();
        assert_eq!(notes().len(), 1);
        assert!(root.join(".trash/1 Ziel.md").exists() && root.join(".trash/a/Nah.md").exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn create_and_scan() {
        let root = temp("scan");
        assert_eq!(create(&root, "Ordner/Neu").unwrap(), "Ordner/Neu.md");
        fs::write(root.join("Ordner/Neu.md"), "[[Z]]").unwrap();
        create(&root, "Ordner/Neu").unwrap();
        for bad in ["", "../raus", "a//b", "C:/x", "nul", "a?", "x.", "/a", r"a\b"] {
            assert!(create(&root, bad).is_err(), "{bad}");
        }
        fs::write(root.join("A.md"), "").unwrap();
        fs::write(root.join("kaputt.md"), [0xff, 0xfe, 0x00]).unwrap();
        fs::create_dir(root.join(".versteckt")).unwrap();
        fs::write(root.join(".versteckt/x.md"), "").unwrap();
        let scan = scan(&root, &[]).unwrap();
        let rels: Vec<_> = scan.notes.iter().map(|n| n.rel.as_str()).collect();
        assert_eq!(rels, ["Ordner/Neu.md", "A.md"]);
        assert_eq!(scan.notes[0].links, ["Z"]);
        assert_eq!(scan.errors.len(), 1);
        fs::remove_dir_all(root).unwrap();
    }
}
