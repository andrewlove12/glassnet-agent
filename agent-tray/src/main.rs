//! glassnet-tray: the Windows tray helper for GlassNet Agent.
//!
//! It does not change the agent's folder rights and does not write config.toml itself. Every change is the agent's own
//! command (`allow-network`, `uninstall`), run elevated from the installed copy next to this file. The agent validates
//! the subnet with the same rules it uses on read.
//!
//! Modes:
//!   glassnet-tray          the tray icon (left click, or Open, starts the panel)
//!   glassnet-tray --panel  the panel window (started by the tray; prints "quit" when the user quits)

#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod status;

#[cfg(windows)]
mod icon;
#[cfg(windows)]
mod panel;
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
        [flag] if flag == "--panel" => std::process::exit(panel::run()),
        _ => tray::run(),
    }
}

