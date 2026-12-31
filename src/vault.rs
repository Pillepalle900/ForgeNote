//! Vault: read `.md` files, save them safely, create and rename notes, and parse wikilinks.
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
    /// Path relative to the vault, always with `/`, e.g. `Projects/Idea.md`.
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

/// `Projects/Idea.md` -> `Idea`
pub fn stem(rel: &str) -> &str {
    strip_md(rel.rsplit('/').next().unwrap_or(rel))
}

fn strip_md(s: &str) -> &str {
    match s.len().checked_sub(3).and_then(|i| s.split_at_checked(i)) {
        Some((head, ext)) if ext.eq_ignore_ascii_case(".md") => head,
        _ => s,
    }
}

/// Code blocks and inline code are the first alternatives in the pattern, without a group:
/// they get "consumed", so `[[...]]` inside them does not count as a link.
static LINK: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?s:```.*?(?:```|\z))|`[^`\n]*`|\[\[([^\[\]|#\r\n]+)[^\[\]\r\n]*\]\]").expect("fixed pattern")
});

/// Targets of all `[[Note]]`, `[[Note.md]]`, `[[Note|Alias]]` and `[[Note#Section]]`.
pub fn parse_links(text: &str) -> Vec<String> {
    let mut links: Vec<String> = LINK
        .captures_iter(text)
        .filter_map(|c| c.get(1))
        // Inside tables one writes `[[Note\|Alias]]`.
        .map(|m| strip_md(m.as_str().trim_end_matches('\\').trim()).to_owned())
        .collect();
    links.sort();
    links.dedup();
    links
}

/// Finds the note for a link target (case-insensitive).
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

    /// Among notes with the same name, the linking note's folder wins, then the shortest path.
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

/// Reads the vault recursively. Unchanged files (same modification time) come from `old`.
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
    // Folders before files, otherwise alphabetical.
    notes.sort_by_cached_key(|n| {
        let depth = n.rel.matches('/').count();
        n.rel.split('/').enumerate().map(|(i, part)| (i == depth, part.to_lowercase())).collect::<Vec<_>>()
    });
    Ok(Scan { notes, errors })
}

/// Text with `\n` line endings, and whether the file uses `\r\n`.
pub fn read(root: &Path, rel: &str) -> io::Result<(String, bool)> {
    let raw = fs::read_to_string(root.join(rel))?;
    let crlf = raw.contains("\r\n");
    Ok((if crlf { raw.replace("\r\n", "\n") } else { raw }, crlf))
}

/// The note open in the editor. `base` is the state on disk, `buf` the edited text.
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

    /// Saves. If another program has changed the file in the meantime, it is not
    /// overwritten: our text goes into a conflict copy (then `Ok(true)`).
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
            rel = format!("{} (Conflict {n}).md", strip_md(&self.rel));
            n += 1;
        }
        let text = if self.crlf { self.buf.replace('\n', "\r\n") } else { self.buf.clone() };
        write_atomic(&root.join(&rel), &text)?;
        self.rel = rel;
        self.base.clone_from(&self.buf);
        Ok(foreign)
    }
}

/// Write to a side file first, then rename: a crash never leaves half a note behind.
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

/// Checks an entered name (`Name` or `Folder/Name`) and returns it without `.md`.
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
        return Err(io::Error::new(ErrorKind::InvalidInput, "Invalid name"));
    }
    Ok(name)
}

/// Creates an empty note. If it already exists, it stays unchanged.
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
    /// New path of the note or folder.
    pub to: String,
    /// Files whose links were updated.
    pub relinked: usize,
    pub errors: Vec<String>,
}

/// Renames or moves a note (`….md`) or a folder and updates all links to it.
pub fn rename(root: &Path, notes: &[Note], from: &str, name: &str) -> io::Result<Moved> {
    let is_note = notes.iter().any(|n| n.rel == from);
    let name = valid_name(name)?;
    let to = if is_note { format!("{name}.md") } else { name.to_owned() };
    let (source, target) = (root.join(from), root.join(&to));
    // Changing only the letter case is allowed, replacing another file is not.
    if target.exists() && from.to_lowercase() != to.to_lowercase() {
        return Err(io::Error::new(ErrorKind::AlreadyExists, format!("“{name}” already exists")));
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
                // The short name is enough as long as it leads to the target.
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

/// Replaces only the target; alias and section stay.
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

/// Never deletes for good: the note or folder moves to the hidden `.trash` folder in the vault.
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
    let file = config_file().ok_or_else(|| io::Error::new(ErrorKind::NotFound, "APPDATA is missing"))?;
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
        let text = "[[A]] [[B.md|x]] ![[C#Part]] [[Folder/D]] [[E\\|y]] [[A]]\n`[[no]]`\n```\n[[no]]\n```\n[[#only]] [[unclosed [[Ü v1.2]]";
        assert_eq!(parse_links(text), ["A", "B", "C", "E", "Folder/D", "Ü v1.2"]);
    }

    #[test]
    fn resolving() {
        let note = |rel: &str| Note::new(rel.into(), "", None);
        let notes = [note("deep/down/Target.md"), note("x/Target.md"), note("y/Target.md")];
        let index = Index::new(&notes);
        assert_eq!(index.resolve(&notes, "", "target"), Some(1));
        assert_eq!(index.resolve(&notes, "y", "Target.md"), Some(2));
        assert_eq!(index.resolve(&notes, "y", "down/Target"), Some(0));
        assert_eq!(index.resolve(&notes, "y", "own/Target"), None);
        assert_eq!(index.resolve(&notes, "", "missing"), None);
    }

    #[test]
    fn save_keeps_line_endings_and_foreign_changes() {
        let root = temp("save");
        fs::write(root.join("a.md"), "one\r\ntwo").unwrap();
        let mut open = Open::load(&root, "a.md").unwrap();
        open.buf.push_str("\nthree");
        assert!(!open.save(&root).unwrap());
        assert_eq!(fs::read_to_string(root.join("a.md")).unwrap(), "one\r\ntwo\r\nthree");

        fs::write(root.join("a.md"), "foreign").unwrap();
        open.buf.push('!');
        assert!(open.save(&root).unwrap());
        assert_eq!(fs::read_to_string(root.join("a.md")).unwrap(), "foreign");
        assert_eq!(open.rel, "a (Conflict 1).md");
        assert!(root.join(&open.rel).exists() && !open.dirty());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn rename_updates_links() {
        let root = temp("rename");
        for (rel, text) in [
            ("a/Target.md", "[[Start]]"),
            ("b/Target.md", ""),
            ("Start.md", "[[a/Target#Part|Alias]] ![[a/Target]]\r\n`[[a/Target]]` [[a/Target\\|x]] [[missing]]"),
            ("a/Near.md", "[[Target]]"),
        ] {
            fs::create_dir_all(root.join(rel).parent().unwrap()).unwrap();
            fs::write(root.join(rel), text).unwrap();
        }
        let text = |rel: &str| fs::read_to_string(root.join(rel)).unwrap();
        let notes = || scan(&root, &[]).unwrap().notes;

        let moved = rename(&root, &notes(), "a/Target.md", "a/New").unwrap();
        assert_eq!((moved.to.as_str(), moved.relinked, moved.errors.len()), ("a/New.md", 2, 0));
        assert_eq!(text("Start.md"), "[[New#Part|Alias]] ![[New]]\r\n`[[a/Target]]` [[New\\|x]] [[missing]]");
        assert_eq!(text("a/Near.md"), "[[New]]");

        // Same name in two folders: the link gets the full path.
        rename(&root, &notes(), "a/New.md", "deep/inside/Target").unwrap();
        assert_eq!(text("a/Near.md"), "[[deep/inside/Target]]");
        rename(&root, &notes(), "deep/inside", "deep/down").unwrap();
        assert_eq!(text("a/Near.md"), "[[deep/down/Target]]");

        assert!(rename(&root, &notes(), "Start.md", "b/Target").is_err());
        assert!(rename(&root, &notes(), "Start.md", "../out").is_err());
        assert_eq!(rename(&root, &notes(), "Start.md", "START").unwrap().relinked, 0);

        trash(&root, "b/Target.md").unwrap();
        trash(&root, "deep/down/Target.md").unwrap();
        trash(&root, "a").unwrap();
        assert_eq!(notes().len(), 1);
        assert!(root.join(".trash/1 Target.md").exists() && root.join(".trash/a/Near.md").exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn create_and_scan() {
        let root = temp("scan");
        assert_eq!(create(&root, "Folder/New").unwrap(), "Folder/New.md");
        fs::write(root.join("Folder/New.md"), "[[Z]]").unwrap();
        create(&root, "Folder/New").unwrap();
        for bad in ["", "../out", "a//b", "C:/x", "nul", "a?", "x.", "/a", r"a\b"] {
            assert!(create(&root, bad).is_err(), "{bad}");
        }
        fs::write(root.join("A.md"), "").unwrap();
        fs::write(root.join("broken.md"), [0xff, 0xfe, 0x00]).unwrap();
        fs::create_dir(root.join(".hidden")).unwrap();
        fs::write(root.join(".hidden/x.md"), "").unwrap();
        let scan = scan(&root, &[]).unwrap();
        let rels: Vec<_> = scan.notes.iter().map(|n| n.rel.as_str()).collect();
        assert_eq!(rels, ["Folder/New.md", "A.md"]);
        assert_eq!(scan.notes[0].links, ["Z"]);
        assert_eq!(scan.errors.len(), 1);
        fs::remove_dir_all(root).unwrap();
    }
}
