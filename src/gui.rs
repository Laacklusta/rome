use eframe::egui;
use std::{
    path::PathBuf,
    process::{Command, Stdio},
    sync::mpsc::{self, Receiver, TryRecvError},
    thread,
    time::{SystemTime, UNIX_EPOCH},
};

const BODY: egui::Color32 = egui::Color32::from_rgb(48, 54, 60);
const FACE: egui::Color32 = egui::Color32::from_rgb(246, 242, 230);
const EDGE: egui::Color32 = egui::Color32::from_rgb(202, 201, 194);
const INK: egui::Color32 = egui::Color32::from_rgb(25, 26, 25);
const GREY: egui::Color32 = egui::Color32::from_rgb(120, 121, 116);
const RED: egui::Color32 = egui::Color32::from_rgb(208, 75, 82);
const BLACK: egui::Color32 = egui::Color32::from_rgb(15, 17, 17);

struct TaskResult { command: String, output: String, success: bool }
pub struct RomeApp {
    port: String, tab: usize, menu_open: bool, add_mode: usize, busy: bool, receiver: Option<Receiver<TaskResult>>,
    log: Vec<String>, last_output: String, status: String,
    firmware: String, flash_list: bool, flash_verbose: bool,
    album: String, song_folder: String, remove_index: String,
    split_input: String, split_output: String, engine_path: String,
    library_path: String, device_songs: Vec<(u16, String)>,
}
impl RomeApp {
    fn discover_engine() -> PathBuf {
        let mut candidates = Vec::new();
        if let Ok(exe) = std::env::current_exe() {
            if let Some(dir) = exe.parent() {
                candidates.push(dir.join("engine"));
                candidates.push(dir.join("resources").join("engine"));
                if let Some(parent) = dir.parent() { candidates.push(parent.join("engine")); }
            }
        }
        if let Ok(cwd) = std::env::current_dir() { candidates.push(cwd.join("engine")); }
        candidates.into_iter().find(|root| {
            root.join("python").join("python.exe").is_file()
                && root.join("python").join("Lib").join("site-packages").join("stem_engine").is_dir()
                && root.join("models").join("hub").join("checkpoints").join("955717e8-8726e21a.th").is_file()
        }).unwrap_or_else(|| std::env::current_exe().ok()
            .and_then(|p| p.parent().map(|d| d.join("engine")))
            .unwrap_or_else(|| PathBuf::from("engine")))
    }
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let mut style = (*cc.egui_ctx.style()).clone();
        style.visuals.dark_mode = false;
        style.visuals.window_fill = BODY;
        style.visuals.panel_fill = BODY;
        style.visuals.override_text_color = Some(INK);
        style.visuals.widgets.inactive.bg_fill = egui::Color32::WHITE;
        style.visuals.widgets.inactive.fg_stroke = egui::Stroke::new(1.0, BLACK);
        style.visuals.widgets.inactive.bg_stroke = egui::Stroke::new(1.0, BLACK);
        style.visuals.widgets.hovered.bg_fill = egui::Color32::WHITE;
        style.visuals.widgets.hovered.fg_stroke = egui::Stroke::new(1.0, BLACK);
        style.visuals.widgets.hovered.bg_stroke = egui::Stroke::new(1.5, BLACK);
        style.visuals.widgets.active.bg_fill = egui::Color32::WHITE;
        style.visuals.widgets.active.fg_stroke = egui::Stroke::new(1.0, BLACK);
        style.visuals.widgets.active.bg_stroke = egui::Stroke::new(1.5, BLACK);
        style.visuals.widgets.noninteractive.fg_stroke = egui::Stroke::new(1.0, INK);
        style.visuals.widgets.noninteractive.bg_fill = FACE;
        style.visuals.widgets.noninteractive.bg_stroke = egui::Stroke::new(1.2, BLACK);
        style.visuals.selection.bg_fill = RED;
        style.visuals.selection.stroke = egui::Stroke::new(1.0, egui::Color32::WHITE);
        style.visuals.extreme_bg_color = egui::Color32::WHITE;
        style.visuals.code_bg_color = egui::Color32::from_rgb(235, 234, 228);
        style.spacing.item_spacing = egui::vec2(12.0, 12.0);
        style.spacing.button_padding = egui::vec2(16.0, 12.0);
        style.text_styles.insert(egui::TextStyle::Body, egui::FontId::proportional(15.0));
        style.text_styles.insert(egui::TextStyle::Button, egui::FontId::proportional(14.0));
        style.text_styles.insert(egui::TextStyle::Small, egui::FontId::proportional(12.0));
        cc.egui_ctx.set_style(style);
        Self {
            port: "COM7".into(), tab: 0, menu_open: false, add_mode: 0, busy: false, receiver: None,
            log: vec!["ROME READY".into()], last_output: String::new(),
            status: "OFFLINE".into(), firmware: String::new(), flash_list: false,
            flash_verbose: false, album: String::new(), song_folder: String::new(),
            remove_index: "0".into(), split_input: String::new(), split_output: "Stem Library".into(),
            engine_path: Self::discover_engine().display().to_string(), library_path: "Stem Library".into(), device_songs: Vec::new(),
        }
    }
    fn stamp() -> String {
        let secs = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs();
        format!("[{}]", secs)
    }
    fn log(&mut self, s: impl Into<String>) { self.log.push(format!("{} {}", Self::stamp(), s.into())); }
    fn run_cli(&mut self, args: Vec<String>, label: &str) {
        if self.busy { return; }
        self.busy = true;
        self.status = "BUSY".into();
        self.log(format!("> rome {}", args.join(" ")));
        let label = label.to_string();
        let (tx, rx) = mpsc::channel();
        self.receiver = Some(rx);
        let port = self.port.trim().to_owned();
        thread::spawn(move || {
            let result = std::env::current_exe().map_err(|e| e.to_string()).and_then(|exe| {
                let mut cmd = Command::new(exe);
                cmd.args(&args);
                if !port.is_empty() && !args.iter().any(|a| a == "--port" || a == "-p") {
                    cmd.args(["--port", &port]);
                }
                cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
                #[cfg(windows)] { use std::os::windows::process::CommandExt; cmd.creation_flags(0x08000000); }
                cmd.output().map_err(|e| e.to_string())
            });
            let (output, success) = match result {
                Ok(out) => {
                    let mut text = String::from_utf8_lossy(&out.stdout).to_string();
                    let err = String::from_utf8_lossy(&out.stderr);
                    if !err.is_empty() { if !text.is_empty() { text.push('\n'); } text.push_str(&err); }
                    if !out.status.success() { text.push_str(&format!("\nExit status: {}", out.status)); }
                    (text, out.status.success())
                },
                Err(e) => (format!("Could not run command: {e}"), false),
            };
            let _ = tx.send(TaskResult { command: label, output, success });
        });
    }
    fn run_splitter(&mut self) {
        if self.busy { return; }
        let root = PathBuf::from(self.engine_path.trim());
        let input = PathBuf::from(self.split_input.trim());
        let output_root = PathBuf::from(self.split_output.trim());
        let track_name = input.file_stem().and_then(|n| n.to_str()).unwrap_or("Untitled").to_string();
        let output = output_root.join(&track_name);
        let python = root.join("python").join("python.exe");
        let package = root.join("python").join("Lib").join("site-packages").join("stem_engine");
        let model = root.join("models").join("hub").join("checkpoints").join("955717e8-8726e21a.th");
        if !python.is_file() || !package.is_dir() || !model.is_file() {
            self.log(format!("Stem Desktop engine incomplete at {}. Expected python/python.exe, stem_engine package, and htdemucs checkpoint.", root.display()));
            self.status = "ENGINE MISSING".into();
            return;
        }
        if !input.is_file() {
            self.log("Choose a valid input audio file before splitting.");
            self.status = "INPUT MISSING".into();
            return;
        }
        if self.split_output.trim().is_empty() {
            self.log("Choose an output folder before splitting.");
            self.status = "OUTPUT MISSING".into();
            return;
        }
        if let Err(e) = std::fs::create_dir_all(&output) {
            self.log(format!("Cannot create output folder: {e}"));
            self.status = "ERROR".into();
            return;
        }

        self.busy = true;
        self.status = "SPLITTING".into();
        self.log(format!("Splitting \"{}\" into library folder {}", track_name, output.display()));
        let (tx, rx) = mpsc::channel();
        self.receiver = Some(rx);
        thread::spawn(move || {
            let script = r#"
import json, os, sys
from pathlib import Path
root = Path(sys.argv[1]).resolve()
models = root / "models"
os.environ["STEM_ENGINE_MODELS"] = str(models)
os.environ["TORCH_HOME"] = str(models)
os.environ["DEMUCS_HOME"] = str(models)
os.environ["STEM_FFMPEG_DIR"] = str(root / "bin")
os.environ["PATH"] = str(root / "bin") + os.pathsep + str(root / "python") + os.pathsep + os.environ.get("PATH", "")
for dll_dir in (root / "python", root / "python" / "DLLs"):
    if dll_dir.is_dir():
        try: os.add_dll_directory(str(dll_dir))
        except (AttributeError, OSError): pass
sys.path.insert(0, str(root / "python" / "Lib" / "site-packages"))
from stem_engine.split import split
def progress(f):
    print(json.dumps({"event":"progress","fraction":f}), flush=True)

def estimate_bpm(drums_path):
    import numpy as np
    import subprocess
    ffmpeg = root / "bin" / "ffmpeg.exe"
    if not ffmpeg.is_file():
        raise RuntimeError("bundled ffmpeg.exe is missing; cannot analyze Demucs drums")
    decoded = subprocess.run(
        [str(ffmpeg), "-v", "error", "-i", str(drums_path), "-ac", "1",
         "-ar", "22050", "-f", "f32le", "pipe:1"],
        stdout=subprocess.PIPE, stderr=subprocess.PIPE, check=True)
    audio = np.frombuffer(decoded.stdout, dtype="<f4")
    sample_rate, frame_size, hop = 22050, 2048, 512
    if audio.size < sample_rate * 8:
        return None
    window = np.hanning(frame_size).astype(np.float32)
    frame_count = 1 + (audio.size - frame_size) // hop
    flux = np.zeros(frame_count, dtype=np.float64)
    previous = None
    for index in range(frame_count):
        start = index * hop
        frame = audio[start:start + frame_size] * window
        spectrum = np.abs(np.fft.rfft(frame))
        if previous is not None:
            flux[index] = np.maximum(spectrum - previous, 0).sum()
        previous = spectrum
    if not np.any(flux):
        return None
    flux -= flux.mean()
    fft_size = 1 << (2 * frame_count - 1).bit_length()
    transformed = np.fft.rfft(flux, n=fft_size)
    correlation = np.fft.irfft(transformed * np.conjugate(transformed), n=fft_size)[:frame_count]
    if correlation[0] <= 0:
        return None
    correlation /= correlation[0]
    best = None
    for bpm_x10 in range(600, 2001):
        bpm = bpm_x10 / 10.0
        lag = int(round(sample_rate * 60.0 / (hop * bpm)))
        if lag < 1 or lag >= frame_count:
            continue
        score = correlation[lag]
        if lag * 2 < frame_count: score += 0.35 * correlation[lag * 2]
        if lag * 3 < frame_count: score += 0.15 * correlation[lag * 3]
        if best is None or score > best[0]:
            best = (score, bpm)
    return None if best is None else best[1]

result = split(sys.argv[2], sys.argv[3], splitter="fast", device="auto", on_progress=progress)
# Tempo is measured from the isolated drum stem, not inferred from audio tags.
drums_candidates = [Path(sys.argv[3]) / "drums.wav"]
drums_candidates += list(Path(sys.argv[3]).rglob("drums.wav"))
drums_path = next((p for p in drums_candidates if p.is_file()), None)
bpm = None
if drums_path is not None:
    try:
        bpm = estimate_bpm(drums_path)
        if bpm is not None:
            (Path(sys.argv[3]) / "BPM.txt").write_text(f"{bpm:.1f}\\n", encoding="utf-8")
    except Exception as exc:
        print(json.dumps({"event":"bpm_warning","message":str(exc)}), flush=True)
print(json.dumps({"event":"result","stems":result["stems"],"model":result["model"],"device":result["device"],"seconds":result["seconds"],"bpm":bpm}), flush=True)
"#;
            let result = Command::new(&python)
                .arg("-c").arg(script)
                .arg(&root).arg(&input).arg(&output)
                .current_dir(&root)
                .env("PYTHONNOUSERSITE", "1")
                .stdout(Stdio::piped()).stderr(Stdio::piped())
                .output();
            let (text, success) = match result {
                Ok(out) => {
                    let mut body = String::from_utf8_lossy(&out.stdout).to_string();
                    let err = String::from_utf8_lossy(&out.stderr);
                    if !err.is_empty() { body.push_str("\n"); body.push_str(&err); }
                    if !out.status.success() { body.push_str(&format!("\nExit status: {}", out.status)); }
                    (body, out.status.success())
                }
                Err(e) => (format!("Could not start Stem Desktop Python runtime: {e}"), false),
            };
            let _ = tx.send(TaskResult { command: format!("Add song: {}", track_name), output: text, success });
        });
    }
    fn poll(&mut self) {
        let Some(rx) = &self.receiver else { return; };
        match rx.try_recv() {
            Ok(r) => {
                self.log(format!("{} — {}", r.command, if r.success { "SUCCESS" } else { "FAILED" }));
                for line in r.output.lines() { self.log(line.to_string()); }
                self.last_output = r.output;
                self.device_songs = Self::parse_device_songs(&self.last_output);
                let refresh_after_device_change = r.success && (r.command == "Remove onboard song" || r.command == "Upload library song");
                self.status = if r.success { "READY".into() } else { "ERROR".into() };
                self.busy = false; self.receiver = None;
                if refresh_after_device_change { self.run(vec!["info".into()], "device library refresh"); }
            },
            Err(TryRecvError::Empty) => {},
            Err(TryRecvError::Disconnected) => {
                self.log("Background command disconnected");
                self.status = "ERROR".into(); self.busy = false; self.receiver = None;
            }
        }
    }
    fn parse_device_songs(output: &str) -> Vec<(u16, String)> {
        let mut songs = Vec::new();
        for line in output.lines() {
            let line = line.trim();
            if !line.starts_with('[') { continue; }
            let Some((idx_text, rest)) = line[1..].split_once(']') else { continue; };
            let Ok(idx) = idx_text.trim().parse::<u16>() else { continue; };
            let rest = rest.trim();
            if rest.starts_with("(deleted)") || !rest.starts_with('"') { continue; }
            if let Some(end) = rest[1..].find('"') {
                songs.push((idx, rest[1..1 + end].to_string()));
            }
        }
        songs
    }
    fn browse(value: &mut String, folder: bool) {
        let picked = if folder { rfd::FileDialog::new().pick_folder() } else { rfd::FileDialog::new().pick_file() };
        if let Some(p) = picked { *value = p.display().to_string(); }
    }
    fn port_args(&self) -> Vec<String> {
        if self.port.trim().is_empty() { vec![] } else { vec!["--port".into(), self.port.trim().into()] }
    }
    fn run(&mut self, mut args: Vec<String>, label: &str) {
        // Clap accepts --port on each device subcommand; keep it next to that subcommand.
        if !self.port.trim().is_empty() && !args.iter().any(|a| a == "--port" || a == "-p") {
            args.push("--port".into()); args.push(self.port.trim().into());
        }
        self.run_cli(args, label);
    }
    fn frame<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
        egui::Frame::new().fill(FACE).stroke(egui::Stroke::new(1.0, EDGE))
            .corner_radius(egui::CornerRadius::same(7)).inner_margin(12.0).show(ui, add).inner
    }
    fn field(ui: &mut egui::Ui, label: &str, value: &mut String) {
        ui.horizontal(|ui| {
            ui.add_sized([150.0, 32.0], egui::Label::new(egui::RichText::new(label).color(INK).strong().size(13.0)));
            egui::Frame::new().fill(egui::Color32::from_rgb(255, 250, 235))
                .stroke(egui::Stroke::new(1.2, BLACK)).corner_radius(egui::CornerRadius::same(6))
                .inner_margin(egui::Margin::symmetric(8, 4)).show(ui, |ui| {
                    ui.add_sized([ui.available_width(), 24.0], egui::TextEdit::singleline(value)
                        .frame(false).desired_width(ui.available_width()));
                });
        });
    }
    fn button_enabled(ui: &mut egui::Ui, label: &str, enabled: bool) -> egui::Response {
        let (rect, response) = ui.allocate_exact_size(egui::vec2(156.0, 46.0),
            if enabled { egui::Sense::click() } else { egui::Sense::hover() });
        let t = ui.ctx().animate_bool_with_time(response.id,
            enabled && (response.hovered() || response.is_pointer_button_down_on()), 0.16);
        let base_top = if enabled { egui::Color32::from_rgb(255, 250, 235) } else { egui::Color32::from_rgb(214, 212, 205) };
        let base_bottom = if enabled { egui::Color32::from_rgb(226, 218, 199) } else { egui::Color32::from_rgb(194, 192, 185) };
        let top = base_top.lerp_to_gamma(egui::Color32::from_rgb(224, 216, 197), t);
        let bottom = base_bottom.lerp_to_gamma(egui::Color32::from_rgb(255, 248, 229), t);
        ui.painter().rect_filled(rect.translate(egui::vec2(0.0, 2.0)), egui::CornerRadius::same(7), egui::Color32::from_black_alpha(if enabled { 35 } else { 12 }));
        let mut mesh = egui::epaint::Mesh::default();
        mesh.colored_vertex(rect.left_top(), top);
        mesh.colored_vertex(rect.right_top(), top);
        mesh.colored_vertex(rect.right_bottom(), bottom);
        mesh.colored_vertex(rect.left_bottom(), bottom);
        mesh.add_triangle(0, 1, 2);
        mesh.add_triangle(0, 2, 3);
        ui.painter().add(egui::Shape::mesh(mesh));
        ui.painter().rect_stroke(rect, egui::CornerRadius::same(7), egui::Stroke::new(1.2, BLACK), egui::StrokeKind::Inside);
        let font_size = (14.0_f32).min(210.0 / label.chars().count().max(1) as f32).max(9.5);
        let color = if enabled { BLACK } else { egui::Color32::from_rgb(90, 90, 86) };
        ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, label,
            egui::FontId::proportional(font_size), color);
        response
    }
    fn button(ui: &mut egui::Ui, label: &str) -> egui::Response {
        Self::button_enabled(ui, label, true)
    }
    fn tabs(&mut self, ui: &mut egui::Ui) {
        let names = ["HOME", "FLASH", "INFO", "FORMAT", "ALBUM", "ADD FOLDER", "REMOVE", "DEVICE LIST", "ADD SONG", "LIBRARY", "LOG"];
        ui.horizontal_wrapped(|ui| {
            for (i, name) in names.iter().enumerate() {
                let selected = self.tab == i;
                let b = ui.add(egui::Button::new(egui::RichText::new(*name).size(12.0).strong()
                    .color(BLACK))
                    .fill(egui::Color32::WHITE)
                    .stroke(egui::Stroke::new(if selected { 2.0 } else { 1.0 }, BLACK))
                    .corner_radius(egui::CornerRadius::same(3)));
                if b.clicked() { self.tab = i; }
            }
        });
    }

}
impl eframe::App for RomeApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll();
        egui::TopBottomPanel::top("device_header").frame(egui::Frame::new().fill(FACE).inner_margin(egui::Margin::symmetric(16, 10))).show(ctx, |ui| {
            ui.horizontal(|ui| {
                if Self::button(ui, "☰").clicked() { self.menu_open = !self.menu_open; }
                ui.label(egui::RichText::new("R").size(22.0).strong().color(RED));
                ui.label(egui::RichText::new("ROME").size(15.0).strong());
                ui.separator();
                ui.label(egui::RichText::new("SP—01").size(11.0).color(GREY));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(egui::RichText::new(&self.status).size(12.0).strong().color(if self.status == "ERROR" { RED } else { GREY }));
                    ui.label(egui::RichText::new("PORT").strong().color(INK));
                    let ports = serialport::available_ports().unwrap_or_default().into_iter().map(|p| p.port_name).collect::<Vec<_>>();
                    egui::Frame::new().fill(egui::Color32::from_rgb(255, 250, 235))
                        .stroke(egui::Stroke::new(1.2, BLACK)).corner_radius(egui::CornerRadius::same(6))
                        .inner_margin(egui::Margin::symmetric(8, 4)).show(ui, |ui| {
                            egui::ComboBox::from_id_salt("serial_port_picker")
                                .selected_text(if self.port.is_empty() { "Select COM port" } else { &self.port })
                                .width(150.0)
                                .show_ui(ui, |ui| {
                                    for name in &ports {
                                        ui.selectable_value(&mut self.port, name.clone(), name);
                                    }
                                });
                        });
                });
            });
        });
        let menu_progress = ctx.animate_bool_with_time(egui::Id::new("navigation_slide_progress"), self.menu_open, 0.24);
        if menu_progress > 0.01 {
            egui::SidePanel::left("main_navigation").resizable(false).exact_width(236.0 * menu_progress)
                .frame(egui::Frame::new().fill(FACE).inner_margin(egui::Margin::same((16.0 * menu_progress).round() as i8)))
                .show(ctx, |ui| {
                    let title_progress = ctx.animate_bool_with_time(egui::Id::new("navigation_title_slide"), self.menu_open, 0.18);
                    ui.add_space((1.0 - title_progress) * 22.0);
                    ui.heading(egui::RichText::new("ROME MENU").strong().color(INK));
                    for (label, destination) in [("HOME",0),("ADD SONG",8),("SONG LIBRARY",9),("DEVICE LOG",10),("FLASH",1),("FORMAT",3),("STEM LIBRARY",9)] {
                        let item_progress = ctx.animate_bool_with_time(egui::Id::new(("navigation_item_slide", destination)), self.menu_open, 0.18);
                        ui.add_space((1.0 - item_progress) * 28.0);
                        if Self::button(ui, label).clicked() {
                            self.tab = destination;
                            self.menu_open = false;
                        }
                    }
                });
        }
        egui::CentralPanel::default().frame(egui::Frame::new().fill(BODY).inner_margin(egui::Margin::same(18))).show(ctx, |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| {
                match self.tab {
                    0 => Self::frame(ui, |ui| {
                        ui.heading(egui::RichText::new("SP-01 CONTROL").size(24.0).strong());
                        ui.label("Your music workspace.");
                        ui.add_space(16.0);
                        ui.horizontal_wrapped(|ui| {
                            if Self::button(ui, "ADD SONG").clicked() { self.tab = 8; }
                            if Self::button(ui, "SONG LIBRARY").clicked() { self.tab = 9; }
                            if Self::button(ui, "DEVICE LOG").clicked() { self.tab = 10; }
                        });
                        ui.horizontal_wrapped(|ui| {
                            if Self::button(ui, "FLASH").clicked() { self.tab = 1; }
                            if Self::button(ui, "FORMAT").clicked() { self.tab = 3; }
                            if Self::button(ui, "DEVICE LOG").clicked() { self.tab = 10; }
                            if Self::button(ui, "SETTINGS").clicked() { self.tab = 11; }
                        });
                    }),
                    1 => Self::frame(ui, |ui| {
                        ui.heading("FLASH");
                        Self::field(ui, "Firmware .bin", &mut self.firmware);
                        ui.horizontal(|ui| {
                            if Self::button(ui, "BROWSE").clicked() { Self::browse(&mut self.firmware, false); }
                            ui.checkbox(&mut self.flash_list, "List bootloader ports");
                            ui.checkbox(&mut self.flash_verbose, "Verbose");
                        });
                        if Self::button(ui, "FLASH FIRMWARE").clicked() {
                            let mut a = vec!["flash".into()];
                            if self.flash_list { a.push("--list".into()); }
                            else {
                                if !self.port.trim().is_empty() { a.extend(["--port".into(), self.port.trim().into()]); }
                                if !self.firmware.trim().is_empty() { a.push(self.firmware.trim().into()); }
                            }
                            if self.flash_verbose { a.push("--verbose".into()); }
                            self.run(a, "flash");
                        }
                    }),
                    2 => Self::frame(ui, |ui| {
                        ui.heading("DEVICE LOG");
                        if Self::button(ui, "READ DEVICE / REFRESH").clicked() { self.run(vec!["info".into()], "device info"); }
                        ui.label("Device information and command output appear here.");
                        ui.separator();
                        ui.horizontal(|ui| {
                            if Self::button(ui, "CLEAR LOG").clicked() { self.log.clear(); }
                            if Self::button(ui, "COPY LOG").clicked() { ctx.copy_text(self.log.join("\\n")); }
                        });
                        egui::ScrollArea::vertical().max_height(520.0).stick_to_bottom(true).show(ui, |ui| {
                            for line in &self.log { ui.label(egui::RichText::new(line).monospace().size(12.0).color(INK)); }
                        });
                    }),
                    3 => Self::frame(ui, |ui| {
                        ui.heading("FORMAT STORAGE");
                        ui.colored_label(RED, "Warning: formatting erases every song on the SP-01.");
                        if Self::button(ui, "FORMAT DISK").clicked() { self.run(vec!["format".into(), "--yes".into()], "format"); }
                    }),
                    4 => Self::frame(ui, |ui| {
                        ui.heading("ALBUM UPLOAD");
                        Self::field(ui, "Album folder", &mut self.album);
                        if Self::button(ui, "BROWSE FOLDER").clicked() { Self::browse(&mut self.album, true); }
                        ui.label("Each track is a subfolder containing drums.wav, bass.wav, vocals.wav and other.wav.");
                        if Self::button(ui, "UPLOAD ALBUM").clicked() {
                            self.run(vec!["album".into(), self.album.clone()], "album upload");
                        }
                    }),
                    5 => Self::frame(ui, |ui| {
                        ui.heading("ADD TRACK FROM FOLDER");
                        Self::field(ui, "Track folder", &mut self.song_folder);
                        if Self::button(ui, "BROWSE FOLDER").clicked() { Self::browse(&mut self.song_folder, true); }
                        ui.label("Select one folder containing drums.wav, bass.wav, vocals.wav and other.wav.");
                        if Self::button(ui, "UPLOAD TRACK").clicked() {
                            self.run(vec!["song".into(), "add-folder".into(), self.song_folder.clone()], "song add-folder");
                        }
                    }),
                    6 => Self::frame(ui, |ui| {
                        ui.heading("REMOVE TRACK");
                        Self::field(ui, "Catalog index", &mut self.remove_index);
                        ui.colored_label(RED, "This permanently removes the selected catalog entry.");
                        if Self::button(ui, "REMOVE TRACK").clicked() {
                            self.run(vec!["song".into(), "rm".into(), self.remove_index.clone()], "song rm");
                        }
                    }),
                    7 => Self::frame(ui, |ui| {
                        ui.heading("DEVICE SONG LIST");
                        if Self::button(ui, "REFRESH LIST").clicked() { self.run(vec!["song".into(), "list".into()], "song list"); }
                    }),
                    8 => Self::frame(ui, |ui| {
                        ui.heading("ADD SONG");
                        ui.horizontal_wrapped(|ui| {
                            for (label, mode) in [("AI SPLIT AUDIO",0),("IMPORT TRACK FOLDER",1),("IMPORT ALBUM",2)] {
                                if Self::button(ui, label).clicked() { self.add_mode = mode; }
                            }
                        });
                        ui.separator();
                        if self.add_mode == 0 {
                        Self::field(ui, "Input audio", &mut self.split_input);
                        if Self::button(ui, "CHOOSE AUDIO").clicked() { Self::browse(&mut self.split_input, false); }
                        ui.label("The song is named after the original audio file and saved automatically in your Stem Library.");
                        self.split_output = self.library_path.clone();
                        let engine_ok = PathBuf::from(&self.engine_path).join("python/python.exe").is_file();
                        ui.colored_label(if engine_ok { egui::Color32::from_rgb(42, 145, 86) } else { RED }, if engine_ok { "AI engine ready" } else { "AI engine not found — check Settings" });
                        ui.label("Splits locally into four stems, detects tempo from drums, and writes BPM.txt.");
                        if Self::button(ui, "ADD SONG").clicked() { self.split_output = self.library_path.clone(); self.run_splitter(); }
                        } else if self.add_mode == 1 {
                            Self::field(ui, "Track folder", &mut self.song_folder);
                            if Self::button(ui, "BROWSE FOLDER").clicked() { Self::browse(&mut self.song_folder, true); }
                            ui.label("Choose a folder containing drums.wav, bass.wav, vocals.wav and other.wav.");
                            if Self::button(ui, "IMPORT TRACK").clicked() { self.run(vec!["song".into(), "add-folder".into(), self.song_folder.clone()], "song add-folder"); }
                        } else {
                            Self::field(ui, "Album folder", &mut self.album);
                            if Self::button(ui, "BROWSE FOLDER").clicked() { Self::browse(&mut self.album, true); }
                            ui.label("Each track should be a subfolder containing its stem WAV files.");
                            if Self::button(ui, "IMPORT ALBUM").clicked() { self.run(vec!["album".into(), self.album.clone()], "album upload"); }
                        }
                    }),
                    9 => Self::frame(ui, |ui| {
                        if self.device_songs.is_empty() && self.last_output.is_empty() && !self.busy {
                            self.run(vec!["info".into()], "device library refresh");
                        }
                        ui.heading("STEM LIBRARY");
                        ui.label("Songs stored locally and on the SP-01.");
                        Self::field(ui, "Library folder", &mut self.library_path);
                        self.split_output = self.library_path.clone();
                        ui.horizontal_wrapped(|ui| {
                            if Self::button(ui, "BROWSE FOLDER").clicked() { Self::browse(&mut self.library_path, true); }
                            if Self::button(ui, "USE SPLIT OUTPUT FOLDER").clicked() { self.library_path = self.split_output.clone(); }
                        });
                        ui.separator();
                        ui.heading("ON SP-01");
                        ui.horizontal(|ui| {
                            if Self::button(ui, "REFRESH DEVICE SONGS").clicked() { self.run(vec!["info".into()], "device library refresh"); }
                            ui.label("Select Remove on a track to delete it from the player.");
                        });
                        if self.device_songs.is_empty() {
                            ui.label("No onboard songs loaded. Refresh the device list to check the SP-01.");
                        } else {
                            let songs = self.device_songs.clone();
                            for (idx, name) in songs {
                                ui.horizontal(|ui| {
                                    ui.label(egui::RichText::new(format!("{name}  ·  #{idx}")).strong().color(INK));
                                    if Self::button(ui, "REMOVE").clicked() {
                                        self.run(vec!["song".into(), "rm".into(), idx.to_string()], "Remove onboard song");
                                    }
                                });
                            }
                        }
                        ui.separator();
                        ui.heading("SPLIT SONGS ON THIS PC");
                        let root = PathBuf::from(self.library_path.trim());
                        if !root.is_dir() {
                            ui.colored_label(RED, "Library folder not found. Choose the folder where split songs are saved.");
                        } else {
                            let mut folders = std::fs::read_dir(&root).ok().into_iter().flatten()
                                .filter_map(Result::ok).filter(|e| e.path().is_dir())
                                .map(|e| e.file_name().to_string_lossy().to_string()).collect::<Vec<_>>();
                            folders.sort_by_key(|v| v.to_lowercase());
                            if folders.is_empty() {
                                ui.label("No split-song folders found yet. Split a song into this folder to populate your library.");
                            }
                            egui::ScrollArea::vertical().max_height(420.0).show(ui, |ui| {
                                for folder in folders {
                                    Self::frame(ui, |ui| {
                                        ui.label(egui::RichText::new(&folder).strong().size(15.0).color(INK));
                                        let dir = root.join(&folder);
                                        let bpm_path = if dir.join("BPM.txt").is_file() { dir.join("BPM.txt") } else { dir.join("bpm.txt") };
                                        let bpm_label = std::fs::read_to_string(&bpm_path).ok().map(|v| v.trim().to_owned()).filter(|v| !v.is_empty()).unwrap_or_else(|| "not detected".into());
                                        ui.label(egui::RichText::new(format!("BPM: {bpm_label}")).color(GREY).size(12.0));
                                        for stem in ["drums.wav", "bass.wav", "vocals.wav", "other.wav"] {
                                            let exists = dir.join(stem).is_file();
                                            ui.horizontal(|ui| {
                                                ui.label(egui::RichText::new(if exists { "●" } else { "○" }).color(if exists { egui::Color32::from_rgb(42, 145, 86) } else { RED }));
                                                ui.label(egui::RichText::new(stem).color(INK).size(12.0));
                                            });
                                        }
                                        let required = ["drums.wav", "bass.wav", "vocals.wav", "other.wav"];
                                        let complete = required.iter().all(|stem| dir.join(stem).is_file());
                                        let already_on_player = self.device_songs.iter()
                                            .any(|(_, onboard)| onboard.eq_ignore_ascii_case(&folder));
                                        let valid_player_name = folder.as_bytes().len() <= 23;
                                        ui.horizontal_wrapped(|ui| {
                                            let label = if already_on_player { "ALREADY ON PLAYER" }
                                                else if !valid_player_name { "NAME TOO LONG (23 BYTE LIMIT)" }
                                                else if !complete { "MISSING STEMS" }
                                                else { "PUSH TO SP-01" };
                                            if Self::button_enabled(ui, label, !already_on_player && valid_player_name && complete && !self.busy).clicked() {
                                                self.run(vec!["song".into(), "add-folder".into(), dir.display().to_string()], "Upload library song");
                                            }
                                            if Self::button(ui, "OPEN SONG FOLDER").clicked() {
                                                #[cfg(target_os = "windows")]
                                                { let _ = Command::new("explorer").arg(&dir).spawn(); }
                                            }
                                        });
                                    });
                                }
                            });
                        }
                    }),
                    10 => Self::frame(ui, |ui| {
                        ui.heading("DEVICE LOG");
                        ui.horizontal(|ui| {
                            if Self::button(ui, "CLEAR LOG").clicked() { self.log.clear(); }
                            if Self::button(ui, "COPY LOG").clicked() { ctx.copy_text(self.log.join("\\n")); }
                        });
                        egui::ScrollArea::vertical().max_height(520.0).stick_to_bottom(true).show(ui, |ui| {
                            for line in &self.log { ui.label(egui::RichText::new(line).monospace().size(12.0).color(INK)); }
                        });
                    }),
                    11 => Self::frame(ui, |ui| {
                        ui.heading("SETTINGS");
                        ui.label("Stable folders used by ROME.");
                        Self::field(ui, "Engine folder", &mut self.engine_path);
                        if Self::button(ui, "AUTO-DETECT ENGINE").clicked() { self.engine_path = Self::discover_engine().display().to_string(); }
                        Self::field(ui, "Library folder", &mut self.library_path);
                        if Self::button(ui, "BROWSE LIBRARY").clicked() { Self::browse(&mut self.library_path, true); }
                    }),
                    _ => Self::frame(ui, |ui| { ui.heading("ROME"); ui.label("Choose a section from the menu."); }),
                }
                if self.tab != 10 && self.tab != 11 {
                    ui.add_space(12.0);
                    Self::frame(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(egui::RichText::new("LAST OUTPUT").size(12.0).strong().color(INK));
                            if Self::button(ui, "OPEN FULL LOG").clicked() { self.tab = 10; }
                        });
                        egui::ScrollArea::vertical().max_height(130.0).show(ui, |ui| {
                            ui.label(egui::RichText::new(if self.last_output.is_empty() { "No command output yet.".into() } else { self.last_output.clone() }).monospace().size(12.0).color(INK));
                        });
                    });
                }
            });
        });
        ctx.request_repaint_after(std::time::Duration::from_millis(100));
    }
}
pub fn run() -> eframe::Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_inner_size([980.0, 820.0])
            .with_min_inner_size([760.0, 680.0]).with_title("ROME — SP-01"),
        ..Default::default()
    };
    eframe::run_native("ROME — SP-01", options, Box::new(|cc| Ok(Box::new(RomeApp::new(cc)))))
}
