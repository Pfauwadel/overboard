//! Gives the Windows executable its icon, version and manifest.

fn main() {
    println!("cargo::rerun-if-changed=assets/overboard.ico");
    println!("cargo::rerun-if-changed=assets/overboard.manifest");
    if std::env::var_os("CARGO_CFG_WINDOWS").is_none() {
        return;
    }
    let mut resource = winresource::WindowsResource::new();
    resource
        .set_icon("assets/overboard.ico")
        .set_manifest_file("assets/overboard.manifest")
        .set("ProductName", "Overboard")
        .set("FileDescription", "Overboard")
        .set("LegalCopyright", "Pfauwadel");
    if let Err(error) = resource.compile() {
        // It runs without them.
        println!("cargo::warning=ressources Windows : {error}");
    }
}
