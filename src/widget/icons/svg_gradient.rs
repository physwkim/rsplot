//! Qt's raster shading of the gradients qtsvg builds: the colour table of
//! `QGradientCache` (qpaintengine_raster.cpp) and the 32-bit linear and radial
//! fetches of qdrawhelper.cpp.

use resvg::tiny_skia::Transform;
use resvg::usvg;

/// `GRADIENT_STOPTABLE_SIZE`.
const SIZE: i64 = 1024;

/// A `QRgba64`: red, green, blue, alpha.
type Rgba64 = [u64; 4];

/// A gradient brush set up for one painter transform and opacity.
pub(super) struct Gradient {
    /// Premultiplied RGBA.
    table: Vec<[u8; 4]>,
    spread: usvg::SpreadMethod,
    /// Device to gradient coordinates: `x' = m[0] x + m[1] y + m[2]`, then `y'`.
    inverse: [f64; 6],
    shape: Shape,
}

enum Shape {
    /// `LinearGradientValues`; `column` marks the vertical fast path.
    Linear {
        dx: f64,
        dy: f64,
        off: f64,
        column: bool,
    },
    /// `RadialGradientValues` with the focal radius zero, as qtsvg leaves it.
    Radial {
        focal: (f64, f64),
        dx: f64,
        dy: f64,
        radius: f64,
        a: f64,
    },
}

impl Gradient {
    /// `None` for a paint that is no gradient or has no inverse transform.
    pub(super) fn new(paint: &usvg::Paint, opacity: f32, ts: Transform) -> Option<Self> {
        let (stops, spread, transform) = match paint {
            usvg::Paint::LinearGradient(g) => (g.stops(), g.spread_method(), g.transform()),
            usvg::Paint::RadialGradient(g) => (g.stops(), g.spread_method(), g.transform()),
            usvg::Paint::Color(_) | usvg::Paint::Pattern(_) => return None,
        };
        let inverse = invert(ts, transform)?;
        let shape = match paint {
            usvg::Paint::LinearGradient(g) => {
                let (x1, y1) = (f64::from(g.x1()), f64::from(g.y1()));
                let (mut dx, mut dy) = (f64::from(g.x2()) - x1, f64::from(g.y2()) - y1);
                // `qBlendGradient`'s `isVerticalGradient`.
                let column = dx == 0.0 && inverse[1] == 0.0 && inverse[3] == 0.0;
                let l = dx * dx + dy * dy;
                let mut off = 0.0;
                if l != 0.0 {
                    dx /= l;
                    dy /= l;
                    off = -dx * x1 - dy * y1;
                }
                Shape::Linear {
                    dx,
                    dy,
                    off,
                    column,
                }
            }
            usvg::Paint::RadialGradient(g) => {
                let focal = (f64::from(g.fx()), f64::from(g.fy()));
                let (dx, dy) = (f64::from(g.cx()) - focal.0, f64::from(g.cy()) - focal.1);
                let radius = f64::from(g.r().get());
                Shape::Radial {
                    focal,
                    dx,
                    dy,
                    radius,
                    a: radius * radius - dx * dx - dy * dy,
                }
            }
            usvg::Paint::Color(_) | usvg::Paint::Pattern(_) => return None,
        };
        Some(Self {
            table: color_table(stops, (opacity.clamp(0.0, 1.0) * 256.0) as u64),
            spread,
            inverse,
            shape,
        })
    }

    /// The colours of the pixels from `(x, y)` rightwards, fetched as one span.
    pub(super) fn fetch(&self, x: usize, y: usize, out: &mut [[u8; 4]]) {
        let m = &self.inverse;
        let (cx, cy) = (x as f64 + 0.5, y as f64 + 0.5);
        let (mut rx, mut ry) = (m[0] * cx + m[1] * cy + m[2], m[3] * cx + m[4] * cy + m[5]);
        match self.shape {
            Shape::Linear {
                dx,
                dy,
                off,
                column,
            } => {
                let scale = (SIZE - 1) as f64 * 256.0;
                let (mut t, inc) = if column {
                    // `calculate_fixed_gradient_factors`.
                    let step = (dy * m[4] * scale) as i64;
                    let base = ((dy * (m[4] * 0.5 + m[5]) + off) * scale) as i64;
                    (step * y as i64 + base, 0)
                } else if dx == 0.0 && dy == 0.0 {
                    (0, 0)
                } else {
                    let t = (dx * rx + dy * ry + off) * (SIZE - 1) as f64;
                    let inc = (dx * m[0] + dy * m[3]) * (SIZE - 1) as f64;
                    let inc = if inc.abs() < 1e-5 { 0.0 } else { inc };
                    ((t * 256.0) as i64, (inc * 256.0) as i64)
                };
                for color in out {
                    *color = self.entry((t + 128) >> 8);
                    t += inc;
                }
            }
            Shape::Radial {
                focal,
                dx,
                dy,
                radius,
                a,
            } => {
                // `qFuzzyIsNull`.
                if a.abs() <= 1e-12 {
                    out.fill([0; 4]);
                    return;
                }
                rx -= focal.0;
                ry -= focal.1;
                let (step_x, step_y) = (m[0], m[3]);
                let inv_a = 1.0 / (2.0 * a);
                let b = 2.0 * (rx * dx + ry * dy);
                let delta_b = 2.0 * (step_x * dx + step_y * dy);
                let (bb, b_delta_b) = (b * b, 2.0 * b * delta_b);
                let (delta_bb, delta_delta_bb) = (delta_b * delta_b, 2.0 * delta_b * delta_b);
                let (mut b, delta_b) = (b * inv_a, delta_b * inv_a);
                let squared = rx * rx + ry * ry;
                let delta_squared = step_x * step_x + step_y * step_y;
                let cross = 2.0 * (rx * step_x + ry * step_y);
                let inv_a = inv_a * inv_a;
                let mut det = (bb + 4.0 * a * squared) * inv_a;
                let mut delta_det =
                    (b_delta_b + delta_bb + 4.0 * a * (cross + delta_squared)) * inv_a;
                let delta_delta_det = (delta_delta_bb + 8.0 * a * delta_squared) * inv_a;
                for color in out {
                    *color = [0; 4];
                    if det >= 0.0 {
                        let w = det.sqrt() - b;
                        // A focal point outside the circle leaves a cone bare.
                        if a > 0.0 || radius * w >= 0.0 {
                            *color = self.entry((w * (SIZE - 1) as f64 + 0.5) as i64);
                        }
                    }
                    det += delta_det;
                    delta_det += delta_delta_det;
                    b += delta_b;
                }
            }
        }
    }

    /// The table entry at `i`, brought into range by `qt_gradient_clamp`.
    fn entry(&self, i: i64) -> [u8; 4] {
        let i = match self.spread {
            usvg::SpreadMethod::Pad => i.clamp(0, SIZE - 1),
            usvg::SpreadMethod::Repeat => i.rem_euclid(SIZE),
            usvg::SpreadMethod::Reflect => {
                let i = i.rem_euclid(2 * SIZE);
                i.min(2 * SIZE - 1 - i)
            }
        };
        self.table[i as usize]
    }
}

/// The inverse of `ts` after `gradient`, as `QSpanData::setupMatrix` takes it.
fn invert(ts: Transform, gradient: Transform) -> Option<[f64; 6]> {
    let rows = |t: Transform| [t.sx, t.kx, t.tx, t.ky, t.sy, t.ty].map(f64::from);
    let (p, q) = (rows(ts), rows(gradient));
    let [a, b, c, d, e, f] = [
        p[0] * q[0] + p[1] * q[3],
        p[0] * q[1] + p[1] * q[4],
        p[0] * q[2] + p[1] * q[5] + p[2],
        p[3] * q[0] + p[4] * q[3],
        p[3] * q[1] + p[4] * q[4],
        p[3] * q[2] + p[4] * q[5] + p[5],
    ];
    let det = a * e - b * d;
    if det == 0.0 {
        return None;
    }
    // "make sure we round off correctly": the brush is nudged by 1/65536.
    let nudge = 1.0 / 65536.0;
    Some([
        e / det,
        -b / det,
        (b * f - e * c) / det - nudge,
        -d / det,
        a / det,
        (d * c - a * f) / det - nudge,
    ])
}

/// `generateGradientColorTable` under `ComponentInterpolation`, which qtsvg
/// sets, then `toArgb32`. `opacity` is out of 256.
fn color_table(stops: &[usvg::Stop], opacity: u64) -> Vec<[u8; 4]> {
    let stops: Vec<(f64, Rgba64)> = stops
        .iter()
        .map(|s| {
            let c = s.color();
            let [r, g, b] = [c.red, c.green, c.blue].map(|v| u64::from(v) * 257);
            // `QColor::setAlphaF`, then `combineAlpha256`.
            let a = (f64::from(s.opacity().get()) * 65535.0).round() as u64;
            (f64::from(s.offset().get()), [r, g, b, (a * opacity) >> 8])
        })
        .collect();
    let table = if let [first, second] = stops[..] {
        two_stops(first, second)
    } else {
        many_stops(&stops)
    };
    table
        .into_iter()
        // `div_257`.
        .map(|c| c.map(|v| ((v + 0x80 - ((v + 0x80) >> 8)) >> 8) as u8))
        .collect()
}

/// `QRgba64::premultiplied`.
fn premultiply([r, g, b, a]: Rgba64) -> Rgba64 {
    let scale = |v: u64| {
        let t = v * a;
        (t + (t >> 16) + 0x8000) >> 16
    };
    [scale(r), scale(g), scale(b), a]
}

/// The two-stop branch: 16.16 steps between the stops' entries.
fn two_stops(first: (f64, Rgba64), second: (f64, Rgba64)) -> Vec<Rgba64> {
    let index = |at: f64| (at * (SIZE - 1) as f64).round() as i64;
    let (from, to) = (index(first.0), index(second.0));
    let start = first.1.map(|v| (v << 16) as i64);
    let delta: [i64; 4] = std::array::from_fn(|i| {
        let end = (second.1[i] << 16) as i64;
        ((end - start[i]) as f64 / (to - from) as f64).round() as i64
    });
    (0..SIZE)
        .map(|i| {
            premultiply(if i <= from {
                first.1
            } else if i < to {
                std::array::from_fn(|c| {
                    ((start[c] + (1 << 15) + delta[c] * (i - from)) >> 16) as u64
                })
            } else {
                second.1
            })
        })
        .collect()
}

/// The general branch: entries sampled half a step late, mixed out of 256.
fn many_stops(stops: &[(f64, Rgba64)]) -> Vec<Rgba64> {
    let size = SIZE as usize;
    let (first, last) = (stops[0], stops[stops.len() - 1]);
    let incr = 1.0 / SIZE as f64;
    let mut dpos = 1.5 * incr;
    let mut table = vec![premultiply(first.1)];
    while dpos <= first.0 && table.len() < size {
        table.push(table[table.len() - 1]);
        dpos += incr;
    }
    let mut stop = 0;
    while dpos < last.0 && table.len() < size {
        while dpos > stops[stop + 1].0 {
            stop += 1;
        }
        let ((p0, c0), (p1, c1)) = (stops[stop], stops[stop + 1]);
        let c = if p1 == p0 { 0.0 } else { 256.0 / (p1 - p0) };
        let mut t = (dpos - p0) * c;
        let t_delta = incr * c;
        loop {
            let dist = t.round() as u64;
            let mixed =
                std::array::from_fn(|i| ((c0[i] * (256 - dist)) >> 8) + ((c1[i] * dist) >> 8));
            table.push(premultiply(mixed));
            dpos += incr;
            t += t_delta;
            if dpos >= last.0 || dpos > p1 || table.len() >= size {
                break;
            }
        }
    }
    table.resize(size, premultiply(last.1));
    table[size - 1] = premultiply(last.1);
    table
}
