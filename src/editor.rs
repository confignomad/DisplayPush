// The Theme Editor: a round canvas where items are added, dragged, resized and
// layered, with undo and redo.

use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, TryRecvError};
use std::sync::Arc;

use egui::{Color32, CursorIcon, Frame, Key, Modifiers, Pos2, Rect, RichText, Rounding, Sense};
use egui::{Stroke, Ui, Vec2};

use crate::layout::{self, Align, Classic, Item, Kind, Source, TimeStyle};
use crate::picture::{self, BackImage, Picture};
use crate::sensors::Readings;
use crate::{color_edit, draw_round_preview, fonts, settings, unit_picker, AppConfig, ThemeEntry};
use crate::{ACCENT, ERROR, NEW_THEME_BACK, NEW_THEME_FRONT, PANEL_BG, TEXT, TEXT_DIM};

const CANVAS: f32 = 440.0;
/// Items this close to the middle jump onto it.
const SNAP: f32 = 0.015;
const HANDLE: f32 = 12.0;
const MAX_UNDO: usize = 200;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Items,
    Background,
}

struct Drag {
    resize: bool,
    /// The item as it was when the drag began.
    before: Item,
}

pub enum Action {
    Save,
    Cancel,
}

pub struct EditDraft {
    /// Position among the user's own themes, or None for a new one.
    pub editing_index: Option<usize>,
    pub theme: ThemeEntry,
    selected: Option<usize>,
    tab: Tab,
    snap: bool,
    drag: Option<Drag>,
    undo: Vec<ThemeEntry>,
    redo: Vec<ThemeEntry>,
    /// The theme as of the last undo step.
    settled: ThemeEntry,
    /// A picture being chosen and read in the background, and whether it
    /// becomes an item rather than the background.
    picking: Option<(Receiver<Result<Picture, String>>, bool)>,
    picture_error: Option<String>,
    /// Font files being chosen and read, and the item that gets the font.
    adding_font: Option<(Receiver<Result<String, String>>, usize)>,
}

impl EditDraft {
    pub fn new_blank() -> Self {
        Self::new(
            None,
            ThemeEntry {
                name: String::from("My Theme"),
                back: NEW_THEME_BACK,
                front: NEW_THEME_FRONT,
                image: None,
                items: Classic::default().items(),
                custom: true,
            },
        )
    }

    pub fn from_theme(index: usize, t: &ThemeEntry) -> Self {
        Self::new(Some(index), t.clone())
    }

    /// A new theme that starts out looking like `t`.
    pub fn copy_of(t: &ThemeEntry) -> Self {
        let name = format!("{} copy", t.name);
        Self::new(None, ThemeEntry { name, custom: true, ..t.clone() })
    }

    fn new(editing_index: Option<usize>, theme: ThemeEntry) -> Self {
        Self {
            editing_index,
            settled: theme.clone(),
            theme,
            selected: None,
            tab: Tab::Items,
            snap: true,
            drag: None,
            undo: Vec::new(),
            redo: Vec::new(),
            picking: None,
            picture_error: None,
            adding_font: None,
        }
    }

    /// A picture dropped on the window goes where the open tab says.
    pub fn drop_picture(&mut self, path: PathBuf) {
        if self.picking.is_none() {
            self.choose_picture(Some(path), self.tab == Tab::Items);
        }
    }

    /// Reads `path`, or asks for a file first.
    fn choose_picture(&mut self, path: Option<PathBuf>, as_item: bool) {
        let (tx, rx) = channel();
        self.picking = Some((rx, as_item));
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

    /// Asks for font files, several at once for regular and bold.
    fn choose_fonts(&mut self, item: usize) {
        let (tx, rx) = channel();
        self.adding_font = Some((rx, item));
        self.picture_error = None;
        std::thread::spawn(move || {
            let files = rfd::FileDialog::new()
                .set_title("Add fonts (pick regular and bold together)")
                .add_filter("Fonts (TTF, OTF)", &["ttf", "otf"])
                .pick_files();
            let folder = settings::data_folder().join(fonts::FOLDER);
            let added: Result<Vec<String>, String> =
                files.unwrap_or_default().iter().map(|f| fonts::add(&folder, f)).collect();
            // No answer means the user canceled.
            if let Some(result) = added.map(|all| all.into_iter().next()).transpose() {
                let _ = tx.send(result);
            }
        });
    }

    fn check_fonts(&mut self) {
        let Some((rx, item)) = &self.adding_font else { return };
        match rx.try_recv() {
            Ok(Ok(family)) => {
                if let Some(item) = self.theme.items.get_mut(*item).filter(|i| i.is_text()) {
                    item.font = family;
                }
            }
            Ok(Err(e)) => self.picture_error = Some(e),
            Err(TryRecvError::Disconnected) => {}
            Err(TryRecvError::Empty) => return,
        }
        self.adding_font = None;
    }

    /// Takes the chosen picture once it has been read.
    fn check_picture(&mut self) {
        let Some((rx, as_item)) = &self.picking else { return };
        match rx.try_recv() {
            Ok(Ok(picture)) if *as_item => self.add(Kind::Image(Arc::new(picture)), 0.4),
            Ok(Ok(picture)) => self.theme.image = Some(BackImage::new(Arc::new(picture))),
            Ok(Err(e)) => self.picture_error = Some(e),
            Err(TryRecvError::Disconnected) => {}
            Err(TryRecvError::Empty) => return,
        }
        self.picking = None;
    }

    fn add(&mut self, kind: Kind, size: f32) {
        if self.theme.items.len() < layout::MAX_ITEMS {
            self.theme.items.push(Item::new(kind, 0.0, size, 100));
            self.selected = Some(self.theme.items.len() - 1);
        }
    }

    /// Makes an undo step out of whatever changed since the last one.
    fn settle(&mut self) {
        if self.theme != self.settled {
            self.undo.push(std::mem::replace(&mut self.settled, self.theme.clone()));
            if self.undo.len() > MAX_UNDO {
                self.undo.remove(0);
            }
            self.redo.clear();
        }
    }

    fn step(&mut self, back: bool) {
        self.settle();
        let (from, to) =
            if back { (&mut self.undo, &mut self.redo) } else { (&mut self.redo, &mut self.undo) };
        if let Some(theme) = from.pop() {
            to.push(std::mem::replace(&mut self.theme, theme.clone()));
            self.settled = theme;
        }
        self.drag = None;
        self.selected = self.selected.filter(|i| *i < self.theme.items.len());
    }

    fn duplicate(&mut self) {
        let Some(i) = self.selected.filter(|_| self.theme.items.len() < layout::MAX_ITEMS) else {
            return;
        };
        let mut copy = self.theme.items[i].clone();
        let limit = layout::MAX_OFFSET;
        copy.x = (copy.x + 0.04).min(limit);
        copy.y = (copy.y + 0.04).min(limit);
        self.theme.items.insert(i + 1, copy);
        self.selected = Some(i + 1);
    }

    fn delete(&mut self) {
        if let Some(i) = self.selected.take() {
            self.theme.items.remove(i);
        }
    }

    /// Swaps the selected item with its neighbor above or below.
    fn layer(&mut self, up: bool) {
        let Some(i) = self.selected else { return };
        let to = if up { i + 1 } else { i.wrapping_sub(1) };
        if to < self.theme.items.len() {
            self.theme.items.swap(i, to);
            self.selected = Some(to);
        }
    }

    fn keys(&mut self, ui: &Ui) {
        // Leave the keyboard to text boxes while one is in use.
        if ui.ctx().wants_keyboard_input() {
            return;
        }
        let press = |m: Modifiers, k: Key| ui.input_mut(|i| i.consume_key(m, k));
        if press(Modifiers::CTRL | Modifiers::SHIFT, Key::Z) || press(Modifiers::CTRL, Key::Y) {
            self.step(false);
        }
        if press(Modifiers::CTRL, Key::Z) {
            self.step(true);
        }
        if press(Modifiers::CTRL, Key::D) {
            self.duplicate();
        }
        if press(Modifiers::NONE, Key::Delete) {
            self.delete();
        }
        let Some(item) = self.selected.and_then(|i| self.theme.items.get_mut(i)) else { return };
        let pixel = 1.0 / crate::serial::WIDTH as f32;
        for (key, dx, dy) in [
            (Key::ArrowLeft, -pixel, 0.0),
            (Key::ArrowRight, pixel, 0.0),
            (Key::ArrowUp, 0.0, -pixel),
            (Key::ArrowDown, 0.0, pixel),
        ] {
            if press(Modifiers::NONE, key) {
                item.x = (item.x + dx).clamp(-layout::MAX_OFFSET, layout::MAX_OFFSET);
                item.y = (item.y + dy).clamp(-layout::MAX_OFFSET, layout::MAX_OFFSET);
            }
        }
    }

    /// Selecting, moving and resizing with the mouse.
    fn canvas(&mut self, ui: &mut Ui, cfg: &AppConfig, data: &Readings) {
        let shown = draw_round_preview(ui, CANVAS, &self.theme, cfg, data);
        let screen = shown.rect;
        let mouse = ui.interact(screen, ui.id().with("canvas"), Sense::click_and_drag());
        if self.tab == Tab::Background {
            if let Some(image) = &mut self.theme.image {
                let moved = mouse.drag_delta() / screen.width();
                let limit = picture::MAX_OFFSET;
                image.x = (image.x + moved.x).clamp(-limit, limit);
                image.y = (image.y + moved.y).clamp(-limit, limit);
                mouse.on_hover_cursor(CursorIcon::Move);
            }
            return;
        }
        let painter = ui.painter_at(screen);
        let area_of = |item: &Item| layout::bounds(&painter, screen, item, cfg.fahrenheit, data);
        let at = |p: Pos2| {
            layout::item_at(&painter, screen, &self.theme.items, p, cfg.fahrenheit, data)
        };
        let origin = ui.input(|i| i.pointer.press_origin());
        let now = mouse.interact_pointer_pos();

        if mouse.clicked() {
            self.selected = now.and_then(at);
        }
        if mouse.drag_started() {
            if let Some(p) = origin {
                let held = self.selected.map(|i| (i, area_of(&self.theme.items[i])));
                let resize = held.is_some_and(|(i, a)| {
                    handle(a, &self.theme.items[i], screen).expand(4.0).contains(p)
                });
                // A selected item can be dragged even from under another one.
                let keep = resize
                    || held.is_some_and(|(i, _)| {
                        let only = std::slice::from_ref(&self.theme.items[i]);
                        layout::item_at(&painter, screen, only, p, cfg.fahrenheit, data).is_some()
                    });
                if !keep {
                    self.selected = at(p);
                }
                self.drag = self
                    .selected
                    .map(|i| Drag { resize, before: self.theme.items[i].clone() });
            }
        }
        let mut guides = (false, false);
        if let (true, Some(drag), Some(i), Some(from), Some(to)) =
            (mouse.dragged(), &self.drag, self.selected, origin, now)
        {
            let item = &mut self.theme.items[i];
            if drag.resize {
                let fixed = layout::anchor(screen, &drag.before);
                let grow = to.distance(fixed) / from.distance(fixed).max(1.0);
                item.size = (drag.before.size * grow)
                    .clamp(*layout::SIZE_RANGE.start(), *layout::SIZE_RANGE.end());
            } else {
                let moved = (to - from) / screen.width();
                let place = |before: f32, moved: f32| {
                    let v = (before + moved).clamp(-layout::MAX_OFFSET, layout::MAX_OFFSET);
                    if self.snap && v.abs() < SNAP { 0.0 } else { v }
                };
                item.x = place(drag.before.x, moved.x);
                item.y = place(drag.before.y, moved.y);
                guides = (self.snap && item.x == 0.0, self.snap && item.y == 0.0);
            }
        }
        if mouse.drag_stopped() {
            self.drag = None;
        }

        let line = Stroke::new(1.0_f32, ACCENT);
        if guides.0 {
            painter.vline(screen.center().x, screen.y_range(), line);
        }
        if guides.1 {
            painter.hline(screen.x_range(), screen.center().y, line);
        }
        let hover = mouse.hover_pos();
        if let Some(item) = self.selected.and_then(|i| self.theme.items.get(i)) {
            let area = layout::bounds(&painter, screen, item, cfg.fahrenheit, data);
            painter.rect_stroke(area.intersect(screen.shrink(1.0)), Rounding::ZERO, line);
            let grip = handle(area, item, screen);
            painter.rect(grip, Rounding::same(2.0), ACCENT, Stroke::new(1.0_f32, Color32::BLACK));
            if hover.is_some_and(|p| grip.expand(4.0).contains(p)) {
                let left = item.is_text() && item.align == Align::Right;
                ui.ctx().set_cursor_icon(if left {
                    CursorIcon::ResizeNeSw
                } else {
                    CursorIcon::ResizeNwSe
                });
                return;
            }
        }
        let items = &self.theme.items;
        if hover
            .and_then(|p| layout::item_at(&painter, screen, items, p, cfg.fahrenheit, data))
            .is_some()
        {
            ui.ctx().set_cursor_icon(CursorIcon::Move);
        }
    }

    fn items_tab(&mut self, ui: &mut Ui, cfg: &mut AppConfig, data: &Readings) {
        ui.horizontal(|ui| {
            let room = self.theme.items.len() < layout::MAX_ITEMS && self.picking.is_none();
            ui.add_enabled_ui(room, |ui| {
                ui.menu_button("+ Add item", |ui| {
                    let mut add = |ui: &mut Ui, kind: Kind, size: f32| {
                        let label = match &kind {
                            Kind::Text(_) => "Text".into(),
                            _ => Item::new(kind.clone(), 0.0, size, 100).name(),
                        };
                        if ui.button(label).clicked() {
                            self.add(kind, size);
                            ui.close_menu();
                        }
                    };
                    add(ui, Kind::Text("Text".into()), 0.1);
                    for source in Source::ALL {
                        add(ui, Kind::Value { source, before: String::new() }, 0.12);
                    }
                    for style in TimeStyle::ALL {
                        add(ui, Kind::Time(style), 0.1);
                    }
                    add(ui, Kind::Ring(Source::Cpu), 0.5);
                    add(ui, Kind::Bar(Source::Cpu), 0.5);
                    add(ui, Kind::Ticks, 1.0);
                    if ui.button("Image…").clicked() {
                        self.choose_picture(None, true);
                        ui.close_menu();
                    }
                });
            });
            let any = !self.theme.items.is_empty();
            if ui.add_enabled(any, egui::Button::new("Clear all")).clicked() {
                self.theme.items.clear();
                self.selected = None;
            }
            if self.picking.is_some() {
                ui.label(small("Choosing a picture…"));
            }
        });
        Frame::none().fill(crate::SIDEBAR_BG).inner_margin(6.0).show(ui, |ui| {
            egui::ScrollArea::vertical().id_source("layers").max_height(120.0).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 2.0;
                ui.spacing_mut().button_padding = Vec2::new(8.0, 4.0);
                if self.theme.items.is_empty() {
                    ui.label(small("Nothing here yet. Add an item to start."));
                }
                // Top layer first, as in other editors.
                for i in (0..self.theme.items.len()).rev() {
                    let name = self.theme.items[i].name();
                    if ui.selectable_label(self.selected == Some(i), name).clicked() {
                        self.selected = Some(i);
                    }
                }
            });
        });
        let Some(i) = self.selected.filter(|i| *i < self.theme.items.len()) else {
            ui.label(small("Click an item in the preview or the list to change it."));
            return;
        };
        let theme_color = self.theme.front;
        let item = &mut self.theme.items[i];
        if item_controls(ui, i, item, theme_color, cfg, data) && self.adding_font.is_none() {
            self.choose_fonts(i);
        }
        let last = self.theme.items.len() - 1;
        ui.horizontal(|ui| {
            ui.spacing_mut().button_padding.x = 10.0;
            if ui.add_enabled(i < last, egui::Button::new("Bring up")).clicked() {
                self.layer(true);
            }
            if ui.add_enabled(i > 0, egui::Button::new("Send down")).clicked() {
                self.layer(false);
            }
            if ui.button("Duplicate").on_hover_text("Ctrl+D").clicked() {
                self.duplicate();
            }
            if ui.button("Delete").on_hover_text("Delete key").clicked() {
                self.delete();
            }
        });
    }

    fn background_tab(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            ui.label(small("Color"));
            color_edit(ui, &mut self.theme.back);
        });
        ui.horizontal(|ui| {
            let label = match (&self.picking, &self.theme.image) {
                (Some(_), _) => "Choosing…",
                (None, Some(_)) => "Change picture…",
                (None, None) => "Choose picture…",
            };
            if ui.add_enabled(self.picking.is_none(), egui::Button::new(label)).clicked() {
                self.choose_picture(None, false);
            }
            if self.theme.image.is_some() && ui.button("Remove").clicked() {
                self.theme.image = None;
            }
        });
        let Some(image) = &mut self.theme.image else {
            ui.label(small("PNG or JPG, shown behind everything. You can also drop one here."));
            return;
        };
        if image.picture.is_missing() {
            let text =
                "This theme's picture file is missing or damaged. Choose it again or remove it.";
            ui.add(egui::Label::new(RichText::new(text).color(ERROR).size(12.0)).wrap(true));
            return;
        }
        egui::Grid::new("picture_grid").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
            ui.label(small("Zoom"));
            ui.add(
                egui::Slider::new(&mut image.zoom, picture::ZOOM_RANGE)
                    .logarithmic(true)
                    .fixed_decimals(2)
                    .suffix("×"),
            );
            ui.end_row();
            ui.label(small("Rotate"));
            ui.horizontal(|ui| {
                let turn = egui::Slider::new(&mut image.rotate, -180.0..=180.0);
                ui.add(turn.fixed_decimals(0).suffix("°"));
                if ui.button("Turn 90°").clicked() {
                    image.rotate = quarter_turn(image.rotate);
                }
            });
            ui.end_row();
            ui.label(small("Darken"));
            ui.horizontal(|ui| {
                ui.add(egui::Slider::new(&mut image.darken, 0..=picture::MAX_DARKEN).suffix("%"));
                if ui
                    .button("Reset")
                    .on_hover_text("Back to filling the screen, centered")
                    .clicked()
                {
                    *image = BackImage::new(image.picture.clone());
                }
            });
            ui.end_row();
        });
        ui.label(small("Drag the picture in the preview to move it."));
    }

    /// Draws the editor. Returns what the user chose to do, if anything.
    pub fn show(
        &mut self,
        ui: &mut Ui,
        cfg: &mut AppConfig,
        data: &Readings,
    ) -> Option<Action> {
        self.check_picture();
        self.check_fonts();
        self.keys(ui);
        let mut action = None;
        ui.horizontal_top(|ui| {
            card(ui, |ui| {
                ui.set_width(CANVAS);
                self.canvas(ui, cfg, data);
                ui.horizontal(|ui| {
                    let can_undo = !self.undo.is_empty() || self.theme != self.settled;
                    let undo = ui.add_enabled(can_undo, egui::Button::new("Undo"));
                    if undo.on_hover_text("Ctrl+Z").clicked() {
                        self.step(true);
                    }
                    let redo = ui.add_enabled(!self.redo.is_empty(), egui::Button::new("Redo"));
                    if redo.on_hover_text("Ctrl+Y").clicked() {
                        self.step(false);
                    }
                    ui.checkbox(&mut self.snap, "Snap to center");
                });
                ui.label(small(match self.tab {
                    Tab::Items => "Drag to move, pull the corner to resize. Arrow keys move one pixel.",
                    Tab::Background => "Open the Items tab to move or change items.",
                }));
            });
            ui.add_space(4.0);
            card(ui, |ui| {
                ui.set_width(ui.available_width() - 18.0);
                ui.horizontal(|ui| {
                    ui.label(small("Name"));
                    ui.add(egui::TextEdit::singleline(&mut self.theme.name).desired_width(170.0));
                    ui.label(small("Theme color"));
                    color_edit(ui, &mut self.theme.front);
                });
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut self.tab, Tab::Items, "Items");
                    ui.selectable_value(&mut self.tab, Tab::Background, "Background");
                    // Up here so a long list of controls can't push them away.
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button("Cancel").clicked() {
                            action = Some(Action::Cancel);
                        }
                        if ui.button(RichText::new("Save").color(ACCENT)).clicked() {
                            action = Some(Action::Save);
                        }
                    });
                });
                if let Some(e) = &self.picture_error {
                    let text = RichText::new(e).color(ERROR).size(12.0);
                    ui.add(egui::Label::new(text).wrap(true));
                }
                match self.tab {
                    Tab::Items => self.items_tab(ui, cfg, data),
                    Tab::Background => self.background_tab(ui),
                }
            });
        });
        // One undo step per finished drag or text edit, not one per frame.
        let busy = ui.input(|i| i.pointer.any_down()) || ui.ctx().wants_keyboard_input();
        if !busy {
            self.settle();
        }
        action
    }
}

fn card(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    Frame::none().fill(PANEL_BG).rounding(Rounding::same(14.0)).inner_margin(18.0).show(
        ui,
        |ui| {
            ui.vertical(add);
        },
    );
}

fn small(text: &str) -> RichText {
    RichText::new(text).color(TEXT_DIM).size(12.0)
}

/// The square to pull, at the item's lower right but always on the canvas. Text
/// aligned right grows to the left, so its handle is there.
fn handle(area: Rect, item: &Item, screen: Rect) -> Rect {
    let left = item.is_text() && item.align == Align::Right;
    let corner = if left { area.left_bottom() } else { area.max };
    let inside = screen.shrink(HANDLE / 2.0);
    Rect::from_center_size(inside.clamp(corner), Vec2::splat(HANDLE))
}

/// Returns true if the user wants to add a font file.
fn item_controls(
    ui: &mut Ui,
    index: usize,
    item: &mut Item,
    theme_color: Color32,
    cfg: &mut AppConfig,
    data: &Readings,
) -> bool {
    let mut add_font = false;
    ui.label(RichText::new(item.name()).color(TEXT).size(13.0).strong());
    egui::Grid::new(("item_grid", index)).num_columns(2).spacing([12.0, 6.0]).show(ui, |ui| {
        match &mut item.kind {
            Kind::Text(text) => {
                ui.label(small("Text"));
                ui.add(egui::TextEdit::singleline(text).char_limit(60));
                ui.end_row();
            }
            Kind::Value { source, before } => {
                source_picker(ui, source);
                if *source == Source::CpuTemperature {
                    ui.label(small("Unit"));
                    ui.horizontal(|ui| {
                        unit_picker(ui, &mut cfg.fahrenheit);
                        ui.label(small("for all themes"));
                    });
                    ui.end_row();
                }
                ui.label(small("Words in front"));
                ui.add(egui::TextEdit::singleline(before).char_limit(60));
                ui.end_row();
            }
            Kind::Ring(source) | Kind::Bar(source) => source_picker(ui, source),
            Kind::Time(style) => {
                ui.label(small("Shows"));
                egui::ComboBox::from_id_source("time").selected_text(style.label()).show_ui(
                    ui,
                    |ui| {
                        for s in TimeStyle::ALL {
                            ui.selectable_value(style, s, s.label());
                        }
                    },
                );
                ui.end_row();
            }
            Kind::Image(picture) if picture.is_missing() => {
                ui.label(small("Picture"));
                ui.label(RichText::new("Missing or damaged").color(ERROR).size(12.0));
                ui.end_row();
            }
            Kind::Image(_) | Kind::Ticks => {}
        }
        if item.is_text() {
            ui.label(small("Font"));
            ui.horizontal(|ui| add_font = font_picker(ui, item));
            ui.end_row();
            ui.label(small("Align"));
            ui.horizontal(|ui| {
                for align in Align::ALL {
                    let button = ui.selectable_label(item.align == align, align.label());
                    if button.on_hover_text("What stays put when the text gets longer").clicked() {
                        realign(ui, item, align, cfg, data);
                    }
                }
            });
            ui.end_row();
        }
        if !matches!(item.kind, Kind::Image(_)) {
            ui.label(small("Color"));
            ui.horizontal(|ui| {
                let mut own = item.color.unwrap_or(theme_color);
                let before = own;
                color_edit(ui, &mut own);
                if own != before {
                    item.color = Some(own);
                }
                let follows = item.color.is_none();
                if ui.selectable_label(follows, "Theme color").clicked() {
                    item.color = if follows { Some(theme_color) } else { None };
                }
            });
            ui.end_row();
        }
        ui.label(small("Position"));
        ui.horizontal(|ui| {
            let pixels = crate::serial::WIDTH as f32;
            let limit = layout::MAX_OFFSET;
            for (value, name) in [(&mut item.x, "x "), (&mut item.y, "y ")] {
                let mut shown = *value * pixels;
                let edit = egui::DragValue::new(&mut shown)
                    .prefix(name)
                    .max_decimals(0)
                    .clamp_range(-limit * pixels..=limit * pixels);
                if ui.add(edit).changed() {
                    *value = shown / pixels;
                }
            }
            if ui.button("Center").clicked() {
                (item.x, item.y) = (0.0, 0.0);
            }
        });
        ui.end_row();
        ui.label(small("Size"));
        let mut percent = item.size * 100.0;
        let range = layout::SIZE_RANGE.start() * 100.0..=layout::SIZE_RANGE.end() * 100.0;
        let slider = egui::Slider::new(&mut percent, range).logarithmic(true).max_decimals(1);
        if ui.add(slider.suffix("%")).changed() {
            item.size = percent / 100.0;
        }
        ui.end_row();
        ui.label(small("Opacity"));
        ui.add(egui::Slider::new(&mut item.opacity, 5..=100).suffix("%"));
        ui.end_row();
    });
    add_font
}

/// Returns true if the user wants to add a font file.
fn font_picker(ui: &mut Ui, item: &mut Item) -> bool {
    const STANDARD: &str = "Standard";
    let mut add = false;
    let shown = if item.font.is_empty() { STANDARD } else { &item.font };
    egui::ComboBox::from_id_source("font").selected_text(shown).width(150.0).show_ui(ui, |ui| {
        ui.selectable_value(&mut item.font, String::new(), STANDARD);
        for family in fonts::families() {
            // Each name in its own font, except where that couldn't be read.
            let shown = if family.starts_with("DSEG") { "" } else { &family };
            let font = fonts::font_id(ui.ctx(), shown, false, 14.0);
            let name = RichText::new(&family).font(font);
            ui.selectable_value(&mut item.font, family, name);
        }
        ui.separator();
        add = ui.selectable_label(false, "Add font files…").clicked();
    });
    if fonts::is_missing(&item.font) {
        ui.label(RichText::new("Not on this PC").color(ERROR).size(12.0));
    } else {
        let both = fonts::has_both(&item.font);
        // With only one weight there's nothing to choose.
        ui.add_enabled(both, egui::Checkbox::new(&mut item.bold, "Bold"))
            .on_disabled_hover_text("This font has one weight here. Add its bold file to choose.");
    }
    add
}

/// Changes the alignment without moving the text.
fn realign(ui: &Ui, item: &mut Item, align: Align, cfg: &AppConfig, data: &Readings) {
    let screen = Rect::from_min_size(Pos2::ZERO, Vec2::splat(CANVAS));
    let area = layout::bounds(ui.painter(), screen, item, cfg.fahrenheit, data);
    let x = (align.point(area).x - screen.center().x) / CANVAS;
    item.x = x.clamp(-layout::MAX_OFFSET, layout::MAX_OFFSET);
    item.align = align;
}

fn source_picker(ui: &mut Ui, source: &mut Source) {
    ui.label(small("Shows"));
    egui::ComboBox::from_id_source("source").selected_text(source.label()).show_ui(ui, |ui| {
        for s in Source::ALL {
            ui.selectable_value(source, s, s.label());
        }
    });
    ui.end_row();
}

/// A quarter turn clockwise, kept within -180 to 180.
fn quarter_turn(degrees: f32) -> f32 {
    let turned = degrees + 90.0;
    if turned > 180.0 {
        turned - 360.0
    } else {
        turned
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Event, PointerButton, RawInput};

    /// Runs the real editor without a window.
    struct Bench {
        ctx: egui::Context,
        draft: EditDraft,
        cfg: AppConfig,
        shapes: Vec<egui::epaint::ClippedShape>,
        time: f64,
    }

    impl Bench {
        fn new(items: Vec<Item>) -> Self {
            let mut theme = EditDraft::new_blank().theme;
            theme.items = items;
            let draft = EditDraft::from_theme(0, &theme);
            let mut bench = Self {
                ctx: egui::Context::default(),
                draft,
                cfg: AppConfig::default(),
                shapes: Vec::new(),
                time: 0.0,
            };
            bench.frame(vec![]);
            bench.frame(vec![]);
            bench
        }

        fn frame(&mut self, events: Vec<Event>) {
            self.time += 0.1;
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1100.0, 800.0))),
                time: Some(self.time),
                events,
                ..Default::default()
            };
            let data = Readings { cpu: Some(40.0), ..Default::default() };
            let out = self.ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    self.draft.show(ui, &mut self.cfg, &data);
                });
            });
            self.shapes = out.shapes;
        }

        /// A point on the canvas, from its center, in screen widths.
        fn at(&self, x: f32, y: f32) -> Pos2 {
            // Panel margin 8, card margin 18.
            Pos2::new(26.0 + CANVAS / 2.0 + x * CANVAS, 26.0 + CANVAS / 2.0 + y * CANVAS)
        }

        fn button(pos: Pos2, pressed: bool) -> Event {
            let button = PointerButton::Primary;
            Event::PointerButton { pos, button, pressed, modifiers: Modifiers::NONE }
        }

        fn drag(&mut self, from: Pos2, to: Pos2) {
            self.frame(vec![Event::PointerMoved(from)]);
            self.frame(vec![Self::button(from, true)]);
            for i in 1..=5 {
                let p = from + (to - from) * i as f32 / 5.0;
                self.frame(vec![Event::PointerMoved(p)]);
            }
            self.frame(vec![Self::button(to, false)]);
            self.frame(vec![]);
        }

        fn click(&mut self, at: Pos2) {
            self.frame(vec![Event::PointerMoved(at)]);
            self.frame(vec![Self::button(at, true)]);
            self.frame(vec![Self::button(at, false)]);
            self.frame(vec![]);
        }

        fn key(&mut self, key: Key, modifiers: Modifiers) {
            let event = Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers };
            self.frame(vec![event]);
            self.frame(vec![]);
        }

        /// The middle of some text in the window.
        fn find(&self, text: &str) -> Option<Pos2> {
            self.shapes.iter().find_map(|s| match &s.shape {
                egui::Shape::Text(t) if t.galley.text() == text => {
                    Some(t.pos + t.galley.size() / 2.0)
                }
                _ => None,
            })
        }

        fn item(&self, i: usize) -> &Item {
            &self.draft.theme.items[i]
        }
    }

    fn text(y: f32) -> Item {
        Item::new(Kind::Text("Hello".into()), y, 0.1, 100)
    }

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 0.01
    }

    #[test]
    fn dragging_moves_snaps_and_undoes_in_one_step() {
        let ring = Item::new(Kind::Ring(Source::Cpu), 0.0, 0.84, 100);
        let mut b = Bench::new(vec![ring.clone(), text(0.0)]);
        b.drag(b.at(0.0, 0.0), b.at(0.2, -0.1));
        assert!(b.draft.selected == Some(1), "the text inside the ring was picked");
        assert!(close(b.item(1).x, 0.2) && close(b.item(1).y, -0.1), "{}", b.item(1).x);
        assert!(*b.item(0) == ring);

        // Near the middle, sideways only.
        b.drag(b.at(0.2, -0.1), b.at(0.01, -0.2));
        assert_eq!(b.item(1).x, 0.0);
        assert!(close(b.item(1).y, -0.2));

        assert_eq!(b.draft.undo.len(), 2);
        b.key(Key::Z, Modifiers::CTRL);
        assert!(close(b.item(1).x, 0.2));
        b.key(Key::Z, Modifiers::CTRL);
        assert_eq!((b.item(1).x, b.item(1).y), (0.0, 0.0));
        b.key(Key::Y, Modifiers::CTRL);
        assert!(close(b.item(1).x, 0.2));
        // A new change drops what could be redone.
        b.key(Key::ArrowRight, Modifiers::NONE);
        assert!(b.draft.redo.is_empty() && b.item(1).x > 0.2);
    }

    #[test]
    fn corner_resizes_and_empty_space_deselects() {
        let mut b = Bench::new(vec![Item::new(Kind::Bar(Source::Cpu), 0.0, 0.4, 100)]);
        b.click(b.at(0.0, 0.0));
        assert_eq!(b.draft.selected, Some(0));
        // The bar's lower right corner, pulled to twice the distance.
        b.drag(b.at(0.2, 0.02), b.at(0.4, 0.04));
        assert!(close(b.item(0).size, 0.8), "{}", b.item(0).size);
        assert_eq!((b.item(0).x, b.item(0).y), (0.0, 0.0));
        b.click(b.at(0.0, 0.3));
        assert_eq!(b.draft.selected, None);
    }

    #[test]
    fn layers_copies_and_deletes() {
        let mut b = Bench::new(vec![text(-0.2), text(0.2)]);
        b.click(b.at(0.0, -0.2));
        assert_eq!(b.draft.selected, Some(0));
        b.key(Key::D, Modifiers::CTRL);
        assert_eq!((b.draft.theme.items.len(), b.draft.selected), (3, Some(1)));
        b.draft.layer(true);
        assert_eq!(b.draft.selected, Some(2));
        assert!(close(b.item(2).y, -0.16) && close(b.item(1).y, 0.2));
        b.draft.layer(true); // already on top
        assert_eq!(b.draft.selected, Some(2));
        b.key(Key::Delete, Modifiers::NONE);
        assert_eq!((b.draft.theme.items.len(), b.draft.selected), (2, None));
        b.key(Key::Delete, Modifiers::NONE); // nothing selected
        assert_eq!(b.draft.theme.items.len(), 2);
    }

    #[test]
    fn alignment_keeps_the_text_in_place_and_resizes_from_its_end() {
        let mut b = Bench::new(vec![text(0.0)]);
        b.click(b.at(0.0, 0.0));
        let middle = |b: &Bench| b.find("Hello").unwrap();
        let before = middle(&b);
        for (button, side) in [("Right", 1.0), ("Left", -1.0)] {
            b.click(b.find(button).unwrap());
            assert!(middle(&b).distance(before) < 1.5, "{button}");
            assert!(b.item(0).x * side > 0.03, "{button} {}", b.item(0).x);
        }
        // The left end stays where it is while the corner is pulled.
        let x = b.item(0).x;
        b.drag(b.at(-x, 0.06), b.at(-x + 0.2, 0.12));
        assert!(b.item(0).size > 0.15 && b.item(0).x == x, "{}", b.item(0).size);
        b.click(b.find("Center").unwrap());
        assert_eq!(b.item(0).align, Align::Center);
    }

    #[test]
    fn temperature_items_offer_both_units() {
        let kind = Kind::Value { source: Source::CpuTemperature, before: String::new() };
        let mut b = Bench::new(vec![Item::new(kind, 0.0, 0.1, 100), text(0.3)]);
        b.click(b.at(0.0, 0.3));
        assert!(b.find("°F").is_none(), "only for temperatures");
        b.click(b.at(0.0, 0.0));
        assert!(b.find("--°C").is_some());
        b.click(b.find("°F").unwrap());
        assert!(b.cfg.fahrenheit && b.find("--°F").is_some());
        b.click(b.find("°C").unwrap());
        assert!(!b.cfg.fahrenheit && b.find("--°C").is_some());
    }

    #[test]
    fn items_never_leave_for_good() {
        let mut b = Bench::new(vec![text(0.0)]);
        b.drag(b.at(0.0, 0.0), b.at(5.0, 5.0));
        assert_eq!((b.item(0).x, b.item(0).y), (layout::MAX_OFFSET, layout::MAX_OFFSET));
    }
}
