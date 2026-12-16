//! glassnet-tray: the Windows tray helper for GlassNet Agent.
//!
//! It does not change the agent's folder rights and does not write config.toml itself. Every change is the agent's own
//! command (`allow-network`, `uninstall`), run elevated from the installed copy next to this file, or a service
//! control change (restart). The agent validates the subnet with the same rules it uses on read.
//!
//! Modes:
//!   glassnet-tray                      the tray icon and menu
//!   glassnet-tray --sheet subnet       themed "Allow a subnet" sheet; prints the CIDR on success
//!   glassnet-tray --sheet remove       themed remove confirmation; prints "yes" on success

#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod status;

#[cfg(windows)]
mod sheet;
#[cfg(windows)]
mod tray;
#[cfg(windows)]
mod win;

#[cfg(not(windows))]
fn main() {
    eprintln!("glassnet-tray is for Windows.");
    std::process::exit(2);
}

#[cfg(windows)]
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.as_slice() {
        [flag, kind] if flag == "--sheet" => {
            let kind = match kind.as_str() {
                "subnet" => sheet::Kind::Subnet,
                "remove" => sheet::Kind::Remove,
                _ => std::process::exit(2),
            };
            let agent = match win::agent_exe() {
                Ok(p) => p,
                Err(e) => {
                    eprintln!("{e}");
                    std::process::exit(2);
                }
            };
            std::process::exit(sheet::run(kind, agent));
        }
        _ => tray::run(),
    }
}
