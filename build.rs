//! Embeds the SwiftBridge icon into the Windows executable.

fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut resource = winresource::WindowsResource::new();
        resource.set_icon("assets/icon.ico");
        // A missing resource compiler should not stop anyone from building.
        if let Err(err) = resource.compile() {
            println!("cargo:warning=could not embed the icon: {err}");
        }
    }
}
