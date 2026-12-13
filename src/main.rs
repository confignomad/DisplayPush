// DisplayPush: shows live PC stats on a small round USB screen.

#![cfg_attr(not(test), windows_subsystem = "windows")]

mod clip;
#[cfg(windows)]
mod cputemp;
mod editor;
mod fonts;
#[cfg(windows)]
mod gpu;
mod layout;
mod media;
mod palettes;
mod panel;
mod picture;
#[cfg(windows)]
mod power;
mod pusher;
mod render;
mod sensors;
mod serial;
mod settings;
mod speed;
#[cfg(windows)]
mod startup;
#[cfg(windows)]
mod tray;
mod video;

#[cfg(windows)]
use windows_sys::Win32::System::Console::{AttachConsole, ATTACH_PARENT_PROCESS};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, TryRecvError};
use std::sync::Arc;

use eframe::egui;
use editor::EditDraft;
use layout::{Classic, Item};
use picture::{BackImage, Picture};
use egui::{
    Align, Color32, ColorImage, Event, FontId, Frame,
    Layout, Pos2, Rect, RichText, Rounding, Sense, Stroke, Ui, Vec2, ViewportCommand,
};

const BRIGHTNESS_DEFAULT: u8 = 200;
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
const ERROR: Color32 = Color32::from_rgb(220, 90, 90);
const DIVIDER: Color32 = Color32::from_rgb(0x1c, 0x28, 0x3c);

#[derive(Copy, Clone, PartialEq, Eq)]
enum Page {
    Home,
    ThemeShop,
    ThemeEditor,
    Settings,
    About,
}

#[derive(Clone, PartialEq)]
struct ThemeEntry {
    name: String,
    front: Color32,
    back: Color32,
    /// Drawn over the background color.
    /// What the background color changes to, if it does.
    fade: Option<picture::Fade>,
    image: Option<BackImage>,
    /// Bottom layer first.
    items: Vec<Item>,
    custom: bool,
}

impl ThemeEntry {
    /// The background picture and any used as items.
    fn pictures(&self) -> impl Iterator<Item = &Arc<Picture>> {
        let items = self.items.iter().filter_map(|i| match &i.kind {
            layout::Kind::Image(picture) => Some(picture),
            _ => None,
        });
        self.image.iter().map(|i| &i.picture).chain(items)
    }

    /// The background video, if there is one.
    fn clip(&self) -> Option<&Arc<clip::Clip>> {
        self.image.as_ref()?.clip.as_ref()
    }

    /// Names of the kept files this theme uses.
    fn files(&self) -> impl Iterator<Item = &str> {
        self.pictures().map(|p| p.file.as_str()).chain(self.clip().map(|c| c.file.as_str()))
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
    /// Closing the window leaves the app running in the tray.
    keep_running: bool,
    /// Live readings were on when the app closed, so it turns them on again.
    screen_on: bool,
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
            keep_running: true,
            screen_on: false,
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

/// What happens once the user has decided about unsaved changes.
enum Next {
    Open(Box<EditDraft>),
    CloseEditor,
    Quit,
}

struct App {
    page: Page,
    cfg: AppConfig,
    link: serial::Link,
    themes: Vec<ThemeEntry>,
    custom_themes: Vec<ThemeEntry>,
    draft: EditDraft,
    /// The user's own theme waiting for a yes or no to being deleted.
    deleting: Option<usize>,
    /// Waiting for an answer about unsaved changes.
    leaving: Option<Next>,
    /// Everything is settled, so the next close really quits.
    quit_now: bool,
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
    /// Missing if Windows wouldn't add the icon. Closing then quits.
    #[cfg(windows)]
    tray: Option<tray::Tray>,
    /// Started by Windows: the window goes to the tray after its first frame.
    start_in_tray: bool,
    /// Whether Windows starts the app. Read again each time Settings opens.
    #[cfg(windows)]
    with_windows: Option<bool>,
    #[cfg(windows)]
    temperature_setup: TemperatureSetup,
}

// How often Settings re-lists the COM ports (catches unplug/replug).
const PORT_REFRESH: std::time::Duration = std::time::Duration::from_secs(2);

/// How often the window redraws with nobody touching it.
const REDRAW: std::time::Duration = std::time::Duration::from_millis(100);

struct ScreenshotRequest {
    path: PathBuf,
    frames_needed: u32,
    frames_drawn: u32,
    saved: bool,
}

impl App {
    fn new(screenshot: Option<PathBuf>) -> Self {
        Self::with_folder(settings::data_folder(), screenshot)
    }

    fn with_folder(folder: PathBuf, screenshot: Option<PathBuf>) -> Self {
        let themes = built_in_themes();
        let sensors = sensors::Sensors::start();
        let copy_error = settings::bring_over_old_files(&folder)
            .err()
            .map(|e| format!("Couldn't copy your DisplayDeck settings and themes: {e}"));
        fonts::load_added(&folder.join(fonts::FOLDER));
        let user_themes_path = folder.join("themes.json");
        let (custom_themes, load_error) = panel::load_list(&user_themes_path);
        let items = custom_themes.iter().flat_map(|t| &t.items);
        fonts::use_installed(items.map(|i| i.font.as_str()));
        let settings_path = folder.join("settings.txt");
        let all: Vec<&ThemeEntry> = themes.iter().chain(&custom_themes).collect();
        let cfg = settings::from_text(
            &std::fs::read_to_string(&settings_path).unwrap_or_default(),
            &all,
        );
        let saver = settings::Saver::new(settings_path, settings::to_text(&cfg, &all));
        let pusher = pusher::Pusher::new(sensors.clone());
        #[cfg(windows)]
        if screenshot.is_none() {
            power::watch(pusher.clone());
        }
        if cfg.screen_on && screenshot.is_none() {
            pusher.start();
        }
        Self {
            page: Page::Home,
            cfg,
            link: serial::Link::default(),
            themes,
            custom_themes,
            draft: EditDraft::new_blank(),
            deleting: None,
            leaving: None,
            quit_now: false,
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
            pusher,
            #[cfg(windows)]
            tray: None,
            start_in_tray: false,
            #[cfg(windows)]
            with_windows: None,
            #[cfg(windows)]
            temperature_setup: TemperatureSetup::default(),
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
        for old in replaced.iter().flat_map(ThemeEntry::files) {
            if result.is_ok() {
                result = picture::remove_if_unused(&folder, old, &self.custom_themes);
            }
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
                Ok(Ok(theme)) => {
                    fonts::use_installed(theme.items.iter().map(|i| i.font.as_str()));
                    self.import = Import::Preview(Box::new(theme));
                }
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
            self.draft.drop_picture(path);
        } else if clip::EXTENSIONS.contains(&kind.as_str()) && self.page == Page::ThemeEditor {
            self.draft.drop_video(path);
        } else if kind == panel::EXTENSION {
            // Don't swap out a theme the user is still deciding about.
            if matches!(self.import, Import::None) {
                self.import_theme(Some(path));
            }
        } else {
            self.page = Page::ThemeShop;
            self.file_note = Some(Err(String::from(
                "Drop a .displaypush theme anywhere, or a picture or video on the Theme Editor.",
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

    /// Opens the selected theme, or a copy of it if it's built in.
    fn edit_current(&mut self) {
        let built = self.themes.len();
        self.open_editor(match self.cfg.theme_index.checked_sub(built) {
            Some(j) if j < self.custom_themes.len() => {
                EditDraft::from_theme(j, &self.custom_themes[j])
            }
            _ => EditDraft::copy_of(self.current_theme()),
        });
    }

    fn open_editor(&mut self, draft: EditDraft) {
        self.page = Page::ThemeEditor;
        // Already open with changes: carry on with those.
        let same =
            draft.editing_index.is_some() && draft.editing_index == self.draft.editing_index;
        if !(same && self.draft.is_changed()) {
            self.leave_draft(Next::Open(Box::new(draft)));
        }
    }

    /// Does `next` now, or after asking about unsaved changes.
    fn leave_draft(&mut self, next: Next) {
        if self.draft.is_changed() {
            self.page = Page::ThemeEditor;
            self.leaving = Some(next);
            return;
        }
        match next {
            Next::Open(draft) => self.draft = *draft,
            Next::CloseEditor => {
                self.draft = EditDraft::new_blank();
                self.page = Page::ThemeShop;
            }
            Next::Quit => self.quit_now = true,
        }
    }

    fn save_draft(&mut self) {
        let draft = std::mem::replace(&mut self.draft, EditDraft::new_blank());
        let mut theme = draft.theme;
        if theme.name.trim().is_empty() {
            theme.name = String::from("My Theme");
        }
        let replaced = match draft.editing_index {
            Some(i) if i < self.custom_themes.len() => {
                self.cfg.theme_index = self.themes.len() + i;
                Some(std::mem::replace(&mut self.custom_themes[i], theme))
            }
            _ => {
                theme.name = panel::free_name(&theme.name, &self.custom_themes);
                self.custom_themes.push(theme);
                self.cfg.theme_index = self.total_themes() - 1;
                None
            }
        };
        self.save_themes(replaced);
    }

    fn leaving_window(&mut self, ctx: &egui::Context) {
        if self.leaving.is_none() {
            return;
        }
        let (mut save, mut discard, mut stay) = (false, false, false);
        egui::Window::new("Save your changes?")
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .show(ctx, |ui| {
                ui.label(RichText::new(&self.draft.theme.name).size(15.0).strong());
                let text = "This theme has changes you haven't saved.";
                ui.label(RichText::new(text).color(TEXT_DIM).size(12.0));
                ui.horizontal(|ui| {
                    let label = RichText::new("Save changes").color(ACCENT);
                    let button = ui.add_enabled(self.draft.is_ready(), egui::Button::new(label));
                    save = button.on_disabled_hover_text(editor::CHOOSE_FIRST).clicked();
                    discard = ui.button("Discard").clicked();
                    stay = ui.button("Keep editing").clicked();
                });
            });
        if !(save || discard || stay) {
            return;
        }
        let Some(next) = self.leaving.take().filter(|_| !stay) else { return };
        if save {
            self.save_draft();
            // Don't quit on a theme that couldn't be written.
            if self.save_error.is_some() && matches!(next, Next::Quit) {
                self.page = Page::ThemeShop;
                return;
            }
        } else {
            self.draft = EditDraft::new_blank();
        }
        self.leave_draft(next);
    }

    fn delete_window(&mut self, ctx: &egui::Context) {
        let Some(j) = self.deleting.filter(|j| *j < self.custom_themes.len()) else { return };
        let (mut yes, mut no) = (false, false);
        egui::Window::new("Delete this theme?")
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .show(ctx, |ui| {
                ui.label(RichText::new(&self.custom_themes[j].name).size(15.0).strong());
                let text = "This can't be undone. Export it first if you might want it back.";
                ui.label(RichText::new(text).color(TEXT_DIM).size(12.0));
                ui.horizontal(|ui| {
                    yes = ui.button(RichText::new("Delete").color(ERROR)).clicked();
                    no = ui.button("Cancel").clicked();
                });
            });
        if yes || no {
            self.deleting = None;
        }
        if !yes {
            return;
        }
        let deleted = self.custom_themes.remove(j);
        // Keep the same theme selected now that the list has shifted.
        let removed = self.themes.len() + j;
        match self.cfg.theme_index.cmp(&removed) {
            std::cmp::Ordering::Greater => self.cfg.theme_index -= 1,
            std::cmp::Ordering::Equal => self.cfg.theme_index = 0,
            std::cmp::Ordering::Less => {}
        }
        // The editor may hold a theme from this list, too.
        self.draft.editing_index = match self.draft.editing_index {
            Some(i) if i == j => None,
            Some(i) if i > j => Some(i - 1),
            other => other,
        };
        self.save_themes(Some(deleted));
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
            self.nav_item(ui, Page::ThemeShop, "Themes");
            let unsaved = self.draft.is_changed();
            let label = if unsaved { "Theme Editor (unsaved)" } else { "Theme Editor" };
            self.nav_item(ui, Page::ThemeEditor, label);
            self.nav_item(ui, Page::Settings, "Settings");
            self.nav_item(ui, Page::About, "About");
            ui.add_space(20.0);
        });
    }

    fn nav_item(&mut self, ui: &mut Ui, page: Page, label: &str) {
        let active = self.page == page;
        let full = ui.available_width();
        let (rect, resp) = ui.allocate_exact_size(Vec2::new(full, 42.0), Sense::click());
        if resp.clicked() && page == Page::ThemeEditor && !active && !self.draft.is_changed() {
            self.edit_current();
        } else if resp.clicked() {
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
        page_title(ui, "Home", "Pick a theme and show it on your screen.");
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
                    // Left open in the background, the still picture is enough.
                    if ui.input(|i| i.focused) {
                        clip::animate(ui.ctx(), &theme);
                    }
                    draw_round_preview(ui, 280.0, &theme, &self.cfg, &self.sensors.read());
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        ui.vertical(|ui| {
                            ui.label(RichText::new(&theme.name).color(TEXT).size(13.0).strong());
                            let (kind, color) = if theme.custom {
                                ("Your theme", ACCENT)
                            } else {
                                ("Built-in theme", TEXT_DIM)
                            };
                            ui.label(RichText::new(kind).color(color).size(11.0));
                        });
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let button = if theme.custom {
                                ui.button("Edit")
                            } else {
                                ui.button("Customize").on_hover_text(CUSTOMIZE)
                            };
                            if button.clicked() {
                                self.edit_current();
                            }
                        });
                    });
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
                    ui.label(RichText::new("Screen").size(14.0).color(TEXT));
                    ui.add_space(4.0);
                    let yellow = Color32::from_rgb(240, 200, 80);
                    let (status_text, status_color) = match push.mode {
                        Mode::Off if push.link.is_some() => ("Turning off…", yellow),
                        Mode::Off => ("Off", TEXT_DIM),
                        _ if push.link.is_none() => ("Waiting for the screen…", yellow),
                        _ if push.preparing => ("Preparing the video…", yellow),
                        Mode::Live => ("Live", ACCENT),
                        Mode::Paused => ("Paused", Color32::from_rgb(140, 170, 220)),
                        Mode::Single if push.shown => ("Showing, not live", ACCENT),
                        Mode::Single => ("Sending…", yellow),
                    };
                    ui.horizontal(|ui| {
                        let (r, _) = ui.allocate_exact_size(Vec2::splat(10.0), Sense::hover());
                        ui.painter().circle_filled(r.center(), 5.0, status_color);
                        ui.label(RichText::new(status_text).color(status_color).size(13.0))
                            .on_hover_text(format!(
                                "Updates sent: {} ({} only the parts that changed)",
                                push.frames_sent, push.partial_sent
                            ));
                    });
                    ui.add_space(6.0);
                    let big = Vec2::new(push_w, 40.0);
                    if matches!(push.mode, Mode::Live | Mode::Paused) {
                        if ui.add_sized(big, egui::Button::new("Stop")).clicked() {
                            self.pusher.stop();
                            self.cfg.screen_on = false;
                        }
                    } else {
                        let label = RichText::new("Show on screen").color(BG_DARK).size(15.0);
                        let button = egui::Button::new(label.strong()).fill(ACCENT);
                        let hint = "Keeps the readings live, and turns on by itself next time";
                        if ui.add_sized(big, button).on_hover_text(hint).clicked() {
                            self.pusher.start();
                            self.cfg.screen_on = true;
                        }
                    }
                    ui.horizontal(|ui| {
                        if push.mode == Mode::Live {
                            let hint = if self.current_theme().clip().is_some() {
                                "Freezes the readings. The video keeps playing."
                            } else {
                                "Freezes what's on the screen now"
                            };
                            if ui.button("Pause").on_hover_text(hint).clicked() {
                                self.pusher.pause();
                            }
                        } else if push.mode == Mode::Paused {
                            if ui.button("Resume").clicked() {
                                self.pusher.start();
                            }
                        } else {
                            let hint = "Sends the theme as it is now, without keeping it live";
                            if ui.button("Show once").on_hover_text(hint).clicked() {
                                self.pusher.upload();
                                self.cfg.screen_on = false;
                            }
                        }
                        if push.mode == Mode::Single && ui.button("Stop").clicked() {
                            self.pusher.stop();
                        }
                    });
                    ui.add_space(6.0);
                    ui.add(egui::Label::new(RichText::new(&push.message).color(TEXT_DIM).size(11.0)).wrap(true));
                    let temperature = Some(layout::Source::CpuTemperature);
                    let shows_it = self.current_theme().items.iter().any(|i| i.source() == temperature);
                    if shows_it && self.sensors.read().cpu_temp_c.is_none() {
                        ui.add_space(4.0);
                        temperature_hint(ui);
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
                            if ui.button("+ New theme").clicked() {
                                self.open_editor(EditDraft::new_blank());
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
                                    self.open_editor(EditDraft::from_theme(j, &self.custom_themes[j]));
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
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Built-in themes").size(15.0).color(TEXT));
                    // With themes of their own, the button is in that row.
                    if self.custom_themes.is_empty() {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui.button("+ New theme").clicked() {
                                self.open_editor(EditDraft::new_blank());
                            }
                        });
                    }
                });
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

    /// The "Connected screen" part of Settings.
    fn device_section(&mut self, ui: &mut Ui) {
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
                            RichText::new("Connected screen")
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
        page_title(ui, "Themes", "Yours first, then the built-in ones.");
        if let Some(e) = &self.save_error {
            ui.label(RichText::new(e).color(ERROR).size(12.0));
            ui.add_space(8.0);
        }
        ui.horizontal(|ui| {
            if ui.button("+ New theme").clicked() {
                self.open_editor(EditDraft::new_blank());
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
                Some(Err(text)) => RichText::new(text).color(ERROR),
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
        let mut copy: Option<ThemeEntry> = None;
        let can_export = self.exporting.is_none();
        let showing = self.pusher.status().mode == pusher::Mode::Live;
        egui::ScrollArea::vertical().show(ui, |ui| {
            let mut i = 0;
            while i < all.len() {
                ui.horizontal(|ui| {
                    for c in 0..cols {
                        if i + c >= all.len() {
                            break;
                        }
                        let (abs_i, t) = &all[i + c];
                        let selected = *abs_i == self.cfg.theme_index;
                        Frame::none()
                            .fill(PANEL_BG)
                            .stroke(if selected { Stroke::new(1.5_f32, ACCENT) } else { Stroke::NONE })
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
                                    if t.clip().is_some() {
                                        ui.label(RichText::new("video").color(TEXT_DIM).size(10.0));
                                    }
                                });
                                ui.add_space(4.0);
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().button_padding.x = 10.0;
                                    if selected {
                                        selected_badge(ui, showing);
                                    } else if ui.button("Use").clicked() {
                                        apply = Some(*abs_i);
                                    }
                                    if ui.add_enabled(can_export, egui::Button::new("Export")).clicked() {
                                        export = Some(t.clone());
                                    }
                                    if !t.custom
                                        && ui
                                            .button("Customize")
                                            .on_hover_text(CUSTOMIZE)
                                            .clicked()
                                    {
                                        copy = Some(t.clone());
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
        if let Some(t) = copy {
            self.open_editor(EditDraft::copy_of(&t));
        }
        if let Some(t) = export {
            self.export_theme(t);
        }
        if let Some(i) = apply {
            self.cfg.theme_index = i;
        }
        if let Some(j) = edit {
            self.open_editor(EditDraft::from_theme(j, &self.custom_themes[j]));
        }
        if delete.is_some() {
            self.deleting = delete;
        }
    }

    fn page_theme_editor(&mut self, ui: &mut Ui) {
        let new = self.draft.editing_index.is_none();
        let heading = if new { "New Theme" } else { "Edit Theme" };
        let about = match &self.draft.copied_from {
            Some(name) => format!("Your own copy of {name}. The built-in theme stays as it is."),
            None => String::from("Add items, drag them into place, save."),
        };
        page_title(ui, heading, &about);
        match self.draft.show(ui, &mut self.cfg, &self.sensors.read()) {
            Some(editor::Action::Save) => {
                self.save_draft();
                self.page = Page::ThemeShop;
            }
            Some(editor::Action::Cancel) => self.leave_draft(Next::CloseEditor),
            None => {}
        }
    }

    fn page_settings(&mut self, ui: &mut Ui) {
        page_title(ui, "Settings", "How the screen looks, updates and connects.");
        if let Some(e) = &self.save_error {
            ui.label(RichText::new(e).color(ERROR).size(12.0));
            ui.add_space(8.0);
        }
        ui.columns(2, |cols| {
            Frame::none()
                .fill(PANEL_BG)
                .rounding(Rounding::same(14.0))
                .inner_margin(egui::Margin::same(20.0))
                .show(&mut cols[0], |ui| {
                    ui.set_min_size(Vec2::new(ui.available_width(), 140.0));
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
            Frame::none()
                .fill(PANEL_BG)
                .rounding(Rounding::same(14.0))
                .inner_margin(egui::Margin::same(20.0))
                .show(&mut cols[1], |ui| {
                    ui.set_min_size(Vec2::new(ui.available_width(), 140.0));
                    ui.label(RichText::new("Readings").size(14.0).color(TEXT));
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Temperature").color(TEXT_DIM).size(12.0));
                        unit_picker(ui, &mut self.cfg.fahrenheit);
                    });
                    #[cfg(windows)]
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("CPU temperature").color(TEXT_DIM).size(12.0));
                        let source = self.temperature_setup.source(&self.sensors.read());
                        ui.label(RichText::new(source).size(12.0));
                        let change = if source == "Not set up" { "Set up" } else { "Change" };
                        if ui.link(RichText::new(change).color(ACCENT).size(12.0)).clicked() {
                            ui.data_mut(|d| d.insert_temp(temperature_help(), true));
                        }
                    });
                    if let Some(name) = self.sensors.gpu_name() {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("Graphics card").color(TEXT_DIM).size(12.0));
                            ui.label(RichText::new(name).size(12.0));
                        });
                    }
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Extra delay between updates").color(TEXT_DIM).size(12.0));
                        ui.add(egui::Slider::new(&mut self.cfg.extra_delay_ms, 0..=5000).suffix(" ms"));
                    });
                });
        });
        ui.add_space(12.0);
        Frame::none()
            .fill(PANEL_BG)
            .rounding(Rounding::same(14.0))
            .inner_margin(egui::Margin::same(20.0))
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.label(RichText::new("When I close the window").size(14.0).color(TEXT));
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut self.cfg.keep_running, true, "Keep running");
                    ui.selectable_value(&mut self.cfg.keep_running, false, "Quit");
                });
                let text = if self.cfg.keep_running {
                    "The screen stays on. DisplayPush moves to the tray by the clock: click its icon to open it, or right-click and pick Quit."
                } else {
                    "DisplayPush closes and the screen goes black."
                };
                ui.label(RichText::new(text).color(TEXT_DIM).size(12.0));
                #[cfg(windows)]
                self.startup_switch(ui);
            });
        ui.add_space(12.0);
        self.device_section(ui);
    }

    #[cfg(windows)]
    fn startup_switch(&mut self, ui: &mut Ui) {
        ui.add_space(12.0);
        ui.label(RichText::new("When Windows starts").size(14.0).color(TEXT));
        ui.add_space(8.0);
        let was = *self.with_windows.get_or_insert_with(startup::is_on);
        let mut on = was;
        ui.horizontal(|ui| {
            ui.selectable_value(&mut on, true, "Start DisplayPush");
            ui.selectable_value(&mut on, false, "Do nothing");
        });
        if on != was {
            if let Err(e) = startup::set(on) {
                self.note_save("Start with Windows choice", Err(e));
            }
            self.with_windows = None;
        }
        let text = if !on {
            "Open DisplayPush yourself to turn on the screen."
        } else if self.cfg.screen_on {
            "DisplayPush opens in the tray after you sign in, and your theme comes on."
        } else {
            "DisplayPush opens in the tray after you sign in. The screen stays off until you click Show on screen on Home."
        };
        ui.label(RichText::new(text).color(TEXT_DIM).size(12.0));
    }

    fn page_about(&mut self, ui: &mut Ui) {
        page_title(ui, "About", "");
        Frame::none()
            .fill(PANEL_BG)
            .rounding(Rounding::same(14.0))
            .inner_margin(egui::Margin::same(24.0))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.add(egui::Image::new((logo(ui.ctx()), Vec2::splat(64.0))));
                    ui.add_space(8.0);
                    ui.vertical(|ui| {
                        let name = RichText::new("DisplayPush").color(ACCENT).size(28.0);
                        ui.label(name.strong());
                        ui.label(RichText::new("USB display studio").color(TEXT_DIM));
                    });
                });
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
                        #[cfg(windows)]
                        {
                            ui.label("");
                            ui.label("CPU temperature module: PawnIO.Modules by namazso, LGPL-2.1");
                            ui.end_row();
                        }
                    });
            });
    }
}

/// The large icon, loaded once.
fn logo(ctx: &egui::Context) -> egui::TextureId {
    let id = egui::Id::new("logo");
    let loaded: Option<egui::TextureHandle> = ctx.data(|d| d.get_temp(id));
    let texture = loaded.unwrap_or_else(|| {
        let pixels = image::load_from_memory(LOGO).expect("a PNG built into the app").into_rgba8();
        let size = [pixels.width() as usize, pixels.height() as usize];
        let pixels = ColorImage::from_rgba_unmultiplied(size, &pixels);
        let texture = ctx.load_texture("logo", pixels, egui::TextureOptions::LINEAR);
        ctx.data_mut(|d| d.insert_temp(id, texture.clone()));
        texture
    });
    texture.id()
}

impl App {
    /// Closing the window hides it, unless Quit was picked or that's turned off.
    /// Quitting asks about unsaved changes first.
    fn check_close(&mut self, ctx: &egui::Context) {
        if self.screenshot.is_some() || !ctx.input(|i| i.viewport().close_requested()) {
            return;
        }
        #[cfg(windows)]
        if let Some(tray) = &self.tray {
            if self.cfg.keep_running && !tray.quitting() && !self.quit_now {
                tray.hide_window();
                ctx.send_viewport_cmd(ViewportCommand::CancelClose);
                // Nothing runs here while hidden, so save now, not in a second.
                let text = self.settings_text();
                if let Err(e) = self.saver.flush(text) {
                    self.note_save("settings", Err(e));
                }
                return;
            }
        }
        if !self.quit_now && self.draft.is_changed() {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            self.leave_draft(Next::Quit);
            #[cfg(windows)]
            if let Some(tray) = &self.tray {
                tray.stay();
            }
        }
    }

    /// Everything in the window.
    fn show(&mut self, ctx: &egui::Context) {
        // One thing at a time while a question is open.
        let asking = self.leaving.is_some() || self.deleting.is_some();
        egui::SidePanel::left("nav")
            .exact_width(220.0)
            .resizable(false)
            .frame(Frame::none().fill(SIDEBAR_BG))
            .show(ctx, |ui| {
                ui.set_enabled(!asking);
                self.sidebar(ui);
            });

        egui::CentralPanel::default()
            .frame(
                Frame::none()
                    .fill(BG_DARK)
                    .inner_margin(egui::Margin::symmetric(26.0, 22.0)),
            )
            .show(ctx, |ui| {
                ui.set_enabled(!asking);
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| match self.page {
                        Page::Home => self.page_home(ui),
                        Page::ThemeShop => self.page_theme_shop(ui),
                        Page::ThemeEditor => self.page_theme_editor(ui),
                        Page::Settings => self.page_settings(ui),
                        Page::About => self.page_about(ui),
                    });
            });

        self.check_files(ctx);
        self.import_window(ctx);
        self.delete_window(ctx);
        self.leaving_window(ctx);
        #[cfg(windows)]
        self.temperature_setup.window(ctx, &self.sensors.read());
        self.check_close(ctx);
        if self.quit_now {
            ctx.send_viewport_cmd(ViewportCommand::Close);
        }
    }
}

impl eframe::App for App {
    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        // Don't leave a frozen reading on the screen. Switched off, it also
        // can't get stuck if the PC sleeps later.
        if self.screenshot.is_none() {
            self.pusher.sleep(std::time::Duration::from_secs(4));
        }
        if self.screenshot.is_none() {
            let text = self.settings_text();
            if let Err(e) = self.saver.flush(text) {
                eprintln!("Couldn't save your settings: {e}");
            }
        }
    }

    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        fonts::sync(ctx);
        self.apply_style(ctx);
        self.pusher.set_scene(self.current_theme(), &self.cfg);
        if self.screenshot.is_none() {
            let text = self.settings_text();
            if let Err(e) = self.saver.update(text) {
                self.note_save("settings", Err(e));
            }
        }

        self.show(ctx);
        #[cfg(windows)]
        {
            if self.page != Page::Settings {
                self.with_windows = None;
            }
            if std::mem::take(&mut self.start_in_tray) {
                if let Some(tray) = &self.tray {
                    tray.start_hidden();
                }
            }
        }
        // Mouse and keys redraw right away by themselves. This is for readings,
        // and drawing nonstop would keep a processor core busy.
        ctx.request_repaint_after(REDRAW);

        if let Some(shot) = self.screenshot.as_mut() {
            ctx.request_repaint();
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

/// For the window, taskbar and tray. The .exe has its own, from build.rs.
const ICON: &[u8] = include_bytes!("../assets/icon-window.png");
const LOGO: &[u8] = include_bytes!("../assets/icon-256.png");

const CUSTOMIZE: &str = "Make your own version of this theme. The built-in one stays as it is.";

/// Takes the place of "Use" on the theme that's already picked.
fn selected_badge(ui: &mut Ui, showing: bool) {
    let (label, hint) = if showing {
        ("In use", "This theme is on the screen")
    } else {
        ("Selected", "Click Show on screen on the Home page to see it")
    };
    let badge = egui::Button::new(RichText::new(label).color(ACCENT))
        .fill(Color32::TRANSPARENT)
        .stroke(Stroke::new(1.0_f32, ACCENT))
        .sense(Sense::hover());
    ui.add(badge).on_hover_text(hint);
}

fn temperature_help() -> egui::Id {
    egui::Id::new("temperature help")
}

/// Says why a temperature shows "--", with a way to the steps.
fn temperature_hint(ui: &mut Ui) {
    ui.horizontal(|ui| {
        ui.label(RichText::new("No CPU temperature yet.").color(TEXT_DIM).size(12.0));
        if ui.link(RichText::new("How to set it up").color(ACCENT).size(12.0)).clicked() {
            ui.data_mut(|d| d.insert_temp(temperature_help(), true));
        }
    });
}

fn color_warning() -> Color32 {
    Color32::from_rgb(255, 200, 70)
}

/// The "Show the CPU temperature" window, and the setup behind it.
#[cfg(windows)]
#[derive(Default)]
struct TemperatureSetup {
    now: cputemp::Setup,
    checked: Option<std::time::Instant>,
    /// Waiting for Windows' question and the change after it.
    changing: Option<Receiver<Result<(), String>>>,
    error: Option<String>,
}

#[cfg(windows)]
impl TemperatureSetup {
    fn refresh(&mut self) {
        if let Some(result) = self.changing.as_ref().and_then(|rx| rx.try_recv().ok()) {
            self.changing = None;
            self.error = result.err();
            self.checked = None;
        }
        if self.checked.is_none_or(|t| t.elapsed() > std::time::Duration::from_secs(1)) {
            self.now = cputemp::Setup::check();
            self.checked = Some(std::time::Instant::now());
        }
    }

    fn start(&mut self, change: cputemp::Change) {
        self.error = None;
        self.changing = Some(cputemp::start_change(change));
    }

    /// For Settings: where the temperature comes from.
    fn source(&mut self, data: &sensors::Readings) -> &'static str {
        self.refresh();
        match (data.cpu_temp_c, self.now.service) {
            (Some(_), true) if self.now.problem.is_none() => "Read in the background",
            (Some(_), _) => "From HWiNFO",
            (None, true) => "Not working",
            (None, false) => "Not set up",
        }
    }

    fn window(&mut self, ctx: &egui::Context, data: &sensors::Readings) {
        let mut open = ctx.data(|d| d.get_temp(temperature_help())).unwrap_or(false);
        if !open {
            return;
        }
        self.refresh();
        let supported = cputemp::cpu_is_supported();
        egui::Window::new("Show the CPU temperature")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_width(400.0)
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .show(ctx, |ui| {
                if supported || self.now.service {
                    self.background_steps(ui, data);
                    ui.add_space(6.0);
                    egui::CollapsingHeader::new("Use HWiNFO instead")
                        .show(ui, |ui| hwinfo_steps(ui, data));
                } else {
                    hwinfo_steps(ui, data);
                }
                if let Some(c) = data.cpu_temp_c {
                    ui.add_space(6.0);
                    let text = format!("Working: {c:.0}°C ({:.0}°F)", c * 1.8 + 32.0);
                    ui.label(RichText::new(text).color(ACCENT).strong());
                }
            });
        ctx.data_mut(|d| d.insert_temp(temperature_help(), open));
    }

    fn background_steps(&mut self, ui: &mut Ui, data: &sensors::Readings) {
        let done = |ui: &mut Ui, text: &str| {
            ui.label(RichText::new(text).color(ACCENT));
        };
        ui.label("DisplayPush can read it in the background, with no other program open.");
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.label("1.  Install PawnIO, a free driver, from");
            ui.hyperlink_to("pawnio.eu", "https://pawnio.eu/");
            if self.now.driver {
                done(ui, "Installed");
            }
        });
        ui.horizontal(|ui| {
            ui.label("2.  Click Set up. Windows asks for permission once.");
            if self.now.service {
                done(ui, "Done");
            }
        });
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            if self.changing.is_some() {
                ui.spinner();
                ui.label("Waiting for Windows. Click Yes when it asks.");
                return;
            }
            // Setting up again repairs a service that stopped working.
            let works = self.now.service && self.now.problem.is_none() && data.cpu_temp_c.is_some();
            if !works {
                let text = if self.now.service { "Set up again" } else { "Set up" };
                let button = egui::Button::new(RichText::new(text).color(ACCENT));
                let button = ui.add_enabled(self.now.driver, button);
                if button.on_disabled_hover_text("Install PawnIO first").clicked() {
                    self.start(cputemp::Change::SetUp);
                }
            }
            if self.now.service {
                let hint = "Takes the background service off this PC. Do this before uninstalling PawnIO.";
                if ui.button("Remove").on_hover_text(hint).clicked() {
                    self.start(cputemp::Change::Remove);
                }
            }
        });
        let problem = self.error.as_ref().or(self.now.problem.as_ref());
        if let (Some(problem), None) = (problem, &self.changing) {
            let text = RichText::new(problem).color(color_warning());
            ui.add(egui::Label::new(text).wrap(true));
        }
    }
}

#[cfg(windows)]
fn hwinfo_steps(ui: &mut Ui, data: &sensors::Readings) {
    ui.label("HWiNFO is a separate program that has to stay open.");
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        ui.label("1.  Install HWiNFO 64 from");
        ui.hyperlink_to("hwinfo.com", "https://www.hwinfo.com/download/");
    });
    for step in [
        "2.  Start it with Sensors-only ticked, or click Sensors if it's open already.",
        "3.  In the sensors window, click the gear and go to the HWiNFO Gadget tab.",
        "4.  Tick Enable reporting to Gadget.",
        "5.  Scroll down the list, past the core rows, and click CPU (Tctl/Tdie) on AMD or CPU Package on Intel. Pick the temperature, not the power.",
        "6.  Tick Report value in Gadget (gray until you click a row), then click OK.",
        "7.  Leave HWiNFO running. You can minimize it.",
    ] {
        ui.label(step);
    }
    if data.cpu_temp_c.is_none() {
        ui.add_space(6.0);
        ui.label(RichText::new(sensors::what_is_missing()).color(color_warning()));
    }
}

/// °C or °F, for the whole app.
fn unit_picker(ui: &mut Ui, fahrenheit: &mut bool) {
    ui.selectable_value(fahrenheit, false, "°C");
    ui.selectable_value(fahrenheit, true, "°F");
}

fn draw_round_preview(
    ui: &mut Ui,
    size: f32,
    theme: &ThemeEntry,
    cfg: &AppConfig,
    data: &sensors::Readings,
) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    draw_round(&ui.painter_at(rect), rect, theme, cfg, data);
    resp
}

/// The theme as the round screen shows it: nothing outside the circle.
fn draw_round(
    painter: &egui::Painter,
    square: Rect,
    theme: &ThemeEntry,
    cfg: &AppConfig,
    data: &sensors::Readings,
) {
    layout::draw_theme(painter, square, theme, cfg.fahrenheit, data);
    let (center, width) = (square.center(), square.width());
    painter.circle_stroke(center, width * 0.605, Stroke::new(width * 0.21, PANEL_BG));
    // Dim overlay to suggest brightness
    let a = 255 - cfg.brightness;
    if a > 0 {
        let shade = Color32::from_rgba_unmultiplied(0, 0, 0, a / 2);
        painter.circle_filled(center, width / 2.0 - 1.0, shade);
    }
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
    draw_round(&ui.painter_at(inner_rect), inner_rect, theme, cfg, data);
    painter.text(
        Pos2::new(rect.center().x, rect.max.y - 10.0),
        egui::Align2::CENTER_CENTER,
        &theme.name,
        FontId::proportional(11.0),
        if selected { TEXT } else { TEXT_DIM },
    );
    resp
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
            fade: None,
            image: None,
            items: Classic::default().items(),
            custom: false,
        })
        .collect()
}

fn color_edit(ui: &mut Ui, color: &mut Color32) {
    let mut arr = [color.r(), color.g(), color.b()];
    if ui.color_edit_button_srgb(&mut arr).changed() {
        *color = Color32::from_rgb(arr[0], arr[1], arr[2]);
    }
    // The code, to read, type or paste. Until it's complete the color stays.
    let id = ui.next_auto_id().with("hex");
    let mut text = format!("#{:02X}{:02X}{:02X}", color.r(), color.g(), color.b());
    if ui.memory(|m| m.has_focus(id)) {
        text = ui.data(|d| d.get_temp(id)).unwrap_or(text);
    }
    let edit = egui::TextEdit::singleline(&mut text)
        .id(id)
        .desired_width(58.0)
        .font(egui::FontId::proportional(11.0));
    if ui.add(edit).changed() {
        let code = text.trim();
        if let Some(typed) = parse_hex_color(code.strip_prefix('#').unwrap_or(code)) {
            *color = typed;
        }
    }
    ui.data_mut(|d| d.insert_temp(id, text));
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
                clip: None,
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
                items: Classic {
                    ring: fchar(0),
                    percent: fchar(1),
                    temperature: fchar(2),
                    clock: fchar(3),
                    ticks: fchar(4),
                    // Themes saved before this option existed don't have it.
                    ram: flags.chars().nth(5) == Some('1'),
                    label,
                }
                .items(),
                fade: None,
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

/// These print to the terminal they're run from. The app has none of its own,
/// so no black window opens next to it.
#[cfg(windows)]
const TERMINAL_COMMANDS: [&str; 7] = [
    "--probe",
    "--test-red",
    "--test-pattern",
    "--test-image",
    "--speed-test",
    "--video-list",
    "--video-test",
];

fn main() -> Result<(), eframe::Error> {
    let args: Vec<String> = std::env::args().collect();
    // First, so the part with full rights never runs anything else.
    #[cfg(windows)]
    if let Some(code) = cputemp::handle_command(&args) {
        std::process::exit(code);
    }
    #[cfg(windows)]
    if args.iter().any(|a| TERMINAL_COMMANDS.contains(&a.as_str())) {
        // SAFETY: no pointers. Fails harmlessly without a terminal.
        unsafe { AttachConsole(ATTACH_PARENT_PROCESS) };
    }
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
    if args.iter().any(|a| a == "--video-list") {
        std::process::exit(video::run_list_cli());
    }
    if let Some(Some(clip)) = value_of("--video-test") {
        std::process::exit(video::run_test_cli(&clip, 20));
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
    #[cfg(windows)]
    let in_tray = args.iter().any(|a| a == startup::IN_TRAY);
    #[cfg(windows)]
    let only = if is_shot {
        None
    } else if let Some(only) = tray::OnlyCopy::claim(!in_tray) {
        Some(only)
    } else {
        if theme_file.is_some() {
            rfd::MessageDialog::new()
                .set_title("DisplayPush")
                .set_description("DisplayPush is already open. Use Import on its Themes page to add this theme.")
                .show();
        }
        return Ok(());
    };
    let mut viewport = egui::ViewportBuilder::default()
        .with_inner_size([1280.0, 820.0])
        .with_min_inner_size([1280.0, 820.0])
        .with_max_inner_size([1280.0, 820.0])
        .with_resizable(false)
        .with_title("DisplayPush");
    if let Ok(icon) = eframe::icon_data::from_png_bytes(ICON) {
        viewport = viewport.with_icon(icon);
    }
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
            #[cfg(windows)]
            if let Some(only) = only {
                startup::follow_move();
                match tray::Tray::new(cc, only) {
                    Ok(tray) => {
                        app.tray = Some(tray);
                        app.start_in_tray = in_tray;
                    }
                    Err(e) => eprintln!("No tray icon: {e}"),
                }
            }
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

#[cfg(test)]
mod tests {
    use super::*;

    /// Runs the whole app without a window or a screen.
    struct Bench {
        ctx: egui::Context,
        app: App,
        shapes: Vec<egui::epaint::ClippedShape>,
        commands: Vec<ViewportCommand>,
        folder: PathBuf,
    }

    impl Bench {
        fn new(name: &str) -> Self {
            let folder =
                std::env::temp_dir().join(format!("displaypush-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&folder);
            std::fs::create_dir_all(&folder).unwrap();
            let app = App::with_folder(folder.clone(), None);
            let ctx = egui::Context::default();
            let mut b = Self { ctx, app, shapes: vec![], commands: vec![], folder };
            b.frame(vec![], false);
            b.frame(vec![], false);
            b
        }

        fn frame(&mut self, events: Vec<Event>, close: bool) {
            let mut input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1280.0, 820.0))),
                events,
                ..Default::default()
            };
            if close {
                let window = input.viewports.entry(egui::ViewportId::ROOT).or_default();
                window.events.push(egui::ViewportEvent::Close);
            }
            let mut out = self.ctx.run(input, |ctx| self.app.show(ctx));
            self.shapes = out.shapes;
            let window = out.viewport_output.remove(&egui::ViewportId::ROOT);
            self.commands = window.map(|w| w.commands).unwrap_or_default();
        }

        fn find(&self, text: &str) -> Option<Pos2> {
            self.shapes.iter().find_map(|s| match &s.shape {
                egui::Shape::Text(t) if t.galley.text() == text => {
                    Some(t.pos + t.galley.size() / 2.0)
                }
                _ => None,
            })
        }

        fn click(&mut self, text: &str) {
            let pos = self.find(text).unwrap_or_else(|| panic!("no {text:?} to click"));
            let button = |pressed| Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Default::default(),
            };
            self.frame(vec![Event::PointerMoved(pos)], false);
            self.frame(vec![button(true)], false);
            self.frame(vec![button(false)], false);
            self.frame(vec![], false);
            self.frame(vec![], false);
        }

        fn change_draft(&mut self, name: &str) {
            self.app.draft.theme.name = name.into();
            self.frame(vec![], false);
        }
    }

    impl Drop for Bench {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.folder);
        }
    }

    #[test]
    fn a_dropped_video_is_cut_placed_and_saved() {
        let mut b = Bench::new("video-editor");
        let file = b.folder.join("my clip.mp4");
        std::fs::write(&file, media::tests::test_video(640, 480, 60)).unwrap();
        b.click("Theme Editor");
        b.app.draft.drop_video(file);
        let wait = |b: &mut Bench, text: &str| {
            let start = std::time::Instant::now();
            while b.find(text).is_none() {
                let d = &b.app.draft;
                let state = (d.picture_error(), d.is_ready(), d.theme.clip().map(|c| c.seconds));
                assert!(start.elapsed().as_secs() < 20, "no {text:?}: {state:?}");
                std::thread::sleep(std::time::Duration::from_millis(20));
                b.frame(vec![], false);
            }
            // Things settle into place a frame after they first appear.
            b.frame(vec![], false);
            b.frame(vec![], false);
        };
        wait(&mut b, "Use this part");
        assert!(b.app.draft.is_changed() && !b.app.draft.is_ready());
        b.click("Save");
        assert!(b.app.custom_themes.is_empty(), "nothing to save yet");
        b.click("Cancel video");
        assert!(!b.app.draft.is_changed() && b.app.draft.is_ready());

        b.app.draft.drop_video(b.folder.join("my clip.mp4"));
        wait(&mut b, "Use this part");
        b.click("Use this part");
        wait(&mut b, "Video, 2.0 seconds, plays in a loop.");
        wait(&mut b, "Reset");
        b.click("Reset");
        assert!(b.app.draft.theme.clip().is_some(), "Reset keeps the video");
        b.click("Save");
        assert_eq!(b.app.custom_themes.len(), 1);
        let kept = b.app.custom_themes[0].clip().unwrap().file.clone();
        assert!(b.folder.join("images").join(&kept).exists());

        // A file that isn't a video says so and changes nothing.
        b.click("Theme Editor");
        let bad = b.folder.join("notes.mp4");
        std::fs::write(&bad, "just text").unwrap();
        b.app.draft.drop_video(bad);
        let start = std::time::Instant::now();
        while b.app.draft.picture_error().is_none() {
            assert!(start.elapsed().as_secs() < 20);
            std::thread::sleep(std::time::Duration::from_millis(20));
            b.frame(vec![], false);
        }
        assert!(b.app.draft.picture_error().unwrap().starts_with("Can't use notes.mp4"));
        assert!(b.app.draft.theme.clip().is_some());
    }

    #[test]
    fn editor_opens_the_current_theme_and_never_drops_changes() {
        let mut b = Bench::new("leaving");
        // The selected theme is built in, so it opens as a copy.
        b.click("Theme Editor");
        assert_eq!(b.app.draft.theme.name, "Neon Core copy");
        assert!(!b.app.draft.is_changed());
        b.change_draft("First");

        // Looking elsewhere and coming back keeps the changes.
        b.click("Themes");
        b.click("Theme Editor (unsaved)");
        assert_eq!(b.app.draft.theme.name, "First");

        // Starting another theme asks. First stay, then save.
        b.click("Themes");
        b.click("+ New theme");
        b.click("Keep editing");
        assert_eq!(b.app.draft.theme.name, "First");
        assert!(b.app.custom_themes.is_empty());
        b.click("Themes");
        b.click("+ New theme");
        b.click("Save changes");
        assert_eq!(b.app.custom_themes[0].name, "First");
        assert_eq!(b.app.draft.theme.name, "My Theme");
        assert!(!b.app.draft.is_changed() && b.app.page == Page::ThemeEditor);

        // Cancel asks too, and Discard drops it.
        b.change_draft("Second");
        b.click("Cancel");
        assert_eq!(b.app.draft.theme.name, "Second");
        b.click("Discard");
        assert_eq!(b.app.custom_themes.len(), 1);
        assert!(b.app.page == Page::ThemeShop);

        // The saved theme is now the selected one, so it opens itself.
        b.click("Theme Editor");
        assert_eq!(b.app.draft.editing_index, Some(0));
    }

    #[test]
    fn quitting_asks_about_changes_first() {
        let mut b = Bench::new("quitting");
        let close = |b: &Bench| b.commands.contains(&ViewportCommand::Close);
        let cancel = |b: &Bench| b.commands.contains(&ViewportCommand::CancelClose);
        b.frame(vec![], true);
        assert!(!cancel(&b), "nothing to lose, so it just closes");

        b.change_draft("Unsaved");
        b.frame(vec![], true);
        assert!(cancel(&b));
        b.frame(vec![], false);
        b.frame(vec![], false);
        b.click("Keep editing");
        assert!(!close(&b) && b.app.page == Page::ThemeEditor);

        b.frame(vec![], true);
        b.frame(vec![], false);
        b.frame(vec![], false);
        b.click("Save changes");
        assert_eq!(b.app.custom_themes[0].name, "Unsaved");
        assert!(close(&b));
        b.frame(vec![], true);
        assert!(!cancel(&b), "this time it closes");
    }

    #[test]
    fn settings_holds_the_connected_screen() {
        let mut b = Bench::new("device");
        assert!(b.find("Device Manager").is_none());
        b.click("Settings");
        assert!(b.find("Connected screen").is_some());
        assert!(b.find("Connect").is_some());
    }

    #[test]
    fn themes_show_which_one_is_selected() {
        let mut b = Bench::new("selected");
        b.click("Themes");
        assert!(b.find("Selected").is_some());
        b.click("Use"); // the first one that isn't selected
        assert_eq!(b.app.cfg.theme_index, 1);
        assert!(b.find("Selected").is_some());
    }

    #[test]
    fn missing_temperature_leads_to_the_steps() {
        let mut b = Bench::new("temperature");
        if b.app.sensors.read().cpu_temp_c.is_some() {
            return; // this PC has one
        }
        b.click("How to set it up");
        assert!(b.find("Show the CPU temperature").is_some());
        // A theme without a temperature has nothing to explain.
        b.app.themes[0].items.clear();
        b.frame(vec![], false);
        assert!(b.find("How to set it up").is_none());
    }
}
