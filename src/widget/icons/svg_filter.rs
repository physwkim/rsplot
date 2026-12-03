//! qtsvg's filtered node: `QSvgNode::draw` renders it into a buffer,
//! `QSvgFeGaussianBlur::apply` blurs it and the result is blitted back. Every
//! blit is nearest-pixel, since both transforms leave only a translation.

use resvg::tiny_skia::{Pixmap, PremultipliedColorU8, Transform};
use resvg::usvg::{self, filter};

use super::gray_raster::{self, Segment};
use super::svg_paint::{blend, byte_mul, group, rgba};

/// Paint `node` if it is the filtered group qtsvg draws for bundled icons: one
/// blur of the whole filter region under an upright transform. `false` leaves
/// it to the caller.
pub(super) fn paint(node: &usvg::Group, ts: Transform, opacity: f32, canvas: &mut Pixmap) -> bool {
    let [filter] = node.filters() else {
        return false;
    };
    let [primitive] = filter.primitives() else {
        return false;
    };
    let filter::Kind::GaussianBlur(blur) = primitive.kind() else {
        return false;
    };
    let ts = ts.pre_concat(node.transform());
    if *blur.input() != filter::Input::SourceGraphic
        || primitive.rect() != filter.rect()
        || node.clip_path().is_some()
        || node.mask().is_some()
        || node.blend_mode() != usvg::BlendMode::Normal
        || !(ts.sx > 0.0 && ts.sy > 0.0 && ts.kx == 0.0 && ts.ky == 0.0)
    {
        return false;
    }
    let (sx, sy) = (f64::from(ts.sx), f64::from(ts.sy));
    let (tx, ty) = (f64::from(ts.tx), f64::from(ts.ty));
    let region = filter.rect();
    let (x, y) = (f64::from(region.x()), f64::from(region.y()));
    let (w, h) = (f64::from(region.width()), f64::from(region.height()));
    // The region in device pixels, and scaled but not yet translated.
    let device = Rect::rounded(sx * x + tx, sy * y + ty, sx * w, sy * h);
    let scaled = Rect::rounded(sx * x, sy * y, sx * w, sy * h);
    let (Some(mut source), Some(mut blurred), Some(mut result)) =
        (device.pixmap(), scaled.pixmap(), device.pixmap())
    else {
        return true;
    };

    // The buffer takes neither the node's opacity nor its ancestors'.
    let into = Transform::from_row(
        ts.sx,
        0.0,
        0.0,
        ts.sy,
        ts.tx - device.x as f32,
        ts.ty - device.y as f32,
    );
    group(node, into, 1.0, &mut source);

    copy(
        &source,
        &mut blurred,
        f64::from(device.x) - tx - f64::from(scaled.x),
        f64::from(device.y) - ty - f64::from(scaled.y),
    );
    let (dx, dy) = (
        sx * f64::from(blur.std_dev_x().get()),
        sy * f64::from(blur.std_dev_y().get()),
    );
    if dx != 0.0 || dy != 0.0 {
        box_blurs(&mut blurred, box_size(dx), box_size(dy));
    }
    copy(
        &blurred,
        &mut result,
        f64::from(scaled.x) + tx - f64::from(device.x),
        f64::from(scaled.y) + ty - f64::from(device.y),
    );
    clip(
        &mut result,
        sx * x + tx - f64::from(device.x),
        sy * y + ty - f64::from(device.y),
        sx * w,
        sy * h,
    );

    // `intOpacity`, as the textured blend applies it.
    let alpha = (((opacity * node.opacity().get() * 256.0) as u32).min(256) * 255) >> 8;
    let width = canvas.width() as i64;
    let height = canvas.height() as i64;
    let pixels = canvas.pixels_mut();
    for (i, pixel) in result.pixels().iter().enumerate() {
        let px = i64::from(device.x) + (i as i64 % i64::from(device.width));
        let py = i64::from(device.y) + (i as i64 / i64::from(device.width));
        if (0..width).contains(&px) && (0..height).contains(&py) {
            blend(
                &mut pixels[(py * width + px) as usize],
                byte_mul(rgba(*pixel), alpha),
            );
        }
    }
    true
}

#[derive(Clone, Copy)]
struct Rect {
    x: i32,
    y: i32,
    width: i32,
    height: i32,
}

impl Rect {
    /// `QRectF::toRect`.
    fn rounded(x: f64, y: f64, width: f64, height: f64) -> Self {
        let (nx, ny) = (x.round(), y.round());
        Self {
            x: nx as i32,
            y: ny as i32,
            width: (width + (x - nx) / 2.0).round() as i32,
            height: (height + (y - ny) / 2.0).round() as i32,
        }
    }

    fn pixmap(self) -> Option<Pixmap> {
        Pixmap::new(self.width.try_into().ok()?, self.height.try_into().ok()?)
    }
}

/// Draw `from` into the empty `to` at `(x, y)`, rounded to whole pixels.
fn copy(from: &Pixmap, to: &mut Pixmap, x: f64, y: f64) {
    let (x, y) = (x.round() as i64, y.round() as i64);
    let (from_width, from_height) = (i64::from(from.width()), i64::from(from.height()));
    let width = i64::from(to.width());
    for (i, pixel) in to.pixels_mut().iter_mut().enumerate() {
        let (u, v) = (i as i64 % width - x, i as i64 / width - y);
        if (0..from_width).contains(&u) && (0..from_height).contains(&v) {
            *pixel = from.pixels()[(v * from_width + u) as usize];
        }
    }
}

/// The box width that three box blurs need for a deviation of `sigma` pixels.
fn box_size(sigma: f64) -> usize {
    // `3 * sqrt(2 * pi) / 4`.
    (sigma * 0.75 * std::f64::consts::TAU.sqrt() + 0.5).floor() as usize
}

/// The three box blurs, each reading a summed-area table. A box reaches from
/// just after `i - left` to `i + right`, so a box of one changes nothing but
/// the first row and column, which it clears.
fn box_blurs(image: &mut Pixmap, dx: usize, dy: usize) {
    let (width, height) = (image.width() as usize, image.height() as usize);
    let reach = |d: usize, pass: usize| {
        let d = d.max(1);
        match (d % 2, pass) {
            (1, _) => (d / 2 + 1, d / 2),
            (_, 0) => (d / 2 + 1, d / 2 - 1),
            (_, 1) => (d / 2, d / 2),
            _ => (d / 2 + 1, d / 2),
        }
    };
    let mut sums = vec![[0u64; 4]; width * height];
    for pass in 0..3 {
        let ((left, right), (top, bottom)) = (reach(dx, pass), reach(dy, pass));
        for y in 0..height {
            let mut row = [0; 4];
            for x in 0..width {
                let pixel = rgba(image.pixels()[y * width + x]);
                for c in 0..4 {
                    row[c] += u64::from(pixel[c]);
                }
                let above = if y > 0 {
                    sums[(y - 1) * width + x]
                } else {
                    [0; 4]
                };
                sums[y * width + x] = std::array::from_fn(|c| row[c] + above[c]);
            }
        }
        let area = ((left + right) * (top + bottom)) as u64;
        for (i, pixel) in image.pixels_mut().iter_mut().enumerate() {
            let (x, y) = (i % width, i / width);
            let (x1, x2) = (x.saturating_sub(left), (x + right).min(width - 1));
            let (y1, y2) = (y.saturating_sub(top), (y + bottom).min(height - 1));
            let at = |x: usize, y: usize| sums[y * width + x];
            let [r, g, b, a] = std::array::from_fn(|c| {
                ((at(x2, y2)[c] + at(x1, y1)[c] - at(x1, y2)[c] - at(x2, y1)[c]) / area) as u8
            });
            // Means of premultiplied pixels stay premultiplied.
            if let Some(mean) = PremultipliedColorU8::from_rgba(r, g, b, a) {
                *pixel = mean;
            }
        }
    }
}

/// `clipToTransformedBounds`: erase what lies outside the region, by area.
fn clip(image: &mut Pixmap, x: f64, y: f64, width: f64, height: f64) {
    let (w, h) = (f64::from(image.width()), f64::from(image.height()));
    let rect = |x0: f64, y0: f64, x1: f64, y1: f64| {
        [(x0, y0), (x1, y0), (x1, y1), (x0, y1)]
            .into_iter()
            .enumerate()
            .map(|(i, p)| {
                let p = gray_raster::to_26_6(p);
                if i == 0 {
                    Segment::Move(p)
                } else {
                    Segment::Line(p)
                }
            })
    };
    let outline: Vec<Segment> = rect(-10.0, -10.0, w + 20.0, h + 20.0)
        .chain(rect(x, y, x + width, y + height))
        .collect();
    let coverage = gray_raster::coverage(&outline, w as usize, h as usize, true);
    for (pixel, cover) in image.pixels_mut().iter_mut().zip(coverage) {
        let [r, g, b, a] = byte_mul(rgba(*pixel), 255 - u32::from(cover));
        if let Some(kept) = PremultipliedColorU8::from_rgba(r, g, b, a) {
            *pixel = kept;
        }
    }
}
