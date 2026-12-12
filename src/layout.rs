// The items that make up a theme, and how they're drawn.
//
// Positions and sizes are fractions of the screen's width, so the same code
// draws the small previews and the real 480x480 screen.

use std::f32::consts::TAU;
use std::sync::Arc;

use egui::{Align2, Color32, FontId, Painter, Pos2, Rect, Rounding, Shape, Stroke, Vec2};
use serde::{Deserialize, Serialize};

use crate::picture::{self, Picture};
use crate::sensors::Readings;
use crate::serial::WIDTH;
use crate::{fonts, ThemeEntry};

pub const MAX_ITEMS: usize = 100;
/// Item centers can sit a little outside the screen, but not get lost.
pub const MAX_OFFSET: f32 = 0.6;
pub const SIZE_RANGE: std::ops::RangeInclusive<f32> = 0.02..=1.5;

// The ring sweeps three quarters of a circle, with the gap at the bottom.
const RING_START: f32 = TAU * 3.0 / 8.0;
const RING_SWEEP: f32 = TAU * 3.0 / 4.0;
/// Thickness as a fraction of the ring's outside width.
const RING_THICKNESS: f32 = 0.05 / 0.84;
/// Height as a fraction of the bar's width.
const BAR_HEIGHT: f32 = 0.1;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    Cpu,
    Ram,
    CpuTemperature,
}

impl Source {
    pub const ALL: [Self; 3] = [Self::Cpu, Self::Ram, Self::CpuTemperature];

    pub fn label(self) -> &'static str {
        match self {
            Self::Cpu => "CPU usage",
            Self::Ram => "RAM usage",
            Self::CpuTemperature => "CPU temperature",
        }
    }

    fn text(self, data: &Readings, fahrenheit: bool) -> String {
        match self {
            Self::Cpu => whole(data.cpu, "%"),
            Self::Ram => whole(data.ram, "%"),
            Self::CpuTemperature if fahrenheit => {
                whole(data.cpu_temp_c.map(|c| c * 1.8 + 32.0), "°F")
            }
            Self::CpuTemperature => whole(data.cpu_temp_c, "°C"),
        }
    }

    /// 0 to 1, for rings and bars. A temperature fills them at 100 °C.
    fn fraction(self, data: &Readings) -> f32 {
        let value = match self {
            Self::Cpu => data.cpu,
            Self::Ram => data.ram,
            Self::CpuTemperature => data.cpu_temp_c,
        };
        value.unwrap_or(0.0).clamp(0.0, 100.0) / 100.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum TimeStyle {
    #[serde(rename = "24h")]
    Hours24,
    #[serde(rename = "12h")]
    Hours12,
    #[serde(rename = "date")]
    Date,
}

impl TimeStyle {
    pub const ALL: [Self; 3] = [Self::Hours24, Self::Hours12, Self::Date];

    pub fn label(self) -> &'static str {
        match self {
            Self::Hours24 => "Clock, 24-hour",
            Self::Hours12 => "Clock, 12-hour",
            Self::Date => "Date",
        }
    }

    fn format(self) -> &'static str {
        match self {
            Self::Hours24 => "%H:%M",
            Self::Hours12 => "%-I:%M %p",
            Self::Date => "%a %b %-d",
        }
    }
}

#[derive(Clone, PartialEq)]
pub enum Kind {
    Text(String),
    /// A reading as text, with optional words in front.
    Value { source: Source, before: String },
    Time(TimeStyle),
    Ring(Source),
    Bar(Source),
    Ticks,
    Image(Arc<Picture>),
}

/// Which part of a text stays put when its length changes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Align {
    Left,
    #[default]
    Center,
    Right,
}

impl Align {
    pub const ALL: [Self; 3] = [Self::Left, Self::Center, Self::Right];

    pub fn label(self) -> &'static str {
        match self {
            Self::Left => "Left",
            Self::Center => "Center",
            Self::Right => "Right",
        }
    }

    /// That part of `area`, halfway down.
    pub fn point(self, area: Rect) -> Pos2 {
        match self {
            Self::Left => area.left_center(),
            Self::Center => area.center(),
            Self::Right => area.right_center(),
        }
    }
}

#[derive(Clone, PartialEq)]
pub struct Item {
    pub kind: Kind,
    /// Distance from the screen's center to the item's center, or to its left
    /// or right end if it's text aligned that way. Right and down are positive.
    pub x: f32,
    pub y: f32,
    /// Letter height for text, otherwise the width.
    pub size: f32,
    /// Percent.
    pub opacity: u8,
    /// None follows the theme's color.
    pub color: Option<Color32>,
    /// Family name. Empty is the standard font. Text only, like the next two.
    pub font: String,
    pub bold: bool,
    pub align: Align,
}

impl Item {
    pub fn new(kind: Kind, y: f32, size: f32, opacity: u8) -> Self {
        Self {
            kind,
            x: 0.0,
            y,
            size,
            opacity,
            color: None,
            font: String::new(),
            bold: false,
            align: Align::Center,
        }
    }

    /// What the layer list calls it.
    pub fn name(&self) -> String {
        match &self.kind {
            Kind::Text(text) if text.is_empty() => "Text (empty)".into(),
            Kind::Text(text) => format!("Text: {text}"),
            Kind::Value { source, .. } => source.label().into(),
            Kind::Time(style) => style.label().into(),
            Kind::Ring(source) => format!("Ring: {}", source.label()),
            Kind::Bar(source) => format!("Bar: {}", source.label()),
            Kind::Ticks => "Dial ticks".into(),
            Kind::Image(_) => "Image".into(),
        }
    }

    pub fn is_text(&self) -> bool {
        matches!(self.kind, Kind::Text(_) | Kind::Value { .. } | Kind::Time(_))
    }

    fn text(&self, data: &Readings, fahrenheit: bool) -> Option<String> {
        match &self.kind {
            Kind::Text(text) => Some(text.clone()),
            Kind::Value { source, before } => {
                Some(format!("{before}{}", source.text(data, fahrenheit)))
            }
            Kind::Time(style) => Some(chrono::Local::now().format(style.format()).to_string()),
            _ => None,
        }
    }
}

/// The fixed choices themes had before they could hold any items.
pub struct Classic {
    pub ring: bool,
    pub percent: bool,
    pub temperature: bool,
    pub ram: bool,
    pub clock: bool,
    pub ticks: bool,
    pub label: String,
}

impl Default for Classic {
    fn default() -> Self {
        Self {
            ring: true,
            percent: true,
            temperature: true,
            ram: false,
            clock: false,
            ticks: true,
            label: String::from("CPU"),
        }
    }
}

impl Classic {
    /// The same picture as before, as separate items. Bottom layer first.
    pub fn items(self) -> Vec<Item> {
        let value = |source, before: &str| Kind::Value { source, before: before.into() };
        let mut out = Vec::new();
        if self.ticks {
            out.push(Item::new(Kind::Ticks, 0.0, 1.0, 100));
        }
        if self.ring {
            out.push(Item::new(Kind::Ring(Source::Cpu), 0.0, 0.84, 100));
        }
        if self.percent {
            out.push(Item::new(value(Source::Cpu, ""), -0.04, 0.18, 100));
        }
        if !self.label.is_empty() {
            out.push(if self.percent {
                Item::new(Kind::Text(self.label), 0.1, 0.07, 71)
            } else {
                Item::new(Kind::Text(self.label), 0.0, 0.1, 100)
            });
        }
        if self.ram {
            out.push(Item::new(value(Source::Ram, "RAM "), 0.19, 0.065, 78));
        }
        if self.temperature {
            out.push(Item::new(value(Source::CpuTemperature, ""), 0.33, 0.065, 78));
        }
        if self.clock {
            out.push(Item::new(Kind::Time(TimeStyle::Hours24), -0.21, 0.09, 86));
        }
        out
    }
}

/// A rounded reading with its unit, or "--" when there isn't one.
fn whole(value: Option<f32>, unit: &str) -> String {
    match value {
        Some(v) => format!("{v:.0}{unit}"),
        None => format!("--{unit}"),
    }
}

fn faded(color: Color32, percent: f32) -> Color32 {
    let alpha = (percent / 100.0 * 255.0).round() as u8;
    Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), alpha)
}

/// Draws a whole theme, square corners included, into `screen`.
pub fn draw_theme(
    painter: &Painter,
    screen: Rect,
    theme: &ThemeEntry,
    fahrenheit: bool,
    data: &Readings,
) {
    let (center, width) = (screen.center(), screen.width());
    let radius = width / 2.0;
    match picture::texture(painter.ctx(), theme) {
        Some(texture) => {
            let mut shape =
                egui::epaint::RectShape::filled(screen, Rounding::same(radius), Color32::WHITE);
            shape.fill_texture_id = texture;
            shape.uv = WHOLE_PICTURE;
            painter.add(shape);
        }
        None => {
            painter.circle_filled(center, radius, theme.back);
        }
    }
    let edge = |inset: f32, line: f32, color| {
        painter.circle_stroke(center, radius - inset, Stroke::new(line, color));
    };
    edge(1.0, 2.0, Color32::from_rgba_unmultiplied(255, 255, 255, 20));
    edge(4.0, 1.0, Color32::from_rgba_unmultiplied(0, 0, 0, 60));
    for item in &theme.items {
        draw_item(painter, screen, theme, item, fahrenheit, data);
    }
}

const WHOLE_PICTURE: Rect = Rect { min: Pos2::ZERO, max: Pos2::new(1.0, 1.0) };

fn draw_item(
    painter: &Painter,
    screen: Rect,
    theme: &ThemeEntry,
    item: &Item,
    fahrenheit: bool,
    data: &Readings,
) {
    let area = bounds(painter, screen, item, fahrenheit, data);
    let (center, width) = (area.center(), area.width());
    let opacity = f32::from(item.opacity.min(100));
    let full = item.color.unwrap_or(theme.front);
    let front = faded(full, opacity);
    // A solid mix rather than see-through, so overlaps don't show.
    let dim = |front: u8, back: u8| (f32::from(front) * 0.22 + f32::from(back) * 0.78) as u8;
    let (f, b) = (full, theme.back);
    let track = Color32::from_rgb(dim(f.r(), b.r()), dim(f.g(), b.g()), dim(f.b(), b.b()));
    let track = faded(track, opacity);

    if let Some(text) = item.text(data, fahrenheit) {
        let font = font_of(painter, item, screen.width());
        painter.text(center, Align2::CENTER_CENTER, text, font, front);
        return;
    }
    match &item.kind {
        Kind::Ring(source) => {
            let used = source.fraction(data);
            draw_arc(painter, center, width, 1.0, track);
            if used > 0.0 {
                draw_arc(painter, center, width, used, front);
            }
        }
        Kind::Bar(source) => {
            let round = Rounding::same(area.height() / 2.0);
            painter.rect_filled(area, round, track);
            let used = source.fraction(data);
            if used > 0.0 {
                // Never shorter than its rounded ends.
                let length = area.height() + (width - area.height()) * used;
                let filled = Rect::from_min_size(area.min, Vec2::new(length, area.height()));
                painter.rect_filled(filled, round, front);
            }
        }
        Kind::Ticks => {
            // In pixels of the real screen, so every preview matches it.
            let px = width / WIDTH as f32;
            for i in 0..60 {
                let big = i % 5 == 0;
                let out = Vec2::angled(i as f32 / 60.0 * TAU - TAU / 4.0);
                let from = width / 2.0 - 10.0 * px;
                let to = width / 2.0 - if big { 18.0 } else { 14.0 } * px;
                let color = if big { front } else { faded(full, opacity * 120.0 / 255.0) };
                let line = Stroke::new(if big { 1.6 } else { 1.0 } * px, color);
                painter.line_segment([center + out * from, center + out * to], line);
            }
        }
        Kind::Image(picture) => {
            let share = area.size() / screen.width();
            if let Some(texture) = picture::item_texture(painter.ctx(), picture, share) {
                // Even fading. `faded` would wash a photo out.
                let tint = Color32::from_white_alpha((opacity * 2.55).round() as u8);
                painter.image(texture, area, WHOLE_PICTURE, tint);
            }
        }
        Kind::Text(_) | Kind::Value { .. } | Kind::Time(_) => {}
    }
}

fn draw_arc(painter: &Painter, center: Pos2, width: f32, fraction: f32, color: Color32) {
    let thick = width * RING_THICKNESS;
    let steps = (fraction * 90.0).ceil().max(1.0) as usize;
    let points: Vec<Pos2> = (0..=steps)
        .map(|i| {
            let angle = RING_START + RING_SWEEP * fraction * i as f32 / steps as f32;
            center + Vec2::angled(angle) * (width - thick) / 2.0
        })
        .collect();
    // Round ends overlap the arc, which would show through a faded one.
    if color.a() == 255 {
        for end in [points[0], points[steps]] {
            painter.circle_filled(end, thick / 2.0, color);
        }
    }
    painter.add(Shape::line(points, Stroke::new(thick, color)));
}

fn font_of(painter: &Painter, item: &Item, width: f32) -> FontId {
    fonts::font_id(painter.ctx(), &item.font, item.bold, item.size * width)
}

/// The point an item is placed by, which stays put when it's resized.
pub fn anchor(screen: Rect, item: &Item) -> Pos2 {
    screen.center() + Vec2::new(item.x, item.y) * screen.width()
}

/// Where an item sits inside `screen`.
pub fn bounds(
    painter: &Painter,
    screen: Rect,
    item: &Item,
    fahrenheit: bool,
    data: &Readings,
) -> Rect {
    let width = item.size * screen.width();
    let size = if let Some(text) = item.text(data, fahrenheit) {
        painter.layout_no_wrap(text, font_of(painter, item, screen.width()), Color32::WHITE).size()
    } else {
        match &item.kind {
            Kind::Bar(_) => Vec2::new(width, width * BAR_HEIGHT),
            Kind::Image(picture) => Vec2::new(width, width * picture.height_per_width()),
            _ => Vec2::splat(width),
        }
    };
    let area = Rect::from_center_size(anchor(screen, item), size);
    if item.is_text() {
        area.translate(area.center() - item.align.point(area))
    } else {
        area
    }
}

/// The item under `at`, topmost first. Rings and ticks only count along their
/// edge, so things inside them stay easy to pick.
pub fn item_at(
    painter: &Painter,
    screen: Rect,
    items: &[Item],
    at: Pos2,
    fahrenheit: bool,
    data: &Readings,
) -> Option<usize> {
    let near = screen.width() * 0.012;
    (0..items.len()).rev().find(|&i| {
        let area = bounds(painter, screen, &items[i], fahrenheit, data);
        let out = at.distance(area.center());
        let outside = area.width() / 2.0;
        let band = match items[i].kind {
            Kind::Ring(_) => area.width() * RING_THICKNESS,
            Kind::Ticks => area.width() * 18.0 / WIDTH as f32,
            _ => return area.expand(near).contains(at),
        };
        (outside - band - near..=outside + near).contains(&out)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn readings_show_dashes_when_missing() {
        let data = Readings { cpu: Some(41.6), ram: None, cpu_temp_c: Some(50.0) };
        assert_eq!(Source::Cpu.text(&data, false), "42%");
        assert_eq!(Source::Ram.text(&data, false), "--%");
        assert_eq!(Source::CpuTemperature.text(&data, false), "50°C");
        assert_eq!(Source::CpuTemperature.text(&data, true), "122°F");
        assert_eq!(Source::Ram.fraction(&data), 0.0);
        let item = Item::new(Kind::Value { source: Source::Ram, before: "RAM ".into() }, 0., 0.1, 100);
        assert_eq!(item.text(&data, false).unwrap(), "RAM --%");
    }
}
