//! The tray icon. Left click (or the menu's Open item) starts the panel window as a child process: `glassnet-tray --panel`.
//! The panel runs in its own process so egui's event loop never shares a thread with the tray's. The tray menu has two
//! items only, Open and Quit, like the Mac menu bar item. The service state is polled every few seconds for the tooltip.
//! When the panel's Quit is chosen, the panel prints "quit" on stdout; the tray reads that line and exits.

use crate::icon;
use crate::status::ServiceState;
use crate::win;
use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tao::event::{Event, StartCause};
use tao::event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy};
use tray_icon::menu::{Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

pub enum UserEvent {
    Tick,
    Menu(MenuId),
    Click,
    PanelQuit,
}

fn tray_icon_image() -> Icon {
    let size = icon::TRAY_SIZE;
    Icon::from_rgba(icon::tray_rgba(), size, size).expect("valid icon")
}

/// Starts the panel unless one is already open. The reader thread watches the panel's stdout: a "quit" line asks the
/// tray to exit; the end of the output means the window closed.
fn open_panel(proxy: EventLoopProxy<UserEvent>, open: Arc<AtomicBool>) {
    if open.swap(true, Ordering::SeqCst) {
        return;
    }
    let exe = match std::env::current_exe() {
        Ok(e) => e,
        Err(_) => {
            open.store(false, Ordering::SeqCst);
            return;
        }
    };
    let child = Command::new(exe)
        .arg("--panel")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn();
    let mut child = match child {
        Ok(c) => c,
        Err(_) => {
            open.store(false, Ordering::SeqCst);
            return;
        }
    };
    let Some(stdout) = child.stdout.take() else {
        open.store(false, Ordering::SeqCst);
        return;
    };
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            if line.trim() == "quit" {
                let _ = proxy.send_event(UserEvent::PanelQuit);
            }
        }
        let _ = child.wait();
        open.store(false, Ordering::SeqCst);
    });
}

pub fn run() {
    let event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();
    let proxy = event_loop.create_proxy();
    let panel_open = Arc::new(AtomicBool::new(false));

    {
        let p = proxy.clone();
        MenuEvent::set_event_handler(Some(move |e: MenuEvent| {
            let _ = p.send_event(UserEvent::Menu(e.id));
        }));
    }
    {
        let p = proxy.clone();
        TrayIconEvent::set_event_handler(Some(move |e: TrayIconEvent| {
            if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = e {
                let _ = p.send_event(UserEvent::Click);
            }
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
    let mut open_id: Option<MenuId> = None;
    let mut quit_id: Option<MenuId> = None;
    let mut last_state = ServiceState::Unknown;

    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::Wait;
        match event {
            Event::NewEvents(StartCause::Init) => {
                let open = MenuItem::new("Open GlassNet Agent", true, None);
                let quit = MenuItem::new("Quit", true, None);
                let menu = Menu::new();
                menu.append_items(&[&open, &PredefinedMenuItem::separator(), &quit]).ok();
                open_id = Some(open.id().clone());
                quit_id = Some(quit.id().clone());
                tray = TrayIconBuilder::new()
                    .with_menu(Box::new(menu))
                    .with_menu_on_left_click(false)
                    .with_tooltip("GlassNet Agent")
                    .with_icon(tray_icon_image())
                    .build()
                    .ok();
            }
            Event::UserEvent(UserEvent::Tick) => {
                let s = win::service_state();
                if s != last_state {
                    last_state = s;
                    if let Some(t) = &tray {
                        let _ = t.set_tooltip(Some(format!("GlassNet Agent: {}", s.label())));
                    }
                }
            }
            Event::UserEvent(UserEvent::Click) => {
                open_panel(proxy.clone(), panel_open.clone());
            }
            Event::UserEvent(UserEvent::Menu(id)) => {
                if Some(&id) == quit_id.as_ref() {
                    tray.take();
                    *control_flow = ControlFlow::Exit;
                } else if Some(&id) == open_id.as_ref() {
                    open_panel(proxy.clone(), panel_open.clone());
                }
            }
            Event::UserEvent(UserEvent::PanelQuit) => {
                tray.take();
                *control_flow = ControlFlow::Exit;
            }
            _ => {}
        }
    });
}
