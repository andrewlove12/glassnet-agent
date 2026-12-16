//! Link flag for the Windows binary. `/DEPENDENTLOADFLAG:0x800` (LOAD_LIBRARY_SEARCH_SYSTEM32) makes the exe's own
//! imports load from System32 only, so a DLL planted next to glassnet-agent.exe is never loaded. It lives here, not in
//! .cargo/config.toml, so every build (CI, the release job, a self-build with the README command) gets it with no
//! extra flags. `/Brepro` makes the PE timestamp and the PDB GUID a hash of the content instead of the clock, so two
//! builds of the same source give the same bytes. Both options are MSVC linker options and apply only to that target.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    let os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let env = std::env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    if os == "windows" && env == "msvc" {
        println!("cargo:rustc-link-arg-bins=/DEPENDENTLOADFLAG:0x800");
        println!("cargo:rustc-link-arg-bins=/Brepro");
    }
}
