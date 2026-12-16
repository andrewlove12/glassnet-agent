//! The tray icon and its menu. Status is read through the service control API every few seconds. Everything that needs
//! admin rights runs as the installed agent (or cmd.exe / sc.exe / PING.EXE from System32, by full path) through a UAC
//! prompt, and writes its output to a temp file the user owns, which the tray then reads and deletes.

use crate::sheet;
use crate::status::{elevated_status_params, parse_status_json, parse_status_text, quote_arg, ServiceRow, ServiceState};
use crate::win;
use std::path::{Path, PathBuf};
use std::time::Duration;
use tao::event::{Event, StartCause};
use tao::event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy};
use tray_icon::menu::{Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem, Submenu};
use tray_icon::{Icon, TrayIcon, TrayIconBuilder};

pub enum UserEvent {
    Tick,
    Menu(MenuId),
    Details { name: Option<String>, services: Vec<ServiceRow> },
    Message(String),
    Sheet(sheet::Kind, Option<String>),
}

struct Items {
    header: MenuItem,
    state: MenuItem,
    message: MenuItem,
    services: Submenu,
    allow: MenuItem,
    restart: MenuItem,
    details: MenuItem,
    log: MenuItem,
    remove: MenuItem,
    quit: MenuItem,
}

fn icon() -> Icon {
    // A solid indigo disc (#7C86FF) on a transparent square.
    let size = 32u32;
    let mut rgba = Vec::with_capacity((size * size * 4) as usize);
    for y in 0..size {
        for x in 0..size {
            let dx = x as f32 - 15.5;
            let dy = y as f32 - 15.5;
            if dx * dx + dy * dy <= 14.0 * 14.0 {
                rgba.extend_from_slice(&[0x7C, 0x86, 0xFF, 0xFF]);
            } else {
                rgba.extend_from_slice(&[0, 0, 0, 0]);
            }
        }
    }
    Icon::from_rgba(rgba, size, size).expect("valid icon")
}

fn quoted_path(p: &Path) -> Result<String, String> {
    quote_arg(&p.to_string_lossy())
}

/// Runs `cmd.exe /d /s /c "<command>"` elevated, waits, and returns (exit code, combined output text).
fn elevated_cmd(command: &str, out: &Path) -> Result<(u32, String), String> {
    let cmd = win::system_tool("cmd.exe")?;
    let params = format!("/d /s /c \"{command} > {} 2>&1\"", quoted_path(out)?);
    let code = win::run_elevated(&cmd, &params, true)?;
    let text = std::fs::read_to_string(out).unwrap_or_default();
    let _ = std::fs::remove_file(out);
    Ok((code, text))
}

/// Reads status with one elevated prompt: `status` (name, last result) and `export-status` (service results).
fn load_details(proxy: EventLoopProxy<UserEvent>) {
    let result = (|| -> Result<UserEvent, String> {
        let agent = win::agent_exe()?;
        let status_out = win::temp_file("status");
        let json_out = win::temp_file("status-json");
        let params = elevated_status_params(
            &agent.to_string_lossy(),
            &status_out.to_string_lossy(),
            &json_out.to_string_lossy(),
        )?;
        let cmd = win::system_tool("cmd.exe")?;
        let code = win::run_elevated(&cmd, &params, true)?;
        let text = std::fs::read_to_string(&status_out).unwrap_or_default();
        let json = std::fs::read_to_string(&json_out).unwrap_or_default();
        let _ = std::fs::remove_file(&status_out);
        let _ = std::fs::remove_file(&json_out);
        if code != 0 && json.is_empty() {
            return Err(format!("could not read status (exit {code})"));
        }
        let parsed = parse_status_text(&text);
        let services = parse_status_json(&json).unwrap_or_default();
        Ok(UserEvent::Details { name: parsed.name, services })
    })();
    let event = match result {
        Ok(e) => e,
        Err(msg) => UserEvent::Message(msg),
    };
    let _ = proxy.send_event(event);
}

/// Spawns the themed sheet as a child process and reports its answer back to the event loop.
fn open_sheet(proxy: EventLoopProxy<UserEvent>, kind: sheet::Kind) {
    std::thread::spawn(move || {
        let exe = match std::env::current_exe() {
            Ok(e) => e,
            Err(_) => return,
        };
        let arg = match kind {
            sheet::Kind::Subnet => "subnet",
            sheet::Kind::Remove => "remove",
        };
        let out = std::process::Command::new(exe)
            .args(["--sheet", arg])
            .stdin(std::process::Stdio::null())
            .output();
        let value = match out {
            Ok(o) if o.status.success() => Some(String::from_utf8_lossy(&o.stdout).trim().to_string()),
            _ => None,
        };
        let _ = proxy.send_event(UserEvent::Sheet(kind, value));
    });
}

fn run_in_background(proxy: EventLoopProxy<UserEvent>, work: impl FnOnce() -> Result<String, String> + Send + 'static) {
    std::thread::spawn(move || {
        let msg = match work() {
            Ok(m) => m,
            Err(m) => m,
        };
        let _ = proxy.send_event(UserEvent::Message(msg));
    });
}

pub fn run() {
    let event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();
    let proxy = event_loop.create_proxy();

    {
        let p = proxy.clone();
        MenuEvent::set_event_handler(Some(move |e: MenuEvent| {
            let _ = p.send_event(UserEvent::Menu(e.id));
        }));
    }
    {
        let p = proxy.clone();
        std::thread::spawn(move || loop {
            std::thread::sleep(Duration::from_secs(5));
            if p.send_event(UserEvent::Tick).is_err() {
                break;
            }
        });
    }

    let mut tray: Option<TrayIcon> = None;
    let mut items: Option<Items> = None;
    let mut last_state = ServiceState::Unknown;
    let mut service_items: Vec<MenuItem> = Vec::new();

    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::Wait;
        match event {
            Event::NewEvents(StartCause::Init) => {
                let header = MenuItem::new("GlassNet Agent", false, None);
                let state = MenuItem::new("Checking…", false, None);
                let message = MenuItem::new("", false, None);
                let services = Submenu::new("Services", true);
                let placeholder = MenuItem::new("Load service results first", false, None);
                services.append(&placeholder).ok();
                service_items.push(placeholder);
                let allow = MenuItem::new("Allow a subnet…", true, None);
                let restart = MenuItem::new("Restart service", true, None);
                let details = MenuItem::new("Load service results (admin)…", true, None);
                let log = MenuItem::new("Open log (admin)", true, None);
                let remove = MenuItem::new("Remove service…", true, None);
                let quit = MenuItem::new("Quit tray icon", true, None);
                let menu = Menu::new();
                menu.append_items(&[
                    &header,
                    &state,
                    &message,
                    &PredefinedMenuItem::separator(),
                    &allow,
                    &restart,
                    &details,
                    &services,
                    &log,
                    &PredefinedMenuItem::separator(),
                    &remove,
                    &quit,
                ])
                .ok();
                tray = TrayIconBuilder::new()
                    .with_menu(Box::new(menu))
                    .with_tooltip("GlassNet Agent")
                    .with_icon(icon())
                    .build()
                    .ok();
                items = Some(Items { header, state, message, services, allow, restart, details, log, remove, quit });
            }
            Event::UserEvent(UserEvent::Tick) => {
                let s = win::service_state();
                if s != last_state {
                    last_state = s;
                    if let Some(it) = &items {
                        it.state.set_text(s.label());
                    }
                    if let Some(t) = &tray {
                        let _ = t.set_tooltip(Some(format!("GlassNet Agent: {}", s.label())));
                    }
                }
            }
            Event::UserEvent(UserEvent::Menu(id)) => {
                let Some(it) = &items else { return };
                if id == *it.quit.id() {
                    tray.take();
                    *control_flow = ControlFlow::Exit;
                } else if id == *it.allow.id() {
                    open_sheet(proxy.clone(), sheet::Kind::Subnet);
                } else if id == *it.remove.id() {
                    open_sheet(proxy.clone(), sheet::Kind::Remove);
                } else if id == *it.details.id() {
                    let p = proxy.clone();
                    std::thread::spawn(move || load_details(p));
                } else if id == *it.log.id() {
                    let p = proxy.clone();
                    std::thread::spawn(move || {
                        let dir = std::env::var("ProgramData").unwrap_or_else(|_| "C:\\ProgramData".into());
                        let log = PathBuf::from(dir).join("GlassNet").join("Agent").join("agent.log");
                        let msg = (|| -> Result<String, String> {
                            let notepad = win::system_tool("notepad.exe")?;
                            win::run_elevated(&notepad, &quoted_path(&log)?, false)?;
                            Ok("Opened the log.".into())
                        })()
                        .unwrap_or_else(|m| m);
                        let _ = p.send_event(UserEvent::Message(msg));
                    });
                } else if id == *it.restart.id() {
                    let p = proxy.clone();
                    run_in_background(p, || {
                        win::agent_exe()?; // refuse before any prompt when the install is incomplete
                        let sc = win::system_tool("sc.exe")?;
                        let ping = win::system_tool("PING.EXE")?;
                        let cmd = format!(
                            "{} stop {svc} & {} -n 6 127.0.0.1 >nul & {} start {svc}",
                            quoted_path(&sc)?,
                            quoted_path(&ping)?,
                            quoted_path(&sc)?,
                            svc = win::SERVICE_NAME
                        );
                        let out = win::temp_file("restart");
                        let (code, text) = elevated_cmd(&cmd, &out)?;
                        if code == 0 {
                            Ok("Service restarted.".into())
                        } else {
                            Err(format!("Restart failed (exit {code}). {}", text.trim()))
                        }
                    });
                }
            }
            Event::UserEvent(UserEvent::Sheet(sheet::Kind::Subnet, Some(cidr))) => {
                let p = proxy.clone();
                run_in_background(p, move || {
                    let agent = win::agent_exe()?;
                    let command = format!("{} allow-network {}", quoted_path(&agent)?, quote_arg(&cidr)?);
                    let out = win::temp_file("allow");
                    let (code, text) = elevated_cmd(&command, &out)?;
                    if code == 0 {
                        Ok(format!("Allowed {cidr}. The service picks it up at its next check-in."))
                    } else {
                        Err(format!("Not saved: {}", text.trim()))
                    }
                });
            }
            Event::UserEvent(UserEvent::Sheet(sheet::Kind::Remove, Some(_))) => {
                let p = proxy.clone();
                run_in_background(p, || {
                    let agent = win::agent_exe()?;
                    let command = format!("{} uninstall", quoted_path(&agent)?);
                    let out = win::temp_file("uninstall");
                    let (code, text) = elevated_cmd(&command, &out)?;
                    if code == 0 {
                        Ok("Service removed. Config and token are kept.".into())
                    } else {
                        Err(format!("Not removed: {}", text.trim()))
                    }
                });
            }
            Event::UserEvent(UserEvent::Sheet(_, None)) => {}
            Event::UserEvent(UserEvent::Details { name, services, .. }) => {
                let Some(it) = &items else { return };
                let title = name.map(|n| format!("GlassNet Agent: {n}")).unwrap_or_else(|| "GlassNet Agent".into());
                it.header.set_text(title);
                for old in service_items.drain(..) {
                    let _ = it.services.remove(&old);
                }
                if services.is_empty() {
                    let item = MenuItem::new("No service results yet", false, None);
                    let _ = it.services.append(&item);
                    service_items.push(item);
                }
                for s in &services {
                    let text = match (s.ok, s.latency_ms) {
                        (true, Some(ms)) => format!("{}: up, {ms:.0} ms", s.id),
                        (true, None) => format!("{}: up", s.id),
                        (false, _) => format!("{}: down", s.id),
                    };
                    let item = MenuItem::new(text, false, None);
                    let _ = it.services.append(&item);
                    service_items.push(item);
                }
                it.message.set_text("Service results loaded.");
            }
            Event::UserEvent(UserEvent::Message(msg)) => {
                if let Some(it) = &items {
                    it.message.set_text(msg);
                }
            }
            _ => {}
        }
    });
}
