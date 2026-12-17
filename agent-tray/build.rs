//! Embeds the GlassNet icon (assets/glassnet.ico, multi-resolution, built from the official NetKit app icon) as
//! glassnet-tray.exe's icon resource. Explorer, the Start menu and desktop shortcuts, and Apps & Features
//! (UninstallDisplayIcon) all read that resource. Windows MSVC builds only; other targets get nothing.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=assets/glassnet.rc");
    println!("cargo:rerun-if-changed=assets/glassnet.ico");
    let os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let env = std::env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    if os == "windows" && env == "msvc" {
        embed_resource::compile("assets/glassnet.rc", embed_resource::NONE)
            .manifest_optional()
            .expect("cannot embed assets/glassnet.ico in glassnet-tray.exe");
    }
}
