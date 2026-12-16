//! The themed sheet: a small window for "Allow a subnet" and for the uninstall confirmation. The tray starts it as a
//! child process, so the tray's event loop never waits on a window. The result goes to stdout:
//!   subnet:  the canonical CIDR, exit 0 (checked by the agent's own `allow-network --dry-run` first)
//!   remove:  "yes", exit 0
//! Cancel, or closing the window, exits 1 and prints nothing.
//! Colours follow the GlassNet iOS theme (dark values): indigo accent #7C86FF, navy base #05060F, bad #FB4B55.

use crate::status::is_plain_argument;
use egui::{Color32, CornerRadius, Frame, Margin, RichText, Stroke};
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::Command;
use std::sync::{Arc, Mutex};

const ACCENT: Color32 = Color32::from_rgb(0x7C, 0x86, 0xFF);
const BASE: Color32 = Color32::from_rgb(0x05, 0x06, 0x0F);
const BAD: Color32 = Color32::from_rgb(0xFB, 0x4B, 0x55);
const SECONDARY: Color32 = Color32::from_rgb(0x99, 0xA1, 0xAF);
const TEXT: Color32 = Color32::from_rgb(0xF1, 0xF2, 0xF8);
/// CREATE_NO_WINDOW: the agent's dry run must not flash a console.
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Subnet,
    Remove,
}

struct Sheet {
    kind: Kind,
    agent: PathBuf,
    text: String,
    error: Option<String>,
    result: Arc<Mutex<Option<String>>>,
    finished: bool,
}

/// Runs the sheet and returns the process exit code: 0 with the result printed, 1 when cancelled.
pub fn run(kind: Kind, agent: PathBuf) -> i32 {
    let result = Arc::new(Mutex::new(None));
    let app = Sheet {
        kind,
        agent,
        text: String::new(),
        error: None,
        result: result.clone(),
        finished: false,
    };
    let title = match kind {
        Kind::Subnet => "Allow a subnet",
        Kind::Remove => "Remove GlassNet Agent",
    };
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(title)
            .with_inner_size([400.0, 260.0])
            .with_resizable(false),
        ..Default::default()
    };
    let ran = eframe::run_native(
        title,
        options,
        Box::new(move |cc| {
            let mut visuals = egui::Visuals::dark();
            visuals.panel_fill = BASE;
            visuals.window_fill = BASE;
            visuals.hyperlink_color = ACCENT;
            visuals.selection.bg_fill = ACCENT;
            cc.egui_ctx.set_visuals(visuals);
            Ok(Box::new(app))
        }),
    );
    if ran.is_err() {
        return 1;
    }
    match result.lock().ok().and_then(|g| g.clone()) {
        Some(value) => {
            println!("{value}");
            0
        }
        None => 1,
    }
}

impl Sheet {
    fn finish(&mut self, ctx: &egui::Context, value: Option<String>) {
        if let Ok(mut slot) = self.result.lock() {
            *slot = value;
        }
        self.finished = true;
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }

    /// Checks the subnet with the agent's own rules, without any admin right or write.
    fn check_subnet(&mut self, ctx: &egui::Context) {
        let text = self.text.trim().to_string();
        if !is_plain_argument(&text) {
            self.error = Some("Enter a subnet such as 192.168.20.0/24.".into());
            return;
        }
        let out = Command::new(&self.agent)
            .args(["allow-network", "--dry-run", &text])
            .creation_flags(CREATE_NO_WINDOW)
            .output();
        match out {
            Ok(o) if o.status.success() => {
                let canonical = String::from_utf8_lossy(&o.stdout).trim().to_string();
                self.finish(ctx, Some(canonical));
            }
            Ok(o) => {
                let msg = String::from_utf8_lossy(&o.stderr).trim().to_string();
                self.error = Some(msg.strip_prefix("error: ").unwrap_or(&msg).to_string());
            }
            Err(e) => self.error = Some(format!("cannot run the agent: {e}")),
        }
    }

}

fn card(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    Frame::new()
            .fill(Color32::from_rgba_unmultiplied(255, 255, 255, 14))
            .stroke(Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(255, 255, 255, 30)))
            .corner_radius(CornerRadius::same(14))
            .inner_margin(Margin::same(16))
            .show(ui, add);
}

impl eframe::App for Sheet {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if self.finished {
            return;
        }
        egui::CentralPanel::default()
            .frame(Frame::new().fill(BASE).inner_margin(Margin::same(16)))
            .show(ctx, |ui| {
                card(ui, |ui| match self.kind {
                    Kind::Subnet => {
                        ui.label(RichText::new("Allow a subnet").size(17.0).strong().color(ACCENT));
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new("Home ranges only. No broader than /16 (IPv4) or /48 (IPv6).")
                                .size(12.0)
                                .color(SECONDARY),
                        );
                        ui.add_space(10.0);
                        let edit = ui.add(
                            egui::TextEdit::singleline(&mut self.text)
                                .hint_text("192.168.20.0/24")
                                .desired_width(f32::INFINITY),
                        );
                        if edit.lost_focus() && ctx.input(|i| i.key_pressed(egui::Key::Enter)) {
                            self.check_subnet(ctx);
                        }
                        if let Some(err) = &self.error {
                            ui.add_space(6.0);
                            ui.label(RichText::new(err).size(12.0).color(BAD));
                        }
                        ui.add_space(12.0);
                        ui.horizontal(|ui| {
                            if ui.button("Cancel").clicked() {
                                self.finish(ctx, None);
                            }
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                let allow = egui::Button::new(RichText::new("Allow").color(Color32::WHITE))
                                    .fill(ACCENT);
                                if ui.add(allow).clicked() {
                                    self.check_subnet(ctx);
                                }
                            });
                        });
                    }
                    Kind::Remove => {
                        ui.label(RichText::new("Remove the service?").size(17.0).strong().color(TEXT));
                        ui.add_space(6.0);
                        ui.label(
                            RichText::new(
                                "The GlassNet Agent service stops and is removed. Your config and token are kept.",
                            )
                            .size(12.0)
                            .color(SECONDARY),
                        );
                        ui.add_space(14.0);
                        ui.horizontal(|ui| {
                            if ui.button("Cancel").clicked() {
                                self.finish(ctx, None);
                            }
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                let remove = egui::Button::new(RichText::new("Remove").color(Color32::WHITE))
                                    .fill(BAD);
                                if ui.add(remove).clicked() {
                                    self.finish(ctx, Some("yes".into()));
                                }
                            });
                        });
                    }
                });
            });
    }
}
