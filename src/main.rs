// DisplayPush: shows live PC stats on a small round USB screen.

mod panel;
mod picture;
mod pusher;
mod render;
mod sensors;
mod serial;
mod settings;
mod speed;

use std::f32::consts::TAU;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, TryRecvError};
use std::sync::Arc;

use eframe::egui;
use picture::{BackImage, Picture};
use egui::{
    Align, Color32, ColorImage, Event, FontId, Frame,
    Layout, Pos2, Rect, RichText, Rounding, Sense, Stroke, Ui, Vec2, ViewportCommand,
};

const BRIGHTNESS_DEFAULT: u8 = 200;
// The usage gauge, as fractions of the screen width. It sweeps three quarters
// of a circle and leaves the gap at the bottom for the temperature.
const GAUGE_RADIUS: f32 = 0.395;
const GAUGE_THICKNESS: f32 = 0.05;
const GAUGE_START: f32 = TAU * 3.0 / 8.0;
const GAUGE_SWEEP: f32 = TAU * 3.0 / 4.0;
// Starting colors for a new theme.
const NEW_THEME_BACK: Color32 = Color32::from_rgb(0x10, 0x18, 0x20);
const NEW_THEME_FRONT: Color32 = Color32::from_rgb(0xff, 0xb3, 0x47);

const BG_DARK: Color32 = Color32::from_rgb(0x0b, 0x12, 0x1e);
const PANEL_BG: Color32 = Color32::from_rgb(0x12, 0x1b, 0x2b);
const SIDEBAR_BG: Color32 = Color32::from_rgb(0x08, 0x0f, 0x1a);
const ACCENT: Color32 = Color32::from_rgb(0x2e, 0xc1, 0xff);
const ACCENT_DIM: Color32 = Color32::from_rgb(0x1a, 0x6c, 0x92);
const TEXT: Color32 = Color32::from_rgb(0xe6, 0xef, 0xf7);
const TEXT_DIM: Color32 = Color32::from_rgb(0x8b, 0x9a, 0xaf);
const DIVIDER: Color32 = Color32::from_rgb(0x1c, 0x28, 0x3c);

#[derive(Copy, Clone, PartialEq, Eq)]
enum Page {
    Home,
    DeviceManager,
    ThemeShop,
    ThemeEditor,
    Settings,
    About,
}

#[derive(Clone)]
struct ThemeEntry {
    name: String,
    front: Color32,
    back: Color32,
    /// Drawn over the background color.
    image: Option<BackImage>,
    widgets: ThemeWidgets,
    custom: bool,
}

#[derive(Clone)]
struct ThemeWidgets {
    show_cpu_arc: bool,
    show_percent: bool,
    show_clock: bool,
    show_temp: bool,
    show_ram: bool,
    show_ticks: bool,
    label: String,
}

impl Default for ThemeWidgets {
    fn default() -> Self {
        Self {
            show_cpu_arc: true,
            show_percent: true,
            show_clock: false,
            show_temp: true,
            show_ram: false,
            show_ticks: true,
            label: String::from("CPU"),
        }
    }
}

struct EditDraft {
    editing_index: Option<usize>, // index into custom_themes, or None for new
    name: String,
    back: Color32,
    front: Color32,
    image: Option<BackImage>,
    /// A picture being chosen and read in the background.
    picking: Option<Receiver<Result<Picture, String>>>,
    picture_error: Option<String>,
    widgets: ThemeWidgets,
}

impl EditDraft {
    fn new_blank() -> Self {
        Self {
            editing_index: None,
            name: String::from("My Theme"),
            back: NEW_THEME_BACK,
            front: NEW_THEME_FRONT,
            image: None,
            picking: None,
            picture_error: None,
            widgets: ThemeWidgets::default(),
        }
    }
    fn from_theme(index: usize, t: &ThemeEntry) -> Self {
        Self {
            editing_index: Some(index),
            name: t.name.clone(),
            back: t.back,
            front: t.front,
            image: t.image.clone(),
            picking: None,
            picture_error: None,
            widgets: t.widgets.clone(),
        }
    }
    fn to_theme(&self) -> ThemeEntry {
        ThemeEntry {
            name: self.name.clone(),
            front: self.front,
            back: self.back,
            image: self.image.clone(),
            widgets: self.widgets.clone(),
            custom: true,
        }
    }

    /// Reads `path`, or asks for a file first.
    fn choose_picture(&mut self, path: Option<PathBuf>) {
        let (tx, rx) = channel();
        self.picking = Some(rx);
        self.picture_error = None;
        std::thread::spawn(move || {
            let chosen = path.or_else(|| {
                rfd::FileDialog::new()
                    .set_title("Choose a picture")
                    .add_filter("Pictures (PNG, JPG)", &["png", "jpg", "jpeg"])
                    .pick_file()
            });
            // No answer means the user canceled.
            if let Some(path) = chosen {
                let _ = tx.send(Picture::import(&path));
            }
        });
    }

    /// Takes the chosen picture once it has been read.
    fn check_picture(&mut self) {
        let Some(rx) = &self.picking else { return };
        match rx.try_recv() {
            Ok(Ok(picture)) => self.image = Some(BackImage::new(Arc::new(picture))),
            Ok(Err(e)) => self.picture_error = Some(e),
            Err(TryRecvError::Disconnected) => {}
            Err(TryRecvError::Empty) => return,
        }
        self.picking = None;
    }
}

#[derive(Clone, Debug, PartialEq)]
struct AppConfig {
    /// 0 (dark) to 255 (full).
    brightness: u8,
    /// 0 none, 1 horizontal, 2 vertical, 3 both.
    flip: u8,
    /// Clockwise degrees: 0, 90, 180 or 270.
    rotate: i32,
    fahrenheit: bool,
    /// Added to the normal one-second update interval.
    extra_delay_ms: u32,
    theme_index: usize,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            brightness: BRIGHTNESS_DEFAULT,
            flip: 0,
            rotate: 0,
            fahrenheit: false,
            extra_delay_ms: 0,
            theme_index: 0,
        }
    }
}

enum Import {
    None,
    /// Choosing or reading the file in the background.
    Reading(Receiver<Result<ThemeEntry, String>>),
    /// Waiting for the user to look at it and decide.
    Preview(Box<ThemeEntry>),
}

struct App {
    page: Page,
    cfg: AppConfig,
    link: serial::Link,
    themes: Vec<ThemeEntry>,
    custom_themes: Vec<ThemeEntry>,
    draft: EditDraft,
    user_themes_path: PathBuf,
    saver: settings::Saver,
    /// Why the last save failed, if it did.
    save_error: Option<String>,
    import: Import,
    /// An export being saved in the background.
    exporting: Option<Receiver<Result<String, String>>>,
    /// How the last import or export went.
    file_note: Option<Result<String, String>>,
    sensors: sensors::Sensors,
    screenshot: Option<ScreenshotRequest>,
    pusher: pusher::Pusher,
}

// How often Device Manager re-lists the COM ports (catches unplug/replug).
const PORT_REFRESH: std::time::Duration = std::time::Duration::from_secs(2);

struct ScreenshotRequest {
    path: PathBuf,
    frames_needed: u32,
    frames_drawn: u32,
    saved: bool,
}

impl App {
    fn new(screenshot: Option<PathBuf>) -> Self {
        let themes = built_in_themes();
        let sensors = sensors::Sensors::start();
        let folder = settings::data_folder();
        let copy_error = settings::bring_over_old_files(&folder)
            .err()
            .map(|e| format!("Couldn't copy your DisplayDeck settings and themes: {e}"));
        let user_themes_path = folder.join("themes.json");
        let (custom_themes, load_error) = panel::load_list(&user_themes_path);
        let settings_path = folder.join("settings.txt");
        let all: Vec<&ThemeEntry> = themes.iter().chain(&custom_themes).collect();
        let cfg = settings::from_text(
            &std::fs::read_to_string(&settings_path).unwrap_or_default(),
            &all,
        );
        let saver = settings::Saver::new(settings_path, settings::to_text(&cfg, &all));
        Self {
            page: Page::Home,
            cfg,
            link: serial::Link::default(),
            themes,
            custom_themes,
            draft: EditDraft::new_blank(),
            user_themes_path,
            saver,
            save_error: load_error.or(copy_error),
            import: Import::None,
            exporting: None,
            file_note: None,
            screenshot: screenshot.map(|path| ScreenshotRequest {
                path,
                frames_needed: 400,
                frames_drawn: 0,
                saved: false,
            }),
            pusher: pusher::Pusher::new(sensors.clone()),
            sensors,
        }
    }

    fn current_theme(&self) -> &ThemeEntry {
        let total = self.themes.len() + self.custom_themes.len();
        let idx = self.cfg.theme_index % total.max(1);
        if idx < self.themes.len() {
            &self.themes[idx]
        } else {
            &self.custom_themes[idx - self.themes.len()]
        }
    }

    fn settings_text(&self) -> String {
        let all: Vec<&ThemeEntry> = self.themes.iter().chain(&self.custom_themes).collect();
        settings::to_text(&self.cfg, &all)
    }

    fn note_save(&mut self, what: &str, result: std::io::Result<()>) {
        self.save_error = result.err().map(|e| format!("Couldn't save your {what}: {e}"));
    }

    /// `replaced` is the old version of a theme that was changed or deleted.
    fn save_themes(&mut self, replaced: Option<ThemeEntry>) {
        let folder = picture::folder_for(&self.user_themes_path);
        let mut result = panel::save_list(&self.user_themes_path, &self.custom_themes);
        if let Some(image) = replaced.and_then(|t| t.image).filter(|_| result.is_ok()) {
            let file = &image.picture.file;
            result = picture::remove_if_unused(&folder, file, &self.custom_themes);
        }
        self.note_save("themes", result);
    }

    /// Reads a theme file, or asks for one first. The user sees a preview
    /// before anything is added.
    fn import_theme(&mut self, path: Option<PathBuf>) {
        let (tx, rx) = channel();
        self.import = Import::Reading(rx);
        self.file_note = None;
        self.page = Page::ThemeShop;
        std::thread::spawn(move || {
            let chosen = path.or_else(|| {
                rfd::FileDialog::new()
                    .set_title("Import a theme")
                    .add_filter("DisplayPush themes", &[panel::EXTENSION])
                    .pick_file()
            });
            // No answer means the user canceled.
            if let Some(path) = chosen {
                let _ = tx.send(panel::import(&path));
            }
        });
    }

    fn export_theme(&mut self, theme: ThemeEntry) {
        let (tx, rx) = channel();
        self.exporting = Some(rx);
        self.file_note = None;
        std::thread::spawn(move || {
            // Windows asks before replacing an existing file.
            let chosen = rfd::FileDialog::new()
                .set_title("Export a theme")
                .set_file_name(panel::file_name(&theme.name))
                .add_filter("DisplayPush themes", &[panel::EXTENSION])
                .save_file();
            if let Some(path) = chosen {
                let result = panel::export(&path, &theme);
                let _ = tx.send(result.map(|()| format!("Exported to {}", path.display())));
            }
        });
    }

    fn check_files(&mut self, ctx: &egui::Context) {
        if let Import::Reading(rx) = &self.import {
            match rx.try_recv() {
                Ok(Ok(theme)) => self.import = Import::Preview(Box::new(theme)),
                Ok(Err(e)) => {
                    self.file_note = Some(Err(e));
                    self.import = Import::None;
                }
                Err(TryRecvError::Disconnected) => self.import = Import::None,
                Err(TryRecvError::Empty) => {}
            }
        }
        if let Some(rx) = &self.exporting {
            match rx.try_recv() {
                Ok(result) => {
                    self.file_note = Some(result);
                    self.exporting = None;
                }
                Err(TryRecvError::Disconnected) => self.exporting = None,
                Err(TryRecvError::Empty) => {}
            }
        }

        let dropped = ctx.input(|i| i.raw.dropped_files.first().and_then(|f| f.path.clone()));
        let Some(path) = dropped else { return };
        let kind = path.extension().unwrap_or_default().to_string_lossy().to_lowercase();
        let picture = matches!(kind.as_str(), "png" | "jpg" | "jpeg");
        if picture && self.page == Page::ThemeEditor {
            self.draft.choose_picture(Some(path));
        } else if kind == panel::EXTENSION {
            // Don't swap out a theme the user is still deciding about.
            if matches!(self.import, Import::None) {
                self.import_theme(Some(path));
            }
        } else {
            self.page = Page::ThemeShop;
            self.file_note = Some(Err(String::from(
                "Drop a .displaypush theme anywhere, or a PNG or JPG on the Theme Editor.",
            )));
        }
    }

    fn import_window(&mut self, ctx: &egui::Context) {
        let Import::Preview(theme) = &self.import else { return };
        let same_name = self.custom_themes.iter().position(|t| t.name.trim() == theme.name.trim());
        let data = self.sensors.read();
        let (mut add, mut replace, mut cancel) = (false, false, false);
        egui::Window::new("Import this theme?")
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .show(ctx, |ui| {
                draw_round_preview(ui, 300.0, theme, &self.cfg, &data);
                ui.label(RichText::new(&theme.name).size(15.0).strong());
                if same_name.is_some() {
                    let text = "You already have a theme with this name.";
                    ui.label(RichText::new(text).color(Color32::from_rgb(240, 200, 80)).size(12.0));
                }
                ui.horizontal(|ui| {
                    let label = if same_name.is_some() { "Keep both" } else { "Import" };
                    add = ui.button(label).clicked();
                    replace = same_name.is_some() && ui.button("Replace mine").clicked();
                    cancel = ui.button("Cancel").clicked();
                });
            });
        if !(add || replace || cancel) {
            return;
        }
        let Import::Preview(mut theme) = std::mem::replace(&mut self.import, Import::None) else {
            return;
        };
        if cancel {
            return;
        }
        let mut replaced = None;
        if let Some(i) = same_name.filter(|_| replace) {
            self.file_note = Some(Ok(format!("Replaced {:?}.", theme.name)));
            replaced = Some(std::mem::replace(&mut self.custom_themes[i], *theme));
        } else {
            theme.name = panel::free_name(&theme.name, &self.custom_themes);
            self.file_note = Some(Ok(format!("Imported {:?}. Click Apply to use it.", theme.name)));
            self.custom_themes.push(*theme);
        }
        self.save_themes(replaced);
    }

    fn total_themes(&self) -> usize {
        self.themes.len() + self.custom_themes.len()
    }

    fn apply_style(&self, ctx: &egui::Context) {
        let mut style = (*ctx.style()).clone();
        let v = &mut style.visuals;
        v.dark_mode = true;
        v.override_text_color = Some(TEXT);
        v.panel_fill = BG_DARK;
        v.window_fill = PANEL_BG;
        v.widgets.noninteractive.bg_fill = PANEL_BG;
        v.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, TEXT_DIM);
        v.widgets.inactive.bg_fill = Color32::from_rgb(0x1a, 0x25, 0x37);
        v.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, TEXT);
        v.widgets.inactive.rounding = Rounding::same(6.0);
        v.widgets.hovered.bg_fill = Color32::from_rgb(0x21, 0x31, 0x48);
        v.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, TEXT);
        v.widgets.hovered.rounding = Rounding::same(6.0);
        v.widgets.active.bg_fill = ACCENT_DIM;
        v.widgets.active.fg_stroke = Stroke::new(1.0_f32, TEXT);
        v.widgets.active.rounding = Rounding::same(6.0);
        v.selection.bg_fill = ACCENT_DIM;
        v.selection.stroke = Stroke::new(1.0_f32, ACCENT);
        v.hyperlink_color = ACCENT;
        v.extreme_bg_color = SIDEBAR_BG;
        style.spacing.item_spacing = Vec2::new(10.0, 10.0);
        style.spacing.button_padding = Vec2::new(14.0, 8.0);
        ctx.set_style(style);
    }

    fn sidebar(&mut self, ui: &mut Ui) {
        ui.vertical(|ui| {
            ui.add_space(22.0);
            ui.horizontal(|ui| {
                ui.add_space(20.0);
                ui.label(
                    RichText::new("DisplayPush")
                        .color(ACCENT)
                        .size(26.0)
                        .strong(),
                );
            });
            ui.horizontal(|ui| {
                ui.add_space(20.0);
                ui.label(RichText::new("USB display studio").color(TEXT_DIM).size(11.0));
            });
            ui.add_space(26.0);
            self.nav_item(ui, Page::Home, "Home");
            self.nav_item(ui, Page::DeviceManager, "Device Manager");
            self.nav_item(ui, Page::ThemeShop, "Theme Shop");
            self.nav_item(ui, Page::ThemeEditor, "Theme Editor");
            self.nav_item(ui, Page::Settings, "Settings");
            self.nav_item(ui, Page::About, "About");
            ui.add_space(20.0);
        });
    }

    fn nav_item(&mut self, ui: &mut Ui, page: Page, label: &str) {
        let active = self.page == page;
        let full = ui.available_width();
        let (rect, resp) = ui.allocate_exact_size(Vec2::new(full, 42.0), Sense::click());
        if resp.clicked() {
            self.page = page;
        }
        let painter = ui.painter_at(rect);
        if active {
            let bar = Rect::from_min_size(rect.min, Vec2::new(4.0, rect.height()));
            painter.rect_filled(bar, Rounding::ZERO, ACCENT);
            let hi = rect.shrink2(Vec2::new(10.0, 4.0));
            painter.rect_filled(
                hi,
                Rounding::same(6.0),
                Color32::from_rgb(0x11, 0x1d, 0x2e),
            );
        } else if resp.hovered() {
            let hi = rect.shrink2(Vec2::new(10.0, 4.0));
            painter.rect_filled(
                hi,
                Rounding::same(6.0),
                Color32::from_rgb(0x10, 0x18, 0x26),
            );
        }
        let color = if active { TEXT } else { TEXT_DIM };
        painter.text(
            Pos2::new(rect.min.x + 24.0, rect.center().y),
            egui::Align2::LEFT_CENTER,
            label,
            FontId::proportional(14.5),
            color,
        );
    }

    fn page_home(&mut self, ui: &mut Ui) {
        page_title(ui, "Home", "Your display, current theme, and push controls.");
        // Fixed three-column layout: preview | playback | push-to-display.
        let preview_w = 320.0;
        let playback_w = 290.0;
        let push_w = 246.0; // what fits beside the other two columns
        ui.horizontal_top(|ui| {
            Frame::none()
                .fill(PANEL_BG)
                .rounding(Rounding::same(14.0))
                .inner_margin(egui::Margin::same(18.0))
                .show(ui, |ui| { ui.vertical(|ui| {
                    ui.set_width(preview_w);
                    ui.label(RichText::new("Live Preview").size(14.0).color(TEXT));
                    ui.label(
                        RichText::new(format!("{} × {}  •  round", serial::WIDTH, serial::HEIGHT))
                            .color(TEXT_DIM)
                            .size(11.0),
                    );
                    ui.add_space(10.0);
                    let theme = self.current_theme().clone();
                    draw_round_preview(ui, 280.0, &theme, &self.cfg, &self.sensors.read());
                    ui.add_space(8.0);
                    ui.label(
                        RichText::new(&theme.name)
                            .color(TEXT)
                            .size(13.0)
                            .strong(),
                    );
                    if theme.custom {
                        ui.label(RichText::new("Your theme").color(ACCENT).size(11.0));
                    }
                }); });
            ui.add_space(12.0);
            Frame::none()
                .fill(PANEL_BG)
                .rounding(Rounding::same(14.0))
                .inner_margin(egui::Margin::same(18.0))
                .show(ui, |ui| { ui.vertical(|ui| {
                    ui.set_width(playback_w);
                    ui.label(RichText::new("Display").size(14.0).color(TEXT));
                    ui.add_space(4.0);
                    ui.label(RichText::new("Brightness").color(TEXT_DIM).size(12.0));
                    ui.add(egui::Slider::new(&mut self.cfg.brightness, 0..=255));
                    ui.add_space(4.0);
                    ui.label(RichText::new("Theme").color(TEXT_DIM).size(12.0));
                    let total = self.total_themes();
                    let mut idx = self.cfg.theme_index.min(total.saturating_sub(1));
                    let selected_name = {
                        let t = self.current_theme();
                        let suffix = if t.custom { "  (yours)" } else { "" };
                        format!("{}{}", t.name, suffix)
                    };
                    egui::ComboBox::from_id_source("theme_select")
                        .selected_text(selected_name)
                        .show_ui(ui, |ui| {
                            let built = self.themes.len();
                            for (i, t) in self.themes.iter().enumerate() {
                                ui.selectable_value(&mut idx, i, &t.name);
                            }
                            if !self.custom_themes.is_empty() {
                                ui.separator();
                                for (j, t) in self.custom_themes.iter().enumerate() {
                                    ui.selectable_value(
                                        &mut idx,
                                        built + j,
                                        format!("{}  (yours)", t.name),
                                    );
                                }
                            }
                        });
                    self.cfg.theme_index = idx;
                }); });
            ui.add_space(12.0);
            // Push-to-display panel. The work happens in pusher.rs.
            Frame::none()
                .fill(PANEL_BG)
                .rounding(Rounding::same(14.0))
                .inner_margin(egui::Margin::same(18.0))
                .show(ui, |ui| { ui.vertical(|ui| {
                    use pusher::Mode;
                    let push = self.pusher.status();
                    ui.set_width(push_w);
                    ui.label(RichText::new("Push to display").size(14.0).color(TEXT));
                    ui.add_space(4.0);
                    let yellow = Color32::from_rgb(240, 200, 80);
                    let (status_text, status_color) = match push.mode {
                        Mode::Off if push.link.is_some() => ("Stopping…", yellow),
                        Mode::Off => ("Stopped", TEXT_DIM),
                        _ if push.link.is_none() => ("Waiting for the screen…", yellow),
                        Mode::Live => ("Running", ACCENT),
                        Mode::Paused => ("Paused", Color32::from_rgb(140, 170, 220)),
                        Mode::Single if push.shown => ("Uploaded", ACCENT),
                        Mode::Single => ("Uploading…", yellow),
                    };
                    ui.horizontal(|ui| {
                        let (r, _) = ui.allocate_exact_size(Vec2::splat(10.0), Sense::hover());
                        ui.painter().circle_filled(r.center(), 5.0, status_color);
                        ui.label(RichText::new(status_text).color(status_color).size(13.0));
                    });
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new(format!("Selected: {}", self.current_theme().name))
                            .color(TEXT_DIM)
                            .size(11.0),
                    );
                    ui.label(
                        RichText::new(format!(
                            "Updates sent: {} ({} only the parts that changed)",
                            push.frames_sent, push.partial_sent
                        ))
                        .color(TEXT_DIM)
                        .size(10.5),
                    );
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if ui.add_enabled(push.mode != Mode::Off, egui::Button::new("Stop")).clicked() {
                            self.pusher.stop();
                        }
                        if ui
                            .button("Upload")
                            .on_hover_text("Send the theme once and leave it on the screen")
                            .clicked()
                        {
                            self.pusher.upload();
                        }
                        if ui
                            .button("Start")
                            .on_hover_text("Keep the screen updated, about once a second")
                            .clicked()
                        {
                            self.pusher.start();
                        }
                    });
                    ui.horizontal(|ui| {
                        let paused = push.mode == Mode::Paused;
                        let can_pause = paused || push.mode == Mode::Live;
                        if ui
                            .add_enabled(can_pause, egui::Button::new(if paused { "Resume" } else { "Pause" }))
                            .clicked()
                        {
                            if paused { self.pusher.start() } else { self.pusher.pause() }
                        }
                    });
                    ui.add_space(6.0);
                    ui.add(egui::Label::new(RichText::new(&push.message).color(TEXT_DIM).size(11.0)).wrap(true));
                    if self.sensors.read().cpu_temp_c.is_none() {
                        ui.add(
                            egui::Label::new(
                                RichText::new(
                                    "No CPU temperature. Run HWiNFO and turn on \"Report value in Gadget\" for CPU (Tctl/Tdie).",
                                )
                                .color(TEXT_DIM)
                                .size(10.5),
                            )
                            .wrap(true),
                        );
                    }
                }); });
        });
        ui.add_space(14.0);
        if !self.custom_themes.is_empty() {
            Frame::none()
                .fill(PANEL_BG)
                .rounding(Rounding::same(14.0))
                .inner_margin(egui::Margin::same(20.0))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Your themes").size(15.0).color(TEXT));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui.button("+ New").clicked() {
                                self.draft = EditDraft::new_blank();
                                self.page = Page::ThemeEditor;
                            }
                        });
                    });
                    ui.add_space(6.0);
                    egui::ScrollArea::horizontal()
                        .id_source("home_custom_scroll")
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                let data = self.sensors.read();
                                let built = self.themes.len();
                                let mut pick: Option<usize> = None;
                                let mut edit: Option<usize> = None;
                                for (j, t) in self.custom_themes.iter().enumerate() {
                                    let selected = built + j == self.cfg.theme_index;
                                    let r = draw_theme_chip(ui, t, 110.0, selected, &data, &self.cfg);
                                    if r.clicked() {
                                        pick = Some(built + j);
                                    }
                                    if r.secondary_clicked() {
                                        edit = Some(j);
                                    }
                                }
                                if let Some(i) = pick {
                                    self.cfg.theme_index = i;
                                }
                                if let Some(j) = edit {
                                    self.draft = EditDraft::from_theme(j, &self.custom_themes[j]);
                                    self.page = Page::ThemeEditor;
                                }
                            });
                        });
                });
            ui.add_space(14.0);
        }
        Frame::none()
            .fill(PANEL_BG)
            .rounding(Rounding::same(14.0))
            .inner_margin(egui::Margin::same(20.0))
            .show(ui, |ui| {
                ui.label(RichText::new("Built-in themes").size(15.0).color(TEXT));
                ui.add_space(6.0);
                egui::ScrollArea::horizontal()
                    .id_source("home_builtin_scroll")
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            let data = self.sensors.read();
                            let mut pick: Option<usize> = None;
                            for (i, t) in self.themes.iter().enumerate() {
                                let selected = i == self.cfg.theme_index;
                                let resp =
                                    draw_theme_chip(ui, t, 110.0, selected, &data, &self.cfg);
                                if resp.clicked() {
                                    pick = Some(i);
                                }
                            }
                            if let Some(i) = pick {
                                self.cfg.theme_index = i;
                            }
                        });
                    });
            });
    }

    fn page_device_manager(&mut self, ui: &mut Ui) {
        page_title(ui, "Device Manager", "Displays connected over USB.");
        self.link.refresh(PORT_REFRESH);
        let mut link = self.link.status();
        // While the Home page is using the screen, show that connection.
        let push = self.pusher.status();
        let in_use = push.mode != pusher::Mode::Off || push.link.is_some();
        if in_use {
            link.hello = push.link;
            link.message = push.message;
        }
        let mut connect_clicked = false;
        Frame::none()
                .fill(PANEL_BG)
                .rounding(Rounding::same(14.0))
                .inner_margin(egui::Margin::same(18.0))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        let dot = if link.hello.is_some() { ACCENT } else { TEXT_DIM };
                        let (r, _) = ui.allocate_exact_size(Vec2::splat(10.0), Sense::hover());
                        ui.painter().circle_filled(r.center(), 5.0, dot);
                        ui.label(
                            RichText::new("Round screen")
                                .color(TEXT)
                                .size(15.0)
                                .strong(),
                        );
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let label = if in_use {
                                "In use by Home"
                            } else if link.busy {
                                "Connecting…"
                            } else if link.hello.is_some() {
                                "Test again"
                            } else {
                                "Connect"
                            };
                            if ui.add_enabled(!link.busy && !in_use, egui::Button::new(label)).clicked() {
                                connect_clicked = true;
                            }
                        });
                    });
                    ui.add_space(6.0);
                    egui::Grid::new("dev_grid")
                        .num_columns(2)
                        .spacing([24.0, 6.0])
                        .show(ui, |ui| {
                            if link.ports.is_empty() {
                                ui.label(RichText::new("Port").color(TEXT_DIM));
                                ui.label("No screen found");
                                ui.end_row();
                            }
                            for p in &link.ports {
                                ui.label(RichText::new(&p.port).color(TEXT_DIM));
                                ui.label(format!(
                                    "USB {}  •  serial {}  •  {}",
                                    p.usb_id(),
                                    p.serial,
                                    p.state.label()
                                ));
                                ui.end_row();
                            }
                            ui.label(RichText::new("Reply").color(TEXT_DIM));
                            ui.label(match &link.hello {
                                Some((_, reply)) => reply.as_str(),
                                None => "Not connected yet",
                            });
                            ui.end_row();
                            ui.label(RichText::new("Status").color(TEXT_DIM));
                            ui.label(&link.message);
                            ui.end_row();
                            ui.label(RichText::new("Size").color(TEXT_DIM));
                            ui.label(format!("{} × {} px", serial::WIDTH, serial::HEIGHT));
                            ui.end_row();
                        });
                });
        if connect_clicked {
            self.link.connect();
        }
    }

    fn page_theme_shop(&mut self, ui: &mut Ui) {
        page_title(ui, "Theme Shop", "Built-in themes and your own.");
        if let Some(e) = &self.save_error {
            ui.label(RichText::new(e).color(Color32::from_rgb(220, 90, 90)).size(12.0));
            ui.add_space(8.0);
        }
        ui.horizontal(|ui| {
            if ui.button("+ Create new theme").clicked() {
                self.draft = EditDraft::new_blank();
                self.page = Page::ThemeEditor;
            }
            let ready = matches!(self.import, Import::None);
            if ui
                .add_enabled(ready, egui::Button::new("Import…"))
                .on_hover_text("Add a theme from a .displaypush file, or drop one on this window")
                .clicked()
            {
                self.import_theme(None);
            }
            let note = match &self.file_note {
                Some(Ok(text)) => RichText::new(text).color(ACCENT),
                Some(Err(text)) => RichText::new(text).color(Color32::from_rgb(220, 90, 90)),
                None => return,
            };
            ui.add(egui::Label::new(note.size(12.0)).wrap(true));
        });
        ui.add_space(10.0);
        let cols = 3usize;
        let avail = ui.available_width();
        let gap = 14.0;
        let between = gap + ui.spacing().item_spacing.x;
        let cell = ((avail - between * (cols as f32 - 1.0)) / cols as f32).max(220.0);
        let data = self.sensors.read();

        // The user's own themes first. The numbers are positions in the full
        // list, where built-in themes come first.
        let built = self.themes.len();
        let own = self.custom_themes.iter().enumerate().map(|(j, t)| (built + j, t.clone()));
        let all: Vec<(usize, ThemeEntry)> =
            own.chain(self.themes.iter().cloned().enumerate()).collect();

        let mut apply: Option<usize> = None;
        let mut edit: Option<usize> = None;
        let mut delete: Option<usize> = None;
        let mut export: Option<ThemeEntry> = None;
        let can_export = self.exporting.is_none();
        egui::ScrollArea::vertical().show(ui, |ui| {
            let mut i = 0;
            while i < all.len() {
                ui.horizontal(|ui| {
                    for c in 0..cols {
                        if i + c >= all.len() {
                            break;
                        }
                        let (abs_i, t) = &all[i + c];
                        Frame::none()
                            .fill(PANEL_BG)
                            .rounding(Rounding::same(12.0))
                            .inner_margin(egui::Margin::same(14.0))
                            .show(ui, |ui| { ui.vertical(|ui| {
                                ui.set_width(cell - 28.0);
                                draw_round_preview(
                                    ui,
                                    cell - 60.0,
                                    t,
                                    &self.cfg,
                                    &data,
                                );
                                ui.add_space(6.0);
                                ui.horizontal(|ui| {
                                    ui.label(
                                        RichText::new(&t.name)
                                            .color(TEXT)
                                            .size(13.0)
                                            .strong(),
                                    );
                                    if t.custom {
                                        ui.label(
                                            RichText::new("yours").color(ACCENT).size(10.0),
                                        );
                                    }
                                });
                                ui.add_space(4.0);
                                ui.horizontal(|ui| {
                                    if ui.button("Apply").clicked() {
                                        apply = Some(*abs_i);
                                    }
                                    if ui.add_enabled(can_export, egui::Button::new("Export")).clicked() {
                                        export = Some(t.clone());
                                    }
                                    if t.custom {
                                        if ui.button("Edit").clicked() {
                                            edit = Some(*abs_i - built);
                                        }
                                        if ui.button("Delete").clicked() {
                                            delete = Some(*abs_i - built);
                                        }
                                    }
                                });
                            }); });
                        if c + 1 < cols && i + c + 1 < all.len() {
                            ui.add_space(gap);
                        }
                    }
                });
                ui.add_space(gap);
                i += cols;
            }
        });
        if let Some(t) = export {
            self.export_theme(t);
        }
        if let Some(i) = apply {
            self.cfg.theme_index = i;
        }
        if let Some(j) = edit {
            self.draft = EditDraft::from_theme(j, &self.custom_themes[j]);
            self.page = Page::ThemeEditor;
        }
        if let Some(j) = delete {
            if j < self.custom_themes.len() {
                let deleted = self.custom_themes.remove(j);
                // Keep the same theme selected now that the list has shifted.
                let removed = self.themes.len() + j;
                match self.cfg.theme_index.cmp(&removed) {
                    std::cmp::Ordering::Greater => self.cfg.theme_index -= 1,
                    std::cmp::Ordering::Equal => self.cfg.theme_index = 0,
                    std::cmp::Ordering::Less => {}
                }
                self.save_themes(Some(deleted));
            }
        }
    }

    fn page_theme_editor(&mut self, ui: &mut Ui) {
        let heading = if self.draft.editing_index.is_some() {
            "Edit Theme"
        } else {
            "New Theme"
        };
        page_title(ui, heading, "Pick colors and a picture, choose what to show, save.");
        let data = self.sensors.read();
        self.draft.check_picture();
        let preview_theme = self.draft.to_theme();
        ui.horizontal_top(|ui| {
            Frame::none()
                .fill(PANEL_BG)
                .rounding(Rounding::same(14.0))
                .inner_margin(egui::Margin::same(22.0))
                .show(ui, |ui| { ui.vertical(|ui| {
                    ui.set_width(380.0);
                    ui.label(RichText::new("Live preview").size(15.0).color(TEXT));
                    ui.add_space(8.0);
                    let preview = draw_round_preview(ui, 320.0, &preview_theme, &self.cfg, &data);
                    picture_controls(ui, &mut self.draft, preview.rect);
                }); });
            ui.add_space(14.0);
            Frame::none()
                .fill(PANEL_BG)
                .rounding(Rounding::same(14.0))
                .inner_margin(egui::Margin::same(22.0))
                .show(ui, |ui| { ui.vertical(|ui| {
                    ui.set_width(420.0);
                    ui.label(RichText::new("Details").size(15.0).color(TEXT));
                    ui.add_space(8.0);
                    ui.label(RichText::new("Name").color(TEXT_DIM).size(12.0));
                    ui.text_edit_singleline(&mut self.draft.name);
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Background").color(TEXT_DIM).size(12.0));
                        color_edit(ui, &mut self.draft.back);
                    });
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Foreground").color(TEXT_DIM).size(12.0));
                        color_edit(ui, &mut self.draft.front);
                    });
                    ui.add_space(10.0);
                    ui.label(RichText::new("Widgets").color(TEXT_DIM).size(12.0));
                    ui.checkbox(&mut self.draft.widgets.show_cpu_arc, "CPU usage arc");
                    ui.checkbox(&mut self.draft.widgets.show_percent, "Percentage number");
                    ui.checkbox(&mut self.draft.widgets.show_temp, "CPU temperature");
                    ui.checkbox(&mut self.draft.widgets.show_ram, "RAM usage");
                    ui.checkbox(&mut self.draft.widgets.show_clock, "Clock");
                    ui.checkbox(&mut self.draft.widgets.show_ticks, "Dial ticks");
                    ui.add_space(6.0);
                    ui.label(RichText::new("Label").color(TEXT_DIM).size(12.0));
                    ui.text_edit_singleline(&mut self.draft.widgets.label);
                    ui.add_space(14.0);
                    ui.horizontal(|ui| {
                        if ui.button("Save").clicked() {
                            let new_theme = self.draft.to_theme();
                            let replaced = match self.draft.editing_index {
                                Some(i) if i < self.custom_themes.len() => {
                                    self.cfg.theme_index =
                                        self.themes.len() + i;
                                    Some(std::mem::replace(&mut self.custom_themes[i], new_theme))
                                }
                                _ => {
                                    self.custom_themes.push(new_theme);
                                    self.cfg.theme_index =
                                        self.total_themes() - 1;
                                    None
                                }
                            };
                            self.save_themes(replaced);
                            self.page = Page::ThemeShop;
                        }
                        if ui.button("Cancel").clicked() {
                            self.page = Page::ThemeShop;
                        }
                    });
                }); });
        });
    }

    fn page_settings(&mut self, ui: &mut Ui) {
        page_title(ui, "Settings", "How the screen looks and updates.");
        if let Some(e) = &self.save_error {
            ui.label(RichText::new(e).color(Color32::from_rgb(220, 90, 90)).size(12.0));
            ui.add_space(8.0);
        }
        Frame::none()
            .fill(PANEL_BG)
            .rounding(Rounding::same(14.0))
            .inner_margin(egui::Margin::same(20.0))
            .show(ui, |ui| {
                ui.label(RichText::new("Display").size(14.0).color(TEXT));
                ui.add_space(8.0);
                ui.label(RichText::new("Brightness").color(TEXT_DIM).size(12.0));
                ui.add(egui::Slider::new(&mut self.cfg.brightness, 0..=255));
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Rotate").color(TEXT_DIM).size(12.0));
                    egui::ComboBox::from_id_source("rotate")
                        .selected_text(format!("{}°", self.cfg.rotate))
                        .show_ui(ui, |ui| {
                            for v in [0, 90, 180, 270] {
                                ui.selectable_value(&mut self.cfg.rotate, v, format!("{v}°"));
                            }
                        });
                    ui.add_space(20.0);
                    ui.label(RichText::new("Image flip").color(TEXT_DIM).size(12.0));
                    egui::ComboBox::from_id_source("flip")
                        .selected_text(flip_label(self.cfg.flip))
                        .show_ui(ui, |ui| {
                            for v in 0..=3 {
                                ui.selectable_value(&mut self.cfg.flip, v, flip_label(v));
                            }
                        });
                });
            });
        ui.add_space(12.0);
        Frame::none()
            .fill(PANEL_BG)
            .rounding(Rounding::same(14.0))
            .inner_margin(egui::Margin::same(20.0))
            .show(ui, |ui| {
                ui.label(RichText::new("Readings").size(14.0).color(TEXT));
                ui.add_space(8.0);
                ui.checkbox(&mut self.cfg.fahrenheit, "Use Fahrenheit");
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Extra delay between updates").color(TEXT_DIM).size(12.0));
                    ui.add(egui::Slider::new(&mut self.cfg.extra_delay_ms, 0..=5000).suffix(" ms"));
                });
            });
    }

    fn page_about(&mut self, ui: &mut Ui) {
        page_title(ui, "About", "");
        Frame::none()
            .fill(PANEL_BG)
            .rounding(Rounding::same(14.0))
            .inner_margin(egui::Margin::same(24.0))
            .show(ui, |ui| {
                ui.label(RichText::new("DisplayPush").color(ACCENT).size(28.0).strong());
                ui.label(RichText::new("USB display studio").color(TEXT_DIM));
                ui.add_space(10.0);
                ui.label("A desktop app for small round USB-attached LCD screens.");
                ui.label("Shows live PC stats, in themes you can design yourself.");
                ui.add_space(16.0);
                egui::Grid::new("about_grid")
                    .num_columns(2)
                    .spacing([24.0, 6.0])
                    .show(ui, |ui| {
                        ui.label(RichText::new("Version").color(TEXT_DIM));
                        ui.label(env!("CARGO_PKG_VERSION"));
                        ui.end_row();
                        ui.label(RichText::new("Target device").color(TEXT_DIM));
                        ui.label(format!("{} × {} round LCD", serial::WIDTH, serial::HEIGHT));
                        ui.end_row();
                        ui.label(RichText::new("Built with").color(TEXT_DIM));
                        ui.label("Rust + eframe/egui");
                        ui.end_row();
                        ui.label(RichText::new("Transport").color(TEXT_DIM));
                        ui.label("USB serial (revision C protocol)");
                        ui.end_row();
                        ui.label(RichText::new("First draft").color(TEXT_DIM));
                        ui.label("December 12, 2026");
                        ui.end_row();
                        ui.label(RichText::new("Credits").color(TEXT_DIM));
                        ui.label("Concept and design by Ron Staples");
                        ui.end_row();
                        ui.label("");
                        ui.label("Vibe programming by Claude AI");
                        ui.end_row();
                        ui.label("");
                        ui.label("License: MIT");
                        ui.end_row();
                    });
            });
    }
}

impl eframe::App for App {
    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        // Don't leave a frozen reading on the screen.
        self.pusher.stop_and_wait(std::time::Duration::from_secs(4));
        if self.screenshot.is_none() {
            let text = self.settings_text();
            if let Err(e) = self.saver.flush(text) {
                eprintln!("Couldn't save your settings: {e}");
            }
        }
    }

    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.apply_style(ctx);
        self.pusher.set_scene(self.current_theme(), &self.cfg);
        if self.screenshot.is_none() {
            let text = self.settings_text();
            if let Err(e) = self.saver.update(text) {
                self.note_save("settings", Err(e));
            }
        }

        egui::SidePanel::left("nav")
            .exact_width(220.0)
            .resizable(false)
            .frame(Frame::none().fill(SIDEBAR_BG))
            .show(ctx, |ui| self.sidebar(ui));

        egui::CentralPanel::default()
            .frame(
                Frame::none()
                    .fill(BG_DARK)
                    .inner_margin(egui::Margin::symmetric(26.0, 22.0)),
            )
            .show(ctx, |ui| {
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| match self.page {
                        Page::Home => self.page_home(ui),
                        Page::DeviceManager => self.page_device_manager(ui),
                        Page::ThemeShop => self.page_theme_shop(ui),
                        Page::ThemeEditor => self.page_theme_editor(ui),
                        Page::Settings => self.page_settings(ui),
                        Page::About => self.page_about(ui),
                    });
            });

        self.check_files(ctx);
        self.import_window(ctx);
        ctx.request_repaint();

        if let Some(shot) = self.screenshot.as_mut() {
            if shot.saved {
                return;
            }
            // Check for a screenshot event from a previous frame first.
            let shot_img: Option<Arc<ColorImage>> = ctx.input(|i| {
                i.raw.events.iter().find_map(|e| match e {
                    Event::Screenshot { image, .. } => Some(image.clone()),
                    _ => None,
                })
            });
            if let Some(img) = shot_img {
                save_screenshot(&img, &shot.path);
                shot.saved = true;
                ctx.send_viewport_cmd(ViewportCommand::Close);
                return;
            }
            shot.frames_drawn += 1;
            if shot.frames_drawn + 2 >= shot.frames_needed {
                ctx.send_viewport_cmd(ViewportCommand::Screenshot);
            }
            if shot.frames_drawn > shot.frames_needed + 30 {
                shot.saved = true;
                ctx.send_viewport_cmd(ViewportCommand::Close);
            }
        }
    }
}

fn save_screenshot(image: &ColorImage, path: &PathBuf) {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let [w, h] = [image.size[0] as u32, image.size[1] as u32];
    let mut pixels: Vec<u8> = Vec::with_capacity((w * h * 4) as usize);
    for p in &image.pixels {
        pixels.extend_from_slice(&p.to_array());
    }
    if let Some(buf) = image::ImageBuffer::<image::Rgba<u8>, _>::from_raw(w, h, pixels) {
        let _ = buf.save(path);
    }
}

fn flip_label(v: u8) -> &'static str {
    match v {
        1 => "Horizontal",
        2 => "Vertical",
        3 => "Both",
        _ => "None",
    }
}

fn page_title(ui: &mut Ui, title: &str, subtitle: &str) {
    ui.label(RichText::new(title).color(TEXT).size(26.0).strong());
    if !subtitle.is_empty() {
        ui.label(RichText::new(subtitle).color(TEXT_DIM).size(12.5));
    }
    ui.add_space(14.0);
    let r = ui.available_rect_before_wrap();
    let line = Rect::from_min_size(r.min, Vec2::new(r.width(), 1.0));
    ui.painter().rect_filled(line, Rounding::ZERO, DIVIDER);
    ui.add_space(14.0);
}

/// A rounded reading with its unit, or "--" when there isn't one.
fn whole(value: Option<f32>, unit: &str) -> String {
    match value {
        Some(v) => format!("{v:.0}{unit}"),
        None => format!("--{unit}"),
    }
}

fn draw_round_preview(
    ui: &mut Ui,
    size: f32,
    theme: &ThemeEntry,
    cfg: &AppConfig,
    data: &sensors::Readings,
) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    let painter = ui.painter_at(rect);
    let center = rect.center();
    let radius = size * 0.5;
    draw_back(&painter, center, radius, theme);
    painter.circle_stroke(
        center,
        radius - 1.0,
        Stroke::new(2.0_f32, Color32::from_rgba_unmultiplied(255, 255, 255, 20)),
    );
    // bezel highlight
    painter.circle_stroke(
        center,
        radius - 4.0,
        Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(0, 0, 0, 60)),
    );

    // Dial ticks
    if theme.widgets.show_ticks {
        for i in 0..60 {
            let a = i as f32 / 60.0 * TAU - TAU / 4.0;
            let (sa, ca) = a.sin_cos();
            let r1 = radius - 10.0;
            let r2 = radius - if i % 5 == 0 { 18.0 } else { 14.0 };
            let p1 = center + Vec2::new(ca, sa) * r1;
            let p2 = center + Vec2::new(ca, sa) * r2;
            let c = if i % 5 == 0 { theme.front } else {
                Color32::from_rgba_unmultiplied(theme.front.r(), theme.front.g(), theme.front.b(), 120)
            };
            painter.line_segment([p1, p2], Stroke::new(if i % 5 == 0 { 1.6_f32 } else { 1.0 }, c));
        }
    }

    if theme.widgets.show_cpu_arc {
        draw_gauge(&painter, center, size, data.cpu, theme);
    }

    if theme.widgets.show_percent {
        painter.text(
            center - Vec2::new(0.0, size * 0.04),
            egui::Align2::CENTER_CENTER,
            whole(data.cpu, "%"),
            FontId::proportional(size * 0.18),
            theme.front,
        );
        painter.text(
            center + Vec2::new(0.0, size * 0.1),
            egui::Align2::CENTER_CENTER,
            &theme.widgets.label,
            FontId::proportional(size * 0.07),
            Color32::from_rgba_unmultiplied(theme.front.r(), theme.front.g(), theme.front.b(), 180),
        );
    } else if !theme.widgets.label.is_empty() {
        painter.text(
            center,
            egui::Align2::CENTER_CENTER,
            &theme.widgets.label,
            FontId::proportional(size * 0.1),
            theme.front,
        );
    }

    if theme.widgets.show_ram {
        painter.text(
            center + Vec2::new(0.0, size * 0.19),
            egui::Align2::CENTER_CENTER,
            format!("RAM {}", whole(data.ram, "%")),
            FontId::proportional(size * 0.065),
            Color32::from_rgba_unmultiplied(theme.front.r(), theme.front.g(), theme.front.b(), 200),
        );
    }

    if theme.widgets.show_temp {
        let temp = if cfg.fahrenheit {
            whole(data.cpu_temp_c.map(|c| c * 1.8 + 32.0), "°F")
        } else {
            whole(data.cpu_temp_c, "°C")
        };
        painter.text(
            center + Vec2::new(0.0, size * 0.33),
            egui::Align2::CENTER_CENTER,
            temp,
            FontId::proportional(size * 0.065),
            Color32::from_rgba_unmultiplied(theme.front.r(), theme.front.g(), theme.front.b(), 200),
        );
    }

    if theme.widgets.show_clock {
        painter.text(
            center - Vec2::new(0.0, size * 0.21),
            egui::Align2::CENTER_CENTER,
            chrono::Local::now().format("%H:%M").to_string(),
            FontId::proportional(size * 0.09),
            Color32::from_rgba_unmultiplied(theme.front.r(), theme.front.g(), theme.front.b(), 220),
        );
    }

    // Dim overlay to suggest brightness
    let a = 255 - cfg.brightness;
    if a > 0 {
        painter.circle_filled(
            center,
            radius - 1.0,
            Color32::from_rgba_unmultiplied(0, 0, 0, a / 2),
        );
    }
    resp
}

/// The background color, with the theme's picture over it.
fn draw_back(painter: &egui::Painter, center: Pos2, radius: f32, theme: &ThemeEntry) {
    let Some(texture) = picture::texture(painter.ctx(), theme) else {
        painter.circle_filled(center, radius, theme.back);
        return;
    };
    let square = Rect::from_center_size(center, Vec2::splat(radius * 2.0));
    let mut shape =
        egui::epaint::RectShape::filled(square, Rounding::same(radius), Color32::WHITE);
    shape.fill_texture_id = texture;
    shape.uv = Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));
    painter.add(shape);
}

/// Choosing and placing the picture, under the editor's preview.
fn picture_controls(ui: &mut Ui, draft: &mut EditDraft, preview: Rect) {
    ui.add_space(8.0);
    ui.horizontal(|ui| {
        let label = match (&draft.picking, &draft.image) {
            (Some(_), _) => "Choosing…",
            (None, Some(_)) => "Change picture…",
            (None, None) => "Choose picture…",
        };
        if ui.add_enabled(draft.picking.is_none(), egui::Button::new(label)).clicked() {
            draft.choose_picture(None);
        }
        if draft.image.is_some() && ui.button("Remove").clicked() {
            draft.image = None;
        }
    });
    if let Some(e) = &draft.picture_error {
        let text = RichText::new(e).color(Color32::from_rgb(220, 90, 90)).size(12.0);
        ui.add(egui::Label::new(text).wrap(true));
    }
    let Some(image) = &mut draft.image else {
        ui.label(RichText::new("PNG or JPG, shown behind the readings. You can also drop one here.").color(TEXT_DIM).size(11.0));
        return;
    };
    if image.picture.is_missing() {
        let text = "This theme's picture file is missing or damaged. Choose it again or remove it.";
        let text = RichText::new(text).color(Color32::from_rgb(220, 90, 90)).size(12.0);
        ui.add(egui::Label::new(text).wrap(true));
        return;
    }
    let drag = ui
        .interact(preview, ui.id().with("move_picture"), Sense::drag())
        .on_hover_cursor(egui::CursorIcon::Move);
    let moved = drag.drag_delta() / preview.width();
    let limit = picture::MAX_OFFSET;
    image.x = (image.x + moved.x).clamp(-limit, limit);
    image.y = (image.y + moved.y).clamp(-limit, limit);

    egui::Grid::new("picture_grid").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
        let name = |ui: &mut Ui, text: &str| {
            ui.label(RichText::new(text).color(TEXT_DIM).size(12.0));
        };
        name(ui, "Zoom");
        ui.add(
            egui::Slider::new(&mut image.zoom, picture::ZOOM_RANGE)
                .logarithmic(true)
                .fixed_decimals(2)
                .suffix("×"),
        );
        ui.end_row();
        name(ui, "Rotate");
        ui.horizontal(|ui| {
            ui.add(egui::Slider::new(&mut image.rotate, -180.0..=180.0).fixed_decimals(0).suffix("°"));
            if ui.button("Turn 90°").clicked() {
                image.rotate = quarter_turn(image.rotate);
            }
        });
        ui.end_row();
        name(ui, "Darken");
        ui.horizontal(|ui| {
            ui.add(egui::Slider::new(&mut image.darken, 0..=picture::MAX_DARKEN).suffix("%"));
            if ui.button("Reset").on_hover_text("Back to filling the screen, centered").clicked() {
                *image = BackImage::new(image.picture.clone());
            }
        });
        ui.end_row();
    });
    ui.label(RichText::new("Drag the picture in the preview to move it.").color(TEXT_DIM).size(11.0));
}

/// A quarter turn clockwise, kept within -180 to 180.
fn quarter_turn(degrees: f32) -> f32 {
    let turned = degrees + 90.0;
    if turned > 180.0 { turned - 360.0 } else { turned }
}

fn draw_theme_chip(
    ui: &mut Ui,
    theme: &ThemeEntry,
    size: f32,
    selected: bool,
    data: &sensors::Readings,
    cfg: &AppConfig,
) -> egui::Response {
    let pad = 8.0;
    let (rect, resp) = ui.allocate_exact_size(
        Vec2::new(size + pad * 2.0, size + pad * 2.0 + 18.0),
        Sense::click(),
    );
    let painter = ui.painter_at(rect);
    let border = if selected {
        ACCENT
    } else if resp.hovered() {
        ACCENT_DIM
    } else {
        DIVIDER
    };
    painter.rect(
        rect,
        Rounding::same(10.0),
        PANEL_BG,
        Stroke::new(if selected { 2.0_f32 } else { 1.0 }, border),
    );
    let inner_rect = Rect::from_center_size(
        Pos2::new(rect.center().x, rect.min.y + pad + size / 2.0),
        Vec2::splat(size),
    );
    let center = inner_rect.center();
    let r = size * 0.5 - 2.0;
    draw_back(&painter, center, r, theme);
    draw_gauge(&painter, center, r * 2.0, data.cpu, theme);
    painter.text(
        center,
        egui::Align2::CENTER_CENTER,
        whole(data.cpu, ""),
        FontId::proportional(size * 0.22),
        theme.front,
    );
    painter.text(
        Pos2::new(rect.center().x, rect.max.y - 10.0),
        egui::Align2::CENTER_CENTER,
        &theme.name,
        FontId::proportional(11.0),
        if selected { TEXT } else { TEXT_DIM },
    );
    // brightness overlay
    let a = 255 - cfg.brightness;
    if a > 0 {
        painter.circle_filled(center, r, Color32::from_rgba_unmultiplied(0, 0, 0, a / 3));
    }
    resp
}

/// A three-quarter ring: a dim track with the usage drawn over it.
fn draw_gauge(
    painter: &egui::Painter,
    center: Pos2,
    size: f32,
    percent: Option<f32>,
    theme: &ThemeEntry,
) {
    let arc = |fraction: f32, color: Color32| {
        let steps = (fraction * 90.0).ceil().max(1.0) as usize;
        let points: Vec<Pos2> = (0..=steps)
            .map(|i| {
                let angle = GAUGE_START + GAUGE_SWEEP * fraction * i as f32 / steps as f32;
                center + Vec2::angled(angle) * size * GAUGE_RADIUS
            })
            .collect();
        for end in [points[0], points[steps]] {
            painter.circle_filled(end, size * GAUGE_THICKNESS * 0.5, color);
        }
        painter.add(egui::Shape::line(points, Stroke::new(size * GAUGE_THICKNESS, color)));
    };
    // A solid mix rather than see-through, so overlaps don't show.
    let dim = |front: u8, back: u8| (front as f32 * 0.22 + back as f32 * 0.78) as u8;
    let (f, b) = (theme.front, theme.back);
    arc(1.0, Color32::from_rgb(dim(f.r(), b.r()), dim(f.g(), b.g()), dim(f.b(), b.b())));
    let used = percent.unwrap_or(0.0).clamp(0.0, 100.0) / 100.0;
    if used > 0.0 {
        arc(used, theme.front);
    }
}

fn built_in_themes() -> Vec<ThemeEntry> {
    let palettes: [(Color32, Color32); 30] = [
        (Color32::from_rgb(0x12, 0x1b, 0x2b), Color32::from_rgb(0x2e, 0xc1, 0xff)),
        (Color32::from_rgb(0x1b, 0x0f, 0x24), Color32::from_rgb(0xff, 0x6b, 0xff)),
        (Color32::from_rgb(0x08, 0x1a, 0x10), Color32::from_rgb(0x58, 0xff, 0x8b)),
        (Color32::from_rgb(0x1f, 0x10, 0x08), Color32::from_rgb(0xff, 0x9a, 0x3c)),
        (Color32::from_rgb(0x0a, 0x0a, 0x0a), Color32::from_rgb(0xff, 0x4c, 0x4c)),
        (Color32::from_rgb(0x10, 0x18, 0x30), Color32::from_rgb(0x8b, 0xa2, 0xff)),
        (Color32::from_rgb(0x12, 0x28, 0x2e), Color32::from_rgb(0x4c, 0xff, 0xe4)),
        (Color32::from_rgb(0x24, 0x12, 0x2a), Color32::from_rgb(0xff, 0x3c, 0xa7)),
        (Color32::from_rgb(0x0e, 0x20, 0x18), Color32::from_rgb(0x9a, 0xff, 0x5a)),
        (Color32::from_rgb(0x20, 0x1a, 0x08), Color32::from_rgb(0xff, 0xd3, 0x3c)),
        (Color32::from_rgb(0x0c, 0x15, 0x1f), Color32::from_rgb(0x58, 0xa9, 0xff)),
        (Color32::from_rgb(0x17, 0x08, 0x20), Color32::from_rgb(0xc0, 0x6a, 0xff)),
        (Color32::from_rgb(0x08, 0x12, 0x0c), Color32::from_rgb(0x34, 0xff, 0x95)),
        (Color32::from_rgb(0x1c, 0x0f, 0x08), Color32::from_rgb(0xff, 0x7b, 0x2c)),
        (Color32::from_rgb(0x10, 0x10, 0x10), Color32::from_rgb(0xe8, 0xe8, 0xe8)),
        (Color32::from_rgb(0x0a, 0x1d, 0x2b), Color32::from_rgb(0x2e, 0xff, 0xc1)),
        (Color32::from_rgb(0x20, 0x0a, 0x1a), Color32::from_rgb(0xff, 0x5c, 0x8b)),
        (Color32::from_rgb(0x12, 0x20, 0x15), Color32::from_rgb(0xa8, 0xff, 0x2e)),
        (Color32::from_rgb(0x18, 0x14, 0x0a), Color32::from_rgb(0xff, 0xaa, 0x14)),
        (Color32::from_rgb(0x05, 0x0a, 0x14), Color32::from_rgb(0x1e, 0x90, 0xff)),
        (Color32::from_rgb(0x0a, 0x10, 0x22), Color32::from_rgb(0x66, 0xd1, 0xff)),
        (Color32::from_rgb(0x1c, 0x14, 0x24), Color32::from_rgb(0xdc, 0xb4, 0xff)),
        (Color32::from_rgb(0x06, 0x14, 0x14), Color32::from_rgb(0x30, 0xff, 0xcc)),
        (Color32::from_rgb(0x1a, 0x14, 0x08), Color32::from_rgb(0xff, 0xcc, 0x66)),
        (Color32::from_rgb(0x14, 0x0a, 0x0a), Color32::from_rgb(0xff, 0x6a, 0x6a)),
        (Color32::from_rgb(0x0c, 0x14, 0x1e), Color32::from_rgb(0x7a, 0xc8, 0xff)),
        (Color32::from_rgb(0x1a, 0x0c, 0x24), Color32::from_rgb(0xa0, 0x5a, 0xff)),
        (Color32::from_rgb(0x08, 0x18, 0x10), Color32::from_rgb(0x72, 0xff, 0xa0)),
        (Color32::from_rgb(0x20, 0x12, 0x06), Color32::from_rgb(0xff, 0x8c, 0x1a)),
        (Color32::from_rgb(0x15, 0x15, 0x1a), Color32::from_rgb(0xff, 0xff, 0xff)),
    ];
    let names = [
        "Neon Core", "Nebula", "Emerald", "Ember", "Crimson",
        "Steel", "Mint", "Pulse", "Lime", "Solar",
        "Deep Sea", "Amethyst", "Jade", "Copper", "Mono",
        "Teal Grid", "Rose", "Neo Green", "Honey", "Midnight",
        "Sky Ring", "Lilac", "Aqua", "Gold Dial", "Sunset",
        "Azure", "Violet", "Spring", "Lava", "Pure",
    ];
    (0..30)
        .map(|i| ThemeEntry {
            name: names[i].to_string(),
            back: palettes[i].0,
            front: palettes[i].1,
            image: None,
            widgets: ThemeWidgets::default(),
            custom: false,
        })
        .collect()
}

fn color_edit(ui: &mut Ui, color: &mut Color32) {
    let mut arr = [color.r(), color.g(), color.b()];
    if ui.color_edit_button_srgb(&mut arr).changed() {
        *color = Color32::from_rgb(arr[0], arr[1], arr[2]);
    }
    ui.label(
        RichText::new(format!("#{:02X}{:02X}{:02X}", arr[0], arr[1], arr[2]))
            .color(TEXT_DIM)
            .size(11.0),
    );
}

/// Reads the text format used before `themes.json`, to convert it.
fn load_custom_themes(path: &Path) -> Vec<ThemeEntry> {
    let Ok(text) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for line in text.lines() {
        let parts: Vec<&str> = line.split('\t').collect();
        if parts.first() == Some(&"theme") && parts.len() >= 5 {
            let name = parts[1].to_string();
            let back = parse_hex_color(parts[2]).unwrap_or(Color32::BLACK);
            let front = parse_hex_color(parts[3]).unwrap_or(Color32::WHITE);
            let flags = parts[4];
            let label = parts.get(5).copied().unwrap_or("").to_string();
            let number = |n: usize, or: f32, least: f32, most: f32| {
                let value = parts.get(n).and_then(|v| v.parse::<f32>().ok());
                value.filter(|v| v.is_finite()).unwrap_or(or).clamp(least, most)
            };
            let (nearest, limit) = (picture::ZOOM_RANGE, picture::MAX_OFFSET);
            let image = parts.get(6).filter(|file| !file.is_empty()).map(|file| BackImage {
                picture: Arc::new(Picture::load(&picture::folder_for(path), file)),
                zoom: number(7, 1.0, *nearest.start(), *nearest.end()),
                x: number(8, 0.0, -limit, limit),
                y: number(9, 0.0, -limit, limit),
                rotate: number(10, 0.0, -180.0, 180.0),
                darken: number(11, 0.0, 0.0, f32::from(picture::MAX_DARKEN)) as u8,
            });
            let fchar = |n: usize| flags.chars().nth(n).unwrap_or('1') == '1';
            out.push(ThemeEntry {
                name,
                back,
                front,
                image,
                widgets: ThemeWidgets {
                    show_cpu_arc: fchar(0),
                    show_percent: fchar(1),
                    show_temp: fchar(2),
                    show_clock: fchar(3),
                    show_ticks: fchar(4),
                    // Themes saved before this option existed don't have it.
                    show_ram: flags.chars().nth(5) == Some('1'),
                    label,
                },
                custom: true,
            });
        }
    }
    out
}

fn parse_hex_color(s: &str) -> Option<Color32> {
    if s.len() != 6 || !s.is_ascii() {
        return None;
    }
    let r = u8::from_str_radix(&s[0..2], 16).ok()?;
    let g = u8::from_str_radix(&s[2..4], 16).ok()?;
    let b = u8::from_str_radix(&s[4..6], 16).ok()?;
    Some(Color32::from_rgb(r, g, b))
}

fn main() -> Result<(), eframe::Error> {
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--probe") {
        std::process::exit(serial::run_probe_cli());
    }
    if args.iter().any(|a| a == "--test-red") {
        std::process::exit(serial::run_test_cli("solid red", &serial::solid(255, 0, 0)));
    }
    if args.iter().any(|a| a == "--test-pattern") {
        std::process::exit(serial::run_test_cli("color pattern", &serial::pattern()));
    }
    let value_of = |flag: &str| {
        let at = args.iter().position(|a| a == flag)?;
        Some(args.get(at + 1).map(PathBuf::from))
    };
    if let Some(path) = value_of("--test-image") {
        std::process::exit(speed::run_image_cli(path.as_deref()));
    }
    if let Some(path) = value_of("--speed-test") {
        std::process::exit(speed::run_speed_cli(path.as_deref()));
    }
    // Opening a theme file with the app shows it for import.
    let theme_file = args[1..]
        .iter()
        .map(PathBuf::from)
        .find(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case(panel::EXTENSION)));
    let mut screenshot: Option<PathBuf> = None;
    let mut initial_page: Option<Page> = None;
    let mut i = 1;
    while i < args.len() {
        if args[i] == "--screenshot" && i + 1 < args.len() {
            screenshot = Some(PathBuf::from(&args[i + 1]));
            i += 2;
        } else if args[i] == "--page" && i + 1 < args.len() {
            initial_page = match args[i + 1].as_str() {
                "home" => Some(Page::Home),
                "devices" => Some(Page::DeviceManager),
                "shop" => Some(Page::ThemeShop),
                "editor" => Some(Page::ThemeEditor),
                "settings" => Some(Page::Settings),
                "about" => Some(Page::About),
                _ => None,
            };
            i += 2;
        } else {
            i += 1;
        }
    }

    let is_shot = screenshot.is_some();
    let mut viewport = egui::ViewportBuilder::default()
        .with_inner_size([1280.0, 820.0])
        .with_min_inner_size([1280.0, 820.0])
        .with_max_inner_size([1280.0, 820.0])
        .with_resizable(false)
        .with_title("DisplayPush");
    if is_shot {
        viewport = viewport.with_active(false);
        #[cfg(target_os = "windows")]
        {
            viewport = viewport.with_window_level(egui::WindowLevel::AlwaysOnBottom);
        }
    }

    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };

    eframe::run_native(
        "DisplayPush",
        options,
        Box::new(move |cc| {
            // ensure the context repaints while unfocused
            cc.egui_ctx.request_repaint();
            let mut app = App::new(screenshot);
            if let Some(p) = initial_page {
                app.page = p;
                let built = app.themes.len();
                if p == Page::ThemeEditor && app.cfg.theme_index >= built {
                    let own = app.cfg.theme_index - built;
                    app.draft = EditDraft::from_theme(own, &app.custom_themes[own]);
                }
            }
            if theme_file.is_some() {
                app.import_theme(theme_file);
            }
            Box::new(app)
        }),
    )
}
