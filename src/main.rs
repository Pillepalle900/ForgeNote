//! ForgeNote: lightweight native Markdown notes with wikilinks and a graph view.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod graph;
mod preview;
mod raster;
mod ui;
mod vault;
mod window;

fn main() {
    if let Err(e) = window::run() {
        // Without a console, the user would only see that nothing happens.
        rfd::MessageDialog::new().set_level(rfd::MessageLevel::Error).set_title("ForgeNote").set_description(format!("ForgeNote had to close: {e}")).show();
        std::process::exit(1);
    }
}
