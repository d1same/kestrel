#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use clap::Parser;
use eframe::egui::{self, Color32, CornerRadius, Margin, RichText, Stroke, Vec2};
use kestrel_agent::{create_control, load_or_create_identity, run_agent, AgentConfig, AgentControl};
use kestrel_proto::{AccessMode, Capabilities};
use std::time::{Duration, Instant};
use sysinfo::System;

#[derive(Parser, Debug, Clone)]
#[command(
    name = "kestrel-quicksupport",
    about = "Tiny zero-install Friends & Family Quick Support helper for Kestrel"
)]
struct Cli {
    #[arg(long, env = "KESTREL_SERVER", default_value = "ws://127.0.0.1:8443/ws/agent")]
    server: String,

    #[arg(long, env = "KESTREL_TOKEN")]
    token: Option<String>,

    #[arg(long, env = "KESTREL_NAME")]
    name: Option<String>,
}

struct QuickSupportApp {
    cli: Cli,
    mode: AccessMode,
    server_url: String,
    token_input: String,
    pairing_code: String,
    expires_at: Instant,
    control: Option<AgentControl>,
    view_control: bool,
    file_transfer: bool,
    clipboard: bool,
    allow_audio: bool,
    chat_draft: String,
    copied_until: Option<Instant>,
    revoked: bool,
    rt: tokio::runtime::Runtime,
}

impl QuickSupportApp {
    fn new(cli: Cli) -> Self {
        let rt = tokio::runtime::Runtime::new().expect("tokio runtime");
        let exe_boot = if std::env::var("KESTREL_ALLOW_FILENAME_BOOTSTRAP")
            .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
            .unwrap_or(false)
        {
            std::env::current_exe()
                .ok()
                .and_then(|p| kestrel_proto::decode_bootstrap_from_path(&p))
        } else {
            None
        };
        let server_url = if cli.server != "ws://127.0.0.1:8443/ws/agent" {
            cli.server.clone()
        } else if let Some(ref b) = exe_boot {
            kestrel_agent::normalize_ws_url(&b.server)
        } else {
            cli.server.clone()
        };
        let token_input = cli
            .token
            .clone()
            .or_else(|| exe_boot.and_then(|b| b.token))
            .unwrap_or_default();
        let mut app = Self {
            server_url,
            token_input,
            cli,
            mode: AccessMode::QuickOneTime,
            pairing_code: kestrel_crypto::generate_pairing_code(),
            expires_at: Instant::now() + Duration::from_secs(600),
            control: None,
            view_control: true,
            file_transfer: false,
            clipboard: true,
            allow_audio: false,
            chat_draft: String::new(),
            copied_until: None,
            revoked: false,
            rt,
        };
        if !app.token_input.trim().is_empty() {
            app.start_agent();
        }
        app
    }

    fn current_caps(&self) -> Capabilities {
        Capabilities {
            view_screen: self.view_control,
            input_control: self.view_control,
            clipboard: self.clipboard,
            file_transfer: self.file_transfer,
            shell: self.mode == AccessMode::Permanent,
            audio: self.allow_audio,
            privacy_curtain: self.mode == AccessMode::Permanent,
            annotation: true,
        }
    }

    fn start_agent(&mut self) {
        if let Some(ctrl) = self.control.take() {
            ctrl.trigger_panic_disconnect();
        }
        self.revoked = false;
        let is_quick = self.mode == AccessMode::QuickOneTime;
        if is_quick {
            self.pairing_code = kestrel_crypto::generate_pairing_code();
            self.expires_at = Instant::now() + Duration::from_secs(600);
        }

        let Ok(identity) = load_or_create_identity(None, is_quick) else {
            return;
        };
        let device_name = self
            .cli
            .name
            .clone()
            .or_else(System::host_name)
            .unwrap_or_else(|| "Friend-PC".into());

        let config = AgentConfig {
            server_ws_url: kestrel_agent::normalize_ws_url(&self.server_url),
            enroll_token: Some(self.token_input.trim().to_string()).filter(|s| !s.is_empty()),
            device_name,
            access_mode: self.mode,
            capabilities: self.current_caps(),
            pairing_code: if is_quick {
                Some(self.pairing_code.clone())
            } else {
                None
            },
            identity_path: None,
            // Never overwrite kestrel-quicksupport.exe with kestrel-agent.exe!
            auto_update: false,
        };

        let (control, disconnect_rx, chat_out_rx) = create_control(&config, &identity);
        let ctrl_clone = control.clone();
        self.control = Some(control);
        self.rt.spawn(async move {
            let _ = run_agent(config, identity, ctrl_clone, disconnect_rx, chat_out_rx).await;
        });
    }

    fn sync_live_caps(&self) {
        if let Some(ref ctrl) = self.control {
            *ctrl.capabilities.lock().unwrap() = self.current_caps();
        }
    }
}

impl Drop for QuickSupportApp {
    fn drop(&mut self) {
        if let Some(ctrl) = self.control.take() {
            ctrl.trigger_panic_disconnect();
        }
    }
}

impl eframe::App for QuickSupportApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        ctx.request_repaint_after(Duration::from_millis(250));

        let bg = Color32::from_rgb(11, 14, 20);
        let card = Color32::from_rgb(19, 24, 34);
        let border = Color32::from_rgb(31, 41, 55);
        let cyan = Color32::from_rgb(34, 211, 238);
        let emerald = Color32::from_rgb(16, 185, 129);
        let danger = Color32::from_rgb(220, 38, 38);
        let muted = Color32::from_rgb(148, 163, 184);

        let mut visuals = egui::Visuals::dark();
        visuals.panel_fill = bg;
        visuals.window_fill = bg;
        ctx.set_visuals(visuals);

        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(bg).inner_margin(Margin::same(20)))
            .show(ctx, |ui| {
                // Header
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.label(
                            RichText::new("Kestrel Quick Support")
                                .size(20.0)
                                .strong()
                                .color(Color32::WHITE),
                        );
                        ui.label(RichText::new("Safe Remote Help").size(12.5).color(muted));
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        egui::Frame::new()
                            .fill(Color32::from_rgba_unmultiplied(16, 185, 129, 24))
                            .stroke(Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(16, 185, 129, 90)))
                            .corner_radius(CornerRadius::same(14))
                            .inner_margin(Margin::symmetric(10, 5))
                            .show(ui, |ui| {
                                ui.label(
                                    RichText::new("End-to-End Encrypted")
                                        .size(11.5)
                                        .strong()
                                        .color(emerald),
                                );
                            });
                    });
                });

                ui.add_space(14.0);

                // Mode Tabs: Quick One-Time vs Permanent Access
                egui::Frame::new()
                    .fill(card)
                    .stroke(Stroke::new(1.0_f32, border))
                    .corner_radius(CornerRadius::same(10))
                    .inner_margin(Margin::same(4))
                    .show(ui, |ui| {
                        ui.columns(2, |cols| {
                            let quick_sel = self.mode == AccessMode::QuickOneTime;
                            let btn_q = egui::Button::new(
                                RichText::new("Quick One-Time Access")
                                    .size(12.5)
                                    .strong()
                                    .color(if quick_sel { cyan } else { muted }),
                            )
                            .fill(if quick_sel {
                                Color32::from_rgba_unmultiplied(34, 211, 238, 28)
                            } else {
                                Color32::TRANSPARENT
                            })
                            .corner_radius(CornerRadius::same(8))
                            .min_size(Vec2::new(cols[0].available_width(), 32.0));
                            if cols[0].add(btn_q).clicked() && !quick_sel {
                                self.mode = AccessMode::QuickOneTime;
                                self.file_transfer = false;
                                if self.control.is_some() {
                                    self.start_agent();
                                }
                            }

                            let perm_sel = self.mode == AccessMode::Permanent;
                            let btn_p = egui::Button::new(
                                RichText::new("Permanent Access")
                                    .size(12.5)
                                    .strong()
                                    .color(if perm_sel { cyan } else { muted }),
                            )
                            .fill(if perm_sel {
                                Color32::from_rgba_unmultiplied(34, 211, 238, 28)
                            } else {
                                Color32::TRANSPARENT
                            })
                            .corner_radius(CornerRadius::same(8))
                            .min_size(Vec2::new(cols[1].available_width(), 32.0));
                            if cols[1].add(btn_p).clicked() && !perm_sel {
                                self.mode = AccessMode::Permanent;
                                self.file_transfer = true;
                                if self.control.is_some() {
                                    self.start_agent();
                                }
                            }
                        });
                    });

                ui.add_space(6.0);
                let subtitle = if self.mode == AccessMode::QuickOneTime {
                    "Auto-closes & deletes session on disconnect • Zero installation"
                } else {
                    "Saves trusted Ed25519 identity for unattended remote access"
                };
                ui.vertical_centered(|ui| {
                    ui.label(RichText::new(subtitle).size(11.5).color(muted));
                });

                ui.add_space(12.0);

                // Pairing Code or Permanent Connection Card
                egui::Frame::new()
                    .fill(card)
                    .stroke(Stroke::new(1.0_f32, border))
                    .corner_radius(CornerRadius::same(12))
                    .inner_margin(Margin::same(16))
                    .show(ui, |ui| {
                        ui.set_min_width(ui.available_width());
                        if self.control.is_none() {
                            ui.label(RichText::new("Relay Server URL").size(11.5).color(muted));
                            ui.text_edit_singleline(&mut self.server_url);
                            ui.add_space(6.0);
                            ui.label(RichText::new("Invite / Enrollment Token").size(11.5).color(muted));
                            ui.text_edit_singleline(&mut self.token_input);
                            ui.add_space(10.0);
                            let connect_btn = egui::Button::new(
                                RichText::new("Start Encrypted Help Session")
                                    .strong()
                                    .color(bg),
                            )
                            .fill(cyan)
                            .corner_radius(CornerRadius::same(8))
                            .min_size(Vec2::new(ui.available_width(), 36.0));
                            if ui.add(connect_btn).clicked() {
                                self.start_agent();
                            }
                        } else if self.mode == AccessMode::QuickOneTime {
                            let formatted = format!(
                                "{}  {}",
                                &self.pairing_code[..3],
                                &self.pairing_code[3..]
                            );
                            ui.vertical_centered(|ui| {
                                ui.horizontal(|ui| {
                                    ui.add_space(36.0);
                                    ui.label(
                                        RichText::new(&formatted)
                                            .size(34.0)
                                            .strong()
                                            .monospace()
                                            .color(Color32::WHITE),
                                    );
                                    ui.add_space(10.0);
                                    let copied = self
                                        .copied_until
                                        .map(|t| t > Instant::now())
                                        .unwrap_or(false);
                                    if ui
                                        .button(if copied { "Copied!" } else { "Copy" })
                                        .clicked()
                                    {
                                        ctx.copy_text(self.pairing_code.clone());
                                        self.copied_until =
                                            Some(Instant::now() + Duration::from_secs(2));
                                    }
                                });
                                let rem = self
                                    .expires_at
                                    .saturating_duration_since(Instant::now())
                                    .as_secs();
                                let has_active_session = self
                                    .control
                                    .as_ref()
                                    .and_then(|c| c.status.lock().unwrap().active_controller.clone())
                                    .is_some();
                                if rem == 0 && !has_active_session && self.control.is_some() {
                                    if let Some(ctrl) = self.control.take() {
                                        ctrl.trigger_panic_disconnect();
                                    }
                                    self.revoked = true;
                                }
                                ui.label(
                                    RichText::new(if rem == 0 && !has_active_session {
                                        "Pairing code expired — restart for a fresh code".to_string()
                                    } else {
                                        format!("Expires in {:02}:{:02}", rem / 60, rem % 60)
                                    })
                                    .size(12.0)
                                    .color(if rem == 0 && !has_active_session {
                                        danger
                                    } else {
                                        muted
                                    }),
                                );
                            });
                        } else {
                            let status = self
                                .control
                                .as_ref()
                                .map(|c| c.status.lock().unwrap().clone());
                            ui.vertical_centered(|ui| {
                                ui.label(
                                    RichText::new("Permanent Unattended Access Active")
                                        .size(15.0)
                                        .strong()
                                        .color(emerald),
                                );
                                if let Some(st) = status {
                                    ui.label(
                                        RichText::new(format!("Device ID: {}", st.device_id))
                                            .monospace()
                                            .size(12.0)
                                            .color(muted),
                                    );
                                }
                            });
                        }

                        if let Some(ref ctrl) = self.control {
                            let st = ctrl.status.lock().unwrap().clone();
                            ui.add_space(6.0);
                            ui.vertical_centered(|ui| {
                                let col = if st.connected { emerald } else { cyan };
                                ui.label(RichText::new(st.status_text).size(12.0).color(col));
                            });
                        }
                    });

                ui.add_space(12.0);

                // Granular Consent Toggles
                egui::Frame::new()
                    .fill(card)
                    .stroke(Stroke::new(1.0_f32, border))
                    .corner_radius(CornerRadius::same(12))
                    .inner_margin(Margin::same(14))
                    .show(ui, |ui| {
                        let mut changed = false;
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("Screen View & Control").color(Color32::WHITE));
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                changed |= ui.checkbox(&mut self.view_control, "").changed();
                            });
                        });
                        ui.separator();
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("File Transfer").color(Color32::WHITE));
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                changed |= ui.checkbox(&mut self.file_transfer, "").changed();
                            });
                        });
                        ui.separator();
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("Clipboard Sync").color(Color32::WHITE));
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                changed |= ui.checkbox(&mut self.clipboard, "").changed();
                            });
                        });
                        ui.separator();
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("System Audio").color(Color32::WHITE));
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                changed |= ui.checkbox(&mut self.allow_audio, "").changed();
                            });
                        });
                        if changed {
                            self.sync_live_caps();
                        }
                    });

                // Live mini support chat when messages exist
                if let Some(ref ctrl) = self.control {
                    let msgs = ctrl.status.lock().unwrap().chat_messages.clone();
                    if !msgs.is_empty() {
                        ui.add_space(8.0);
                        egui::Frame::new()
                            .fill(card)
                            .stroke(Stroke::new(1.0_f32, border))
                            .corner_radius(CornerRadius::same(10))
                            .inner_margin(Margin::same(10))
                            .show(ui, |ui| {
                                for (sender, text) in msgs.iter().rev().take(3).rev() {
                                    ui.label(
                                        RichText::new(format!("{}: {}", sender, text))
                                            .size(12.0)
                                            .color(Color32::WHITE),
                                    );
                                }
                                ui.horizontal(|ui| {
                                    let resp = ui.text_edit_singleline(&mut self.chat_draft);
                                    if (ui.button("Send").clicked()
                                        || (resp.lost_focus()
                                            && ui.input(|i| i.key_pressed(egui::Key::Enter))))
                                        && !self.chat_draft.trim().is_empty()
                                    {
                                        let _ = ctrl
                                            .chat_out_tx
                                            .send(self.chat_draft.trim().to_string());
                                        self.chat_draft.clear();
                                    }
                                });
                            });
                    }
                }

                ui.add_space(16.0);

                // Panic Kill Switch
                let kill_btn = egui::Button::new(
                    RichText::new("Instant Disconnect & Revoke")
                        .size(14.0)
                        .strong()
                        .color(Color32::WHITE),
                )
                .fill(danger)
                .corner_radius(CornerRadius::same(10))
                .min_size(Vec2::new(ui.available_width(), 44.0));

                if ui.add(kill_btn).clicked() {
                    if let Some(ctrl) = self.control.take() {
                        ctrl.trigger_panic_disconnect();
                    }
                    self.revoked = true;
                }

                if self.revoked {
                    ui.add_space(6.0);
                    ui.vertical_centered(|ui| {
                        ui.label(
                            RichText::new("Session severed & ephemeral keys wiped.")
                                .size(12.0)
                                .color(emerald),
                        );
                    });
                }
            });
    }
}

fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    let app_icon = std::sync::Arc::new(egui::IconData {
        rgba: include_bytes!("../../../assets/kestrel-icon-64.rgba").to_vec(),
        width: 64,
        height: 64,
    });
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([430.0, 560.0])
            .with_min_inner_size([380.0, 500.0])
            .with_icon(app_icon)
            .with_title("Kestrel Quick Support"),
        ..Default::default()
    };
    eframe::run_native(
        "Kestrel Quick Support",
        options,
        Box::new(move |_cc| Ok(Box::new(QuickSupportApp::new(cli)))),
    )
    .map_err(|e| anyhow::anyhow!("eframe error: {}", e))?;
    Ok(())
}
