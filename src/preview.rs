//! Markdown-Vorschau: übersetzt die Ereignisse von `pulldown-cmark` direkt in egui-Widgets.
use egui::{self, Color32, FontFamily, FontId, Frame, OpenUrl, RichText, Ui};
use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};

use crate::ui::{ACCENT, BOLD, SURFACE};

#[derive(Default, Clone)]
struct Style {
    bold: bool,
    italic: bool,
    strike: bool,
    link: Option<String>,
}

struct Span {
    text: String,
    style: Style,
    code: bool,
}

/// Zeichnet den Text und liefert das Ziel eines angeklickten Notiz-Links.
pub fn show(ui: &mut Ui, markdown: &str) -> Option<String> {
    let options = Options::ENABLE_TABLES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_WIKILINKS
        | Options::ENABLE_YAML_STYLE_METADATA_BLOCKS;
    let mut clicked = None;
    let mut spans: Vec<Span> = Vec::new();
    let mut style = Style::default();
    let mut size = 15.0;
    let mut lists: Vec<Option<u64>> = Vec::new();
    let mut marker = String::new();
    let mut quotes = 0_usize;
    // Code und Metadaten kommen als Text-Ereignisse und werden hier gesammelt.
    let mut raw: Option<String> = None;
    let mut table: Vec<Vec<Vec<Span>>> = Vec::new();
    let mut tables = 0;

    for event in Parser::new_ext(markdown, options) {
        // Offener Text endet, sobald ein neuer Block beginnt (z. B. eine Unterliste).
        if matches!(event, Event::Start(Tag::List(_) | Tag::Paragraph | Tag::CodeBlock(_) | Tag::BlockQuote(_)) | Event::End(TagEnd::Item)) && !spans.is_empty() {
            block(ui, &mut spans, size, lists.len(), quotes, &mut marker, &mut clicked);
        }
        match event {
            Event::Text(text) => match &mut raw {
                Some(raw) => raw.push_str(&text),
                None => spans.push(Span { text: text.into_string(), style: style.clone(), code: false }),
            },
            Event::Code(text) => spans.push(Span { text: text.into_string(), style: style.clone(), code: true }),
            Event::Html(text) | Event::InlineHtml(text) => spans.push(Span { text: text.into_string(), style: style.clone(), code: true }),
            Event::SoftBreak => spans.push(Span { text: " ".into(), style: style.clone(), code: false }),
            Event::HardBreak => spans.push(Span { text: "\n".into(), style: style.clone(), code: false }),
            Event::TaskListMarker(done) => marker = if done { "☑".into() } else { "☐".into() },
            Event::Rule => {
                ui.separator();
            }
            Event::Start(tag) => match tag {
                Tag::Heading { level, .. } => {
                    size = [28.0, 23.0, 19.0, 17.0, 16.0, 15.0][level as usize - 1];
                    style.bold = true;
                    ui.add_space(6.0);
                }
                Tag::Strong => style.bold = true,
                Tag::Emphasis => style.italic = true,
                Tag::Strikethrough => style.strike = true,
                Tag::Link { dest_url, .. } | Tag::Image { dest_url, .. } => style.link = Some(dest_url.into_string()),
                Tag::BlockQuote(_) => quotes += 1,
                Tag::List(start) => lists.push(start),
                Tag::Item => {
                    marker = match lists.last_mut() {
                        Some(Some(n)) => {
                            *n += 1;
                            format!("{}.", *n - 1)
                        }
                        _ => "•".into(),
                    }
                }
                Tag::CodeBlock(_) | Tag::MetadataBlock(_) => raw = Some(String::new()),
                Tag::TableHead | Tag::TableRow => {
                    style.bold = matches!(tag, Tag::TableHead);
                    table.push(Vec::new());
                }
                _ => {}
            },
            Event::End(tag) => match tag {
                TagEnd::Paragraph | TagEnd::HtmlBlock => block(ui, &mut spans, size, lists.len(), quotes, &mut marker, &mut clicked),
                TagEnd::Heading(_) => {
                    block(ui, &mut spans, size, lists.len(), quotes, &mut marker, &mut clicked);
                    size = 15.0;
                    style.bold = false;
                }
                TagEnd::Strong => style.bold = size > 15.0,
                TagEnd::Emphasis => style.italic = false,
                TagEnd::Strikethrough => style.strike = false,
                TagEnd::Link | TagEnd::Image => style.link = None,
                TagEnd::BlockQuote(_) => quotes = quotes.saturating_sub(1),
                TagEnd::List(_) => {
                    lists.pop();
                    if lists.is_empty() {
                        ui.add_space(6.0);
                    }
                }
                TagEnd::MetadataBlock(_) => raw = None,
                TagEnd::CodeBlock => {
                    let code = raw.take().unwrap_or_default();
                    Frame::new().fill(SURFACE).corner_radius(6).inner_margin(10).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.label(RichText::new(code.trim_end()).monospace().size(13.5));
                    });
                    ui.add_space(6.0);
                }
                TagEnd::TableCell => {
                    if let Some(row) = table.last_mut() {
                        row.push(std::mem::take(&mut spans));
                    }
                }
                TagEnd::TableHead => style.bold = false,
                TagEnd::Table => {
                    tables += 1;
                    egui::ScrollArea::horizontal().id_salt(("table", tables)).show(ui, |ui| {
                        egui::Grid::new(("grid", tables)).striped(true).spacing([18.0, 6.0]).show(ui, |ui| {
                            for row in table.drain(..) {
                                for cell in row {
                                    ui.horizontal(|ui| inline(ui, &cell, size, &mut clicked));
                                }
                                ui.end_row();
                            }
                        });
                    });
                    ui.add_space(6.0);
                }
                _ => {}
            },
            _ => {}
        }
    }
    clicked
}

/// Ein Absatz, Listenpunkt oder eine Überschrift mit Einrückung und Aufzählungszeichen.
fn block(ui: &mut Ui, spans: &mut Vec<Span>, size: f32, depth: usize, quotes: usize, marker: &mut String, clicked: &mut Option<String>) {
    let spans = std::mem::take(spans);
    let marker = std::mem::take(marker);
    let response = ui.horizontal_top(|ui| {
        ui.add_space(quotes as f32 * 16.0 + depth.saturating_sub(1) as f32 * 22.0);
        if depth > 0 {
            ui.allocate_ui(egui::vec2(18.0, size), |ui| {
                ui.set_min_width(18.0);
                ui.label(RichText::new(marker).size(size).color(ACCENT));
            });
        }
        ui.vertical(|ui| ui.horizontal_wrapped(|ui| inline(ui, &spans, size, clicked)));
    });
    if quotes > 0 {
        let rect = response.response.rect;
        ui.painter().vline(rect.left() + 4.0, rect.y_range(), egui::Stroke::new(3.0, ACCENT));
    }
    ui.add_space(if depth > 0 { 0.0 } else { 6.0 });
}

fn inline(ui: &mut Ui, spans: &[Span], size: f32, clicked: &mut Option<String>) {
    ui.spacing_mut().item_spacing.x = 0.0;
    for Span { text, style, code } in spans {
        let family = if *code {
            FontFamily::Monospace
        } else if style.bold {
            FontFamily::Name(BOLD.into())
        } else {
            FontFamily::Proportional
        };
        let mut rich = RichText::new(text).font(FontId::new(size, family));
        if *code {
            rich = rich.background_color(SURFACE);
        }
        if style.bold {
            rich = rich.color(Color32::WHITE);
        }
        if style.italic {
            rich = rich.italics();
        }
        if style.strike {
            rich = rich.strikethrough();
        }
        let Some(target) = &style.link else {
            ui.label(rich);
            continue;
        };
        let response = ui.link(rich.color(ACCENT)).on_hover_text(target);
        if response.clicked() {
            // Nur Web- und Mail-Adressen gehen ans System; alles andere ist eine Notiz.
            if ["http://", "https://", "mailto:"].iter().any(|scheme| target.starts_with(scheme)) {
                ui.ctx().open_url(OpenUrl::new_tab(target));
            } else {
                *clicked = Some(target.split('#').next().unwrap_or_default().replace("%20", " "));
            }
        }
    }
}
