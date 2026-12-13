// Matching color sets that recolor a whole theme in one click.

use egui::Color32;

use crate::layout::{Kind, Paint};
use crate::ThemeEntry;

pub struct Palette {
    pub name: &'static str,
    back: Color32,
    /// Readings and the time.
    main: Color32,
    /// Rings and bars.
    gauge: Color32,
    /// Labels and dial ticks.
    quiet: Color32,
}

const fn palette(name: &'static str, [back, main, gauge, quiet]: [u32; 4]) -> Palette {
    const fn color(hex: u32) -> Color32 {
        Color32::from_rgb((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
    }
    Palette {
        name,
        back: color(back),
        main: color(main),
        gauge: color(gauge),
        quiet: color(quiet),
    }
}

pub const PALETTES: [Palette; 8] = [
    palette("Ocean", [0x0B1F2A, 0xE6F7FF, 0x2EC4FF, 0x7FB3C8]),
    palette("Ember", [0x1E0F0A, 0xFFE9DC, 0xFF7A33, 0xD9A58C]),
    palette("Forest", [0x0E1B12, 0xE8F6EA, 0x5FD068, 0x9BC2A1]),
    palette("Neon", [0x0D0B1E, 0xF4F0FF, 0xFF3CAC, 0x7DE2FF]),
    palette("Violet", [0x160F26, 0xF1E9FF, 0xA970FF, 0xB8A5D6]),
    palette("Gold", [0x15120A, 0xFFF6DC, 0xFFC233, 0xCBB98A]),
    palette("Mono", [0x0C0C0C, 0xFFFFFF, 0xBDBDBD, 0x8A8A8A]),
    palette("Paper", [0xF3EEE3, 0x22252B, 0xC8452F, 0x6B6F76]),
];

impl Palette {
    pub fn colors(&self) -> [Color32; 4] {
        [self.back, self.main, self.gauge, self.quiet]
    }

    /// Colors that follow a reading stay, because they mean something.
    pub fn apply(&self, theme: &mut ThemeEntry) {
        theme.back = self.back;
        theme.fade = None;
        theme.front = self.main;
        for item in &mut theme.items {
            if matches!(item.paint, Paint::Levels(_)) {
                continue;
            }
            item.paint = match item.kind {
                Kind::Ring(_) | Kind::Bar(_) => Paint::Plain(self.gauge),
                Kind::Text(_) | Kind::Ticks => Paint::Plain(self.quiet),
                Kind::Value { .. } | Kind::Time(_) | Kind::Image(_) => Paint::Theme,
            };
        }
    }
}
