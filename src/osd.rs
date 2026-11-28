use crate::{rgba, Telemetry};
use eframe::egui::{self, Align2, Color32, FontId, Pos2, Vec2, ViewportBuilder, ViewportClass, ViewportId, WindowLevel};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Corner {
    #[default]
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

impl Corner {
    fn label(self) -> &'static str {
        match self {
            Self::TopLeft => "Sol Üst",
            Self::TopRight => "Sağ Üst",
            Self::BottomLeft => "Sol Alt",
            Self::BottomRight => "Sağ Alt",
        }
    }
    fn right(self) -> bool { matches!(self, Self::TopRight | Self::BottomRight) }
    fn bottom(self) -> bool { matches!(self, Self::BottomLeft | Self::BottomRight) }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct OsdSettings {
    pub enabled: bool,
    pub corner: Corner,
    pub font_size: f32,
    pub color: [u8; 4],
    pub fps: bool,
    pub gpu_usage: bool,
    pub gpu_temp: bool,
    pub gpu_clock: bool,
    pub vram: bool,
    pub cpu_usage: bool,
    pub cpu_temp: bool,
    pub cpu_clock: bool,
    pub cpu_cores: bool,
    pub ram: bool,
}

impl Default for OsdSettings {
    fn default() -> Self {
        Self {
            enabled: false, corner: Corner::TopLeft, font_size: 18.0,
            color: [245, 245, 245, 255], fps: true,
            gpu_usage: true, gpu_temp: true, gpu_clock: false, vram: true,
            cpu_usage: true, cpu_temp: true, cpu_clock: false, cpu_cores: false, ram: true,
        }
    }
}

impl OsdSettings {
    pub fn sanitize(&mut self) {
        self.font_size = self.font_size.clamp(12.0, 32.0);
        self.color[3] = 255;
    }

    pub fn lines(&self, t: &Telemetry) -> Vec<String> {
        let mut lines = Vec::new();
        if self.fps {
            lines.push(format!("FPS: {}  ({} ms)", optional(t.fps, |v| format!("{v:.0}")),
                optional(t.frame_ms, |v| format!("{v:.1}"))));
        }
        let mut gpu = Vec::new();
        if self.gpu_usage && t.gpu_available { gpu.push(format!("%{:.0}", t.gpu)); }
        if self.gpu_temp { if let Some(v) = t.gpu_temp { gpu.push(format!("{v}°C")); } }
        if self.gpu_clock { if let Some(v) = t.gpu_mhz { gpu.push(format!("{v} MHz")); } }
        if !gpu.is_empty() { lines.push(format!("GPU: {}", gpu.join(" | "))); }
        if self.vram && t.vram_available {
            lines.push(if t.vram_total > 0.0 {
                format!("VRAM: {:.1} / {:.1} GB (%{:.0})", t.vram_used, t.vram_total, t.vram)
            } else { format!("VRAM: {:.1} / -- GB (%--)", t.vram_used) });
        }
        let mut cpu = Vec::new();
        if self.cpu_usage { cpu.push(format!("%{:.0}", t.cpu)); }
        if self.cpu_temp {
            if let Some(v) = t.cpu_temp { cpu.push(format!("{v:.0}°C")); }
            else if let Some(v) = t.acpi_temp { cpu.push(format!("ACPI: {v:.0}°C")); }
        }
        if self.cpu_clock { cpu.push(format!("{:.2} GHz", t.cpu_ghz)); }
        if !cpu.is_empty() { lines.push(format!("CPU: {}", cpu.join(" | "))); }
        if self.cpu_cores {
            // Logical usage and physical temperature are distinct on SMT processors.
            for (start, chunk) in t.cpu_cores.chunks(2).enumerate() {
                let line = chunk.iter().enumerate().map(|(i, v)| {
                    format!("Core {}: %{v:.0}", start * 2 + i)
                }).collect::<Vec<_>>().join(" | ");
                lines.push(line);
            }
            if !t.physical_core_temps.is_empty() {
                for chunk in t.physical_core_temps.chunks(2) {
                    lines.push(chunk.iter().map(|(label, temp)| format!("{label}: {temp:.0}°C"))
                        .collect::<Vec<_>>().join(" | "));
                }
            }
        }
        if self.ram {
            lines.push(format!("RAM: {:.1} / {:.1} GB (%{:.0})", t.ram_used, t.ram_total, t.ram));
        }
        lines
    }
}

fn optional<T>(value: Option<T>, format: impl FnOnce(T) -> String) -> String {
    value.map(format).unwrap_or_else(|| "--".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selected_metrics_and_missing_values() {
        let settings = OsdSettings { gpu_usage: false, gpu_temp: false, gpu_clock: true,
            vram: false, cpu_usage: false, cpu_temp: false, cpu_clock: false,
            ram: false, ..Default::default() };
        let data = Telemetry { fps: Some(120.0), frame_ms: Some(8.333), ..Default::default() };
        assert_eq!(settings.lines(&data), vec!["FPS: 120  (8.3 ms)"]);
        assert_eq!(settings.lines(&Telemetry::default())[0], "FPS: --  (-- ms)");
    }
}

fn card(ui: &mut egui::Ui, title: &str, body: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::new()
        .fill(Color32::from_rgb(34, 36, 41))
        .corner_radius(8.0)
        .inner_margin(10.0)
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.label(egui::RichText::new(title).strong().color(Color32::from_rgb(143, 193, 255)));
            ui.add_space(3.0);
            body(ui);
        });
    ui.add_space(7.0);
}

pub fn controls(ctx: &egui::Context, settings: &mut OsdSettings, snapshot: &Telemetry) -> bool {
    let mut closed = false;
    ctx.show_viewport_immediate(
        ViewportId::from_hash_of("osd_controls"),
        ViewportBuilder::default().with_title("OSD Kontrol Paneli").with_icon(crate::app_icon())
            .with_inner_size([320.0, 440.0]).with_min_inner_size([320.0, 440.0]),
        |ui, class| {
            let local_ctx = ui.ctx().clone();
            if class != ViewportClass::EmbeddedWindow && local_ctx.input(|i| i.viewport().close_requested()) {
                closed = true;
            }
            egui::CentralPanel::default().frame(egui::Frame::new()
                .fill(Color32::from_rgb(22, 23, 27)).inner_margin(12.0))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.heading("Oyun İçi OSD");
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.button("Kapat").clicked() { closed = true; }
                        });
                    });
                    ui.label(egui::RichText::new("Canlı performans katmanı").small().weak());
                    ui.add_space(6.0);
                    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                        card(ui, "GÖRÜNÜM", |ui| {
                            ui.horizontal(|ui| {
                                ui.label("Oyun İçi OSD'yi Etkinleştir");
                                toggle(ui, &mut settings.enabled);
                            });
                            egui::ComboBox::from_id_salt("osd_corner")
                                .selected_text(settings.corner.label()).show_ui(ui, |ui| {
                                    for c in [Corner::TopLeft, Corner::TopRight, Corner::BottomLeft, Corner::BottomRight] {
                                        ui.selectable_value(&mut settings.corner, c, c.label());
                                    }
                                });
                            ui.add(egui::Slider::new(&mut settings.font_size, 12.0..=32.0).text("Yazı boyutu").integer());
                            ui.horizontal(|ui| {
                                ui.label("Metin rengi");
                                let mut rgb = [settings.color[0], settings.color[1], settings.color[2]];
                                if ui.color_edit_button_srgb(&mut rgb).changed() {
                                    settings.color = [rgb[0], rgb[1], rgb[2], 255];
                                }
                            });
                        });
                        card(ui, "GENEL ÖZET", |ui| {
                            ui.checkbox(&mut settings.fps, "FPS ve Frame Time (ms)");
                            ui.weak(if snapshot.fps.is_some() { "DXGI Present ölçümü aktif" }
                                else { "FPS: -- (oyun / ETW verisi bekleniyor)" });
                        });
                        card(ui, "GPU", |ui| {
                            ui.checkbox(&mut settings.gpu_usage, "GPU kullanımı (%)");
                            ui.checkbox(&mut settings.gpu_temp, "GPU sıcaklığı (°C)");
                            ui.checkbox(&mut settings.gpu_clock, "GPU çekirdek hızı (MHz)");
                            ui.checkbox(&mut settings.vram, "VRAM kullanımı (GB / %)");
                        });
                        card(ui, "CPU", |ui| {
                            ui.checkbox(&mut settings.cpu_usage, "CPU genel kullanımı (%)");
                            ui.checkbox(&mut settings.cpu_temp, "CPU sıcaklığı (°C)");
                            ui.checkbox(&mut settings.cpu_clock, "CPU çekirdek hızı (GHz)");
                            ui.checkbox(&mut settings.cpu_cores, "Tüm çekirdekler ve sıcaklıklar");
                            ui.weak("Sensör yoksa -- gösterilir; fiziksel sıcaklıklar ayrı listelenir.");
                        });
                        card(ui, "BELLEK", |ui| {
                            ui.checkbox(&mut settings.ram, "RAM kullanımı (GB / %)");
                        });
                        ui.weak("Kenarlıksız / pencereli oyun modu önerilir. ETW erişimi ve donanım sensörleri sisteme bağlıdır.");
                        if ui.button("OSD varsayılanları").clicked() { *settings = OsdSettings::default(); }
                    });
                });
        });
    !closed
}

fn toggle(ui: &mut egui::Ui, enabled: &mut bool) {
    let (rect, response) = ui.allocate_exact_size(Vec2::new(34.0, 19.0), egui::Sense::click());
    if response.clicked() { *enabled = !*enabled; }
    let bg = if *enabled { Color32::from_rgb(0, 120, 212) } else { Color32::from_gray(76) };
    ui.painter().rect_filled(rect, 10.0, bg);
    let x = if *enabled { rect.right() - 9.5 } else { rect.left() + 9.5 };
    ui.painter().circle_filled(Pos2::new(x, rect.center().y), 6.8, Color32::WHITE);
    response.on_hover_text(if *enabled { "OSD açık" } else { "OSD kapalı" });
}

pub fn show(ctx: &egui::Context, settings: &OsdSettings, snapshot: &Telemetry) {
    if !settings.enabled || ctx.embed_viewports() { return; }
    let lines = settings.lines(snapshot);
    if lines.is_empty() { return; }
    let font = FontId::proportional(settings.font_size);
    let color = rgba(settings.color);
    let line_height = settings.font_size * 1.35;
    let width = ctx.fonts_mut(|f| lines.iter().map(|line|
        f.layout_no_wrap(line.clone(), font.clone(), color).size().x
    ).fold(0.0, f32::max)) + 8.0;
    let monitor = ctx.input(|i| i.viewport().monitor_size).unwrap_or(Vec2::new(1920.0, 1080.0));
    let size = Vec2::new(width.min((monitor.x - 30.0).max(80.0)), (line_height * lines.len() as f32 + 8.0).min((monitor.y - 30.0).max(40.0)));
    let corner = settings.corner;
    let title = format!("Performans OSD [{}]", std::process::id());
    ctx.show_viewport_deferred(
        ViewportId::from_hash_of("game_osd"),
        ViewportBuilder::default().with_title(title.clone())
            .with_inner_size(size).with_position([15.0, 15.0])
            .with_decorations(false).with_resizable(false).with_transparent(true)
            .with_has_shadow(false)
            .with_window_level(WindowLevel::AlwaysOnTop).with_mouse_passthrough(true)
            .with_active(false).with_taskbar(false).with_drag_and_drop(false),
        move |ui, class| {
            if class == ViewportClass::EmbeddedWindow { return; }
            #[cfg(windows)]
            native::position(&title, corner);
            let painter = ui.painter();
            let rect = ui.max_rect();
            for (index, line) in lines.iter().enumerate() {
                let y = rect.top() + 4.0 + index as f32 * line_height;
                if y + line_height > rect.bottom() + 1.0 { break; }
                let x = if corner.right() { rect.right() - 4.0 } else { rect.left() + 4.0 };
                let align = if corner.right() { Align2::RIGHT_TOP } else { Align2::LEFT_TOP };
                let at = Pos2::new(x, y);
                // Text outline stays readable on both light and dark scenes.
                for delta in [(-1.0,-1.0),(0.0,-1.0),(1.0,-1.0),(-1.0,0.0),(1.0,0.0),(-1.0,1.0),(0.0,1.0),(1.0,1.0)] {
                    painter.text(at + Vec2::new(delta.0, delta.1), align, line, font.clone(), Color32::BLACK);
                }
                painter.text(at, align, line, font.clone(), color);
            }
        });
}

#[cfg(windows)]
mod native {
    use super::Corner;
    use windows::core::PCWSTR;
    use windows::Win32::{
        Foundation::RECT,
        Graphics::Gdi::{GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTOPRIMARY},
        UI::{HiDpi::GetDpiForWindow, WindowsAndMessaging::*},
    };

    pub fn position(title: &str, corner: Corner) {
        let title: Vec<u16> = title.encode_utf16().chain(Some(0)).collect();
        // Winit's mouse_passthrough also sets these flags. Reassert only on our OSD HWND.
        unsafe {
            let Ok(hwnd) = FindWindowW(PCWSTR::null(), PCWSTR(title.as_ptr())) else { return; };
            let mut pid = 0;
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
            if pid != std::process::id() { return; }
            let old = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
            let flags = (WS_EX_TRANSPARENT | WS_EX_LAYERED | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW).0 as isize;
            if old & flags != flags {
                SetWindowLongPtrW(hwnd, GWL_EXSTYLE, old | flags);
            }
            let foreground = GetForegroundWindow();
            let mut foreground_pid = 0;
            if !foreground.is_invalid() { GetWindowThreadProcessId(foreground, Some(&mut foreground_pid)); }
            let target = if foreground_pid == std::process::id() { hwnd } else { foreground };
            let monitor = MonitorFromWindow(target, MONITOR_DEFAULTTOPRIMARY);
            let mut info = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
            if !GetMonitorInfoW(monitor, &mut info).as_bool() { return; }
            let mut rect = RECT::default();
            if GetWindowRect(hwnd, &mut rect).is_err() { return; }
            let margin = (15.0 * GetDpiForWindow(hwnd).max(96) as f32 / 96.0).round() as i32;
            let w = rect.right - rect.left;
            let h = rect.bottom - rect.top;
            let m = info.rcMonitor;
            let x = if corner.right() { (m.right - w - margin).max(m.left) } else { m.left + margin };
            let y = if corner.bottom() { (m.bottom - h - margin).max(m.top) } else { m.top + margin };
            if rect.left != x || rect.top != y || old & flags != flags {
                let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), x, y, 0, 0, SWP_NOSIZE | SWP_NOACTIVATE);
            }
        }
    }
}
