// Draws a theme into a 480x480 RGB buffer without a window.
//
// It runs the same `layout::draw_theme` the app shows, through a private egui
// context, then fills the resulting triangles in software. So the screen and
// the preview can't drift apart.

use std::collections::HashMap;

use egui::epaint::{ImageData, Mesh, Primitive, TextureId, Vertex};
use egui::{ColorImage, Pos2, RawInput, Rect, Vec2};

use crate::sensors::Readings;
use crate::serial::{HEIGHT, WIDTH};
use crate::{fonts, layout, AppConfig, ThemeEntry};

pub struct Renderer {
    ctx: egui::Context,
    /// The font atlas and any theme pictures.
    textures: HashMap<TextureId, ColorImage>,
}

impl Renderer {
    pub fn new() -> Self {
        Self { ctx: egui::Context::default(), textures: HashMap::new() }
    }

    /// RGB, 3 bytes per pixel, with the Rotate and Image flip settings applied.
    pub fn render(&mut self, theme: &ThemeEntry, cfg: &AppConfig, data: &Readings) -> Vec<u8> {
        let canvas = self.canvas(theme, cfg, data, true);
        let round = |p: &[f32; 4]| [p[0], p[1], p[2]].map(|c| c.round() as u8);
        let pixels: Vec<[u8; 3]> = canvas.iter().map(round).collect();
        orient(&pixels, cfg.rotate, cfg.flip).concat()
    }

    /// Only what goes on top of the background, as RGBA.
    pub fn render_over(&mut self, theme: &ThemeEntry, cfg: &AppConfig, data: &Readings) -> Vec<u8> {
        let canvas = self.canvas(theme, cfg, data, false);
        let separate = |p: &[f32; 4]| {
            // egui's colors are multiplied by their opacity; undo that.
            let [r, g, b] = [p[0], p[1], p[2]].map(|c| (c * 255.0 / p[3].max(1.0)).min(255.0));
            [r, g, b, p[3]].map(|c| c.round() as u8)
        };
        let pixels: Vec<[u8; 4]> = canvas.iter().map(separate).collect();
        orient(&pixels, cfg.rotate, cfg.flip).concat()
    }

    fn canvas(
        &mut self,
        theme: &ThemeEntry,
        cfg: &AppConfig,
        data: &Readings,
        background: bool,
    ) -> Vec<[f32; 4]> {
        fonts::sync(&self.ctx);
        let size = Vec2::new(WIDTH as f32, HEIGHT as f32);
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
            ..Default::default()
        };
        let out = self.ctx.run(input, |ctx| {
            egui::CentralPanel::default()
                .frame(egui::Frame::none())
                .show(ctx, |ui| {
                    let screen = Rect::from_min_size(Pos2::ZERO, size);
                    if background {
                        layout::draw_background(ui.painter(), screen, theme);
                    }
                    layout::draw_items(ui.painter(), screen, theme, cfg.fahrenheit, data);
                });
        });
        for (id, delta) in &out.textures_delta.set {
            let image = match &delta.image {
                ImageData::Color(c) => (**c).clone(),
                ImageData::Font(f) => ColorImage {
                    size: f.size,
                    pixels: f.srgba_pixels(None).collect(),
                },
            };
            match delta.pos {
                None => {
                    self.textures.insert(*id, image);
                }
                Some([px, py]) => {
                    let Some(whole) = self.textures.get_mut(id) else { continue };
                    for y in 0..image.size[1] {
                        for x in 0..image.size[0] {
                            whole[(px + x, py + y)] = image[(x, y)];
                        }
                    }
                }
            }
        }
        let mut canvas = vec![[0.0f32; 4]; WIDTH * HEIGHT];
        for part in self.ctx.tessellate(out.shapes, out.pixels_per_point) {
            if let Primitive::Mesh(mesh) = part.primitive {
                self.fill_mesh(&mut canvas, &mesh, part.clip_rect);
            }
        }
        for id in &out.textures_delta.free {
            self.textures.remove(id);
        }
        canvas
    }

    fn fill_mesh(&self, canvas: &mut [[f32; 4]], mesh: &Mesh, clip: Rect) {
        let Some(texture) = self.textures.get(&mesh.texture_id) else { return };
        for t in mesh.indices.chunks_exact(3) {
            let [a, b, c] = [t[0], t[1], t[2]].map(|i| mesh.vertices[i as usize]);
            let area = edge(a.pos, b.pos, c.pos);
            if area > 0.0 {
                fill_triangle(canvas, texture, [a, b, c], area, clip);
            } else if area < 0.0 {
                fill_triangle(canvas, texture, [a, c, b], -area, clip);
            }
        }
    }
}

fn fill_triangle(
    canvas: &mut [[f32; 4]],
    texture: &ColorImage,
    v: [Vertex; 3],
    area: f32,
    clip: Rect,
) {
    let p = v.map(|v| v.pos);
    let min = |f: fn(Pos2) -> f32| p.iter().map(|q| f(*q)).fold(f32::MAX, f32::min);
    let max = |f: fn(Pos2) -> f32| p.iter().map(|q| f(*q)).fold(f32::MIN, f32::max);
    let x0 = min(|q| q.x).max(clip.min.x).max(0.0) as usize;
    let y0 = min(|q| q.y).max(clip.min.y).max(0.0) as usize;
    let x1 = max(|q| q.x).min(clip.max.x).clamp(0.0, WIDTH as f32).ceil() as usize;
    let y1 = max(|q| q.y).min(clip.max.y).clamp(0.0, HEIGHT as f32).ceil() as usize;
    let colors = v.map(|v| v.color.to_array().map(f32::from));
    let [tw, th] = texture.size;
    for y in y0..y1 {
        for x in x0..x1 {
            let at = Pos2::new(x as f32 + 0.5, y as f32 + 0.5);
            let w = [edge(p[1], p[2], at), edge(p[2], p[0], at), edge(p[0], p[1], at)];
            // Neighbors share edges; this gives each edge pixel to one of
            // them, so see-through shapes don't get seams.
            let inside = (0..3).all(|i| {
                w[i] > 0.0 || (w[i] == 0.0 && owns_edge(p[(i + 1) % 3], p[(i + 2) % 3]))
            });
            if !inside {
                continue;
            }
            let w = w.map(|e| e / area);
            let mix = |f: &dyn Fn(usize) -> f32| w[0] * f(0) + w[1] * f(1) + w[2] * f(2);
            let tx = (mix(&|i| v[i].uv.x) * tw as f32).clamp(0.0, tw as f32 - 1.0) as usize;
            let ty = (mix(&|i| v[i].uv.y) * th as f32).clamp(0.0, th as f32 - 1.0) as usize;
            let texel = texture[(tx, ty)].to_array().map(f32::from);
            let src = |c: usize| mix(&|i| colors[i][c]) * texel[c] / 255.0;
            // egui colors are premultiplied by alpha.
            let keep = 1.0 - src(3) / 255.0;
            let dst = &mut canvas[y * WIDTH + x];
            for c in 0..4 {
                dst[c] = (src(c) + dst[c] * keep).min(255.0);
            }
        }
    }
}

fn edge(a: Pos2, b: Pos2, p: Pos2) -> f32 {
    (b.x - a.x) * (p.y - a.y) - (b.y - a.y) * (p.x - a.x)
}

fn owns_edge(a: Pos2, b: Pos2) -> bool {
    b.y < a.y || (b.y == a.y && b.x > a.x)
}

/// Rotates clockwise, then flips (0 none, 1 horizontal, 2 vertical, 3 both).
pub fn orient<T: Copy>(canvas: &[T], rotate: i32, flip: u8) -> Vec<T> {
    let (mx, my) = (WIDTH - 1, HEIGHT - 1);
    let mut out = Vec::with_capacity(WIDTH * HEIGHT);
    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            let x = if flip & 1 != 0 { mx - x } else { x };
            let y = if flip & 2 != 0 { my - y } else { y };
            let (sx, sy) = match rotate {
                90 => (y, mx - x),
                180 => (mx - x, my - y),
                270 => (my - y, x),
                _ => (x, y),
            };
            out.push(canvas[sy * WIDTH + sx]);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pixel(rgb: &[u8], x: usize, y: usize) -> [u8; 3] {
        let i = (y * WIDTH + x) * 3;
        [rgb[i], rgb[i + 1], rgb[i + 2]]
    }

    #[test]
    fn theme_fills_the_circle_and_leaves_corners_black() {
        let mut theme = crate::built_in_themes().remove(0);
        theme.items = layout::Classic { ram: true, clock: true, ..Default::default() }.items();
        let data = Readings { cpu: Some(42.0), ram: Some(37.0), cpu_temp_c: Some(58.0), ..Default::default() };
        let rgb = Renderer::new()
            .render(&theme, &AppConfig::default(), &data);
        assert_eq!(rgb.len(), WIDTH * HEIGHT * 3);
        assert_eq!(pixel(&rgb, 0, 0), [0, 0, 0]);
        let back = [theme.back.r(), theme.back.g(), theme.back.b()];
        assert_eq!(pixel(&rgb, 240, 100), back);
        let front = [theme.front.r(), theme.front.g(), theme.front.b()];
        assert!(rgb.chunks_exact(3).filter(|p| *p == front).count() > 5000);
        if let Ok(path) = std::env::var("DISPLAYPUSH_SAMPLE_PNG") {
            image::RgbImage::from_raw(WIDTH as u32, HEIGHT as u32, rgb)
                .unwrap()
                .save(path)
                .unwrap();
        }
    }

    #[test]
    fn gauges_fade_and_follow_the_value() {
        use crate::layout::{Item, Kind, Levels, Paint, Source};
        let (red, blue) = (egui::Color32::RED, egui::Color32::BLUE);
        let mut theme = crate::built_in_themes().remove(0);
        theme.back = egui::Color32::BLACK;
        let mut bar = Item::new(Kind::Bar(Source::Ram), 0.0, 0.5, 100);
        bar.paint = Paint::Fade(red, blue);
        let mut ring = Item::new(Kind::Ring(Source::Ram), 0.0, 0.84, 100);
        ring.paint = bar.paint;
        theme.items = vec![bar, ring];
        let mut renderer = Renderer::new();
        let mut draw = |t: &ThemeEntry, ram: f32| {
            let data = Readings { ram: Some(ram), ..Default::default() };
            renderer.render(t, &AppConfig::default(), &data)
        };
        let rgb = draw(&theme, 100.0);
        let (left, right) = (pixel(&rgb, 130, 240), pixel(&rgb, 350, 240));
        assert!(left[0] > 220 && left[2] < 35 && right[2] > 220 && right[0] < 35);
        // The ring starts at the lower left; its top is halfway.
        let top = pixel(&rgb, 240, 50);
        assert!(top[0].abs_diff(128) < 12 && top[2].abs_diff(128) < 12, "{top:?}");
        assert!(pixel(&rgb, 110, 370)[0] > 220, "{:?}", pixel(&rgb, 110, 370));
        assert!(pixel(&rgb, 370, 370)[2] > 220, "{:?}", pixel(&rgb, 370, 370));
        // A quarter full, the colors stay where they were.
        let part = draw(&theme, 25.0);
        assert_eq!(pixel(&part, 130, 240), left);
        assert!(pixel(&part, 350, 240)[2] < 70, "empty part is dim");

        for item in &mut theme.items {
            item.paint = Paint::Levels(Levels::default());
        }
        for (ram, index) in [(30.0, 0), (70.0, 1), (95.0, 2)] {
            let want = Levels::default().colors[index];
            let rgb = draw(&theme, ram);
            assert_eq!(pixel(&rgb, 130, 240), [want.r(), want.g(), want.b()]);
        }

        theme.items.clear();
        theme.fade = Some(crate::picture::Fade { to: red, outward: false });
        let rgb = draw(&theme, 0.0);
        assert!(pixel(&rgb, 240, 20)[0] < 20 && pixel(&rgb, 240, 460)[0] > 235);
        assert_eq!(pixel(&rgb, 2, 2), [0; 3], "corners stay black");
    }

    #[test]
    fn items_use_their_own_font_color_and_alignment() {
        use crate::layout::{Align, Item, Kind, Paint};
        let dir = std::env::temp_dir().join("displaypush-render-font-test");
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("font.ttf");
        std::fs::write(&file, fonts::tests::sample()).unwrap();
        let mut theme = crate::built_in_themes().remove(0);
        theme.back = egui::Color32::BLACK;
        theme.front = egui::Color32::WHITE;
        theme.items = vec![Item::new(Kind::Text("iiii".into()), 0.0, 0.1, 100)];
        let mut renderer = Renderer::new();
        let mut draw = |t: &ThemeEntry| {
            let rgb = renderer.render(t, &AppConfig::default(), &Readings::default());
            // The columns with anything red or white near the middle.
            let lit: Vec<usize> = (40..440)
                .filter(|&x| (200..280).any(|y| pixel(&rgb, x, y)[0] > 120))
                .collect();
            let green = (40..440).any(|x| (200..280).any(|y| pixel(&rgb, x, y)[1] > 120));
            (lit[0], lit[lit.len() - 1], green)
        };
        let standard = draw(&theme);
        assert!((standard.0 + standard.1).abs_diff(480) < 8 && standard.2, "{standard:?}");

        // Added while running, like in the app. Every letter is equally wide.
        fonts::add(&dir.join("fonts"), &file).unwrap();
        theme.items[0].font = "Hack".into();
        theme.items[0].paint = Paint::Plain(egui::Color32::RED);
        let wide = draw(&theme);
        assert!(wide.1 - wide.0 > (standard.1 - standard.0) * 3 / 2, "{standard:?} {wide:?}");
        assert!(!wide.2, "only red");

        for (align, from, to) in [(Align::Left, 238, 360), (Align::Right, 120, 242)] {
            theme.items[0].align = align;
            let (first, last, _) = draw(&theme);
            assert!(first >= from && last <= to, "{align:?} {first} {last}");
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn items_land_where_they_are_put() {
        use crate::layout::{Item, Kind, Source};
        let mut theme = crate::built_in_themes().remove(0);
        theme.back = egui::Color32::BLACK;
        theme.front = egui::Color32::WHITE;
        // 240 wide and 24 high, centered at 240,360, and 40% full.
        theme.items = vec![Item::new(Kind::Bar(Source::Ram), 0.25, 0.5, 100)];
        let data = Readings { ram: Some(40.0), ..Default::default() };
        let mut renderer = Renderer::new();
        let mut draw = |t: &ThemeEntry| renderer.render(t, &AppConfig::default(), &data);
        let rgb = draw(&theme);
        assert_eq!(pixel(&rgb, 140, 360), [255; 3]);
        assert_eq!(pixel(&rgb, 300, 360), [56; 3], "the empty part is a dim track");
        assert_eq!(pixel(&rgb, 140, 340), [0; 3]);
        assert_eq!(pixel(&rgb, 110, 360), [0; 3]);
        theme.items[0].x = 0.1;
        theme.items[0].opacity = 50;
        let rgb = draw(&theme);
        assert_eq!(pixel(&rgb, 140, 360), [0; 3]);
        // egui fades colors by brightness as the eye sees it, so not exactly half.
        let faded = pixel(&rgb, 188, 360)[0];
        assert!((120..=230).contains(&faded), "{faded}");
        // Text leaves something near its spot and nothing far away.
        theme.items = vec![Item::new(Kind::Text("HHH".into()), -0.3, 0.1, 100)];
        let rgb = draw(&theme);
        let lit = |y0: usize, y1: usize| {
            (y0..y1).any(|y| (150..330).any(|x| pixel(&rgb, x, y)[0] > 200))
        };
        assert!(lit(76, 116) && !lit(130, 460));
    }

    #[test]
    fn picture_sits_behind_the_readings() {
        let dir = std::env::temp_dir().join(format!("displaypush-back-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("p.png");
        image::RgbImage::from_fn(480, 480, |_, y| {
            image::Rgb(if y < 240 { [0, 200, 0] } else { [0, 0, 200] })
        })
        .save(&path)
        .unwrap();
        let picture = crate::picture::Picture::import(&path).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        let mut theme = crate::built_in_themes().remove(0);
        theme.image = Some(crate::picture::BackImage::new(std::sync::Arc::new(picture)));
        let mut renderer = Renderer::new();
        let mut draw = |theme: &ThemeEntry| {
            renderer.render(theme, &AppConfig::default(), &Readings::default())
        };
        let rgb = draw(&theme);
        let near = |a: [u8; 3], b: [u8; 3]| a.iter().zip(b).all(|(a, b)| a.abs_diff(b) < 12);
        assert!(near(pixel(&rgb, 240, 100), [0, 200, 0]), "{:?}", pixel(&rgb, 240, 100));
        assert!(near(pixel(&rgb, 240, 445), [0, 0, 200]), "{:?}", pixel(&rgb, 240, 445));
        assert_eq!(pixel(&rgb, 0, 0), [0, 0, 0]);
        let front = [theme.front.r(), theme.front.g(), theme.front.b()];
        assert!(rgb.chunks_exact(3).any(|p| p == front), "readings are on top");
        // Moving it must show on the next frame.
        theme.image.as_mut().unwrap().rotate = 180.0;
        assert!(near(pixel(&draw(&theme), 240, 100), [0, 0, 200]));
    }

    #[test]
    fn rotate_and_flip_move_the_top_left_pixel() {
        let mut canvas = vec![[0.0; 3]; WIDTH * HEIGHT];
        canvas[0] = [255.0; 3];
        let lit = |rotate, flip| {
            let out = orient(&canvas, rotate, flip);
            let i = out.iter().position(|p| p[0] == 255.0).unwrap();
            (i % WIDTH, i / WIDTH)
        };
        assert_eq!(lit(0, 0), (0, 0));
        assert_eq!(lit(90, 0), (479, 0));
        assert_eq!(lit(180, 0), (479, 479));
        assert_eq!(lit(270, 0), (0, 479));
        assert_eq!(lit(0, 1), (479, 0));
        assert_eq!(lit(0, 2), (0, 479));
    }
}
