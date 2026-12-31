//! Embeds the icon and version info in the EXE.
fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");
    #[cfg(windows)]
    if let Err(e) = winresource::WindowsResource::new().set_icon("assets/icon.ico").set("ProductName", "ForgeNote").set("FileDescription", "ForgeNote").compile() {
        // Without a resource compiler (rc.exe/windres) the app still builds, just without a file icon.
        println!("cargo:warning=icon not embedded: {e}");
    }
}
