//! Graph (Knoten = Notizen, Kanten = Links), Physik und die Zeichnung mit `egui::Painter`.
use std::collections::HashMap;

use egui::{Align2, Color32, CursorIcon, FontId, Pos2, Rect, Sense, Stroke, Ui, Vec2, epaint::PathShape, vec2};

use crate::vault::{Index, Note};

const PALETTE: [Color32; 8] = [
    Color32::from_rgb(0x57, 0xb3, 0x77),
    Color32::from_rgb(0xeb, 0x95, 0x33),
    Color32::from_rgb(0x5f, 0x8e, 0xe8),
    Color32::from_rgb(0xeb, 0x5e, 0x70),
    Color32::from_rgb(0xd9, 0x60, 0xb0),
    Color32::from_rgb(0x9b, 0x6c, 0xf0),
    Color32::from_rgb(0xe3, 0xc5, 0x4a),
    Color32::from_rgb(0x4c, 0xc3, 0xc7),
];
/// Notizen direkt im Vault, ohne Ordner.
const LOOSE: Color32 = Color32::from_rgb(0xb4, 0xbc, 0xc8);

const REPULSION: f32 = 260.0;
const SPRING_LENGTH: f32 = 46.0;
const CENTERING: f32 = 0.035;
const COHESION: f32 = 0.12;
const DAMPING: f32 = 0.6;
const COOLING: f32 = 0.985;
/// Barnes-Hut: Zellen, die kleiner als THETA * Entfernung sind, wirken wie ein einziger Punkt.
const THETA: f32 = 0.9;

struct Node {
    pos: Vec2,
    vel: Vec2,
    radius: f32,
    /// Index des obersten Ordners in `Graph::groups`.
    group: Option<usize>,
}

struct Group {
    members: Vec<usize>,
    /// Meistverlinkte Notiz: ihr Label ist immer sichtbar.
    hub: usize,
}

#[derive(Default)]
pub struct Graph {
    nodes: Vec<Node>,
    edges: Vec<(usize, usize)>,
    neighbors: Vec<Vec<usize>>,
    groups: Vec<Group>,
    pub index: Index,
    /// "Temperatur": skaliert alle Kräfte und kühlt ab, bis der Graph ruht.
    heat: f32,
}

impl Graph {
    /// Baut den Graphen neu und behält die Positionen bekannter Notizen.
    pub fn build(notes: &[Note], old_notes: &[Note], old: &Graph) -> Self {
        let known: HashMap<&str, Vec2> = old_notes.iter().zip(&old.nodes).map(|(n, node)| (n.rel.as_str(), node.pos)).collect();
        let index = Index::new(notes);
        let mut edges = Vec::new();
        for (a, note) in notes.iter().enumerate() {
            for link in &note.links {
                if let Some(b) = index.resolve(notes, note.folder(), link)
                    && a != b
                {
                    edges.push((a.min(b), a.max(b)));
                }
            }
        }
        edges.sort_unstable();
        edges.dedup();
        let mut neighbors = vec![Vec::new(); notes.len()];
        for &(a, b) in &edges {
            neighbors[a].push(b);
            neighbors[b].push(a);
        }

        let mut groups: Vec<Group> = Vec::new();
        let mut by_folder: HashMap<&str, usize> = HashMap::new();
        let nodes = notes
            .iter()
            .enumerate()
            .map(|(i, note)| {
                let group = note.rel.split_once('/').map(|(top, _)| {
                    *by_folder.entry(top).or_insert_with(|| {
                        groups.push(Group { members: Vec::new(), hub: i });
                        groups.len() - 1
                    })
                });
                if let Some(g) = group {
                    groups[g].members.push(i);
                    if neighbors[i].len() > neighbors[groups[g].hub].len() {
                        groups[g].hub = i;
                    }
                }
                // Startpositionen auf einer Sonnenblumen-Spirale: gleichmäßig und ohne Zufall.
                let spiral = Vec2::angled(i as f32 * 2.399_963) * 16.0 * (i as f32 + 0.5).sqrt();
                Node {
                    pos: known.get(note.rel.as_str()).copied().unwrap_or(spiral),
                    vel: Vec2::ZERO,
                    radius: (5.0 + 1.7 * (neighbors[i].len() as f32).sqrt()).min(22.0),
                    group,
                }
            })
            .collect();
        let heat = if known.is_empty() { 1.0 } else { 0.3 };
        Self { nodes, edges, neighbors, groups, index, heat }
    }

    pub fn edge_count(&self) -> usize {
        self.edges.len()
    }

    /// Notizen, die auf `i` verlinken.
    pub fn backlinks<'a>(&'a self, notes: &'a [Note], i: usize) -> impl Iterator<Item = &'a Note> {
        let links_here = move |n: &&Note| n.links.iter().any(|link| self.index.resolve(notes, n.folder(), link) == Some(i));
        self.neighbors[i].iter().map(|&n| &notes[n]).filter(links_here)
    }

    fn moving(&self) -> bool {
        self.heat > 0.004 && self.nodes.len() > 1
    }

    /// Ein Simulationsschritt: Kräfte -> Geschwindigkeit -> Position.
    fn step(&mut self) {
        let heat = self.heat;
        self.heat *= COOLING;

        // 1. Abstoßung aller Knoten, über den Quadtree in O(n log n).
        let positions: Vec<Vec2> = self.nodes.iter().map(|n| n.pos).collect();
        let tree = Tree::new(&positions);
        for (i, node) in self.nodes.iter_mut().enumerate() {
            node.vel += tree.repulsion(i, &positions) * REPULSION * heat;
        }

        // 2. Federn entlang der Kanten. Viel verlinkte Knoten sind träger, sonst zittern Hubs.
        for &(a, b) in &self.edges {
            let delta = positions[b] - positions[a];
            let dist = delta.length().max(0.1);
            let (da, db) = (self.neighbors[a].len() as f32, self.neighbors[b].len() as f32);
            // Links zwischen Ordnern ziehen schwächer, damit die Gruppen getrennt bleiben.
            let same = self.nodes[a].group == self.nodes[b].group;
            let strength = if same { 1.0 } else { 0.15 } / da.min(db);
            let pull = delta / dist * (dist - SPRING_LENGTH) * strength * heat;
            self.nodes[a].vel += pull * (db / (da + db));
            self.nodes[b].vel -= pull * (da / (da + db));
        }

        // 3. Zusammenhalt pro Ordner, und Ordner schieben sich gegenseitig auseinander.
        let blobs: Vec<(Vec2, f32)> = self
            .groups
            .iter()
            .map(|g| {
                let sum = g.members.iter().fold(Vec2::ZERO, |s, &i| s + positions[i]);
                (sum / g.members.len() as f32, 40.0 + 22.0 * (g.members.len() as f32).sqrt())
            })
            .collect();
        for (g, &(center, radius)) in blobs.iter().enumerate() {
            let mut push = Vec2::ZERO;
            for (other, &(c, r)) in blobs.iter().enumerate() {
                let delta = center - c;
                let overlap = radius + r - delta.length();
                if other != g && overlap > 0.0 {
                    push += delta.normalized() * overlap * 0.25;
                }
            }
            for &i in &self.groups[g].members {
                self.nodes[i].vel += (push + (center - positions[i]) * COHESION) * heat;
            }
        }

        // 4. Leichte Zentrierung, Dämpfung, Bewegung.
        for node in &mut self.nodes {
            node.vel = (node.vel - node.pos * CENTERING * heat) * DAMPING;
            let speed = node.vel.length();
            if speed > 60.0 {
                node.vel *= 60.0 / speed;
            }
            node.pos += node.vel;
        }
    }

    fn color(&self, i: usize) -> Color32 {
        self.nodes[i].group.map_or(LOOSE, |g| PALETTE[g % PALETTE.len()])
    }
}

/// Quadtree in Tiefensuche-Reihenfolge; `skip` zeigt hinter den eigenen Teilbaum.
struct Tree {
    cells: Vec<Cell>,
    order: Vec<usize>,
}

struct Cell {
    center: Vec2,
    size: f32,
    start: usize,
    end: usize,
    skip: usize,
    leaf: bool,
}

impl Tree {
    fn new(pos: &[Vec2]) -> Self {
        let (min, max) = pos.iter().fold((Vec2::INFINITY, -Vec2::INFINITY), |(lo, hi), &p| (lo.min(p), hi.max(p)));
        let mut tree = Self { cells: Vec::new(), order: (0..pos.len()).collect() };
        tree.split(pos, 0, pos.len(), min, (max - min).max_elem(), 0);
        tree
    }

    fn split(&mut self, pos: &[Vec2], start: usize, end: usize, min: Vec2, size: f32, depth: u32) {
        let sum = self.order[start..end].iter().fold(Vec2::ZERO, |s, &i| s + pos[i]);
        let leaf = end - start <= 8 || depth > 24;
        let cell = self.cells.len();
        self.cells.push(Cell { center: sum / (end - start) as f32, size, start, end, skip: 0, leaf });
        if !leaf {
            let half = size / 2.0;
            let mid = min + Vec2::splat(half);
            let quadrant = |i: usize| usize::from(pos[i].x >= mid.x) + 2 * usize::from(pos[i].y >= mid.y);
            self.order[start..end].sort_unstable_by_key(|&i| quadrant(i));
            let mut from = start;
            for q in 0..4 {
                let to = from + self.order[from..end].partition_point(|&i| quadrant(i) <= q);
                if to > from {
                    let corner = min + vec2((q % 2) as f32, (q / 2) as f32) * half;
                    self.split(pos, from, to, corner, half, depth + 1);
                }
                from = to;
            }
        }
        self.cells[cell].skip = self.cells.len();
    }

    /// Summe von `Richtung / Abstand` über alle anderen Knoten.
    fn repulsion(&self, i: usize, pos: &[Vec2]) -> Vec2 {
        let mut force = Vec2::ZERO;
        let mut c = 0;
        while let Some(cell) = self.cells.get(c) {
            let delta = pos[i] - cell.center;
            if cell.size * cell.size < THETA * THETA * delta.length_sq() {
                force += delta * (cell.end - cell.start) as f32 / delta.length_sq().max(16.0);
            } else if cell.leaf {
                for &j in &self.order[cell.start..cell.end] {
                    let delta = pos[i] - pos[j];
                    if delta != Vec2::ZERO {
                        force += delta / delta.length_sq().max(16.0);
                    } else if i != j {
                        // Exakt übereinander: jeder Knoten bekommt eine eigene Richtung.
                        force += Vec2::angled(i as f32) * 0.25;
                    }
                }
            } else {
                c += 1;
                continue;
            }
            c = cell.skip;
        }
        force
    }
}

/// Kamera der Graph-Ansicht. `follow` = ganzen Graphen einpassen, bis der Nutzer zoomt oder schiebt.
pub struct Camera {
    center: Vec2,
    zoom: f32,
    follow: bool,
}

impl Default for Camera {
    fn default() -> Self {
        Self { center: Vec2::ZERO, zoom: 1.0, follow: true }
    }
}

/// Zeichnet den Graphen und liefert den angeklickten Knoten (= Index der Notiz).
pub fn show(ui: &mut Ui, graph: &mut Graph, camera: &mut Camera, notes: &[Note], current: Option<usize>) -> Option<usize> {
    let response = ui.allocate_response(ui.available_size(), Sense::click_and_drag());
    let rect = response.rect;
    let painter = ui.painter_at(rect);

    if graph.moving() {
        graph.step();
        ui.ctx().request_repaint();
    }

    if response.dragged() {
        camera.center -= response.drag_delta() / camera.zoom;
        camera.follow = false;
    }
    if let Some(mouse) = response.hover_pos() {
        let factor = ui.input(|i| (i.smooth_scroll_delta().y * 0.004).exp() * i.zoom_delta());
        if factor != 1.0 {
            // Der Punkt unter der Maus bleibt beim Zoomen stehen.
            let offset = mouse - rect.center();
            let zoom = (camera.zoom * factor).clamp(0.02, 8.0);
            camera.center += offset / camera.zoom - offset / zoom;
            camera.zoom = zoom;
            camera.follow = false;
        }
    }
    if camera.follow && !graph.nodes.is_empty() {
        let bounds = Rect::from_points(&graph.nodes.iter().map(|n| n.pos.to_pos2()).collect::<Vec<_>>()).expand(60.0);
        camera.center = bounds.center().to_vec2();
        camera.zoom = (rect.size() / bounds.size()).min_elem().clamp(0.02, 1.6);
    }

    let zoom = camera.zoom;
    let screen: Vec<Pos2> = graph.nodes.iter().map(|n| rect.center() + (n.pos - camera.center) * zoom).collect();
    let radius = |i: usize| (graph.nodes[i].radius * zoom).max(1.6);

    let hovered = response.hover_pos().and_then(|mouse| {
        (0..screen.len())
            .map(|i| (i, screen[i].distance(mouse)))
            .filter(|&(i, d)| d <= radius(i).max(6.0))
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(i, _)| i)
    });
    if response.double_clicked() && hovered.is_none() {
        camera.follow = true;
        ui.ctx().request_repaint();
    }

    for (g, group) in graph.groups.iter().enumerate().filter(|(_, g)| g.members.len() > 1) {
        let color = PALETTE[g % PALETTE.len()];
        let outline = blob(group.members.iter().map(|&i| screen[i]).collect(), 26.0 * zoom + 4.0);
        painter.add(PathShape::convex_polygon(outline, color.gamma_multiply(0.045), Stroke::new(2.0, color.gamma_multiply(0.16))));
    }

    let edge_width = (1.4 * zoom).clamp(0.5, 2.5);
    let edge_color = Color32::from_white_alpha(if hovered.is_some() { 10 } else { 34 });
    for &(a, b) in &graph.edges {
        let active = hovered.is_some_and(|h| h == a || h == b);
        if rect.intersects(Rect::from_two_pos(screen[a], screen[b])) && !active {
            painter.line_segment([screen[a], screen[b]], Stroke::new(edge_width, edge_color));
        }
    }
    if let Some(h) = hovered {
        for &n in &graph.neighbors[h] {
            painter.line_segment([screen[h], screen[n]], Stroke::new(edge_width + 0.8, graph.color(h)));
        }
    }

    let mut lit = vec![hovered.is_none(); screen.len()];
    if let Some(h) = hovered {
        lit[h] = true;
        graph.neighbors[h].iter().for_each(|&n| lit[n] = true);
    }
    let mut labels = Vec::new();
    for i in 0..screen.len() {
        let r = radius(i);
        if !rect.expand(r + 40.0).contains(screen[i]) {
            continue;
        }
        painter.circle_filled(screen[i], r, if lit[i] { graph.color(i) } else { graph.color(i).gamma_multiply(0.2) });
        if current == Some(i) {
            painter.circle_stroke(screen[i], r + 3.0, Stroke::new(1.5, Color32::WHITE));
        }
        let hub = graph.nodes[i].group.is_some_and(|g| graph.groups[g].hub == i);
        if lit[i] && (hovered.is_some() || hub || current == Some(i) || zoom > 1.1) {
            labels.push(i);
        }
    }
    // Der Knoten unter der Maus zuletzt, damit sein Label oben liegt.
    labels.sort_by_key(|&i| hovered == Some(i));
    for i in labels {
        let name = notes.get(i).map_or("", Note::name);
        let galley = painter.layout_no_wrap(name.to_owned(), FontId::proportional(12.0), Color32::from_gray(235));
        let at = Align2::CENTER_TOP.anchor_size(screen[i] + vec2(0.0, radius(i) + 4.0), galley.size());
        painter.rect_filled(at.expand2(vec2(4.0, 1.0)), 3.0, Color32::from_black_alpha(190));
        painter.galley(at.min, galley, Color32::WHITE);
    }

    if hovered.is_some() {
        ui.set_cursor_icon(CursorIcon::PointingHand);
    }
    hovered.filter(|_| response.clicked())
}

/// Weiche Hülle um eine Punktgruppe: konvexe Hülle, Rand aufblasen, Ecken abrunden (Chaikin).
fn blob(points: Vec<Pos2>, margin: f32) -> Vec<Pos2> {
    let padded = convex_hull(points)
        .into_iter()
        .flat_map(|p| (0..8).map(move |k| p + Vec2::angled(k as f32 * std::f32::consts::FRAC_PI_4) * margin))
        .collect();
    let mut outline = convex_hull(padded);
    for _ in 0..3 {
        outline = (0..outline.len())
            .flat_map(|i| {
                let (a, b) = (outline[i], outline[(i + 1) % outline.len()]);
                [a.lerp(b, 0.25), a.lerp(b, 0.75)]
            })
            .collect();
    }
    outline
}

/// Monotone Chain nach Andrew.
fn convex_hull(mut points: Vec<Pos2>) -> Vec<Pos2> {
    points.sort_by(|a, b| a.x.total_cmp(&b.x).then(a.y.total_cmp(&b.y)));
    points.dedup();
    if points.len() < 3 {
        return points;
    }
    let mut hull: Vec<Pos2> = Vec::new();
    let mut half = |points: &mut dyn Iterator<Item = Pos2>| {
        let base = hull.len();
        for p in points {
            while let [.., a, b] = hull[base..]
                && (b - a).rot90().dot(p - a) >= 0.0
            {
                hull.pop();
            }
            hull.push(p);
        }
        hull.pop();
    };
    half(&mut points.iter().copied());
    half(&mut points.iter().rev().copied());
    hull
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::pos2;

    fn note(rel: String, text: &str) -> Note {
        Note::new(rel, text, None)
    }

    #[test]
    fn hull_drops_inner_points() {
        let square = [(0.0, 0.0), (4.0, 0.0), (4.0, 4.0), (0.0, 4.0), (2.0, 2.0), (2.0, 0.0)];
        assert_eq!(convex_hull(square.iter().map(|&(x, y)| pos2(x, y)).collect()).len(), 4);
    }

    #[test]
    fn edges_are_undirected_and_unique() {
        let notes = [note("a.md".into(), "[[b]] [[a]] [[fehlt]]"), note("x/b.md".into(), "[[A]]")];
        let graph = Graph::build(&notes, &[], &Graph::default());
        assert_eq!(graph.edges, [(0, 1)]);
    }

    #[test]
    fn tree_matches_exact_forces() {
        let pos: Vec<Vec2> = (0..500).map(|i| Vec2::angled(i as f32 * 2.4) * (i as f32).sqrt() * 20.0).collect();
        let tree = Tree::new(&pos);
        for i in [0, 100, 499] {
            let exact = pos.iter().filter(|&&p| p != pos[i]).fold(Vec2::ZERO, |f, &p| f + (pos[i] - p) / (pos[i] - p).length_sq().max(16.0));
            assert!((tree.repulsion(i, &pos) - exact).length() < 0.1 * exact.length().max(1.0));
        }
    }

    #[test]
    fn large_graph_settles_quickly() {
        let notes: Vec<Note> = (0..3000).map(|i| note(format!("g{}/n{i}.md", i % 9), &format!("[[n{}]]", i / 7))).collect();
        let mut graph = Graph::build(&notes, &[], &Graph::default());
        let start = std::time::Instant::now();
        let mut steps = 0;
        while graph.moving() {
            graph.step();
            steps += 1;
        }
        println!("{steps} Schritte, {:?} pro Schritt", start.elapsed() / steps);
        assert!(steps < 500);
        assert!(graph.nodes.iter().all(|n| n.pos.is_finite() && n.pos.length() < 20_000.0));
    }
}
