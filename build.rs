//! Bettet Icon und Versionsinfos in die EXE ein.
fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");
    #[cfg(windows)]
    if let Err(e) = winresource::WindowsResource::new().set_icon("assets/icon.ico").set("ProductName", "ForgeNote").set("FileDescription", "ForgeNote").compile() {
        // Ohne Ressourcen-Compiler (rc.exe/windres) baut die App trotzdem, nur ohne Datei-Icon.
        println!("cargo:warning=Icon nicht eingebettet: {e}");
    }
}
