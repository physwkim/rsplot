//! Text as a premultiplied-linear RGBA bitmap, for the 3D scene's `Text2D`
//! billboards (silx rasterizes text into a texture the same way). The glyphs
//! come from egui's own font atlas, run once through a private [`egui::Context`].

use std::sync::{Mutex, OnceLock};

use egui::epaint::{ImageDelta, Primitive};
use egui::{Color32, Context, FontId, RawInput, TextureId};

/// A rasterized text label.
#[derive(Clone, Debug, PartialEq)]
pub struct TextBitmap {
    pub width: u32,
    pub height: u32,
    /// Distance from the bitmap's top to the first line's baseline.
    pub baseline: f32,
    /// Premultiplied-linear RGBA8, row 0 first.
    pub pixels: Vec<u8>,
}

struct Rasterizer {
    ctx: Context,
    /// The font atlas as the context last described it (row-major).
    atlas: Vec<Color32>,
    atlas_size: [usize; 2],
}

impl Rasterizer {
    fn apply(&mut self, id: TextureId, delta: &ImageDelta) {
        if id != TextureId::Managed(0) {
            return;
        }
        let egui::ImageData::Color(image) = &delta.image;
        match delta.pos {
            None => {
                self.atlas_size = image.resolution();
                self.atlas = image.pixels().to_vec();
            }
            Some([x0, y0]) => {
                for row in 0..image.height() {
                    let dst = (y0 + row) * self.atlas_size[0] + x0;
                    let src = row * image.width();
                    self.atlas[dst..dst + image.width()]
                        .copy_from_slice(&image.pixels()[src..src + image.width()]);
                }
            }
        }
    }

    fn texel(&self, u: f32, v: f32) -> Color32 {
        let [w, h] = self.atlas_size;
        let x = ((u * w as f32) as usize).min(w.saturating_sub(1));
        let y = ((v * h as f32) as usize).min(h.saturating_sub(1));
        self.atlas
            .get(y * w + x)
            .copied()
            .unwrap_or(Color32::TRANSPARENT)
    }

    fn render(&mut self, text: &str, size: f32, color: Color32) -> Option<TextBitmap> {
        let mut galley_size = egui::Vec2::ZERO;
        let mut baseline = 0.0;
        let mut out = self.ctx.run_ui(RawInput::default(), |ui| {
            let galley = ui.painter().layout_no_wrap(
                text.to_owned(),
                FontId::proportional(size),
                Color32::WHITE,
            );
            galley_size = galley.size();
            baseline = galley
                .rows
                .first()
                .and_then(|r| r.row.glyphs.first())
                .map_or(galley_size.y, |g| g.pos.y);
            ui.painter()
                .galley(egui::Pos2::ZERO, galley, Color32::WHITE);
        });
        let mut textures = std::mem::take(&mut out.textures_delta);
        for (id, deltas) in &textures.set {
            for delta in deltas {
                self.apply(*id, delta);
            }
        }
        textures.clear();
        let width = galley_size.x.ceil() as u32 + 2;
        let height = galley_size.y.ceil() as u32 + 2;
        if text.is_empty() || width == 0 || height == 0 {
            return None;
        }
        let mut coverage = vec![0.0f32; (width * height) as usize];
        let ppp = out.pixels_per_point;
        for prim in self.ctx.tessellate(out.shapes, ppp) {
            let Primitive::Mesh(mesh) = prim.primitive else {
                continue;
            };
            if mesh.texture_id != TextureId::Managed(0) {
                continue;
            }
            for tri in mesh.indices.as_chunks::<3>().0 {
                let v = [
                    mesh.vertices[tri[0] as usize],
                    mesh.vertices[tri[1] as usize],
                    mesh.vertices[tri[2] as usize],
                ];
                // Glyph quads are axis-aligned: sample each covered pixel's
                // centre at the matching atlas coordinate.
                let (x0, x1) = (
                    v.iter().map(|p| p.pos.x).fold(f32::MAX, f32::min),
                    v.iter().map(|p| p.pos.x).fold(f32::MIN, f32::max),
                );
                let (y0, y1) = (
                    v.iter().map(|p| p.pos.y).fold(f32::MAX, f32::min),
                    v.iter().map(|p| p.pos.y).fold(f32::MIN, f32::max),
                );
                if x1 <= x0 || y1 <= y0 {
                    continue;
                }
                let (ulo, uhi) = (
                    v.iter().map(|p| p.uv.x).fold(f32::MAX, f32::min),
                    v.iter().map(|p| p.uv.x).fold(f32::MIN, f32::max),
                );
                let (vlo, vhi) = (
                    v.iter().map(|p| p.uv.y).fold(f32::MAX, f32::min),
                    v.iter().map(|p| p.uv.y).fold(f32::MIN, f32::max),
                );
                for py in (y0.floor().max(0.0) as u32)..(y1.ceil() as u32).min(height) {
                    for px in (x0.floor().max(0.0) as u32)..(x1.ceil() as u32).min(width) {
                        let (cx, cy) = (px as f32 + 0.5, py as f32 + 0.5);
                        if cx < x0 || cx > x1 || cy < y0 || cy > y1 {
                            continue;
                        }
                        let u = ulo + (cx - x0) / (x1 - x0) * (uhi - ulo);
                        let w = vlo + (cy - y0) / (y1 - y0) * (vhi - vlo);
                        let a = self.texel(u, w).a() as f32 / 255.0;
                        let slot = &mut coverage[(py * width + px) as usize];
                        *slot = slot.max(a);
                    }
                }
            }
        }
        // `Rgba` is linear and premultiplied; coverage scales all four channels.
        let lin = egui::Rgba::from(color).to_array();
        let mut pixels = Vec::with_capacity(coverage.len() * 4);
        for c in coverage {
            pixels.extend(lin.map(|ch| (ch * c * 255.0).round().clamp(0.0, 255.0) as u8));
        }
        Some(TextBitmap {
            width,
            height,
            baseline,
            pixels,
        })
    }
}

/// Rasterize `text` at `size` points in `color`; `None` for an empty string.
pub fn rasterize_text(text: &str, size: f32, color: Color32) -> Option<TextBitmap> {
    static RASTERIZER: OnceLock<Mutex<Rasterizer>> = OnceLock::new();
    let r = RASTERIZER.get_or_init(|| {
        Mutex::new(Rasterizer {
            ctx: Context::default(),
            atlas: Vec::new(),
            atlas_size: [0, 0],
        })
    });
    r.lock().ok()?.render(text, size, color)
}
