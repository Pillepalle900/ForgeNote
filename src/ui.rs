//! Fenster: Sidebar mit Dateibaum und Suche, Editor, Vorschau und Graph-Tab.
use std::{
    collections::HashSet,
    fs::File,
    io,
    os::windows::process::CommandExt,
    path::PathBuf,
    sync::{Arc, mpsc},
    time::{Duration, Instant},
};

use egui::{
    self, Align, Button, CentralPanel, Color32, FontData, FontDefinitions, FontFamily, FontId, Frame, Key, KeyboardShortcut, Layout, Modifiers, Panel, RichText, ScrollArea, Stroke, TextEdit,
    TextStyle, Ui, ViewportCommand, vec2,
};
use regex::RegexBuilder;

use crate::{
    graph::{self, Camera, Graph},
    preview,
    vault::{self, Note, Open, Scan},
};

pub const BOLD: &str = "bold";
pub const ACCENT: Color32 = Color32::from_rgb(0xe0, 0x91, 0x62);
pub const SURFACE: Color32 = Color32::from_rgb(0x20, 0x22, 0x28);
pub const BACKGROUND: Color32 = Color32::from_rgb(0x10, 0x11, 0x14);
const SIDEBAR: Color32 = Color32::from_rgb(0x17, 0x18, 0x1c);
const ERROR: Color32 = Color32::from_rgb(0xeb, 0x5e, 0x70);
const AUTOSAVE: Duration = Duration::from_secs(1);

#[derive(Clone, Copy, PartialEq)]
enum View {
    Editor,
    Preview,
    Graph,
}

/// Was das Namensfeld in der Sidebar gerade tut.
enum Naming {
    New,
    /// Notiz oder Ordner mit diesem Pfad.
    Rename(String),
}

enum Row {
    Folder { path: String, depth: usize },
    Note { index: usize, depth: usize },
}

pub struct App {
    root: Option<PathBuf>,
    notes: Vec<Note>,
    graph: Graph,
    camera: Camera,
    open: Option<Open>,
    view: View,

    query: String,
    /// Treffer der Suche; nur neu berechnet, wenn sich Suchtext oder Notizen ändern.
    hits: Vec<usize>,
    open_folders: HashSet<String>,
    /// Eingabefeld für Namen mit dem Text darin, falls sichtbar.
    naming: Option<(Naming, String)>,
    focus_search: bool,
    focus_editor: bool,

    scan: Option<mpsc::Receiver<io::Result<Scan>>>,
    /// Während eines Scans wurde gespeichert oder der Vault gewechselt: Ergebnis verwerfen, neu scannen.
    scan_stale: bool,
    was_focused: bool,
    last_edit: Instant,
    error: Option<String>,
    info: Option<String>,
    discard_on_close: bool,
}

impl App {
    pub fn new(ctx: &egui::Context) -> Self {
        setup_style(ctx);
        let mut app = Self {
            root: None,
            notes: Vec::new(),
            graph: Graph::default(),
            camera: Camera::default(),
            open: None,
            view: View::Editor,
            query: String::new(),
            hits: Vec::new(),
            open_folders: HashSet::new(),
            naming: None,
            focus_search: false,
            focus_editor: false,
            scan: None,
            scan_stale: false,
            was_focused: true,
            last_edit: Instant::now(),
            error: None,
            info: None,
            discard_on_close: false,
        };
        if let Some(root) = vault::last_vault() {
            app.root = Some(root);
            app.start_scan(ctx);
        }
        app
    }

    fn pick_vault(&mut self, ctx: &egui::Context) {
        if !self.save() {
            return;
        }
        let Some(root) = rfd::FileDialog::new().set_title("Vault-Ordner auswählen").pick_folder() else { return };
        self.error = vault::remember_vault(&root).err().map(|e| format!("Vault wird nicht gemerkt: {e}"));
        self.root = Some(root);
        self.open = None;
        self.naming = None;
        self.query.clear();
        self.open_folders.clear();
        self.camera = Camera::default();
        self.set_notes(Vec::new());
        self.start_scan(ctx);
    }

    /// Liest den Vault im Hintergrund, damit das Fenster sofort da ist.
    fn start_scan(&mut self, ctx: &egui::Context) {
        let Some(root) = self.root.clone() else { return };
        if self.scan.is_some() {
            self.scan_stale = true;
            return;
        }
        self.scan_stale = false;
        let (old, ctx) = (self.notes.clone(), ctx.clone());
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(vault::scan(&root, &old));
            ctx.request_repaint();
        });
        self.scan = Some(rx);
    }

    fn finish_scan(&mut self, ctx: &egui::Context) {
        let Some(result) = self.scan.as_ref().and_then(|rx| rx.try_recv().ok()) else { return };
        self.scan = None;
        if self.scan_stale {
            self.start_scan(ctx);
            return;
        }
        let Scan { notes, errors } = match result {
            Ok(scan) => scan,
            Err(e) => {
                self.error = Some(format!("Vault nicht lesbar: {e}"));
                return;
            }
        };
        if let Some(first) = errors.first() {
            self.error = Some(format!("{} Datei(en) nicht lesbar, z. B. {first}", errors.len()));
        }
        // Von außen geänderte Datei nachladen, aber nie über ungespeicherten Text.
        if let (Some(open), Some(root)) = (&self.open, &self.root)
            && !open.dirty()
        {
            match notes.iter().find(|n| n.rel == open.rel) {
                Some(note) if *note.text != *open.base => {
                    if let Ok(fresh) = Open::load(root, &open.rel) {
                        self.open = Some(fresh);
                    }
                }
                None if errors.is_empty() => self.open = None,
                _ => {}
            }
        }
        self.set_notes(notes);
    }

    fn set_notes(&mut self, notes: Vec<Note>) {
        let same = notes.len() == self.notes.len() && notes.iter().zip(&self.notes).all(|(a, b)| a.rel == b.rel && a.links == b.links);
        if !same {
            self.graph = Graph::build(&notes, &self.notes, &self.graph);
        }
        self.notes = notes;
        self.search();
    }

    /// Volltext- und Namenssuche: Treffer im Namen stehen oben.
    fn search(&mut self) {
        self.hits.clear();
        let query = self.query.trim();
        if query.is_empty() {
            return;
        }
        let Ok(regex) = RegexBuilder::new(&regex::escape(query)).case_insensitive(true).build() else { return };
        let (by_name, rest): (Vec<usize>, Vec<usize>) = (0..self.notes.len()).partition(|&i| regex.is_match(self.notes[i].name()));
        self.hits = by_name;
        self.hits.extend(rest.into_iter().filter(|&i| regex.is_match(&self.notes[i].text)));
    }

    /// Speichert die offene Notiz. `false` = fehlgeschlagen, der Text bleibt im Editor.
    fn save(&mut self) -> bool {
        let (Some(open), Some(root)) = (&mut self.open, &self.root) else { return true };
        if !open.dirty() {
            return true;
        }
        match open.save(root) {
            Ok(conflict) => {
                self.error = conflict.then(|| format!("Datei wurde außerhalb geändert, dein Text liegt in „{}“", open.rel));
                self.discard_on_close = false;
                self.scan_stale = true;
                let mut notes = self.notes.clone();
                match notes.iter_mut().find(|n| n.rel == open.rel) {
                    Some(note) => *note = Note::new(open.rel.clone(), &open.buf, None),
                    None => notes.push(Note::new(open.rel.clone(), &open.buf, None)),
                }
                self.set_notes(notes);
                true
            }
            Err(e) => {
                self.error = Some(format!("Speichern fehlgeschlagen: {e}"));
                false
            }
        }
    }

    fn open_note(&mut self, rel: &str) {
        let Some(root) = self.root.clone() else { return };
        if self.view == View::Graph {
            self.view = View::Editor;
        }
        if self.open.as_ref().is_some_and(|o| o.rel == rel) || !self.save() {
            return;
        }
        self.info = None;
        match Open::load(&root, rel) {
            Ok(open) => {
                self.open = Some(open);
                self.focus_editor = true;
                for (i, _) in rel.match_indices('/') {
                    self.open_folders.insert(rel[..i].to_owned());
                }
            }
            Err(e) => self.error = Some(format!("{rel}: {e}")),
        }
    }

    fn create_note(&mut self, name: &str, ctx: &egui::Context) -> bool {
        let Some(root) = &self.root else { return false };
        match vault::create(root, name) {
            Ok(rel) => {
                self.error = None;
                self.view = View::Editor;
                self.open_note(&rel);
                self.start_scan(ctx);
                true
            }
            Err(e) => {
                self.error = Some(format!("Notiz „{name}“ nicht angelegt: {e}"));
                false
            }
        }
    }

    fn rename(&mut self, from: &str, name: &str, ctx: &egui::Context) -> bool {
        // Erst speichern: das Anpassen der Links liest und schreibt die Dateien auf der Platte.
        let (true, Some(root)) = (self.save(), &self.root) else { return false };
        let moved = match vault::rename(root, &self.notes, from, name) {
            Ok(moved) => moved,
            Err(e) => {
                self.error = Some(format!("Umbenennen fehlgeschlagen: {e}"));
                return false;
            }
        };
        self.error = moved.errors.first().map(|first| format!("{} Datei(en) ohne neue Links, z. B. {first}", moved.errors.len()));
        self.info = Some(format!("Umbenannt, Links in {} Notiz(en) angepasst", moved.relinked));
        if let Some(open) = &self.open {
            let rel = match open.rel.strip_prefix(from) {
                Some(rest) if rest.is_empty() || rest.starts_with('/') => format!("{}{rest}", moved.to),
                _ => open.rel.clone(),
            };
            match Open::load(root, &rel) {
                Ok(open) => self.open = Some(open),
                Err(e) => self.error = Some(format!("{rel}: {e}")),
            }
        }
        if self.open_folders.contains(from) {
            self.open_folders.insert(moved.to);
        }
        self.start_scan(ctx);
        true
    }

    fn trash(&mut self, rel: &str, ctx: &egui::Context) {
        let (true, Some(root)) = (self.save(), &self.root) else { return };
        match vault::trash(root, rel) {
            Ok(()) => {
                self.info = Some(format!("„{}“ liegt jetzt in .trash im Vault", vault::stem(rel)));
                if self.open.as_ref().is_some_and(|o| o.rel.strip_prefix(rel).is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))) {
                    self.open = None;
                }
                self.start_scan(ctx);
            }
            Err(e) => self.error = Some(format!("Löschen fehlgeschlagen: {e}")),
        }
    }

    /// Rechtsklick-Menü einer Notiz oder eines Ordners.
    fn row_menu(&mut self, ui: &mut Ui, rel: &str, is_note: bool) {
        let name = if is_note { &rel[..rel.len() - 3] } else { rel };
        let folder = if is_note { rel.rsplit_once('/').map_or("", |(folder, _)| folder) } else { rel };
        if ui.button("Neue Notiz hier").clicked() {
            self.naming = Some((Naming::New, if folder.is_empty() { String::new() } else { format!("{folder}/") }));
        }
        if ui.button("Umbenennen / verschieben").clicked() {
            self.naming = Some((Naming::Rename(rel.to_owned()), name.to_owned()));
        }
        if is_note && ui.button("Link kopieren").clicked() {
            ui.ctx().copy_text(format!("[[{}]]", vault::stem(rel)));
        }
        if ui.button("Im Explorer zeigen").clicked()
            && let Some(root) = &self.root
        {
            let path = root.join(rel.replace('/', "\\"));
            // Explorer versteht den Pfad nur, wenn die Anführungszeichen genau so stehen.
            if let Err(e) = std::process::Command::new("explorer").raw_arg(format!("/select,\"{}\"", path.display())).spawn() {
                self.error = Some(format!("Explorer startet nicht: {e}"));
            }
        }
        ui.separator();
        if ui.button(RichText::new("Löschen").color(ERROR)).on_hover_text("Verschiebt nach .trash im Vault").clicked() {
            self.trash(rel, ui.ctx());
        }
    }

    /// Klick auf einen Link in der Vorschau; fehlende Notizen werden angelegt.
    fn follow_link(&mut self, target: &str, ctx: &egui::Context) {
        if target.is_empty() {
            return;
        }
        let folder = self.open.as_ref().and_then(|o| o.rel.rsplit_once('/')).map_or("", |(folder, _)| folder);
        match self.graph.index.resolve(&self.notes, folder, target) {
            Some(i) => self.open_note(&self.notes[i].rel.clone()),
            None => {
                self.create_note(target, ctx);
            }
        }
    }

    fn shortcuts(&mut self, ctx: &egui::Context) {
        let pressed = |key| ctx.input_mut(|i| i.consume_shortcut(&KeyboardShortcut::new(Modifiers::COMMAND, key)));
        if pressed(Key::S) {
            self.save();
        }
        if pressed(Key::F) | pressed(Key::K) {
            self.focus_search = true;
        }
        if pressed(Key::N) && self.root.is_some() {
            self.naming = Some((Naming::New, String::new()));
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::F2)) && let Some(open) = &self.open {
            self.naming = Some((Naming::Rename(open.rel.clone()), open.rel[..open.rel.len() - 3].to_owned()));
        }
        if pressed(Key::E) {
            self.view = if self.view == View::Editor { View::Preview } else { View::Editor };
        }
        if pressed(Key::G) {
            self.view = if self.view == View::Graph { View::Editor } else { View::Graph };
        }
    }

    fn sidebar(&mut self, ui: &mut Ui) {
        ui.add_space(4.0);
        let vault_name = self.root.as_ref().and_then(|r| r.file_name()).map(|n| n.to_string_lossy().into_owned());
        ui.horizontal(|ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.add_enabled(self.root.is_some(), Button::new("+")).on_hover_text("Neue Notiz (Strg+N)").clicked() {
                    self.naming = Some((Naming::New, String::new()));
                }
                let label = RichText::new(vault_name.as_deref().unwrap_or("Vault öffnen …")).strong();
                if ui.add_sized([ui.available_width(), 26.0], Button::new(label).truncate()).on_hover_text("Vault-Ordner auswählen").clicked() {
                    self.pick_vault(ui.ctx());
                }
            });
        });

        if let Some((naming, mut name)) = self.naming.take() {
            let edit = ui.add(TextEdit::singleline(&mut name).hint_text("Name oder Ordner/Name").desired_width(f32::INFINITY));
            let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
            // Enter bestätigt, Escape oder ein Klick daneben bricht ab; bei Fehlern bleibt das Feld offen.
            let done = match &naming {
                _ if !enter => edit.lost_focus(),
                Naming::New => self.create_note(&name, ui.ctx()),
                Naming::Rename(from) => self.rename(from, &name, ui.ctx()),
            };
            if !done {
                edit.request_focus();
                self.naming = Some((naming, name));
            }
        }

        let search = ui.add(TextEdit::singleline(&mut self.query).hint_text("Suchen (Strg+K)").desired_width(f32::INFINITY));
        if std::mem::take(&mut self.focus_search) {
            search.request_focus();
        }
        if search.changed() {
            self.search();
        }
        if search.lost_focus() {
            let (enter, escape) = ui.input(|i| (i.key_pressed(Key::Enter), i.key_pressed(Key::Escape)));
            if enter && let Some(&first) = self.hits.first() {
                self.open_note(&self.notes[first].rel.clone());
            }
            if escape {
                self.query.clear();
                self.search();
            }
        }
        ui.add_space(4.0);

        let searching = !self.query.trim().is_empty();
        let rows = if searching { self.hits.iter().map(|&index| Row::Note { index, depth: 0 }).collect() } else { tree_rows(&self.notes, &self.open_folders) };
        if rows.is_empty() && self.root.is_some() {
            let hint = if self.scan.is_some() { "Lade …" } else if searching { "Keine Treffer" } else { "Noch keine Notizen" };
            ui.weak(hint);
        }
        let mut clicked = None;
        ui.spacing_mut().item_spacing.y = 1.0;
        ui.spacing_mut().button_padding.y = 1.0;
        // Nur sichtbare Zeilen werden aufgebaut: auch tausende Notizen kosten nichts.
        ScrollArea::vertical().auto_shrink(false).show_rows(ui, 24.0, rows.len(), |ui, range| {
            for row in &rows[range] {
                let (depth, text, selected, hover) = match row {
                    // Vorn bleibt Platz für den Pfeil.
                    Row::Folder { path, depth } => (*depth, format!("    {}", path.rsplit('/').next().unwrap_or(path)), false, None),
                    Row::Note { index, depth } => {
                        let note = &self.notes[*index];
                        (*depth, note.name().to_owned(), self.open.as_ref().is_some_and(|o| o.rel == note.rel), Some(&note.rel))
                    }
                };
                let response = ui
                    .horizontal(|ui| {
                        ui.add_space(depth as f32 * 14.0);
                        let text = if hover.is_none() { RichText::new(text).color(Color32::from_gray(150)) } else { RichText::new(text) };
                        ui.with_layout(Layout::top_down_justified(Align::Min), |ui| ui.add(Button::selectable(selected, text).truncate().min_size(vec2(0.0, 24.0)))).inner
                    })
                    .inner;
                if let Row::Folder { path, .. } = row {
                    let center = response.rect.left_center() + vec2(12.0, 0.0);
                    let turn = if self.open_folders.contains(path) { std::f32::consts::FRAC_PI_2 } else { 0.0 };
                    let corners = [0.0, 1.0, 2.0].map(|i| center + egui::Vec2::angled(turn + i * std::f32::consts::TAU / 3.0) * 4.5);
                    ui.painter().add(egui::Shape::convex_polygon(corners.to_vec(), Color32::from_gray(130), Stroke::NONE));
                }
                let response = if searching && let Some(rel) = hover { response.on_hover_text(rel) } else { response };
                if response.clicked() {
                    clicked = Some(row);
                }
                let (rel, is_note) = match row {
                    Row::Folder { path, .. } => (path.clone(), false),
                    Row::Note { index, .. } => (self.notes[*index].rel.clone(), true),
                };
                response.context_menu(|ui| self.row_menu(ui, &rel, is_note));
            }
        });
        match clicked {
            Some(Row::Folder { path, .. }) => {
                if !self.open_folders.remove(path) {
                    self.open_folders.insert(path.clone());
                }
            }
            Some(Row::Note { index, .. }) => self.open_note(&self.notes[*index].rel.clone()),
            None => {}
        }
    }

    fn top_bar(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            for (view, label, hint) in [(View::Editor, "Editor", "Strg+E"), (View::Preview, "Vorschau", "Strg+E"), (View::Graph, "Graph", "Strg+G")] {
                ui.selectable_value(&mut self.view, view, label).on_hover_text(hint);
            }
            if self.view != View::Graph && let Some(open) = &self.open {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let (dot, hint) = if open.dirty() { (ACCENT, "Wird gleich gespeichert") } else { (Color32::from_gray(70), "Gespeichert") };
                    ui.colored_label(dot, "●").on_hover_text(hint);
                    ui.add(egui::Label::new(RichText::new(vault::stem(&open.rel)).weak()).truncate());
                });
            }
        });
    }

    fn status_bar(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            if let Some(error) = &self.error {
                let close = ui.small_button("×").on_hover_text("Meldung schließen").clicked();
                ui.add(egui::Label::new(RichText::new(error).small().color(ERROR)).truncate()).on_hover_text(error);
                if close {
                    self.error = None;
                }
                return;
            }
            let counts = || format!("{} Notizen   {} Links", self.notes.len(), self.graph.edge_count());
            ui.label(RichText::new(self.info.clone().unwrap_or_else(counts)).small().weak());
            if let Some(open) = &self.open {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.label(RichText::new(format!("{} Wörter", open.buf.split_whitespace().count())).small().weak());
                });
            }
        });
    }

    fn content(&mut self, ui: &mut Ui) {
        if self.view == View::Graph {
            let current = self.open.as_ref().and_then(|o| self.notes.iter().position(|n| n.rel == o.rel));
            if let Some(i) = graph::show(ui, &mut self.graph, &mut self.camera, &self.notes, current) {
                self.open_note(&self.notes[i].rel.clone());
            }
            return;
        }
        let Some(open) = &mut self.open else {
            ui.centered_and_justified(|ui| {
                ui.weak(if self.root.is_some() { "Notiz links auswählen oder mit Strg+N anlegen" } else { "Öffne links oben einen Ordner mit Markdown-Notizen" });
            });
            return;
        };
        let mut link = None;
        ScrollArea::vertical().id_salt((&open.rel, self.view == View::Preview)).auto_shrink(false).show(ui, |ui| {
            let width = (ui.available_width() - 48.0).min(780.0);
            let height = ui.available_height() - 40.0;
            ui.add_space(16.0);
            ui.horizontal_top(|ui| {
                ui.add_space((ui.available_width() - width) / 2.0);
                ui.vertical(|ui| {
                    ui.set_width(width);
                    if self.view == View::Preview {
                        link = preview::show(ui, &open.buf);
                        let index = self.notes.iter().position(|n| n.rel == open.rel);
                        let backlinks: Vec<&Note> = index.map(|i| self.graph.backlinks(&self.notes, i).collect()).unwrap_or_default();
                        if !backlinks.is_empty() {
                            ui.separator();
                            ui.label(RichText::new("Verlinkt von").small().weak());
                            ui.horizontal_wrapped(|ui| {
                                for note in backlinks {
                                    if ui.link(note.name()).on_hover_text(&note.rel).clicked() {
                                        link = Some(note.rel.clone());
                                    }
                                }
                            });
                        }
                        return;
                    }
                    // Eigene ID pro Notiz: sonst holt Strg+Z den Text der vorigen Notiz zurück.
                    let edit = TextEdit::multiline(&mut open.buf).id_salt(&open.rel).frame(Frame::NONE).lock_focus(true).desired_width(width).min_size(vec2(width, height));
                    let response = ui.add(edit);
                    if std::mem::take(&mut self.focus_editor) {
                        response.request_focus();
                    }
                    if response.changed() {
                        self.last_edit = Instant::now();
                    }
                });
            });
            ui.add_space(16.0);
        });
        if let Some(target) = link {
            self.follow_link(&target, ui.ctx());
        }
    }
}

impl App {
    pub fn logic(&mut self, ctx: &egui::Context) {
        self.finish_scan(ctx);

        // Zurück im Fenster: Änderungen anderer Programme übernehmen.
        let focused = ctx.input(|i| i.viewport().focused.unwrap_or(true));
        if focused && !self.was_focused {
            self.start_scan(ctx);
        }
        self.was_focused = focused;

        if self.open.as_ref().is_some_and(Open::dirty) {
            let waited = self.last_edit.elapsed();
            if waited < AUTOSAVE {
                ctx.request_repaint_after(AUTOSAVE - waited);
            } else if !self.save() {
                self.last_edit = Instant::now();
                ctx.request_repaint_after(AUTOSAVE);
            }
        }

        if ctx.input(|i| i.viewport().close_requested()) && !self.discard_on_close && !self.save() {
            self.discard_on_close = true;
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            let reason = self.error.take().unwrap_or_default();
            self.error = Some(format!("{reason} – nochmal schließen verwirft den Text"));
        }
    }

    pub fn ui(&mut self, ui: &mut Ui) {
        self.shortcuts(&ui.ctx().clone());
        let bar = |fill| Frame::new().fill(fill).inner_margin(egui::Margin::symmetric(10, 6));
        Panel::left("sidebar").default_size(250.0).size_range(170.0..=480.0).frame(bar(SIDEBAR)).show(ui, |ui| self.sidebar(ui));
        Panel::top("tabs").frame(bar(BACKGROUND)).show_separator_line(false).show(ui, |ui| self.top_bar(ui));
        Panel::bottom("status").frame(bar(BACKGROUND)).show_separator_line(false).show(ui, |ui| self.status_bar(ui));
        CentralPanel::no_frame().frame(Frame::new().fill(BACKGROUND)).show(ui, |ui| self.content(ui));
    }
}

/// Sichtbare Zeilen des Dateibaums. `notes` ist sortiert, Ordner liegen also am Stück.
fn tree_rows(notes: &[Note], open: &HashSet<String>) -> Vec<Row> {
    let mut rows = Vec::new();
    let mut previous = "";
    for (index, note) in notes.iter().enumerate() {
        let folder = note.folder();
        let mut visible = true;
        let mut depth = 0;
        for end in folder.match_indices('/').map(|(i, _)| i).chain((!folder.is_empty()).then_some(folder.len())) {
            let path = &folder[..end];
            let known = previous.strip_prefix(path).is_some_and(|rest| rest.is_empty() || rest.starts_with('/'));
            if visible && !known {
                rows.push(Row::Folder { path: path.to_owned(), depth });
            }
            visible &= open.contains(path);
            depth += 1;
        }
        if visible {
            rows.push(Row::Note { index, depth });
        }
        previous = folder;
    }
    rows
}

fn setup_style(ctx: &egui::Context) {
    // Segoe UI und Consolas von Windows; fehlen sie, bleiben die eingebauten Schriften.
    let mut fonts = FontDefinitions::default();
    let fallback = fonts.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    fonts.families.insert(FontFamily::Name(BOLD.into()), fallback);
    let dir = PathBuf::from(std::env::var_os("WINDIR").unwrap_or_else(|| r"C:\Windows".into())).join("Fonts");
    for (file, family) in [("segoeui.ttf", FontFamily::Proportional), ("segoeuib.ttf", FontFamily::Name(BOLD.into())), ("consola.ttf", FontFamily::Monospace)] {
        // Eingeblendet statt kopiert: so teilt sich ForgeNote die Schrift mit allen anderen Programmen.
        // SAFETY: Windows hält seine Systemschriften offen, niemand ändert sie im laufenden Betrieb.
        if let Ok(data) = File::open(dir.join(file)).and_then(|f| unsafe { memmap2::Mmap::map(&f) }) {
            let data: &'static memmap2::Mmap = Box::leak(Box::new(data));
            fonts.font_data.insert(file.to_owned(), Arc::new(FontData::from_static(data)));
            fonts.families.entry(family).or_default().insert(0, file.to_owned());
        }
    }
    ctx.set_fonts(fonts);

    ctx.set_theme(egui::Theme::Dark);
    ctx.all_styles_mut(|style| {
        style.text_styles.insert(TextStyle::Body, FontId::proportional(15.0));
        style.text_styles.insert(TextStyle::Button, FontId::proportional(14.0));
        style.text_styles.insert(TextStyle::Small, FontId::proportional(12.0));
        style.spacing.item_spacing = vec2(6.0, 6.0);
        style.spacing.button_padding = vec2(8.0, 4.0);
        let v = &mut style.visuals;
        v.panel_fill = BACKGROUND;
        v.window_fill = SURFACE;
        v.extreme_bg_color = SURFACE;
        v.faint_bg_color = SIDEBAR;
        v.hyperlink_color = ACCENT;
        v.selection.bg_fill = ACCENT.gamma_multiply(0.35);
        v.selection.stroke = Stroke::new(1.0, Color32::WHITE);
        v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, Color32::from_gray(34));
        v.widgets.noninteractive.fg_stroke.color = Color32::from_gray(208);
        v.widgets.inactive.fg_stroke.color = Color32::from_gray(200);
        v.widgets.inactive.weak_bg_fill = SURFACE;
        v.widgets.hovered.weak_bg_fill = Color32::from_gray(48);
        v.widgets.hovered.bg_stroke = Stroke::NONE;
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tree_hides_closed_folders() {
        let notes: Vec<Note> = ["a/b/1.md", "a/2.md", "ab/3.md", "4.md"].iter().map(|rel| Note::new((*rel).into(), "", None)).collect();
        let show = |open: &[&str]| {
            let open = open.iter().map(|s| (*s).to_owned()).collect();
            tree_rows(&notes, &open)
                .into_iter()
                .map(|row| match row {
                    Row::Folder { path, depth } => format!("{depth}{path}"),
                    Row::Note { index, depth } => format!("{depth}{}", notes[index].name()),
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(show(&[]), ["0a", "0ab", "04"]);
        assert_eq!(show(&["a"]), ["0a", "1a/b", "12", "0ab", "04"]);
        assert_eq!(show(&["a/b"]), ["0a", "0ab", "04"]);
        assert_eq!(show(&["a", "a/b", "ab"]), ["0a", "1a/b", "21", "12", "0ab", "13", "04"]);
    }
}
