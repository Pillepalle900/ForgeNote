//! ForgeNote: schlanke native Markdown-Notizen mit Wikilinks und Graph-Ansicht.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod graph;
mod preview;
mod raster;
mod ui;
mod vault;
mod window;

fn main() {
    if let Err(e) = window::run() {
        // Ohne Konsole sähe man sonst nur, dass nichts passiert.
        rfd::MessageDialog::new().set_level(rfd::MessageLevel::Error).set_title("ForgeNote").set_description(format!("ForgeNote wurde beendet: {e}")).show();
        std::process::exit(1);
    }
}
