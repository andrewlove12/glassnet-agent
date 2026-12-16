//! The GlassNet Agent panel (Windows): the window the tray icon opens. It shows the same sections as the Mac menu, in the
//! same order. It runs as its own process (`glassnet-tray --panel`), so egui's event loop never shares a thread with the
//! tray's.
//!
//! Reads that need the protected folder run elevated in one UAC prompt (status, status.json, networks, service names).
//! Changes are the agent's own commands, run elevated from the installed copy: `allow-network` and `uninstall` (no
//! --purge). The token is never read or shown. Nothing is started by a bare name.
//!
//! Quit prints "quit" on stdout and closes; the tray icon reads that line and exits too.

use crate::icon;
use crate::status::{
    elevated_panel_params, is_plain_argument, panel_services, parse_networks_output, parse_probe_networks_now,
    parse_service_names, parse_status_json, parse_status_text, quote_arg, PanelService,
    ServiceState, Subnets,
};
use crate::win;
use eframe::egui;
use egui::{Color32, CornerRadius, Frame, Margin, RichText, Sense, Stroke};
use std::io::Write;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::{Duration, Instant};

const ACCENT: Color32 = Color32::from_rgb(0x7C, 0x86, 0xFF);
const BASE: Color32 = Color32::from_rgb(0x12, 0x14, 0x1C);
const GOOD: Color32 = Color32::from_rgb(0x4A, 0xDE, 0x80);
const BAD: Color32 = Color32::from_rgb(0xFB, 0x4B, 0x55);
const SECONDARY: Color32 = Color32::from_rgb(0x99, 0xA1, 0xAF);
const TEXT: Color32 = Color32::from_rgb(0xF1, 0xF2, 0xF8);
/// CREATE_NO_WINDOW: the agent's dry run must not flash a console.
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// What the admin read returns: the same fields the Mac panel shows. Never a token.
#[derive(Clone)]
struct Details {
    name: Option<String>,
    last_result: Option<String>,
    services: Vec<PanelService>,
    subnets: Result<Subnets, String>,
}

/// A background job's answer, handled on the UI thread.
enum Job {
    Details(Result<Details, String>),
    /// The canonical subnet written, and the list the agent says is now in effect (when it printed one).
    Allowed(Result<(String, Option<Vec<String>>), String>),
    Uninstalled(Result<(), String>),
}

/// What a click asked for. Collected while drawing, applied after the frame.
#[derive(PartialEq)]
enum Action {
    None,
    Load,
    AllowSubmit,
    AskUninstall,
    CancelUninstall,
    ConfirmUninstall,
    Quit,
}

struct Panel {
    state: ServiceState,
    last_poll: Instant,
    details: Option<Details>,
    busy: bool,
    message: Option<String>,
    subnet_text: String,
    subnet_error: Option<String>,
    confirm_uninstall: bool,
    /// Height last sent to the window, so the window is resized only when the content height changes.
    sent_height: f32,
    tx: Sender<Job>,
    rx: Receiver<Job>,
}

/// Runs the panel window and returns the process exit code.
pub fn run() -> i32 {
    let size = 64u32;
    let icon = egui::IconData { rgba: icon::shield_rgba(size), width: size, height: size };
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("GlassNet Agent")
            .with_inner_size([340.0, 420.0])
            .with_resizable(false)
            .with_icon(icon),
        ..Default::default()
    };
    let ran = eframe::run_native(
        "GlassNet Agent",
        options,
        Box::new(|cc| {
            let mut visuals = egui::Visuals::dark();
            visuals.panel_fill = BASE;
            visuals.window_fill = BASE;
            visuals.hyperlink_color = ACCENT;
            visuals.selection.bg_fill = ACCENT;
            cc.egui_ctx.set_visuals(visuals);
            Ok(Box::new(Panel::new()))
        }),
    );
    if ran.is_err() {
        1
    } else {
        0
    }
}

fn quoted_path(p: &Path) -> Result<String, String> {
    quote_arg(&p.to_string_lossy())
}

/// Runs `cmd.exe /d /s /c "<command> > out 2>&1"` elevated, waits, and returns (exit code, output text).
fn elevated_cmd(command: &str, out: &Path) -> Result<(u32, String), String> {
    let cmd = win::system_tool("cmd.exe")?;
    let params = format!("/d /s /c \"{command} > {} 2>&1\"", quoted_path(out)?);
    let code = win::run_elevated(&cmd, &params, true)?;
    let text = std::fs::read_to_string(out).unwrap_or_default();
    let _ = std::fs::remove_file(out);
    Ok((code, text))
}

/// The admin read: one UAC prompt, four read-only agent commands, four files the user owns. Returns the panel's data.
fn read_details() -> Result<Details, String> {
    let agent = win::agent_exe()?;
    let status_out = win::temp_file("status");
    let json_out = win::temp_file("status-json");
    let nets_out = win::temp_file("networks");
    let names_out = win::temp_file("names");
    let params = elevated_panel_params(
        &agent.to_string_lossy(),
        &status_out.to_string_lossy(),
        &json_out.to_string_lossy(),
        &nets_out.to_string_lossy(),
        &names_out.to_string_lossy(),
    )?;
    let cmd = win::system_tool("cmd.exe")?;
    let code = win::run_elevated(&cmd, &params, true)?;
    let read = |p: &PathBuf| {
        let text = std::fs::read_to_string(p).unwrap_or_default();
        let _ = std::fs::remove_file(p);
        text
    };
    let status_text = read(&status_out);
    let json = read(&json_out);
    let nets = read(&nets_out);
    let names = read(&names_out);
    if json.is_empty() && code != 0 {
        let msg = status_text
            .lines()
            .find_map(|l| l.trim().strip_prefix("error:").map(|s| s.trim().to_string()))
            .unwrap_or_else(|| format!("Could not read the agent (exit {code})."));
        return Err(msg);
    }
    let parsed = parse_status_text(&status_text);
    let rows = parse_status_json(&json).unwrap_or_default();
    Ok(Details {
        name: parsed.name,
        last_result: parsed.last_result,
        services: panel_services(&rows, &parse_service_names(&names)),
        subnets: parse_networks_output(&nets),
    })
}

/// The agent's own check, without admin and without any write. Returns the canonical CIDR or the agent's error text.
fn check_subnet(agent: &Path, text: &str) -> Result<String, String> {
    if !is_plain_argument(text) {
        return Err("Enter a subnet such as 192.168.20.0/24.".into());
    }
    let out = Command::new(agent)
        .args(["allow-network", "--dry-run", text])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| format!("cannot run the agent: {e}"))?;
    if out.status.success() {
        return Ok(String::from_utf8_lossy(&out.stdout).trim().to_string());
    }
    let msg = String::from_utf8_lossy(&out.stderr).trim().to_string();
    Err(msg.strip_prefix("error: ").unwrap_or(&msg).to_string())
}

/// Writes the subnet with the agent's own allow-network, elevated (UAC). The agent checks it again before it writes.
fn allow_elevated(agent: &Path, canonical: &str) -> Result<(String, Option<Vec<String>>), String> {
    let command = format!("{} allow-network {}", quoted_path(agent)?, quote_arg(canonical)?);
    let out = win::temp_file("allow");
    let (code, text) = elevated_cmd(&command, &out)?;
    if code != 0 {
        let msg = text.trim();
        return Err(format!("Not saved: {}", msg.strip_prefix("error: ").unwrap_or(msg)));
    }
    Ok((canonical.to_string(), parse_probe_networks_now(&text)))
}

fn uninstall_elevated() -> Result<(), String> {
    let agent = win::agent_exe()?;
    // The installed agent, run elevated with its own `uninstall` (no --purge): config and token stay.
    let code = win::run_elevated(&agent, "uninstall", true)?;
    if code == 0 {
        Ok(())
    } else {
        Err(format!("Not removed (exit {code})."))
    }
}

impl Panel {
    fn new() -> Self {
        let (tx, rx) = channel();
        Panel {
            state: win::service_state(),
            last_poll: Instant::now(),
            details: None,
            busy: false,
            message: None,
            subnet_text: String::new(),
            subnet_error: None,
            confirm_uninstall: false,
            sent_height: 0.0,
            tx,
            rx,
        }
    }

    /// Installed means the service is registered. Stopped is shown as "Stopped" (red), like the Mac panel.
    fn installed(&self) -> bool {
        self.state != ServiceState::NotInstalled
    }

    fn running(&self) -> bool {
        self.state == ServiceState::Running
    }

    /// Runs `work` on a thread and wakes the window when it answers.
    fn start(&mut self, ctx: &egui::Context, work: impl FnOnce() -> Job + Send + 'static) {
        self.busy = true;
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let job = work();
            let _ = tx.send(job);
            ctx.request_repaint();
        });
    }

    fn drain_jobs(&mut self) {
        while let Ok(job) = self.rx.try_recv() {
            self.busy = false;
            match job {
                Job::Details(Ok(d)) => {
                    self.details = Some(d);
                    self.message = Some("Updated just now.".into());
                }
                Job::Details(Err(e)) => self.message = Some(e),
                Job::Allowed(Ok((cidr, now))) => {
                    self.subnet_text.clear();
                    self.subnet_error = None;
                    if let (Some(d), Some(list)) = (self.details.as_mut(), now) {
                        d.subnets = Ok(Subnets::List(list));
                    }
                    self.message = Some(format!("Allowed {cidr}. The service picks it up at its next check-in."));
                }
                Job::Allowed(Err(e)) => self.message = Some(e),
                Job::Uninstalled(Ok(())) => {
                    self.details = None;
                    self.message = Some("Service removed. Config and token are kept.".into());
                }
                Job::Uninstalled(Err(e)) => self.message = Some(e),
            }
        }
    }

    fn apply(&mut self, action: Action, ctx: &egui::Context) {
        match action {
            Action::None => {}
            Action::Load => {
                self.message = Some("Loading details…".into());
                self.start(ctx, || Job::Details(read_details()));
            }
            Action::AllowSubmit => {
                let text = self.subnet_text.trim().to_string();
                let agent = match win::agent_exe() {
                    Ok(a) => a,
                    Err(e) => {
                        self.subnet_error = Some(e);
                        return;
                    }
                };
                // The agent's own rules first: a refused subnet shows its error and nothing is written.
                match check_subnet(&agent, &text) {
                    Err(e) => self.subnet_error = Some(e),
                    Ok(canonical) => {
                        self.subnet_error = None;
                        self.message = Some("Saving subnet…".into());
                        self.start(ctx, move || Job::Allowed(allow_elevated(&agent, &canonical)));
                    }
                }
            }
            Action::AskUninstall => self.confirm_uninstall = true,
            Action::CancelUninstall => self.confirm_uninstall = false,
            Action::ConfirmUninstall => {
                self.confirm_uninstall = false;
                self.message = Some("Removing…".into());
                self.start(ctx, || Job::Uninstalled(uninstall_elevated()));
            }
            Action::Quit => {
                let mut out = std::io::stdout();
                let _ = writeln!(out, "quit");
                let _ = out.flush();
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
    }

    fn header(&self, ui: &mut egui::Ui) {
        let name = self
            .details
            .as_ref()
            .and_then(|d| d.name.clone())
            .unwrap_or_else(|| "GlassNet Agent".into());
        ui.label(RichText::new(name).size(17.0).strong().color(ACCENT));
        let caption = if self.installed() { "Agent installed" } else { "Agent not installed" };
        ui.label(RichText::new(caption).size(12.0).color(SECONDARY));
        ui.add_space(8.0);
    }

    fn status_card(&self, ui: &mut egui::Ui, action: &mut Action) {
        card(ui, |ui| {
            ui.horizontal(|ui| {
                let (rect, _) = ui.allocate_exact_size(egui::vec2(8.0, 8.0), Sense::hover());
                ui.painter().circle_filled(rect.center(), 4.0, if self.running() { GOOD } else { BAD });
                ui.label(RichText::new(if self.running() { "Running" } else { "Stopped" }).strong().color(TEXT));
            });
            ui.add_space(6.0);
            match &self.details {
                Some(d) => {
                    if let Some(r) = &d.last_result {
                        ui.label(RichText::new(format!("Last check-in: {r}")).size(12.0).color(SECONDARY));
                    }
                    if d.services.is_empty() {
                        ui.label(RichText::new("No service results yet.").size(12.0).color(SECONDARY));
                    }
                    for s in &d.services {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(&s.name).color(TEXT));
                            // A fixed-height row for the right-aligned value: right_to_left in a plain row would take
                            // the whole remaining height and stretch the card.
                            ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), 18.0), egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if s.ok {
                                    let text = s.latency_ms.map(|ms| format!("{ms:.0} ms")).unwrap_or_else(|| "up".into());
                                    ui.label(RichText::new(text).size(12.0).color(GOOD));
                                } else {
                                    ui.label(RichText::new("down").size(12.0).strong().color(BAD));
                                }
                            });
                        });
                    }
                }
                None => {
                    let load = egui::Button::new(RichText::new("Load service results…").color(ACCENT)).frame(false);
                    if ui.add_enabled(!self.busy && self.installed(), load).clicked() {
                        *action = Action::Load;
                    }
                    ui.label(RichText::new("Asks for administrator approval (UAC).").size(12.0).color(SECONDARY));
                }
            }
        });
        ui.add_space(8.0);
    }

    /// Always shown. Before the admin load, the header stays and the load link stays in the service card above (one link).
    fn subnets_card(&self, ui: &mut egui::Ui) {
        card(ui, |ui| {
            ui.label(RichText::new("Allowed subnets").size(13.0).strong().color(TEXT));
            ui.add_space(4.0);
            let Some(d) = &self.details else {
                ui.label(RichText::new("Loads with the service results.").size(12.0).color(SECONDARY));
                return;
            };
            match &d.subnets {
                Ok(Subnets::Default) => {
                    ui.label(RichText::new("This computer's own subnet").size(12.0).color(SECONDARY));
                }
                Ok(Subnets::None) => {
                    ui.label(RichText::new("None").size(12.0).color(SECONDARY));
                }
                Ok(Subnets::List(list)) => {
                    for net in list {
                        ui.label(RichText::new(net).size(12.0).color(TEXT));
                    }
                }
                Err(e) => {
                    ui.label(RichText::new(e).size(12.0).color(BAD));
                }
            }
        });
        ui.add_space(8.0);
    }

    fn allow_card(&mut self, ui: &mut egui::Ui, action: &mut Action) {
        card(ui, |ui| {
            ui.label(RichText::new("Allow a subnet").size(13.0).strong().color(TEXT));
            ui.label(
                RichText::new("Home ranges only, no broader than /16 (IPv4) or /48 (IPv6). Example: 192.168.20.0/24")
                    .size(12.0)
                    .color(SECONDARY),
            );
            ui.add_space(6.0);
            let edit = ui.add(
                egui::TextEdit::singleline(&mut self.subnet_text)
                    .hint_text("192.168.20.0/24")
                    .desired_width(f32::INFINITY),
            );
            if edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                *action = Action::AllowSubmit;
            }
            if let Some(err) = &self.subnet_error {
                ui.label(RichText::new(err).size(12.0).color(BAD));
            }
            ui.add_space(6.0);
            let allow = egui::Button::new(RichText::new("Allow").color(Color32::WHITE)).fill(ACCENT);
            let can = !self.busy && self.installed() && !self.subnet_text.trim().is_empty();
            if ui.add_enabled(can, allow).clicked() {
                *action = Action::AllowSubmit;
            }
        });
        ui.add_space(8.0);
    }

    fn buttons(&self, ui: &mut egui::Ui, action: &mut Action) {
        ui.add_space(4.0);
        if self.installed() {
            let uninstall = egui::Button::new(RichText::new("Uninstall GlassNet Agent").color(BAD)).frame(false);
            if ui.add_enabled(!self.busy, uninstall).clicked() {
                *action = Action::AskUninstall;
            }
            if self.confirm_uninstall {
                card(ui, |ui| {
                    ui.label(RichText::new("Uninstall GlassNet Agent?").size(13.0).strong().color(TEXT));
                    ui.label(
                        RichText::new("The service is removed. Your config and token are kept.")
                            .size(12.0)
                            .color(SECONDARY),
                    );
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if ui.button("Cancel").clicked() {
                            *action = Action::CancelUninstall;
                        }
                        let yes = egui::Button::new(RichText::new("Uninstall").color(Color32::WHITE)).fill(BAD);
                        if ui.add(yes).clicked() {
                            *action = Action::ConfirmUninstall;
                        }
                    });
                });
            }
        }
        ui.add_space(4.0);
        ui.separator();
        let quit = egui::Button::new(RichText::new("Quit GlassNet Agent").color(ACCENT)).frame(false);
        if ui.add(quit).clicked() {
            *action = Action::Quit;
        }
    }
}

fn card(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    Frame::new()
        .fill(Color32::from_rgba_unmultiplied(255, 255, 255, 14))
        .stroke(Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(255, 255, 255, 30)))
        .corner_radius(CornerRadius::same(14))
        .inner_margin(Margin::same(12))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui)
        });
}

impl eframe::App for Panel {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        ctx.request_repaint_after(Duration::from_millis(500));
        if self.last_poll.elapsed() >= Duration::from_secs(2) {
            self.state = win::service_state();
            self.last_poll = Instant::now();
        }
        self.drain_jobs();

        let mut action = Action::None;
        let panel = egui::CentralPanel::default()
            .frame(Frame::new().fill(BASE).inner_margin(Margin::same(14)))
            .show(ctx, |ui| {
                let content = ui.vertical(|ui| {
                    self.header(ui);
                    self.status_card(ui, &mut action);
                    self.subnets_card(ui);
                    self.allow_card(ui, &mut action);
                    self.buttons(ui, &mut action);
                    if let Some(m) = &self.message {
                        ui.add_space(6.0);
                        ui.label(RichText::new(m).size(12.0).color(SECONDARY));
                    }
                });
                content.response.rect.height()
            });
        // The window is only as tall as its content (14 px panel margin above and below).
        let want = (panel.inner + 28.0).ceil();
        if (want - self.sent_height).abs() > 0.5 {
            ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::vec2(340.0, want)));
            self.sent_height = want;
            ctx.request_repaint();
        }
        self.apply(action, ctx);
    }
}
