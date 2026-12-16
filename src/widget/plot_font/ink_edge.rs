//! Where FreeType's smooth rasteriser leaves the last ink column of a glyph:
//! the glyph is hinted as matplotlib loads it (`LoadFlags.DEFAULT`, so the
//! TrueType interpreter at the whole ppem), shifted by the 26.6 pen and
//! baseline offsets it is drawn at, and each pixel cell's covered area is taken
//! as FreeType accumulates it. A cell under 1/256 covers nothing.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use skrifa::instance::{LocationRef, Size};
use skrifa::outline::{DrawSettings, HintingInstance, HintingOptions, OutlinePen};
use skrifa::{FontRef, GlyphId};

use super::Face;

pub(super) type Contour = Vec<(f64, f64)>;

/// The hinted outline of `c` in `face` at `ppem`, in pixels, y up, curves
/// flattened as FreeType's `gray_render_conic` splits them.
pub(super) fn outline(face: Face, c: char, ppem: u32) -> Option<Arc<Vec<Contour>>> {
    type Cache = Mutex<HashMap<(Face, char, u32), Option<Arc<Vec<Contour>>>>>;
    static CACHE: OnceLock<Cache> = OnceLock::new();
    let mut cache = CACHE.get_or_init(Default::default).lock().ok()?;
    cache
        .entry((face, c, ppem))
        .or_insert_with(|| {
            use skrifa::MetadataProvider;
            let font = FontRef::new(face.data()).ok()?;
            let gid: GlyphId = font.charmap().map(c)?;
            let glyphs = font.outline_glyphs();
            let glyph = glyphs.get(gid)?;
            let hinter = HintingInstance::new(
                &glyphs,
                Size::new(ppem as f32),
                LocationRef::default(),
                HintingOptions::default(),
            )
            .ok()?;
            let mut pen = Flattener::default();
            glyph
                .draw(DrawSettings::hinted(&hinter, false), &mut pen)
                .ok()?;
            Some(Arc::new(pen.finish()))
        })
        .clone()
}

#[derive(Default)]
struct Flattener {
    done: Vec<Contour>,
    current: Contour,
}

impl Flattener {
    fn finish(mut self) -> Vec<Contour> {
        self.close();
        self.done
    }
}

impl OutlinePen for Flattener {
    fn move_to(&mut self, x: f32, y: f32) {
        self.close();
        self.current.push((f64::from(x), f64::from(y)));
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.current.push((f64::from(x), f64::from(y)));
    }
    fn quad_to(&mut self, cx: f32, cy: f32, x: f32, y: f32) {
        let Some(&(x0, y0)) = self.current.last() else {
            return;
        };
        let (cx, cy, x, y) = (f64::from(cx), f64::from(cy), f64::from(x), f64::from(y));
        // gray_render_conic: 2^L chords, L the least with the second
        // difference, in 1/256 px, shifted right by 2L down to 64.
        let mut d = ((x0 - 2.0 * cx + x).abs().max((y0 - 2.0 * cy + y).abs()) * 256.0) as u64;
        let mut n = 1u32;
        while d > 64 {
            d >>= 2;
            n <<= 1;
        }
        for i in 1..=n {
            let t = f64::from(i) / f64::from(n);
            let u = 1.0 - t;
            self.current.push((
                u * u * x0 + 2.0 * t * u * cx + t * t * x,
                u * u * y0 + 2.0 * t * u * cy + t * t * y,
            ));
        }
    }
    fn curve_to(&mut self, _: f32, _: f32, _: f32, _: f32, x: f32, y: f32) {
        self.current.push((f64::from(x), f64::from(y)));
    }
    fn close(&mut self) {
        if self.current.len() > 1 {
            self.done.push(std::mem::take(&mut self.current));
        } else {
            self.current.clear();
        }
    }
}

/// Signed area of `poly` clipped to the cell `[x0, x0+1] x [y0, y0+1]`.
pub(super) fn clipped_area(poly: &[(f64, f64)], x0: f64, y0: f64) -> f64 {
    let mut pts = poly.to_vec();
    let sides: [(usize, bool, f64); 4] = [
        (0, true, x0),
        (0, false, x0 + 1.0),
        (1, true, y0),
        (1, false, y0 + 1.0),
    ];
    for (axis, keep_above, edge) in sides {
        let at = |p: (f64, f64)| if axis == 0 { p.0 } else { p.1 };
        let inside = |p: (f64, f64)| (at(p) >= edge) == keep_above;
        let cut = |a: (f64, f64), b: (f64, f64)| {
            let t = (edge - at(a)) / (at(b) - at(a));
            if axis == 0 {
                (edge, a.1 + (b.1 - a.1) * t)
            } else {
                (a.0 + (b.0 - a.0) * t, edge)
            }
        };
        let mut out = Vec::with_capacity(pts.len() + 2);
        for (i, &a) in pts.iter().enumerate() {
            let b = pts[(i + 1) % pts.len()];
            match (inside(a), inside(b)) {
                (true, true) => out.push(b),
                (true, false) => out.push(cut(a, b)),
                (false, true) => {
                    out.push(cut(a, b));
                    out.push(b);
                }
                (false, false) => {}
            }
        }
        if out.len() < 3 {
            return 0.0;
        }
        pts = out;
    }
    0.5 * pts
        .iter()
        .enumerate()
        .map(|(i, a)| {
            let b = pts[(i + 1) % pts.len()];
            a.0 * b.1 - b.0 * a.1
        })
        .sum::<f64>()
}

/// The last column of `c` drawn at `ppem` with its origin at `(pen, ty)` pixels
/// (y up) that FreeType gives any coverage, and the glyph's right edge.
pub(super) fn last_column(c: char, ppem: u32, pen: f64, ty: f64) -> Option<(i64, f64)> {
    let contours = outline(Face::Regular, c, ppem)?;
    let dx = (pen * 64.0).round() / 64.0;
    let dy = (ty * 64.0).round() / 64.0;
    let moved: Vec<Contour> = contours
        .iter()
        .map(|q| q.iter().map(|&(x, y)| (x + dx, y + dy)).collect())
        .collect();
    let right = moved.iter().flatten().map(|p| p.0).fold(f64::MIN, f64::max);
    let (lo, hi) = moved
        .iter()
        .flatten()
        .map(|p| p.1)
        .fold((f64::MAX, f64::MIN), |(l, h), y| (l.min(y), h.max(y)));
    let column = right.ceil() as i64 - 1;
    if right == right.floor() {
        return Some((column, right));
    }
    let inked = (lo.floor() as i64..hi.ceil() as i64).any(|row| {
        let area: f64 = moved
            .iter()
            .map(|q| clipped_area(q, column as f64, row as f64))
            .sum();
        (area.abs() * 256.0) as u32 >= 1
    });
    Some((if inked { column } else { column - 1 }, right))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// FreeType's hinted `9` at 22 ppem (matplotlib 16 pt, 101.6 dpi), read
    /// with `FT2Font.get_path` after `load_char(flags=DEFAULT)`: 67 flattened
    /// points, x from 1.390625 to 12.453125, the lowest y values 0, 9/64, 1/4.
    #[test]
    fn skrifa_hints_nine_as_freetype_does() {
        let o = outline(Face::Regular, '9', 22).unwrap();
        let points: Vec<_> = o.iter().flatten().collect();
        let xs = || points.iter().map(|p| p.0);
        assert_eq!(points.len(), 67);
        assert_eq!(xs().fold(f64::MAX, f64::min), 1.390625);
        assert_eq!(xs().fold(f64::MIN, f64::max), 12.453125);
        let mut ys: Vec<f64> = points.iter().map(|p| (p.1 * 64.0).round() / 64.0).collect();
        ys.sort_by(f64::total_cmp);
        ys.dedup();
        assert_eq!(ys[..3], [0.0, 0.140625, 0.25]);
    }
}
