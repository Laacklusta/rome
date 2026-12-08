use eframe::egui;
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;

const BG: egui::Color32 = egui::Color32::from_rgb(18, 20, 21);
const PANEL: egui::Color32 = egui::Color32::from_rgb(29, 32, 33);
const PANEL_ALT: egui::Color32 = egui::Color32::from_rgb(38, 42, 43);
const TEXT: egui::Color32 = egui::Color32::from_rgb(239, 239, 229);
const MUTED: egui::Color32 = egui::Color32::from_rgb(151, 157, 153);
const ACID: egui::Color32 = egui::Color32::from_rgb(213, 235, 82);
const ORANGE: egui::Color32 = egui::Color32::from_rgb(255, 112, 66);

enum TaskResult { Device(String), Upload(String) }

pub struct RomeApp {
    port: String,
    album_path: String,
    song_path: String,
    status: String,
    device_output: String,
    activity: String,
    busy: bool,
    receiver: Option<Receiver<TaskResult>>,
    selected_tab: usize,
}

impl RomeApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let mut style = (*cc.egui_ctx.style()).clone();
        style.visuals.dark_mode = true;
        style.visuals.window_fill = BG;
        style.visuals.panel_fill = BG;
        style.visuals.override_text_color = Some(TEXT);
        style.visuals.widgets.inactive.bg_fill = PANEL_ALT;
        style.visuals.widgets.hovered.bg_fill = egui::Color32::from_rgb(54, 60, 59);
        style.visuals.widgets.active.bg_fill = ACID;
        style.visuals.selection.bg_fill = ACID;
        style.spacing.item_spacing = egui::vec2(10.0, 10.0);
        cc.egui_ctx.set_style(style);
        Self {
            port: "COM7".into(),
            album_path: String::new(),
            song_path: String::new(),
            status: "NOT CONNECTED".into(),
            device_output: "Connect your SP-01 and select Refresh.".into(),
            activity: "Ready when you are.".into(),
            busy: false,
            receiver: None,
            selected_tab: 0,
        }
    }

    fn start_task(&mut self, args: Vec<String>, upload: bool) {
        if self.busy { return; }
        self.busy = true;
        self.activity = if upload { "Uploading to SP-01…" } else { "Checking device…" }.into();
        let (tx, rx) = mpsc::channel();
        self.receiver = Some(rx);
        let port = self.port.trim().to_owned();
        thread::spawn(move || {
            let exe = std::env::current_exe().expect("cannot locate Rome executable");
            let mut command = Command::new(exe);
            command.args(args);
            if !port.is_empty() { command.args(["--port", &port]); }
            command.stdout(Stdio::piped()).stderr(Stdio::piped());
            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt;
                command.creation_flags(0x08000000);
            }
            let result = command.output().map(|out| {
                let mut text = String::from_utf8_lossy(&out.stdout).to_string();
                text.push_str(&String::from_utf8_lossy(&out.stderr));
                if !out.status.success() {
                    text.push_str(&format!("\nProcess exited with: {}", out.status));
                }
                text
            }).unwrap_or_else(|e| format!("Could not start Rome command: {e}"));
            let _ = tx.send(if upload { TaskResult::Upload(result) } else { TaskResult::Device(result) });
        });
    }

    fn refresh_device(&mut self) {
        self.start_task(vec!["info".into()], false);
    }

    fn upload_album(&mut self) {
        if self.album_path.trim().is_empty() {
            self.activity = "Choose an album folder first.".into();
            return;
        }
        self.start_task(vec!["album".into(), self.album_path.clone()], true);
    }

    fn upload_song_folder(&mut self) {
        if self.song_path.trim().is_empty() {
            self.activity = "Choose a song folder first.".into();
            return;
        }
        self.start_task(vec!["song".into(), "add-folder".into(), self.song_path.clone()], true);
    }

    fn poll_task(&mut self) {
        let Some(rx) = &self.receiver else { return; };
        match rx.try_recv() {
            Ok(TaskResult::Device(output)) => {
                self.device_output = output.clone();
                self.status = if output.to_lowercase().contains("songs:") || output.to_lowercase().contains("disk:") { "DEVICE RESPONDED".into() } else { "CHECK DEVICE".into() };
                self.activity = "Device check finished.".into();
                self.busy = false;
                self.receiver = None;
            }
            Ok(TaskResult::Upload(output)) => {
                self.activity = if output.contains("upload complete") { "Upload complete.".into() } else { "Upload finished — review the log.".into() };
                self.device_output = output;
                self.busy = false;
                self.receiver = None;
            }
            Err(TryRecvError::Empty) => {}
            Err(TryRecvError::Disconnected) => {
                self.activity = "Background task stopped unexpectedly.".into();
                self.busy = false;
                self.receiver = None;
            }
        }
    }

    fn section_title(ui: &mut egui::Ui, eyebrow: &str, title: &str) {
        ui.label(egui::RichText::new(eyebrow).size(10.0).strong().color(ACID));
        ui.label(egui::RichText::new(title).size(24.0).strong().color(TEXT));
    }

    fn action_button(ui: &mut egui::Ui, label: &str) -> egui::Response {
        ui.add_sized([ui.available_width(), 42.0], egui::Button::new(egui::RichText::new(label).strong().color(BG)).fill(ACID).corner_radius(6.0))
    }

    fn panel<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
        egui::Frame::new().fill(PANEL).corner_radius(10.0).inner_margin(16.0).show(ui, add).inner
    }
}

impl eframe::App for RomeApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll_task();
        egui::TopBottomPanel::top("topbar").frame(egui::Frame::new().fill(PANEL).inner_margin(egui::Margin::symmetric(22, 14))).show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("R").size(26.0).strong().color(ACID));
                ui.vertical(|ui| {
                    ui.label(egui::RichText::new("ROME").size(16.0).strong().color(TEXT));
                    ui.label(egui::RichText::new("SP-01 STEM WORKSTATION").size(9.0).strong().color(MUTED));
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(egui::RichText::new("PRIVATE BUILD  /  WINDOWS").size(10.0).color(MUTED));
                    ui.add_space(18.0);
                    ui.label(egui::RichText::new(if self.busy { "● WORKING" } else { "● READY" }).size(11.0).strong().color(if self.busy { ORANGE } else { ACID }));
                });
            });
        });

        egui::SidePanel::left("nav").exact_width(176.0).frame(egui::Frame::new().fill(BG).inner_margin(egui::Margin::same(16))).show(ctx, |ui| {
            ui.add_space(12.0);
            ui.label(egui::RichText::new("WORKSPACE").size(10.0).strong().color(MUTED));
            ui.add_space(10.0);
            for (i, label) in ["Overview", "Upload", "Device", "Activity"].iter().enumerate() {
                let selected = self.selected_tab == i;
                let response = ui.add_sized([ui.available_width(), 38.0], egui::Button::new(egui::RichText::new(*label).strong().color(if selected { ACID } else { TEXT })).fill(if selected { PANEL_ALT } else { BG }).corner_radius(6.0));
                if response.clicked() { self.selected_tab = i; }
            }
            ui.add_space(24.0);
            ui.separator();
            ui.add_space(12.0);
            ui.label(egui::RichText::new("CONNECTED DEVICE").size(9.0).strong().color(MUTED));
            ui.label(egui::RichText::new("TE  /  SP-01").size(14.0).strong().color(TEXT));
            ui.label(egui::RichText::new(&self.status).size(10.0).strong().color(ACID));
            ui.add_space(8.0);
            ui.label(egui::RichText::new("Firmware is left untouched.").size(10.0).color(MUTED));
            ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
                ui.label(egui::RichText::new("ROME  •  PERSONAL EDITION").size(9.0).color(MUTED));
            });
        });

        egui::CentralPanel::default().frame(egui::Frame::new().fill(BG).inner_margin(egui::Margin::same(24))).show(ctx, |ui| {
            match self.selected_tab {
                1 => {
                    Self::section_title(ui, "LIBRARY / TRANSFER", "Upload stems");
                    ui.add_space(16.0);
                    ui.columns(2, |cols| {
                        Self::panel(&mut cols[0], |ui| {
                            ui.label(egui::RichText::new("SINGLE TRACK").size(10.0).strong().color(ACID));
                            ui.label(egui::RichText::new("Upload a stem folder").size(18.0).strong());
                            ui.label(egui::RichText::new("Folder must contain drums.wav, bass.wav, vocals.wav and other.wav.").size(12.0).color(MUTED));
                            ui.add_space(12.0);
                            ui.horizontal(|ui| {
                                ui.add(egui::TextEdit::singleline(&mut self.song_path).hint_text("Choose song folder…").desired_width(ui.available_width()-76.0));
                                if ui.button("Browse").clicked() {
                                    if let Some(p) = rfd::FileDialog::new().pick_folder() { self.song_path = p.display().to_string(); }
                                }
                            });
                            ui.add_space(10.0);
                            if Self::action_button(ui, "UPLOAD TRACK").clicked() { self.upload_song_folder(); }
                        });
                        Self::panel(&mut cols[1], |ui| {
                            ui.label(egui::RichText::new("ALBUM").size(10.0).strong().color(ACID));
                            ui.label(egui::RichText::new("Upload a full album").size(18.0).strong());
                            ui.label(egui::RichText::new("Each track is a subfolder with the four named WAV stems. Tracks upload alphabetically.").size(12.0).color(MUTED));
                            ui.add_space(12.0);
                            ui.horizontal(|ui| {
                                ui.add(egui::TextEdit::singleline(&mut self.album_path).hint_text("Choose album folder…").desired_width(ui.available_width()-76.0));
                                if ui.button("Browse").clicked() {
                                    if let Some(p) = rfd::FileDialog::new().pick_folder() { self.album_path = p.display().to_string(); }
                                }
                            });
                            ui.add_space(10.0);
                            if Self::action_button(ui, "UPLOAD ALBUM").clicked() { self.upload_album(); }
                        });
                    });
                    ui.add_space(16.0);
                    Self::panel(ui, |ui| {
                        ui.label(egui::RichText::new("AI STEM SPLITTING").size(10.0).strong().color(ORANGE));
                        ui.label(egui::RichText::new("Stem Desktop engine integration is the next build step.").size(13.0).color(TEXT));
                        ui.label(egui::RichText::new("This build does not yet expose Split & Upload, so it won't show a fake working control.").size(11.0).color(MUTED));
                    });
                }
                2 => {
                    Self::section_title(ui, "HARDWARE / CONNECTION", "Device");
                    ui.add_space(16.0);
                    Self::panel(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.vertical(|ui| {
                                ui.label(egui::RichText::new("SP-01").size(28.0).strong().color(TEXT));
                                ui.label(egui::RichText::new("USB • CDC SERIAL").size(10.0).strong().color(MUTED));
                            });
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                ui.label(egui::RichText::new(&self.status).size(11.0).strong().color(ACID));
                            });
                        });
                        ui.add_space(14.0);
                        ui.horizontal(|ui| {
                            ui.label("Serial port");
                            ui.add(egui::TextEdit::singleline(&mut self.port).desired_width(120.0));
                            if ui.button("REFRESH DEVICE").clicked() { self.refresh_device(); }
                        });
                        ui.add_space(10.0);
                        ui.label(egui::RichText::new(&self.device_output).monospace().size(11.0).color(MUTED));
                    });
                }
                3 => {
                    Self::section_title(ui, "SYSTEM / OUTPUT", "Activity");
                    ui.add_space(16.0);
                    Self::panel(ui, |ui| {
                        ui.label(egui::RichText::new(&self.activity).size(15.0).strong().color(ACID));
                        ui.add_space(8.0);
                        ui.label(egui::RichText::new(&self.device_output).monospace().size(11.0).color(MUTED));
                    });
                }
                _ => {
                    Self::section_title(ui, "YOUR SP-01 / YOUR STEMS", "Make the player yours.");
                    ui.add_space(16.0);
                    ui.columns(2, |cols| {
                        Self::panel(&mut cols[0], |ui| {
                            ui.label(egui::RichText::new("DEVICE DISPLAY").size(10.0).strong().color(ACID));
                            ui.add_space(6.0);
                            egui::Frame::new().fill(egui::Color32::from_rgb(9, 12, 12)).corner_radius(6.0).inner_margin(16.0).show(ui, |ui| {
                                ui.label(egui::RichText::new("SP-01  /  ROME").size(10.0).strong().color(ACID));
                                ui.add_space(12.0);
                                ui.label(egui::RichText::new("STEM PLAYER").size(24.0).strong().color(TEXT));
                                ui.label(egui::RichText::new("READY FOR YOUR NEXT TRACK").size(9.0).color(MUTED));
                                ui.add_space(12.0);
                                ui.horizontal(|ui| {
                                    for color in [ACID, ORANGE, egui::Color32::from_rgb(87, 180, 194), egui::Color32::from_rgb(177, 144, 210)] {
                                        ui.add_sized([26.0, 5.0], egui::Label::new(egui::RichText::new("━━").color(color)));
                                    }
                                });
                            });
                            ui.add_space(12.0);
                            ui.label(egui::RichText::new("Minimal controls. Maximum focus.").size(12.0).color(MUTED));
                        });
                        Self::panel(&mut cols[1], |ui| {
                            ui.label(egui::RichText::new("QUICK ACTIONS").size(10.0).strong().color(ACID));
                            ui.add_space(8.0);
                            if Self::action_button(ui, "CHECK SP-01").clicked() { self.refresh_device(); }
                            ui.add_space(8.0);
                            if ui.add_sized([ui.available_width(), 42.0], egui::Button::new(egui::RichText::new("OPEN UPLOAD WORKSPACE").strong().color(TEXT)).fill(PANEL_ALT).corner_radius(6.0)).clicked() { self.selected_tab = 1; }
                            ui.add_space(18.0);
                            ui.label(egui::RichText::new("CURRENT TASK").size(10.0).strong().color(MUTED));
                            ui.label(egui::RichText::new(&self.activity).size(14.0).color(TEXT));
                            if self.busy { ui.add(egui::ProgressBar::new(0.35).animate(true).show_percentage()); }
                        });
                    });
                    ui.add_space(16.0);
                    Self::panel(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(egui::RichText::new("DESIGN NOTE").size(10.0).strong().color(ACID));
                            ui.label(egui::RichText::new("TE-inspired industrial minimalism • graphite • warm white • acid accent").size(11.0).color(MUTED));
                        });
                    });
                }
            }
            ui.add_space(14.0);
            ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
                ui.label(egui::RichText::new(&self.activity).size(10.0).color(MUTED));
            });
        });
        ctx.request_repaint_after(std::time::Duration::from_millis(120));
    }
}

pub fn run() -> eframe::Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1120.0, 760.0])
            .with_min_inner_size([860.0, 620.0])
            .with_title("ROME — SP-01 Stem Workstation"),
        ..Default::default()
    };
    eframe::run_native("ROME — SP-01 Stem Workstation", options, Box::new(|cc| Ok(Box::new(RomeApp::new(cc)))))
}
