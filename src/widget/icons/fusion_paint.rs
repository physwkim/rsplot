//! Qt Fusion's push-button panel, header section, scroll bar, line edit frame
//! and spin box frame, rasterised the way Qt 6.12 rasterises them, so every
//! pixel equals a `QWidget::grab` of silx.
//!
//! Sources (qtbase v6.12.0): `QFusionStyle::drawPrimitive(PE_PanelButtonCommand)`,
//! `drawPrimitive(PE_FrameLineEdit)`, `drawControl(CE_HeaderSection)`,
//! `drawComplexControl(CC_ScrollBar)` and `drawComplexControl(CC_SpinBox)` in
//! `qfusionstyle.cpp`, `PE_PanelLineEdit` in `qcommonstyle.cpp`, `buttonColor` in
//! `qfusionstyle_p_p.h`, `QColor` in `qcolor.cpp`, the gradient table in
//! `qpaintengine_raster.cpp`, the cosmetic stroker in `qcosmeticstroker.cpp`
//! and the fill rasteriser `qgrayraster.c`.

use super::cosmetic_stroker::{self, Element};
use crate::widget::memo::{Memo, memo};
use egui::{Color32, Mesh, Rect, Shape, pos2};
use std::collections::BTreeMap;
use std::hash::Hash;
use std::sync::Arc;

// ---------------------------------------------------------------- integers

/// `qt_div_255` (`qdrawhelper_p.h:886`), the rounding of `BYTE_MUL`.
fn div255(x: u32) -> u32 {
    (x + (x >> 8) + 0x80) >> 8
}

/// `qt_div_257` (`qdrawhelper_p.h:888`), the 16 to 8 bit getters of `QColor`.
fn div257(x: u32) -> u32 {
    let y = x + 128;
    (y - (y >> 8)) >> 8
}

/// `QRgba64::toArgb32` (`qrgba64.h:86`), the 16 to 8 bit conversion of a
/// painted colour.
fn to8(v: u32) -> u8 {
    ((v + 128 - (v >> 8)) >> 8) as u8
}

/// `qRound(float)`.
fn qround_f32(d: f32) -> i32 {
    if d >= 0.0 {
        (d + 0.5) as i32
    } else {
        (d - 0.5) as i32
    }
}

/// `qRound(double)`.
fn qround(d: f64) -> i64 {
    (d + 0.5).floor() as i64
}

// ------------------------------------------------------------------ QColor

/// An opaque `QColor` in the two specs the Fusion code meets: 16 bit RGB, and
/// HSV with the hue stored as degrees times 100 (`0xFFFF` for none).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum QColor {
    Rgb([u16; 3]),
    Hsv([u16; 3]),
}

impl QColor {
    pub(super) fn rgb8(c: [u8; 3]) -> Self {
        Self::Rgb(c.map(|v| u16::from(v) * 257))
    }

    /// `QColor::toRgb` (`qcolor.cpp:2216`).
    fn to_rgb16(self) -> [u16; 3] {
        let Self::Hsv([hue, sat, val]) = self else {
            let Self::Rgb(c) = self else { unreachable!() };
            return c;
        };
        if sat == 0 || hue == u16::MAX {
            return [val; 3];
        }
        let h = if hue == 36000 {
            0.0f32
        } else {
            f32::from(hue) / 6000.0
        };
        let s = f32::from(sat) / 65535.0f32;
        let v = f32::from(val) / 65535.0f32;
        let i = h as i32;
        let f = h - i as f32;
        let p = v * (1.0 - s);
        let q = v * (1.0 - (s * f));
        let t = v * (1.0 - (s * (1.0 - f)));
        let r = |x: f32| qround_f32(x * 65535.0) as u16;
        let (red, green, blue) = match i {
            1 => (q, v, p),
            3 => (p, q, v),
            5 => (v, p, q),
            0 => (v, t, p),
            2 => (p, v, t),
            _ => (t, p, v),
        };
        [r(red), r(green), r(blue)]
    }

    /// `QColor::toHsv` (`qcolor.cpp:2364`).
    fn to_hsv16(self) -> [u16; 3] {
        let Self::Rgb([r, g, b]) = self else {
            let Self::Hsv(c) = self else { unreachable!() };
            return c;
        };
        let max = r.max(g).max(b);
        let min = r.min(g).min(b);
        if max == min {
            return [u16::MAX, 0, max];
        }
        let chroma = f32::from(max - min);
        let saturation = qround_f32((chroma / f32::from(max)) * 65535.0) as u16;
        let hue = if max == r {
            let mut hue = 0.0 + (i32::from(g) - i32::from(b)) as f32 / chroma;
            if hue < 0.0 {
                hue += 6.0;
            }
            hue
        } else if max == g {
            2.0 + (i32::from(b) - i32::from(r)) as f32 / chroma
        } else {
            4.0 + (i32::from(r) - i32::from(g)) as f32 / chroma
        };
        [qround_f32(hue * (60 * 100) as f32) as u16, saturation, max]
    }

    /// Returns `hsv` in this colour's own spec (`QColor::convertTo(cspec)`).
    fn respec(self, hsv: [u16; 3]) -> Self {
        match self {
            Self::Rgb(_) => Self::Rgb(Self::Hsv(hsv).to_rgb16()),
            Self::Hsv(_) => Self::Hsv(hsv),
        }
    }

    /// `QColor::lighter` (`qcolor.cpp:2942`).
    pub(super) fn lighter(self, factor: i32) -> Self {
        if factor <= 0 {
            return self;
        }
        if factor < 100 {
            return self.darker(10000 / factor);
        }
        let [h, s, v] = self.to_hsv16();
        let mut s = i32::from(s);
        let mut v = (factor as u32 * u32::from(v)) / 100;
        if v > 65535 {
            s -= (v - 65535) as i32;
            s = s.max(0);
            v = 65535;
        }
        self.respec([h, s as u16, v as u16])
    }

    /// `QColor::darker` (`qcolor.cpp:2987`).
    pub(super) fn darker(self, factor: i32) -> Self {
        if factor <= 0 {
            return self;
        }
        if factor < 100 {
            return self.lighter(10000 / factor);
        }
        let [h, s, v] = self.to_hsv16();
        self.respec([h, s, ((u32::from(v) * 100) / factor as u32) as u16])
    }

    /// `QColor::red()`, `green()`, `blue()`.
    pub(super) fn get8(self) -> [u8; 3] {
        self.to_rgb16().map(|v| div257(u32::from(v)) as u8)
    }

    /// The colour a painter uses: `rgba64()` converted to 8 bits.
    pub(super) fn paint8(self) -> [u8; 3] {
        self.to_rgb16().map(|v| to8(u32::from(v)))
    }

    /// `QColor::getHsv` (`qcolor.cpp:1218`).
    fn get_hsv8(self) -> (i32, i32, i32) {
        let [h, s, v] = self.to_hsv16();
        let hue = if h == u16::MAX {
            -1
        } else {
            i32::from(h) / 100
        };
        (
            hue,
            div257(u32::from(s)) as i32,
            div257(u32::from(v)) as i32,
        )
    }

    /// `QColor::setHsv` (`qcolor.cpp:1268`).
    fn from_hsv8(h: i32, s: i32, v: i32) -> Self {
        let hue = if h == -1 {
            u16::MAX
        } else {
            ((h % 360) * 100) as u16
        };
        Self::Hsv([hue, (s * 0x101) as u16, (v * 0x101) as u16])
    }
}

/// `QFusionStylePrivate::buttonColor` (`qfusionstyle_p_p.h:93`).
pub(super) fn button_color(window: [u8; 3]) -> QColor {
    let [r, g, b] = window.map(i32::from);
    let gray = (r * 11 + g * 16 + b * 5) / 32;
    let c = QColor::rgb8(window).lighter(100 + 1.max((180 - gray) / 6));
    let (h, s, v) = c.get_hsv8();
    QColor::from_hsv8(h, (f64::from(s) * 0.75) as i32, v)
}

/// `mergedColors` (`qfusionstyle.cpp:101`).
fn merged_colors(a: QColor, b: QColor, factor: i32) -> QColor {
    let (a, b) = (a.get8().map(i32::from), b.get8().map(i32::from));
    let m = |i: usize| (a[i] * factor / 100 + b[i] * (100 - factor) / 100) as u8;
    QColor::rgb8([m(0), m(1), m(2)])
}

/// `QFusionStylePrivate::outline` (`qfusionstyle_p_p.h:70`).
fn outline_color(window: [u8; 3]) -> QColor {
    QColor::rgb8(window).darker(140)
}

/// `highlightedOutline` for Fusion's highlight (48, 140, 198)
/// (`qfusionstyle_p_p.h:77`); its value is 158, below the HSL clamp at 160.
fn highlighted_outline() -> QColor {
    QColor::rgb8([48, 140, 198]).darker(125)
}

// ------------------------------------------------------- gradient tables

const TABLE: usize = 1024;

/// The two stop table of `QGradientCache::generateGradientColorTable`
/// (`qpaintengine_raster.cpp:4278`), stops at 0 and 1.
fn gradient_table2(first: [u16; 3], second: [u16; 3]) -> Vec<[u16; 3]> {
    let first_index = 0usize;
    let second_index = TABLE - 1;
    let mut table = Vec::with_capacity(TABLE);
    let mut f = first.map(|v| u32::from(v) << 16);
    let s = second.map(|v| u32::from(v) << 16);
    table.push(first);
    let mut i = first_index + 1;
    if i < second_index {
        let reciprocal = 1.0 / (second_index - first_index) as f64;
        let delta: [i32; 3] = std::array::from_fn(|k| {
            qround((f64::from(s[k]) - f64::from(f[k])) * reciprocal) as i32
        });
        f = f.map(|v| v + (1 << 15));
        while i < second_index {
            f = std::array::from_fn(|k| f[k].wrapping_add(delta[k] as u32));
            table.push(f.map(|v| (v >> 16) as u16));
            i += 1;
        }
    }
    while table.len() < TABLE {
        table.push(second);
    }
    table
}

/// The multi stop table (`qpaintengine_raster.cpp:4348`), with the
/// `interpolate256` of `qdrawhelper_p.h:757` shifting each term on its own.
fn gradient_table(stops: &[(f64, [u16; 3])]) -> Vec<[u16; 3]> {
    let mut table = vec![[0u16; 3]; TABLE];
    let incr = 1.0 / TABLE as f64;
    let mut dpos = 1.5 * incr;
    let mut pos = 0usize;
    let mut cur = stops[0].1;
    table[pos] = cur;
    pos += 1;
    while dpos <= stops[0].0 {
        table[pos] = table[pos - 1];
        pos += 1;
        dpos += incr;
    }
    let end = stops[stops.len() - 1].0;
    let mut cs = 0usize;
    if dpos < end {
        while dpos > stops[cs + 1].0 {
            cs += 1;
        }
        if cs > 0 {
            cur = stops[cs].1;
        }
        let mut next = stops[cs + 1].1;
        let scale = |cs: usize| {
            let diff = stops[cs + 1].0 - stops[cs].0;
            if diff == 0.0 { 0.0 } else { 256.0 / diff }
        };
        let mut c = scale(cs);
        let mut t = (dpos - stops[cs].0) * c;
        let mut td = incr * c;
        loop {
            let dist = qround(t) as u32;
            let idist = 256 - dist;
            table[pos] = std::array::from_fn(|k| {
                (((u32::from(cur[k]) * idist) >> 8) + ((u32::from(next[k]) * dist) >> 8)) as u16
            });
            pos += 1;
            dpos += incr;
            if dpos >= end {
                break;
            }
            t += td;
            let mut skip = 0;
            while dpos > stops[cs + skip + 1].0 {
                skip += 1;
            }
            if skip > 0 {
                cs += skip;
                cur = if skip == 1 { next } else { stops[cs].1 };
                next = stops[cs + 1].1;
                c = scale(cs);
                t = (dpos - stops[cs].0) * c;
                td = incr * c;
            }
        }
    }
    let last = stops[stops.len() - 1].1;
    while pos < TABLE - 1 {
        table[pos] = last;
        pos += 1;
    }
    table[TABLE - 1] = last;
    table
}

/// The colour of each pixel row `0..rows` of a vertical `QLinearGradient`
/// from `y0` to `y1`: `blend_vertical_gradient_argb` over the fixed point
/// factors of `qdrawhelper.cpp:5163`. `shift` is the painter's y translation
/// undone in device space (0.5 for the button, whose painter translates by
/// -0.5).
fn gradient_rows(table: &[[u16; 3]], rows: usize, y0: f64, y1: f64, shift: f64) -> Vec<[u8; 3]> {
    let d = y1 - y0;
    let l = d * d;
    let dy = d / l;
    let off = -(dy * y0);
    let gss = 1023.0;
    let yinc = (dy * gss * 256.0) as i64;
    let roff = ((dy * (0.5 + shift) + off) * gss * 256.0) as i64;
    (0..rows as i64)
        .map(|r| {
            let ip = ((yinc * r + roff + 128) >> 8).clamp(0, 1023) as usize;
            table[ip].map(|v| to8(u32::from(v)))
        })
        .collect()
}

// -------------------------------------------------------------- rasteriser

/// `QCosmeticStroker::drawLineAA` (`qcosmeticstroker.cpp:912`), calling
/// `px(x, y, coverage)`. `caps` is a pen's square or round cap at both ends,
/// which `capAdjust` (`qcosmeticstroker.cpp:694`) runs on by half a pixel;
/// a closed path's segments have none.
fn line_aa(
    px: &mut impl FnMut(i64, i64, u32),
    (x1, y1): (f64, f64),
    (x2, y2): (f64, f64),
    caps: bool,
) {
    let f26 = |v: f64| (v * 64.0) as i64;
    let (mut x1, mut y1, mut x2, mut y2) = (f26(x1), f26(y1), f26(x2), f26(y2));
    let dx = x2 - x1;
    let dy = y2 - y1;
    if dx.abs() < dy.abs() {
        let xinc = dx * 65536 / dy;
        if y1 > y2 {
            std::mem::swap(&mut y1, &mut y2);
            std::mem::swap(&mut x1, &mut x2);
        }
        let mut x = (x1 - 32) * 1024;
        x -= (((y1 & 63) - 32) * xinc) >> 6;
        if caps {
            y1 -= 32;
            x -= xinc >> 1;
            y2 += 32;
        }
        let mut y = y1 >> 6;
        let ys = y2 >> 6;
        let (a_start, a_end) = if y == ys {
            (y2 - y1, 0)
        } else {
            (64 - (y1 & 63), y2 & 63)
        };
        let al = (x >> 8) & 255;
        px(x >> 16, y, (((255 - al) * a_start) >> 6) as u32);
        px((x >> 16) + 1, y, ((al * a_start) >> 6) as u32);
        x += xinc;
        y += 1;
        while y < ys {
            let al = (x >> 8) & 255;
            px(x >> 16, y, (255 - al) as u32);
            px((x >> 16) + 1, y, al as u32);
            x += xinc;
            y += 1;
        }
        if a_end != 0 {
            let al = (x >> 8) & 255;
            px(x >> 16, y, (((255 - al) * a_end) >> 6) as u32);
            px((x >> 16) + 1, y, ((al * a_end) >> 6) as u32);
        }
    } else {
        if dx == 0 {
            return;
        }
        let yinc = dy * 65536 / dx;
        if x1 > x2 {
            std::mem::swap(&mut x1, &mut x2);
            std::mem::swap(&mut y1, &mut y2);
        }
        let mut y = (y1 - 32) * 1024;
        y -= (((x1 & 63) - 32) * yinc) >> 6;
        if caps {
            x1 -= 32;
            y -= yinc >> 1;
            x2 += 32;
        }
        let mut x = x1 >> 6;
        let xs = x2 >> 6;
        let (a_start, a_end) = if x == xs {
            (x2 - x1, 0)
        } else {
            (64 - (x1 & 63), x2 & 63)
        };
        let al = (y >> 8) & 255;
        px(x, y >> 16, (((255 - al) * a_start) >> 6) as u32);
        px(x, (y >> 16) + 1, ((al * a_start) >> 6) as u32);
        y += yinc;
        x += 1;
        while x < xs {
            let al = (y >> 8) & 255;
            px(x, y >> 16, (255 - al) as u32);
            px(x, (y >> 16) + 1, al as u32);
            y += yinc;
            x += 1;
        }
        if a_end != 0 {
            let al = (y >> 8) & 255;
            px(x, y >> 16, (((255 - al) * a_end) >> 6) as u32);
            px(x, (y >> 16) + 1, ((al * a_end) >> 6) as u32);
        }
    }
}

type P2 = [f64; 2];

/// `QCosmeticStroker::splitCubic` (`qcosmeticstroker.cpp:640`).
fn split_cubic(p: &[P2]) -> [P2; 7] {
    let mut out = [[0.0; 2]; 7];
    for k in 0..2 {
        let (p0, p1, p2, p3) = (p[0][k], p[1][k], p[2][k], p[3][k]);
        out[6][k] = p3;
        let mut a = (p0 + p1) * 0.5;
        out[1][k] = a;
        let mut b = (p3 + p2) * 0.5;
        out[5][k] = b;
        let c = (p1 + p2) * 0.5;
        a = (a + c) * 0.5;
        out[2][k] = a;
        b = (b + c) * 0.5;
        out[4][k] = b;
        out[3][k] = (a + b) * 0.5;
        out[0][k] = p0;
    }
    out
}

/// `QCosmeticStroker::renderCubicSubdivision` (`qcosmeticstroker.cpp:666`).
fn cubic_subdivision(px: &mut impl FnMut(i64, i64, u32), pts: &mut [P2; 22], o: usize, level: u32) {
    if level > 0 {
        let p = &pts[o..o + 4];
        let dx = p[3][0] - p[0][0];
        let dy = p[3][1] - p[0][1];
        let len = 0.25 * (dx.abs() + dy.abs());
        let far = |q: P2| (dx * (p[0][1] - q[1]) - dy * (p[0][0] - q[0])).abs();
        if far(p[2]) >= len || far(p[1]) >= len {
            let s = split_cubic(&pts[o..o + 4]);
            pts[o..o + 7].copy_from_slice(&s);
            cubic_subdivision(px, pts, o + 3, level - 1);
            cubic_subdivision(px, pts, o, level - 1);
            return;
        }
    }
    line_aa(
        px,
        (pts[o + 3][0], pts[o + 3][1]),
        (pts[o][0], pts[o][1]),
        false,
    );
}

/// `QCosmeticStroker::renderCubic` (`qcosmeticstroker.cpp:619`).
fn cubic_aa(px: &mut impl FnMut(i64, i64, u32), p1: P2, p2: P2, p3: P2, p4: P2) {
    let mut pts = [[0.0; 2]; 22];
    pts[3] = p1;
    pts[2] = p2;
    pts[1] = p3;
    pts[0] = p4;
    cubic_subdivision(px, &mut pts, 0, 6);
}

/// One element of the outline `QPainterPath::addRoundedRect` builds.
enum Seg {
    Move(P2),
    Line(P2),
    Cubic(P2, P2, P2),
}

const KAPPA: f64 = 0.552_284_749_8;

/// The outline `QPaintEngineEx::drawRoundedRect` (`qpaintengineex.cpp:732-770`)
/// hands the raster engine for `QPainter::drawRoundedRect`, a radius `r` on
/// both axes clamped to half of each side, unnormalised: a rect of no or
/// negative width keeps the shape Qt strokes for it.
fn rounded_rect_segments(x: f64, y: f64, w: f64, h: f64, r: f64) -> Vec<Seg> {
    let (x1, x2, y1, y2) = (x, x + w, y, y + h);
    let xr = r.min(w / 2.0);
    let yr = r.min(h / 2.0);
    let k = 1.0 - KAPPA;
    vec![
        Seg::Move([x1 + xr, y1]),
        Seg::Line([x2 - xr, y1]),
        Seg::Cubic([x2 - k * xr, y1], [x2, y1 + k * yr], [x2, y1 + yr]),
        Seg::Line([x2, y2 - yr]),
        Seg::Cubic([x2, y2 - k * yr], [x2 - k * xr, y2], [x2 - xr, y2]),
        Seg::Line([x1 + xr, y2]),
        Seg::Cubic([x1 + k * xr, y2], [x1, y2 - k * yr], [x1, y2 - yr]),
        Seg::Line([x1, y1 + yr]),
        Seg::Cubic([x1, y1 + k * yr], [x1 + k * xr, y1], [x1 + xr, y1]),
    ]
}

/// `QPainter::drawRoundedRect` with a cosmetic one pixel pen, translated.
fn stroke_rounded_rect(
    px: &mut impl FnMut(i64, i64, u32),
    rect: (f64, f64, f64, f64),
    radius: f64,
    translate: (f64, f64),
) {
    let (x, y, w, h) = rect;
    let at = |p: P2| [p[0] + translate.0, p[1] + translate.1];
    let mut cur = [0.0; 2];
    for seg in rounded_rect_segments(x, y, w, h, radius) {
        match seg {
            Seg::Move(p) => cur = at(p),
            Seg::Line(p) => {
                let q = at(p);
                line_aa(px, (cur[0], cur[1]), (q[0], q[1]), false);
                cur = q;
            }
            Seg::Cubic(c1, c2, e) => {
                let (c1, c2, e) = (at(c1), at(c2), at(e));
                cubic_aa(px, cur, c1, c2, e);
                cur = e;
            }
        }
    }
}

/// `QBezier::addToPolygon` (`qbezier.cpp:66`), threshold 0.25 as
/// `QOutlineMapper::curveTo` passes it.
fn flatten(b: [f64; 8], out: &mut Vec<P2>) {
    let mid = |a: P2, c: P2| [(a[0] + c[0]) * 0.5, (a[1] + c[1]) * 0.5];
    let pt = |b: &[f64; 8], i: usize| [b[2 * i], b[2 * i + 1]];
    let mut stack = vec![(b, 9u32)];
    while let Some(&(b, level)) = stack.last() {
        let [x1, y1, x2, y2, x3, y3, x4, y4] = b;
        let (y4y1, x4x1) = (y4 - y1, x4 - x1);
        let mut l = x4x1.abs() + y4y1.abs();
        let d = if l > 1.0 {
            (x4x1 * (y1 - y2) - y4y1 * (x1 - x2)).abs()
                + (x4x1 * (y1 - y3) - y4y1 * (x1 - x3)).abs()
        } else {
            let d = (x1 - x2).abs() + (y1 - y2).abs() + (x1 - x3).abs() + (y1 - y3).abs();
            l = 1.0;
            d
        };
        stack.pop();
        if d < 0.25 * l || level == 0 {
            out.push([x4, y4]);
        } else {
            let (p1, p2, p3, p4) = (pt(&b, 0), pt(&b, 1), pt(&b, 2), pt(&b, 3));
            let (m12, m23, m34) = (mid(p1, p2), mid(p2, p3), mid(p3, p4));
            let (m1223, m2334) = (mid(m12, m23), mid(m23, m34));
            let c = mid(m1223, m2334);
            let flat = |a: P2, b2: P2, c2: P2, d2: P2| {
                [a[0], a[1], b2[0], b2[1], c2[0], c2[1], d2[0], d2[1]]
            };
            stack.push((flat(c, m2334, m34, p4), level - 1));
            stack.push((flat(p1, m12, m1223, c), level - 1));
        }
    }
}

/// The 26.6 outline `QOutlineMapper` hands the gray raster, from the same
/// rounded rectangle path.
fn rounded_rect_polygon(rect: (f64, f64, f64, f64), radius: f64, translate: (f64, f64)) -> Vec<P2> {
    let (x, y, w, h) = rect;
    let at = |p: P2| [p[0] + translate.0, p[1] + translate.1];
    let mut pts = Vec::new();
    let mut cur = [0.0; 2];
    for seg in rounded_rect_segments(x, y, w, h, radius) {
        match seg {
            Seg::Move(p) => {
                cur = at(p);
                pts.push(cur);
            }
            Seg::Line(p) => {
                cur = at(p);
                pts.push(cur);
            }
            Seg::Cubic(c1, c2, e) => {
                let (c1, c2, e) = (at(c1), at(c2), at(e));
                flatten(
                    [cur[0], cur[1], c1[0], c1[1], c2[0], c2[1], e[0], e[1]],
                    &mut pts,
                );
                cur = e;
            }
        }
    }
    pts
}

const ONE_PIXEL: i64 = 256;

/// The cell accumulation of `qgrayraster.c` (`gray_render_line`,
/// `gray_render_scanline`), 8 bit sub pixels.
#[derive(Default)]
struct Gray {
    cells: BTreeMap<(i64, i64), (i64, i64)>,
    area: i64,
    cover: i64,
    ex: i64,
    ey: i64,
    x: i64,
    y: i64,
}

impl Gray {
    fn record(&mut self) {
        if self.area != 0 || self.cover != 0 {
            let cell = self.cells.entry((self.ey, self.ex)).or_default();
            cell.0 += self.area;
            cell.1 += self.cover;
        }
    }

    fn set_cell(&mut self, ex: i64, ey: i64) {
        if ex != self.ex || ey != self.ey {
            self.record();
            self.area = 0;
            self.cover = 0;
            self.ex = ex;
            self.ey = ey;
        }
    }

    fn move_to(&mut self, x: i64, y: i64) {
        self.record();
        self.area = 0;
        self.cover = 0;
        self.ex = x >> 8;
        self.ey = y >> 8;
        self.x = x;
        self.y = y;
    }

    fn scanline(&mut self, ey: i64, x1: i64, y1: i64, x2: i64, y2: i64) {
        let (mut ex1, ex2) = (x1 >> 8, x2 >> 8);
        if y1 == y2 {
            self.set_cell(ex2, ey);
            return;
        }
        let mut y1 = y1;
        let mut fx1 = x1 & 255;
        let fx2 = x2 & 255;
        if ex1 != ex2 {
            let mut dx = x2 - x1;
            let dy = y2 - y1;
            let (p, first, incr);
            if dx > 0 {
                p = (ONE_PIXEL - fx1) * dy;
                first = ONE_PIXEL;
                incr = 1;
            } else {
                p = fx1 * dy;
                first = 0;
                incr = -1;
                dx = -dx;
            }
            let mut delta = p.div_euclid(dx);
            let mut modulo = p.rem_euclid(dx);
            self.area += (fx1 + first) * delta;
            self.cover += delta;
            y1 += delta;
            ex1 += incr;
            self.set_cell(ex1, ey);
            if ex1 != ex2 {
                let lift = (ONE_PIXEL * dy).div_euclid(dx);
                let rem = (ONE_PIXEL * dy).rem_euclid(dx);
                loop {
                    delta = lift;
                    modulo += rem;
                    if modulo >= dx {
                        modulo -= dx;
                        delta += 1;
                    }
                    self.area += ONE_PIXEL * delta;
                    self.cover += delta;
                    y1 += delta;
                    ex1 += incr;
                    self.set_cell(ex1, ey);
                    if ex1 == ex2 {
                        break;
                    }
                }
            }
            fx1 = ONE_PIXEL - first;
        }
        let dy = y2 - y1;
        self.area += (fx1 + fx2) * dy;
        self.cover += dy;
    }

    fn line_to(&mut self, to_x: i64, to_y: i64) {
        let mut ey1 = self.y >> 8;
        let ey2 = to_y >> 8;
        let fy1 = self.y & 255;
        let fy2 = to_y & 255;
        if ey1 == ey2 {
            self.scanline(ey1, self.x, fy1, to_x, fy2);
        } else {
            let dx = to_x - self.x;
            let mut dy = to_y - self.y;
            if dx == 0 {
                let ex = self.x >> 8;
                let two_fx = (self.x & 255) << 1;
                let first = if dy > 0 { ONE_PIXEL } else { 0 };
                let mut delta = first - fy1;
                self.area += two_fx * delta;
                self.cover += delta;
                delta = first + first - ONE_PIXEL;
                let area = two_fx * delta;
                if dy < 0 {
                    ey1 -= 1;
                    self.set_cell(ex, ey1);
                    while ey1 > ey2 {
                        self.area += area;
                        self.cover += delta;
                        ey1 -= 1;
                        self.set_cell(ex, ey1);
                    }
                } else {
                    ey1 += 1;
                    self.set_cell(ex, ey1);
                    while ey1 < ey2 {
                        self.area += area;
                        self.cover += delta;
                        ey1 += 1;
                        self.set_cell(ex, ey1);
                    }
                }
                delta = fy2 - ONE_PIXEL + first;
                self.area += two_fx * delta;
                self.cover += delta;
            } else {
                let (p, first, incr);
                if dy > 0 {
                    p = (ONE_PIXEL - fy1) * dx;
                    first = ONE_PIXEL;
                    incr = 1;
                } else {
                    p = fy1 * dx;
                    first = 0;
                    incr = -1;
                    dy = -dy;
                }
                let mut delta = p.div_euclid(dy);
                let mut modulo = p.rem_euclid(dy);
                let mut x = self.x + delta;
                self.scanline(ey1, self.x, fy1, x, first);
                ey1 += incr;
                self.set_cell(x >> 8, ey1);
                if ey1 != ey2 {
                    let lift = (ONE_PIXEL * dx).div_euclid(dy);
                    let rem = (ONE_PIXEL * dx).rem_euclid(dy);
                    loop {
                        delta = lift;
                        modulo += rem;
                        if modulo >= dy {
                            modulo -= dy;
                            delta += 1;
                        }
                        let x2 = x + delta;
                        self.scanline(ey1, x, ONE_PIXEL - first, x2, first);
                        x = x2;
                        ey1 += incr;
                        self.set_cell(x >> 8, ey1);
                        if ey1 == ey2 {
                            break;
                        }
                    }
                }
                self.scanline(ey1, x, ONE_PIXEL - first, to_x, fy2);
            }
        }
        self.x = to_x;
        self.y = to_y;
    }
}

/// The coverage `gray_sweep` / `gray_hline` give each pixel of `width` x
/// `height` for the closed `polygon` (non zero winding), 0..=255.
fn fill_coverage(polygon: &[P2], width: usize, height: usize) -> Vec<u8> {
    let fixed = |v: f64| qround(v * 64.0) * 4;
    let pts: Vec<(i64, i64)> = polygon.iter().map(|p| (fixed(p[0]), fixed(p[1]))).collect();
    let mut gray = Gray::default();
    gray.move_to(pts[0].0, pts[0].1);
    for &(x, y) in &pts[1..] {
        gray.line_to(x, y);
    }
    gray.line_to(pts[0].0, pts[0].1);
    gray.record();
    let mut out = vec![0u8; width * height];
    let mut rows: BTreeMap<i64, Vec<(i64, i64, i64)>> = BTreeMap::new();
    for (&(ey, ex), &(area, cover)) in &gray.cells {
        rows.entry(ey).or_default().push((ex, area, cover));
    }
    for (ey, cells) in rows {
        let mut hline = |x: i64, area: i64, count: i64| {
            let cov = (area >> 9).abs().min(255) as u8;
            for k in 0..count {
                let (px, py) = (x + k, ey);
                if (0..width as i64).contains(&px) && (0..height as i64).contains(&py) {
                    out[py as usize * width + px as usize] = cov;
                }
            }
        };
        let mut cover = 0;
        let mut x = 0;
        for (ex, area, c) in cells {
            if ex > x && cover != 0 {
                hline(x, cover * (ONE_PIXEL * 2), ex - x);
            }
            cover += c;
            let area = cover * (ONE_PIXEL * 2) - area;
            if area != 0 && ex >= 0 {
                hline(ex, area, 1);
            }
            x = ex + 1;
        }
        if width as i64 > x && cover != 0 {
            hline(x, cover * (ONE_PIXEL * 2), width as i64 - x);
        }
    }
    out
}

// ------------------------------------------------------------------ button

/// What `PE_PanelButtonCommand` reads from the style option.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) struct ButtonState {
    pub enabled: bool,
    pub default: bool,
    /// `State_Sunken | State_On`.
    pub down: bool,
    /// `State_MouseOver`.
    pub hover: bool,
}

/// Premultiplied source-over target of a `QPainter` on an ARGB pixmap.
struct Pixmap {
    width: usize,
    height: usize,
    color: Vec<[u32; 3]>,
    alpha: Vec<u32>,
}

impl Pixmap {
    fn new(width: usize, height: usize) -> Self {
        Self {
            width,
            height,
            color: vec![[0; 3]; width * height],
            alpha: vec![0; width * height],
        }
    }

    /// An opaque target already showing `color`.
    fn filled(width: usize, height: usize, color: [u8; 3]) -> Self {
        Self {
            width,
            height,
            color: vec![color.map(u32::from); width * height],
            alpha: vec![255; width * height],
        }
    }

    /// A pen or brush `rgb` of `alpha`, scaled by the span `coverage`
    /// (`BYTE_MUL`), over what is there.
    fn blend(&mut self, x: i64, y: i64, rgb: [u8; 3], alpha: u32, coverage: u32) {
        let premultiplied = rgb.map(|c| div255(u32::from(c) * alpha) as u8);
        self.source_over(x, y, premultiplied, alpha, coverage);
    }

    /// `blend` of a colour already premultiplied by `alpha`.
    fn source_over(&mut self, x: i64, y: i64, rgb: [u8; 3], alpha: u32, coverage: u32) {
        if !(0..self.width as i64).contains(&x) || !(0..self.height as i64).contains(&y) {
            return;
        }
        let i = y as usize * self.width + x as usize;
        let sa = div255(alpha * coverage);
        for (dst, &src) in self.color[i].iter_mut().zip(&rgb) {
            let sc = div255(u32::from(src) * coverage);
            *dst = sc + div255(*dst * (255 - sa));
        }
        self.alpha[i] = sa + div255(self.alpha[i] * (255 - sa));
    }

    /// `drawPixmap` onto an opaque `window` (`s + BYTE_MUL(d, 255 - sa)`).
    fn over(&self, window: [u8; 3]) -> Vec<[u8; 3]> {
        (0..self.width * self.height)
            .map(|i| {
                std::array::from_fn(|k| {
                    (self.color[i][k] + div255(u32::from(window[k]) * (255 - self.alpha[i]))) as u8
                })
            })
            .collect()
    }
}

/// The pixels of a `width` x `height` Fusion push button (`PE_PanelButtonCommand`,
/// `qfusionstyle.cpp:706`) over an opaque `window` colour, row major. A
/// non-editable `QComboBox` is painted through the same primitive.
pub(super) fn button_pixels(
    window: [u8; 3],
    width: usize,
    height: usize,
    state: ButtonState,
) -> Vec<[u8; 3]> {
    let mut base = button_color(window);
    if state.default {
        base = merged_colors(base, highlighted_outline().lighter(130), 90);
    }
    let gradient_base = if state.enabled && state.hover {
        base
    } else {
        base.darker(104)
    };
    let fill: Vec<[u8; 3]> = if state.down {
        vec![base.darker(110).paint8(); height]
    } else {
        // `qt_fusion_gradient` (`qfusionstyle.cpp:112`): `lighter(124)` to
        // `lighter(102)` over the rect's top and bottom pixel rows.
        let table = gradient_table2(
            gradient_base.lighter(124).to_rgb16(),
            gradient_base.lighter(102).to_rgb16(),
        );
        gradient_rows(&table, height, 0.0, height as f64 - 1.0, 0.5)
    };
    let dark_outline = if state.default {
        highlighted_outline()
    } else {
        outline_color(window)
    };
    let pen = if state.enabled {
        dark_outline
    } else {
        dark_outline.lighter(115)
    }
    .paint8();

    let (w, h) = (width as f64, height as f64);
    // `rect.adjusted(0, 1, -1, 0)` under `translate(0.5, -0.5)`.
    let rect = (0.0, 1.0, w - 1.0, h - 1.0);
    let translate = (0.5, -0.5);
    let mut pixmap = Pixmap::new(width, height);
    let coverage = fill_coverage(&rounded_rect_polygon(rect, 2.0, translate), width, height);
    for y in 0..height {
        for x in 0..width {
            let c = u32::from(coverage[y * width + x]);
            if c != 0 {
                pixmap.blend(x as i64, y as i64, fill[y], 255, c);
            }
        }
    }
    stroke_rounded_rect(
        &mut |x, y, c| pixmap.blend(x, y, pen, 255, c),
        rect,
        2.0,
        translate,
    );
    // `innerContrastLine` on `r.adjusted(1, 1, -1, -1)`.
    stroke_rounded_rect(
        &mut |x, y, c| pixmap.blend(x, y, [255; 3], 30, c),
        (1.0, 2.0, w - 3.0, h - 3.0),
        2.0,
        translate,
    );
    pixmap.over(window)
}

// ------------------------------------------------------------- edit frames

/// Fusion's inner shadow `topShadow`, black at alpha 18: a square capped
/// cosmetic line from `QPoint(r.left() + 2, r.top() + 1)` to
/// `QPoint(r.right() - 2, r.top() + 1)` under `translate(0.5, 0.5)`, in the
/// `width` wide rect `r` whose top is `top`.
fn top_shadow(pixmap: &mut Pixmap, top: f64, width: f64) {
    let y = top + 1.5;
    cosmetic_stroker::stroke(
        &[Element::Move((2.5, y)), Element::Line((width - 2.5, y))],
        true,
        &mut |x, y, c| pixmap.blend(x, y, [0; 3], 18, c),
    );
}

/// The pixels of a `width` x `height` framed Fusion `QLineEdit` over an opaque
/// `window` colour, row major: `PE_PanelLineEdit` fills the rect 1 px in with
/// `base` (`qcommonstyle.cpp:602-610`, Fusion's frame width 1), then
/// `PE_FrameLineEdit` draws the outline and the inner shadow
/// (`qfusionstyle.cpp:542-566`): with `focus` the outline is
/// `highlightedOutline`, with a second ring of it at alpha 40 one pixel in.
fn line_edit_frame_pixels(
    window: [u8; 3],
    base: [u8; 3],
    width: usize,
    height: usize,
    focus: bool,
) -> Vec<[u8; 3]> {
    let (w, h) = (width as f64, height as f64);
    let mut pixmap = Pixmap::new(width, height);
    for y in 1..height.saturating_sub(1) {
        for x in 1..width.saturating_sub(1) {
            pixmap.blend(x as i64, y as i64, base, 255, 255);
        }
    }
    let pen = if focus {
        highlighted_outline()
    } else {
        outline_color(window)
    }
    .paint8();
    stroke_rounded_rect(
        &mut |x, y, c| pixmap.blend(x, y, pen, 255, c),
        (0.0, 0.0, w - 1.0, h - 1.0),
        2.0,
        (0.5, 0.5),
    );
    if focus {
        stroke_rounded_rect(
            &mut |x, y, c| pixmap.blend(x, y, pen, 40, c),
            (1.0, 1.0, w - 3.0, h - 3.0),
            1.7,
            (0.5, 0.5),
        );
    }
    top_shadow(&mut pixmap, 0.0, w);
    pixmap.over(window)
}

/// The pixels of a `width` x `height` framed Fusion `QSpinBox` but for its
/// arrows, over an opaque `window` colour, row major: `CC_SpinBox`
/// (`qfusionstyle.cpp:1765-1853`), neither hovered, pressed nor focused, in
/// its rect 1 px in top and bottom. The `base` fill, the inner shadow, the
/// button column's gradient and contrast line clipped to `updownRect`, the
/// outline over them and the column's separator.
fn spin_box_frame_pixels(
    window: [u8; 3],
    base: [u8; 3],
    width: usize,
    height: usize,
) -> Vec<[u8; 3]> {
    let (w, h) = (width as f64, height as f64);
    let (wi, hi) = (width as i64, height as i64);
    // `r.adjusted(0, 0, -1, -1)` of `r = pixmapRect.adjusted(0, 1, 0, -1)`.
    let rect = (0.0, 1.0, w - 1.0, h - 3.0);
    let translate = (0.5, 0.5);
    let mut pixmap = Pixmap::new(width, height);
    let coverage = fill_coverage(&rounded_rect_polygon(rect, 2.0, translate), width, height);
    let fill = |pixmap: &mut Pixmap, x: i64, y: i64, rgb: [u8; 3]| {
        let c = coverage[y as usize * width + x as usize];
        if c != 0 {
            pixmap.blend(x, y, rgb, 255, u32::from(c));
        }
    };
    for y in 0..hi {
        for x in 0..wi {
            fill(&mut pixmap, x, y, base);
        }
    }
    top_shadow(&mut pixmap, 1.0, w);
    // `SC_SpinBoxUp` starts 15 px in from the right and 3 px down, and
    // `SC_SpinBoxDown` ends 4 px above the bottom (qfusionstyle.cpp:2909-2928),
    // so `updownRect` is (x, 1, 14, h - 2). Its `setClipRect` under the 0.5
    // translation rounds to the pixels 1 right and 1 down (`qt_mapFillRect`,
    // qmath_p.h:28-44).
    let x = wi - 15;
    let clip = |px: i64, py: i64| (x + 1..=x + 14).contains(&px) && (2..hi).contains(&py);
    let gradient_base = button_color(window).darker(104);
    let table = gradient_table2(
        gradient_base.lighter(124).to_rgb16(),
        gradient_base.lighter(102).to_rgb16(),
    );
    let rows = gradient_rows(&table, height, 1.0, h - 2.0, -0.5);
    for py in 2..hi {
        for px in x + 1..=x + 14 {
            fill(&mut pixmap, px, py, rows[py as usize]);
        }
    }
    stroke_rounded_rect(
        &mut |px, py, c| {
            if clip(px, py) {
                pixmap.blend(px, py, [255; 3], 30, c);
            }
        },
        (1.0, 2.0, w - 3.0, h - 5.0),
        2.0,
        translate,
    );
    let pen = outline_color(window).paint8();
    stroke_rounded_rect(
        &mut |px, py, c| pixmap.blend(px, py, pen, 255, c),
        rect,
        2.0,
        translate,
    );
    // The separator `QLineF(upRect.left(), upRect.top() - 0.5, upRect.left(),
    // downRect.bottom() + 1.5)` comes after the painter's `restore`, so it is
    // aliased and untranslated: its square caps round to the rows 2 to h - 3
    // (`drawLine` of qcosmeticstroker.cpp).
    for py in 2..hi - 2 {
        pixmap.blend(x, py, pen, 255, 255);
    }
    pixmap.over(window)
}

// ------------------------------------------------------------ progress bar

/// `qGray` (`qrgb.h`).
#[cfg(not(target_arch = "wasm32"))]
fn q_gray([r, g, b]: [u8; 3]) -> i32 {
    (i32::from(r) * 11 + i32::from(g) * 16 + i32::from(b) * 5) / 32
}

/// The pixels of a `width` x `height` horizontal Fusion `QProgressBar` of range
/// 0 to `maximum` (above 0) at `value`, without its label, over an opaque
/// `window` colour, row major: `CE_ProgressBarGroove` then
/// `CE_ProgressBarContents` (`qfusionstyle.cpp:1122-1257`) on the widget rect.
#[cfg(not(target_arch = "wasm32"))]
fn progress_bar_pixels(
    window: [u8; 3],
    base: [u8; 3],
    highlight: [u8; 3],
    (width, height): (usize, usize),
    value: i64,
    maximum: i64,
) -> Vec<[u8; 3]> {
    let (w, h) = (width as f64, height as f64);
    let translate = (0.5, 0.5);
    let mut pixmap = Pixmap::filled(width, height, window);
    let fill = |pixmap: &mut Pixmap, rect, clip: &dyn Fn(i64) -> bool, rows: &[[u8; 3]]| {
        let coverage = fill_coverage(&rounded_rect_polygon(rect, 2.0, translate), width, height);
        for (i, &c) in coverage.iter().enumerate() {
            let (x, y) = ((i % width) as i64, i / width);
            if c != 0 && clip(x) {
                pixmap.blend(x, y as i64, rows[y], 255, u32::from(c));
            }
        }
    };
    let line = |pixmap: &mut Pixmap, from, to, rgb, alpha| {
        cosmetic_stroker::stroke(
            &[Element::Move(from), Element::Line(to)],
            true,
            &mut |x, y, c| pixmap.blend(x, y, rgb, alpha, c),
        );
    };

    // The groove; its `shadowAlpha` line lies on row -1.
    line(&mut pixmap, (0.5, -0.5), (w - 0.5, -0.5), [0; 3], 16);
    let groove = (0.0, 0.0, w - 1.0, h - 1.0);
    fill(&mut pixmap, groove, &|_| true, &vec![base; height]);
    let pen = outline_color(window).paint8();
    stroke_rounded_rect(
        &mut |x, y, c| pixmap.blend(x, y, pen, 255, c),
        groove,
        2.0,
        translate,
    );
    line(&mut pixmap, (1.5, 1.5), (w - 1.5, 1.5), [0; 3], 18);

    // The contents: `progressBar` is `QRect(0, 0, bar - 1, h - 1)`.
    let bar = value.max(0) * width as i64 / maximum.max(1);
    let complete = value == maximum;
    let highlight = QColor::rgb8(highlight);
    let mut outline = outline_color(window);
    if q_gray(outline.get8()) > q_gray(highlight.darker(140).get8()) {
        outline = highlight.darker(140);
    }
    let b = bar as f64;
    if value > 0 {
        let table = gradient_table2(highlight.lighter(120).to_rgb16(), highlight.to_rgb16());
        let rows = gradient_rows(&table, height, 0.0, h - 1.0, -0.5);
        // Short of complete, the fill is 2 px wider than `progressBar` and its
        // clip `QRectF(progressBar).adjusted(-1, -1, 0.5, 1)` maps to the
        // columns left of `bar` (`qt_mapFillRect`, qmath_p.h:28-44).
        let clip = |x: i64| complete || x < bar;
        let fill_rect = if complete {
            groove
        } else {
            (0.0, 0.0, (b + 1.0).min(w - 1.0), h - 1.0)
        };
        fill(&mut pixmap, fill_rect, &clip, &rows);
        let pen = outline.paint8();
        stroke_rounded_rect(
            &mut |x, y, c| {
                if clip(x) {
                    pixmap.blend(x, y, pen, 255, c);
                }
            },
            fill_rect,
            2.0,
            translate,
        );
        stroke_rounded_rect(
            &mut |x, y, c| pixmap.blend(x, y, [255; 3], 50, c),
            (1.0, 1.0, b - 3.0, h - 3.0),
            1.0,
            translate,
        );
    }
    if !complete {
        let (top, bottom) = (1.5, h - 1.5);
        line(&mut pixmap, (b + 0.5, top), (b + 0.5, bottom), [0; 3], 35);
        let dark = highlight.darker(140).paint8();
        line(&mut pixmap, (b - 0.5, top), (b - 0.5, bottom), dark, 255);
    }
    pixmap.over(window)
}

// ------------------------------------------------------------------ header

/// The rows of a `CE_HeaderSection` of `height` pixels (`qfusionstyle.cpp:1076`)
/// over its whole width: the gradient, the `innerContrastLine` in the top row
/// and the outline in the bottom one.
pub(super) fn header_rows(window: [u8; 3], height: usize) -> Vec<[u8; 3]> {
    let button = button_color(window);
    let start = button.lighter(104);
    let stop = button.darker(102);
    let mid1 = merged_colors(start, stop, 60);
    let mid2 = merged_colors(start, stop, 40);
    let table = gradient_table(&[
        (0.0, start.to_rgb16()),
        (0.5, mid1.to_rgb16()),
        (0.501, mid2.to_rgb16()),
        (0.92, stop.to_rgb16()),
        (1.0, stop.darker(104).to_rgb16()),
    ]);
    let mut rows = gradient_rows(&table, height, 0.0, height as f64 - 1.0, 0.0);
    if let Some(top) = rows.first_mut() {
        *top = top.map(over_contrast);
    }
    if let Some(bottom) = rows.last_mut() {
        *bottom = outline_color(window).paint8();
    }
    rows
}

/// `innerContrastLine` (255, 255, 255, 30) over a channel value.
fn over_contrast(c: u8) -> u8 {
    (30 + div255(u32::from(c) * 225)) as u8
}

/// The `QColor(0, 0, 0, 40)` separator over a channel value.
fn over_shadow(c: u8) -> u8 {
    div255(u32::from(c) * 215) as u8
}

/// A horizontal `QHeaderView` strip `width` x `height` pixels: its sections end
/// at the columns `separators` (their last pixel), each but the strip's last
/// drawing the `(0, 0, 0, 40)` line there and the contrast line before it from
/// the top to the row above the bottom outline (`qfusionstyle.cpp:1100`).
pub(super) fn header_grid(
    window: [u8; 3],
    width: usize,
    height: usize,
    separators: &[usize],
) -> Vec<[u8; 3]> {
    let body = header_rows(window, height);
    let mut pixels: Vec<[u8; 3]> = body.iter().flat_map(|&c| vec![c; width]).collect();
    for &x in separators.iter().filter(|&&x| x < width) {
        for y in 0..height.saturating_sub(1) {
            pixels[y * width + x] = body[y].map(over_shadow);
            if x > 0 {
                pixels[y * width + x - 1] = body[y].map(over_contrast);
            }
        }
    }
    pixels
}

/// A vertical `QHeaderView` section `width` x `height` pixels: the horizontal
/// gradient rows with the outline down its right edge (`qfusionstyle.cpp:1111`).
pub(super) fn row_header_grid(window: [u8; 3], width: usize, height: usize) -> Vec<[u8; 3]> {
    let outline = outline_color(window).paint8();
    let mut pixels: Vec<[u8; 3]> = header_rows(window, height)
        .iter()
        .flat_map(|&c| vec![c; width])
        .collect();
    for y in 0..height {
        pixels[y * width + width - 1] = outline;
    }
    pixels
}

// -------------------------------------------------------------- scroll bar

/// `PM_ScrollBarExtent` (`qfusionstyle.cpp:2563`).
const SCROLL_BAR_EXTENT: usize = 14;

/// The `QPalette` colours `CC_ScrollBar` reads, `window_text` for the arrows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) struct ScrollBarPalette {
    pub window: [u8; 3],
    pub button: [u8; 3],
    pub base: [u8; 3],
    pub window_text: [u8; 3],
}

/// What a `CC_ScrollBar` paints besides its palette.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) struct ScrollBarOption {
    pub horizontal: bool,
    /// The widget's length along the bar.
    pub length: usize,
    /// `SC_ScrollBarSlider`: its start and length along the groove, and state.
    pub slider: (i64, i64, ControlState),
    /// `SC_ScrollBarSubLine` and `SC_ScrollBarAddLine`.
    pub buttons: [ControlState; 2],
}

/// `QSolidPattern`/pen colour of `alpha`: premultiplied in 16 bits
/// (`QRgba64::premultiplied`), then converted for the 32 bit target.
fn premultiplied(color: QColor, alpha: u8) -> [u8; 3] {
    let a = u32::from(alpha) * 257;
    color.to_rgb16().map(|c| {
        let x = u32::from(c) * a;
        to8((x + (x >> 16) + 0x8000) >> 16)
    })
}

/// An antialiased `QRect` fill under `translate(0.5, 0.5)`
/// (`QRasterizer::rasterizeLine`): half cover on the outer columns and rows.
/// `brush(x, y, span_start)` is the source pixel.
fn fill_offset_rect(
    pixmap: &mut Pixmap,
    (x, y, w, h): (i64, i64, i64, i64),
    brush: &dyn Fn(i64, i64, i64) -> [u8; 3],
) {
    for py in y..=y + h {
        // 16.16 fixed point, as `QScFixed`.
        let row: u64 = if py == y || py == y + h {
            1 << 15
        } else {
            1 << 16
        };
        for px in x..=x + w {
            let (column, start): (u64, i64) = if px == x {
                (255 << 15, x)
            } else if px == x + w {
                (255 << 15, x + w)
            } else {
                (255 << 16, x + 1)
            };
            let coverage = ((row * column) >> 32) as u32;
            pixmap.blend(px, py, brush(px, py, start), 255, coverage);
        }
    }
}

/// The antialiased cosmetic outline of `drawRect(QRect)` under
/// `translate(0.5, 0.5)`.
fn stroke_offset_rect(
    pixmap: &mut Pixmap,
    (x, y, w, h): (i64, i64, i64, i64),
    rgb: [u8; 3],
    alpha: u8,
) {
    let (x0, y0) = (x as f64 + 0.5, y as f64 + 0.5);
    let (x1, y1) = (x0 + w as f64, y0 + h as f64);
    let corners = [[x0, y0], [x1, y0], [x1, y1], [x0, y1], [x0, y0]];
    for side in corners.windows(2) {
        line_aa(
            &mut |px, py, c| pixmap.source_over(px, py, rgb, u32::from(alpha), c),
            (side[0][0], side[0][1]),
            (side[1][0], side[1][1]),
            false,
        );
    }
}

/// The `fill_offset_rect` brush of a `QLinearGradient` across the bar, from a
/// groove or slider rect's first pixel to its last (`QRect::right`/`bottom`).
fn across_gradient(table: &[[u16; 3]], horizontal: bool) -> impl Fn(i64, i64, i64) -> [u8; 3] + '_ {
    let last = (SCROLL_BAR_EXTENT - 1) as f64;
    let rows = gradient_rows(table, SCROLL_BAR_EXTENT + 1, 0.0, last, -0.5);
    move |x, y, span| {
        if horizontal {
            rows[y.clamp(0, SCROLL_BAR_EXTENT as i64) as usize]
        } else {
            // `qt_fetch_linear_gradient`: fixed point steps from the span start.
            let step = 1023.0 / last;
            let t = (span as f64 * step * 256.0) as i64 + (x - span) * (step * 256.0) as i64;
            table[((t + 128) >> 8).clamp(0, 1023) as usize].map(|v| to8(u32::from(v)))
        }
    }
}

/// A scroll bar sub control as the pointer leaves it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum ControlState {
    Normal,
    Hovered,
    /// Held down on it, wherever the pointer has moved since.
    Pressed,
}

/// A Fusion `QScrollBar` (`CC_ScrollBar`, `qfusionstyle.cpp:2112`):
/// `option.length` pixels along the bar by [`SCROLL_BAR_EXTENT`] across, row
/// major, with its width. A disabled slider is painted as a normal one.
/// `backdrop` is its parent's colour under it: the bar fills no background
/// of its own and its half covered outer row and column show it.
pub(super) fn scroll_bar_pixels(
    palette: ScrollBarPalette,
    option: ScrollBarOption,
    backdrop: [u8; 3],
) -> (usize, Vec<[u8; 3]>) {
    let ScrollBarOption {
        horizontal,
        length,
        slider: (start, len, state),
        buttons,
    } = option;
    let extent = SCROLL_BAR_EXTENT;
    let (width, height) = if horizontal {
        (length, extent)
    } else {
        (extent, length)
    };
    // `QStyleHelper::backgroundColor` is the Base role.
    let dark = palette.base.iter().all(|&c| c < 128);
    let button = button_color(palette.button);
    let (edge, flat) = if dark {
        let base = QColor::rgb8(palette.base);
        (base.lighter(157), base.lighter(155))
    } else {
        (button.darker(107), button.darker(105))
    };
    let groove = gradient_table(&[
        (0.0, edge.to_rgb16()),
        (0.1, flat.to_rgb16()),
        (0.9, flat.to_rgb16()),
        (1.0, edge.to_rgb16()),
    ]);
    let extent = extent as i64;
    let length = length as i64;
    // `QRect`s as (x, y, w, h), `along` the bar and across it.
    let rect = |along: i64, across: i64, len: i64, thick: i64| {
        if horizontal {
            (along, across, len, thick)
        } else {
            (across, along, thick, len)
        }
    };
    let mut pixmap = Pixmap::filled(width, height, backdrop);
    // The widget's whole rect, which runs on under the end buttons.
    fill_offset_rect(
        &mut pixmap,
        rect(0, 0, length, extent),
        &across_gradient(&groove, horizontal),
    );
    let outline = premultiplied(outline_color(palette.window), 180);
    let (from, to) = (0.5, length as f64 - 0.5);
    let ends = if horizontal {
        ((from, 0.5), (to, 0.5))
    } else {
        ((0.5, from), (0.5, to))
    };
    // `drawLine` with `QPen`'s default `Qt::SquareCap`.
    line_aa(
        &mut |px, py, c| pixmap.source_over(px, py, outline, 180, c),
        ends.0,
        ends.1,
        true,
    );
    // `subtleEdge`, the groove's rect one in from the outline side.
    stroke_offset_rect(
        &mut pixmap,
        rect(extent, 1, length - 2 * extent - 1, extent - 2),
        premultiplied(outline_color(palette.window), 40),
        40,
    );
    let stop = button;
    let start_color = button.lighter(118);
    let mid = merged_colors(start_color, stop, 40).paint8();
    let table = gradient_table2(button.lighter(108).to_rgb16(), stop.to_rgb16());
    let highlighted = gradient_table2(
        start_color.darker(102).to_rgb16(),
        stop.lighter(102).to_rgb16(),
    );
    let gradient = across_gradient(&table, horizontal);
    let highlighted = across_gradient(&highlighted, horizontal);
    let brush = |x, y, span| match state {
        ControlState::Hovered => highlighted(x, y, span),
        ControlState::Normal if !dark => gradient(x, y, span),
        ControlState::Normal | ControlState::Pressed => mid,
    };
    let start = extent + start;
    let body = rect(start - 1, 0, len + 1, extent - 1);
    fill_offset_rect(&mut pixmap, body, &brush);
    stroke_offset_rect(&mut pixmap, body, outline, 180);
    // `innerContrastLine`; the brush is still set, so the inner rect is filled
    // again.
    let inner = rect(start, 1, len - 1, extent - 2);
    let contrast = premultiplied(QColor::rgb8([255; 3]), 30);
    fill_offset_rect(&mut pixmap, inner, &brush);
    stroke_offset_rect(&mut pixmap, inner, contrast, 30);
    // `drawUpDown`.
    let pressed = stop.paint8();
    for (end, (at, state)) in [0, length - extent].into_iter().zip(buttons).enumerate() {
        stroke_offset_rect(&mut pixmap, rect(at, 0, extent, extent), outline, 180);
        let inner = rect(at + 1, 1, extent - 2, extent - 2);
        fill_offset_rect(&mut pixmap, inner, &|x, y, span| match state {
            ControlState::Normal => gradient(x, y, span),
            ControlState::Hovered => highlighted(x, y, span),
            ControlState::Pressed => pressed,
        });
        stroke_offset_rect(&mut pixmap, inner, contrast, 30);
        // `qt_fusion_draw_arrow`: 8 across and 4 deep, half covered where its
        // two slopes cross a pixel.
        for depth in 0..4 {
            let along = at + 6 + if end == 0 { depth } else { 3 - depth };
            for across in 7 - depth..=8 + depth {
                let half = across == 7 - depth || across == 8 + depth;
                let (x, y, ..) = rect(along, across, 1, 1);
                let coverage = if half { 127 } else { 255 };
                pixmap.blend(x, y, palette.window_text, 160, coverage);
            }
        }
    }
    (width, pixmap.over(backdrop))
}

// -------------------------------------------------------------- menu glyph

/// The `mdi6-menu` glyph of `qtawesome` drawn into a `px` square (silx's
/// `PlotOptionButton`): the coverage, 0..=255, of every touched pixel as
/// `(x, y, coverage)` relative to the square.
pub(super) fn menu_glyph(px: u32) -> Vec<(i32, i32, u8)> {
    static CACHE: Memo<u32, Vec<(i32, i32, u8)>> = Memo::new();
    memo(&CACHE, px, || menu_glyph_uncached(px))
}

fn menu_glyph_uncached(px: u32) -> Vec<(i32, i32, u8)> {
    // The three bars of `materialdesignicons6-webfont` (units per em 512,
    // ascent 448): (left, right, bottom, top) in font units.
    const BARS: [(i32, i32, i32, i32); 3] =
        [(64, 448, 277, 320), (64, 448, 171, 213), (64, 448, 64, 107)];
    // `qtawesome/iconic_font.py:210` draws the glyph at 0.875 of the box,
    // centred; FreeType scales font units to 26.6 pixels, rounding each.
    let draw = (0.875 * px as f32).round();
    let unit = draw * 64.0 / 512.0;
    let scaled = |fu: i32| (fu as f32 * unit).round() as i32;
    let left = ((px as f32 - draw) / 2.0 * 64.0) as i32;
    let baseline = (((px as f32 - draw) / 2.0 + 448.0 * draw / 512.0).round() * 64.0) as i32;
    let mut cells: BTreeMap<(i32, i32), u32> = BTreeMap::new();
    for (x0, x1, y0, y1) in BARS {
        let (x0, x1) = (left + scaled(x0), left + scaled(x1));
        let (top, bottom) = (baseline - scaled(y1), baseline - scaled(y0));
        for y in top.div_euclid(64)..=(bottom - 1).div_euclid(64) {
            for x in x0.div_euclid(64)..=(x1 - 1).div_euclid(64) {
                let across = (x1.min(x * 64 + 64) - x0.max(x * 64)).max(0);
                let down = (bottom.min(y * 64 + 64) - top.max(y * 64)).max(0);
                *cells.entry((x, y)).or_default() += (across * down) as u32;
            }
        }
    }
    // qgrayraster.c: the area in 1/64 x 1/64 pixels, 256 at full cover.
    cells
        .into_iter()
        .map(|((x, y), area)| (x, y, (area / 16).min(255) as u8))
        .collect()
}

// ---------------------------------------------------------------- painting

/// The grid meshes [`pixel_grid_shape`] keeps, per key.
pub(super) type GridMeshes<K> = Memo<K, Arc<Mesh>>;

/// Paints the grid `pixels` makes, `(width, row-major pixels)`, with its top
/// left at `origin`. A frame looks the same every frame and costs more to
/// rasterise than to move, so its mesh is kept per `key`, which holds every
/// input of `pixels`.
pub(super) fn pixel_grid_shape<K: Hash + Eq>(
    cache: &'static GridMeshes<K>,
    key: K,
    origin: egui::Pos2,
    pixels: impl FnOnce() -> (usize, Vec<[u8; 3]>),
) -> Shape {
    let mesh = memo(cache, key, || {
        let (width, pixels) = pixels();
        Arc::new(grid_mesh(width, &pixels))
    });
    let mut mesh = Mesh::clone(&mesh);
    mesh.translate(origin.to_vec2());
    Shape::mesh(mesh)
}

/// `pixels` (row major, `width` wide) as opaque rects from the origin,
/// merging equal neighbours.
fn grid_mesh(width: usize, pixels: &[[u8; 3]]) -> Mesh {
    let height = pixels.len() / width.max(1);
    let color = |c: [u8; 3]| Color32::from_rgb(c[0], c[1], c[2]);
    let mut mesh = Mesh::default();
    // (x0, x1, first row, colour) of the runs still growing downwards.
    let mut open: Vec<(usize, usize, usize, [u8; 3])> = Vec::new();
    let flush = |mesh: &mut Mesh, run: (usize, usize, usize, [u8; 3]), end: usize| {
        let (x0, x1, y0, c) = run;
        let rect = Rect::from_min_max(pos2(x0 as f32, y0 as f32), pos2(x1 as f32, end as f32));
        mesh.add_colored_rect(rect, color(c));
    };
    for y in 0..height {
        let row = &pixels[y * width..(y + 1) * width];
        let mut runs = Vec::new();
        let mut x = 0;
        while x < width {
            let mut end = x + 1;
            while end < width && row[end] == row[x] {
                end += 1;
            }
            runs.push((x, end, row[x]));
            x = end;
        }
        let mut next = Vec::with_capacity(runs.len());
        for (x0, x1, c) in runs {
            if let Some(i) = open.iter().position(|o| (o.0, o.1, o.3) == (x0, x1, c)) {
                next.push(open.swap_remove(i));
            } else {
                next.push((x0, x1, y, c));
            }
        }
        for run in open.drain(..) {
            flush(&mut mesh, run, y);
        }
        open = next;
    }
    for run in open {
        flush(&mut mesh, run, height);
    }
    mesh
}

fn rgb(c: Color32) -> [u8; 3] {
    [c.r(), c.g(), c.b()]
}

/// A framed `QLineEdit`'s panel and frame filling `rect` over `window`, for
/// its text to be drawn on, outlined when it has keyboard focus.
pub(crate) fn focusable_line_edit_frame(
    rect: Rect,
    window: Color32,
    base: Color32,
    focus: bool,
) -> Shape {
    let (w, h) = (
        rect.width().round() as usize,
        rect.height().round() as usize,
    );
    type Key = ([u8; 3], [u8; 3], usize, usize, bool);
    static CACHE: GridMeshes<Key> = Memo::new();
    let (window, base) = (rgb(window), rgb(base));
    pixel_grid_shape(&CACHE, (window, base, w, h, focus), rect.min, || {
        (w, line_edit_frame_pixels(window, base, w, h, focus))
    })
}

/// A framed `QSpinBox` filling `rect` over `window`, for its value and arrows
/// to be drawn on.
pub(crate) fn spin_box_frame(rect: Rect, window: Color32, base: Color32) -> Shape {
    let (w, h) = (
        rect.width().round() as usize,
        rect.height().round() as usize,
    );
    static CACHE: GridMeshes<([u8; 3], [u8; 3], usize, usize)> = Memo::new();
    let (window, base) = (rgb(window), rgb(base));
    pixel_grid_shape(&CACHE, (window, base, w, h), rect.min, || {
        (w, spin_box_frame_pixels(window, base, w, h))
    })
}

/// The groove and contents of a horizontal `QProgressBar` of range 0 to
/// `maximum` at `value` filling `rect` over `window`, for its label to be
/// drawn on.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn progress_bar(
    rect: Rect,
    [window, base, highlight]: [Color32; 3],
    value: i64,
    maximum: i64,
) -> Shape {
    let size = (
        rect.width().round() as usize,
        rect.height().round() as usize,
    );
    type Key = ([[u8; 3]; 3], (usize, usize), i64, i64);
    static CACHE: GridMeshes<Key> = Memo::new();
    let colours = [rgb(window), rgb(base), rgb(highlight)];
    pixel_grid_shape(&CACHE, (colours, size, value, maximum), rect.min, || {
        let [window, base, highlight] = colours;
        let pixels = progress_bar_pixels(window, base, highlight, size, value, maximum);
        (size.0, pixels)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const WINDOW: [u8; 3] = [239, 239, 239];

    fn grid(state: ButtonState, w: usize, h: usize) -> Vec<[u8; 3]> {
        button_pixels(WINDOW, w, h, state)
    }

    fn rest() -> ButtonState {
        ButtonState {
            enabled: true,
            default: false,
            down: false,
            hover: false,
        }
    }

    /// A grid is made once per key; elsewhere it is the same mesh moved.
    #[test]
    fn a_kept_grid_is_the_same_grid_moved() {
        static CACHE: GridMeshes<u8> = Memo::new();
        let made = std::cell::Cell::new(0);
        let mesh_at = |origin| {
            let shape = pixel_grid_shape(&CACHE, 0, origin, || {
                made.set(made.get() + 1);
                (30, grid(rest(), 30, 20))
            });
            match shape {
                Shape::Mesh(mesh) => mesh,
                _ => unreachable!(),
            }
        };
        let here = mesh_at(pos2(0.0, 0.0));
        let there = mesh_at(pos2(10.5, 3.0));
        assert_eq!(made.get(), 1);
        assert_eq!(here.indices, there.indices);
        for (a, b) in here.vertices.iter().zip(&there.vertices) {
            assert_eq!(b.pos, a.pos + egui::vec2(10.5, 3.0));
            assert_eq!(a.color, b.color);
        }
    }

    fn gray(v: &[u8]) -> Vec<[u8; 3]> {
        v.iter().map(|&g| [g; 3]).collect()
    }

    fn column(px: &[[u8; 3]], w: usize, x: usize, rows: std::ops::Range<usize>) -> Vec<[u8; 3]> {
        rows.map(|y| px[y * w + x]).collect()
    }

    fn patch(
        px: &[[u8; 3]],
        w: usize,
        rows: std::ops::Range<usize>,
        cols: std::ops::Range<usize>,
    ) -> Vec<Vec<u8>> {
        rows.map(|y| cols.clone().map(|x| px[y * w + x][0]).collect())
            .collect()
    }

    // Expected values are `QWidget::grab()` of a Fusion `QPushButton` /
    // `QComboBox` / `QHeaderView` (PySide6, qtbase 6.12 sources), window 239.

    #[test]
    fn normal_button_gradient_is_qts_at_both_heights() {
        let h25 = grid(rest(), 80, 25);
        assert_eq!(
            column(&h25, 80, 6, 1..24),
            gray(&[
                253, 253, 252, 251, 250, 250, 249, 248, 247, 246, 246, 245, 244, 243, 243, 242,
                241, 240, 239, 239, 238, 237, 238
            ])
        );
        let h31 = grid(rest(), 80, 31);
        assert_eq!(
            column(&h31, 80, 6, 1..30),
            gray(&[
                254, 253, 253, 252, 251, 251, 250, 249, 249, 248, 248, 247, 246, 246, 245, 244,
                244, 243, 243, 242, 241, 241, 240, 239, 239, 238, 238, 237, 238
            ])
        );
    }

    /// The four 4 x 4 corner patches of a `w` x `h` grid, red channel.
    fn corners(px: &[[u8; 3]], w: usize, h: usize) -> [Vec<Vec<u8>>; 4] {
        [
            patch(px, w, 0..4, 0..4),
            patch(px, w, 0..4, w - 4..w),
            patch(px, w, h - 4..h, 0..4),
            patch(px, w, h - 4..h, w - 4..w),
        ]
    }

    // `QWidget::grab()` of silx's `FloatEdit` and of a `QSpinBox(1..1000)`,
    // Fusion offscreen at Noto 9 and 14 pt: 108 x 25 and 176 x 34, 55 x 26
    // and 74 x 35.

    #[test]
    fn line_edit_frame_is_qts_pixel_for_pixel() {
        for (w, h) in [(108, 25), (176, 34)] {
            let px = line_edit_frame_pixels(WINDOW, [255; 3], w, h, false);
            assert_eq!(
                corners(&px, w, h),
                [
                    vec![
                        vec![239, 202, 188, 171],
                        vec![202, 205, 237, 237],
                        vec![188, 255, 255, 255],
                        vec![171, 255, 255, 255],
                    ],
                    vec![
                        vec![171, 188, 203, 239],
                        vec![237, 237, 204, 203],
                        vec![255, 255, 255, 188],
                        vec![255, 255, 255, 171],
                    ],
                    vec![
                        vec![171, 255, 255, 255],
                        vec![188, 255, 255, 255],
                        vec![203, 204, 255, 255],
                        vec![239, 203, 188, 171],
                    ],
                    vec![
                        vec![255, 255, 255, 171],
                        vec![255, 255, 255, 188],
                        vec![255, 255, 203, 203],
                        vec![171, 188, 203, 239],
                    ],
                ],
                "{w} x {h}"
            );
            assert_eq!(patch(&px, w, 0..3, 4..w - 4), {
                let row = |v: u8| vec![v; w - 8];
                vec![row(171), row(237), row(255)]
            });
            assert_eq!(column(&px, w, 0, 4..h - 4), gray(&vec![171; h - 8]));
        }
    }

    // `grab()` of the same line edit with keyboard focus.
    #[test]
    fn focused_line_edit_frame_is_qts_pixel_for_pixel() {
        const OUT: [u8; 3] = [38, 112, 158];
        const IN: [u8; 3] = [221, 233, 240];
        const BASE: [u8; 3] = [255; 3];
        for (w, h) in [(108, 25), (176, 34)] {
            let px = line_edit_frame_pixels(WINDOW, BASE, w, h, true);
            let corner = |x: usize, y: usize| -> Vec<Vec<[u8; 3]>> {
                (y..y + 4)
                    .map(|y| (x..x + 4).map(|x| px[y * w + x]).collect())
                    .collect()
            };
            assert_eq!(
                corner(0, 0),
                [
                    [WINDOW, [130, 170, 195], [89, 144, 179], OUT],
                    [
                        [130, 170, 195],
                        [123, 169, 196],
                        [214, 222, 227],
                        [208, 218, 224]
                    ],
                    [[89, 144, 179], [230, 239, 244], [237, 243, 247], BASE],
                    [OUT, [224, 235, 241], BASE, BASE],
                ],
                "top left, {w} x {h}"
            );
            assert_eq!(
                corner(w - 4, 0),
                [
                    [OUT, [89, 144, 179], [132, 171, 196], WINDOW],
                    [
                        [207, 217, 223],
                        [214, 222, 227],
                        [122, 168, 196],
                        [131, 171, 196]
                    ],
                    [BASE, [237, 243, 247], [230, 239, 244], [89, 144, 179]],
                    [BASE, BASE, [224, 235, 241], OUT],
                ],
                "top right, {w} x {h}"
            );
            assert_eq!(
                corner(0, h - 4),
                [
                    [OUT, [223, 233, 240], BASE, BASE],
                    [[89, 144, 179], [230, 239, 244], [237, 243, 247], BASE],
                    [
                        [132, 171, 196],
                        [122, 168, 196],
                        [230, 239, 244],
                        [224, 235, 241]
                    ],
                    [WINDOW, [131, 171, 196], [89, 144, 179], OUT],
                ],
                "bottom left, {w} x {h}"
            );
            assert_eq!(
                corner(w - 4, h - 4),
                [
                    [BASE, BASE, [223, 233, 240], OUT],
                    [BASE, [235, 241, 245], [231, 240, 245], [89, 144, 179]],
                    [
                        [223, 233, 240],
                        [231, 240, 245],
                        [121, 168, 195],
                        [134, 172, 196]
                    ],
                    [OUT, [89, 144, 179], [134, 172, 196], WINDOW],
                ],
                "bottom right, {w} x {h}"
            );
            let rows = [0, 1, 2, h - 3, h - 2, h - 1].map(|y| px[y * w + 4]);
            assert_eq!(
                rows,
                [OUT, [205, 217, 223], BASE, BASE, [221, 233, 240], OUT]
            );
            for (x, color) in [(0, OUT), (1, IN), (2, BASE), (w - 2, IN), (w - 1, OUT)] {
                assert!((4..h - 4).all(|y| px[y * w + x] == color), "column {x}");
            }
        }
    }

    #[test]
    fn spin_box_frame_is_qts_pixel_for_pixel() {
        let gradient_9 = [
            239, 171, 254, 253, 253, 252, 251, 250, 249, 249, 248, 247, 246, 245, 244, 244, 243,
            242, 241, 240, 240, 239, 238, 239, 171, 239,
        ];
        let contrast_9 = [
            239, 205, 203, 253, 253, 252, 251, 251, 250, 250, 249, 248, 247, 246, 245, 245, 244,
            244, 243, 242, 242, 241, 239, 196, 204, 239,
        ];
        let gradient_14 = [
            239, 171, 254, 254, 253, 253, 252, 252, 251, 250, 250, 249, 249, 248, 247, 247, 246,
            246, 245, 245, 244, 243, 243, 242, 242, 241, 240, 240, 239, 239, 238, 238, 239, 171,
            239,
        ];
        let contrast_14 = [
            239, 205, 203, 254, 253, 253, 252, 252, 251, 251, 251, 250, 250, 249, 248, 248, 247,
            247, 246, 246, 245, 244, 244, 244, 244, 243, 242, 242, 241, 241, 240, 239, 196, 204,
            239,
        ];
        for (w, h, gradient, contrast) in [
            (55, 26, &gradient_9[..], &contrast_9[..]),
            (74, 35, &gradient_14[..], &contrast_14[..]),
        ] {
            let px = spin_box_frame_pixels(WINDOW, [255; 3], w, h);
            assert_eq!(
                corners(&px, w, h),
                [
                    vec![
                        vec![239, 239, 239, 239],
                        vec![239, 203, 190, 171],
                        vec![203, 205, 237, 237],
                        vec![190, 255, 255, 255],
                    ],
                    vec![
                        vec![239, 239, 239, 239],
                        vec![171, 190, 205, 239],
                        vec![gradient[2], gradient[2], 203, 205],
                        vec![gradient[3], gradient[3], gradient[3], 191],
                    ],
                    vec![
                        vec![190, 255, 255, 255],
                        vec![205, 204, 255, 255],
                        vec![239, 204, 190, 171],
                        vec![239, 239, 239, 239],
                    ],
                    vec![
                        vec![238, 240, 239, 189],
                        vec![239, 238, 196, 204],
                        vec![171, 189, 204, 239],
                        vec![239, 239, 239, 239],
                    ],
                ],
                "{w} x {h}"
            );
            assert_eq!(column(&px, w, w - 14, 0..h), gray(gradient), "{w} x {h}");
            assert_eq!(column(&px, w, w - 2, 0..h), gray(contrast), "{w} x {h}");
            let mut separator = vec![171; h];
            (separator[0], separator[h - 1]) = (239, 239);
            assert_eq!(column(&px, w, w - 15, 0..h), gray(&separator));
            assert_eq!(patch(&px, w, 2..3, 4..w - 15), vec![vec![237; w - 19]]);
            assert_eq!(patch(&px, w, 3..4, 4..w - 15), vec![vec![255; w - 19]]);
        }
    }

    fn rgb_patch(
        px: &[[u8; 3]],
        w: usize,
        rows: std::ops::Range<usize>,
        cols: std::ops::Range<usize>,
    ) -> Vec<Vec<[u8; 3]>> {
        rows.map(|y| cols.clone().map(|x| px[y * w + x]).collect())
            .collect()
    }

    // `QWidget::grab()` of the `QProgressBar` of silx's `_video360` dialog,
    // 178 x 25 with its label hidden, `setRange(0, 100)`, Fusion offscreen.

    #[test]
    fn progress_bar_is_qts_pixel_for_pixel() {
        let px =
            |value| progress_bar_pixels(WINDOW, [255; 3], [48, 140, 198], (178, 25), value, 100);
        let (o, d) = ([34, 100, 141], [220; 3]);
        // Empty, `value()` -1 or 0: the inner shadow darkens column 0.
        assert_eq!(px(-1), px(0));
        let mut edge = vec![[148; 3]; 25];
        (edge[0], edge[1], edge[2]) = ([239; 3], [175; 3], [164; 3]);
        (edge[22], edge[23], edge[24]) = ([164; 3], [177; 3], [239; 3]);
        assert_eq!(column(&px(0), 178, 0, 0..25), edge);
        assert_eq!(
            rgb_patch(&px(0), 178, 0..3, 0..4),
            [
                vec![[239; 3], [203; 3], [190; 3], [171; 3]],
                vec![[175; 3], [191; 3], [237; 3], [237; 3]],
                vec![[164; 3], [255; 3], [255; 3], [255; 3]],
            ]
        );
        // 1 %: a bar 1 px wide, its inner contrast rect of negative width.
        assert_eq!(
            rgb_patch(&px(1), 178, 0..4, 0..4),
            [
                vec![[229, 233, 236], [203; 3], [190; 3], [171; 3]],
                vec![o, [167; 3], [237; 3], [237; 3]],
                vec![o, d, [255; 3], [255; 3]],
                vec![o, d, [255; 3], [255; 3]],
            ]
        );
        // 50 %: the bar ends at column 89, 88 its `highlight.darker(140)`.
        let half = px(50);
        assert_eq!(
            rgb_patch(&half, 178, 0..3, 86..91),
            [
                vec![o, o, [55, 118, 156], [171; 3], [171; 3]],
                vec![[97, 185, 240], [67, 171, 236], o, [204; 3], [237; 3]],
                vec![[57, 166, 234], [96, 184, 238], o, d, [255; 3]],
            ]
        );
        assert_eq!(
            rgb_patch(&half, 178, 22..25, 86..91),
            [
                vec![[49, 142, 201], [90, 164, 212], o, d, [255; 3]],
                vec![[89, 164, 211], [58, 147, 202], o, d, [255; 3]],
                vec![o, o, [54, 114, 151], [171; 3], [171; 3]],
            ]
        );
        assert_eq!(
            column(&half, 178, 10, 0..25),
            [
                o,
                [96, 184, 240],
                [57, 166, 234],
                [56, 164, 233],
                [56, 163, 231],
                [56, 162, 229],
                [55, 161, 228],
                [55, 160, 226],
                [54, 159, 224],
                [54, 157, 223],
                [54, 156, 221],
                [53, 155, 219],
                [53, 154, 218],
                [52, 153, 216],
                [52, 152, 214],
                [52, 151, 213],
                [51, 149, 211],
                [51, 148, 210],
                [50, 147, 208],
                [50, 146, 206],
                [50, 145, 205],
                [49, 144, 203],
                [49, 142, 201],
                [89, 163, 211],
                o,
            ]
        );
        // Complete: the fill takes the groove's rounded right end.
        let full = px(100);
        assert_eq!(
            rgb_patch(&full, 178, 0..4, 174..178),
            [
                vec![o, [57, 120, 159], [101, 146, 175], [239; 3]],
                vec![
                    [96, 184, 240],
                    [97, 185, 240],
                    [53, 132, 182],
                    [99, 145, 173]
                ],
                vec![
                    [57, 166, 234],
                    [57, 166, 234],
                    [96, 184, 238],
                    [57, 120, 158]
                ],
                vec![[56, 164, 233], [56, 164, 233], [95, 182, 237], o],
            ]
        );
        assert_eq!(
            rgb_patch(&full, 178, 21..25, 174..178),
            [
                vec![[49, 144, 203], [49, 144, 203], [89, 166, 213], o],
                vec![
                    [49, 142, 201],
                    [49, 142, 201],
                    [90, 164, 212],
                    [56, 117, 154]
                ],
                vec![
                    [89, 163, 211],
                    [89, 164, 211],
                    [50, 122, 168],
                    [101, 144, 172]
                ],
                vec![o, [56, 117, 154], [101, 144, 172], [239; 3]],
            ]
        );
    }

    #[test]
    fn normal_button_corners_are_qts_pixel_for_pixel() {
        let px = grid(rest(), 80, 25);
        assert_eq!(
            patch(&px, 80, 0..5, 0..6),
            vec![
                vec![239, 203, 190, 171, 171, 171],
                vec![203, 204, 253, 253, 253, 253],
                vec![190, 253, 253, 253, 253, 253],
                vec![171, 252, 252, 252, 252, 252],
                vec![171, 251, 251, 251, 251, 251],
            ]
        );
        assert_eq!(
            patch(&px, 80, 20..25, 0..6),
            vec![
                vec![171, 241, 239, 239, 239, 239],
                vec![171, 240, 238, 238, 238, 238],
                vec![188, 238, 239, 237, 237, 237],
                vec![203, 197, 237, 238, 238, 238],
                vec![239, 202, 188, 171, 171, 171],
            ]
        );
        assert_eq!(
            patch(&px, 80, 21..25, 75..80),
            vec![
                vec![238, 238, 238, 240, 171],
                vec![237, 237, 239, 238, 188],
                vec![238, 238, 237, 196, 203],
                vec![171, 171, 188, 203, 239],
            ]
        );
    }

    #[test]
    fn default_button_is_the_highlight_merged_gradient() {
        let px = grid(
            ButtonState {
                default: true,
                ..rest()
            },
            80,
            25,
        );
        assert_eq!(
            column(&px, 80, 6, 1..24),
            [
                [252, 253, 253],
                [250, 251, 252],
                [249, 250, 251],
                [247, 249, 250],
                [245, 248, 249],
                [244, 246, 248],
                [242, 245, 247],
                [241, 244, 246],
                [239, 243, 245],
                [237, 242, 244],
                [236, 240, 243],
                [234, 239, 242],
                [233, 238, 241],
                [231, 237, 240],
                [230, 235, 239],
                [228, 234, 238],
                [226, 233, 237],
                [225, 232, 236],
                [223, 230, 235],
                [222, 229, 234],
                [220, 228, 233],
                [218, 227, 232],
                [221, 229, 234],
            ]
        );
        assert_eq!(px[3], [38, 112, 158]);
        assert_eq!(px[80 + 1], [122, 168, 196]);
    }

    #[test]
    fn checked_button_is_the_darker_110_fill() {
        let px = grid(
            ButtonState {
                down: true,
                ..rest()
            },
            80,
            25,
        );
        let mut want = vec![223];
        want.extend([219; 21]);
        want.push(223);
        assert_eq!(column(&px, 80, 6, 1..24), gray(&want));
        assert_eq!(
            patch(&px, 80, 0..4, 0..5),
            vec![
                vec![239, 199, 186, 171, 171],
                vec![199, 190, 221, 223, 223],
                vec![186, 221, 222, 219, 219],
                vec![171, 223, 219, 219, 219],
            ]
        );
    }

    #[test]
    fn hovered_button_drops_the_darker_104() {
        let px = grid(
            ButtonState {
                hover: true,
                ..rest()
            },
            80,
            25,
        );
        assert_eq!(
            column(&px, 80, 6, 1..24),
            gray(&[
                254, 254, 253, 253, 253, 252, 252, 252, 251, 251, 250, 250, 250, 249, 249, 248,
                248, 248, 247, 247, 247, 246, 247
            ])
        );
    }

    #[test]
    fn disabled_button_has_the_outline_lighter_115() {
        let px = grid(
            ButtonState {
                enabled: false,
                ..rest()
            },
            80,
            25,
        );
        assert_eq!(
            patch(&px, 80, 0..4, 0..5),
            vec![
                vec![239, 217, 210, 196, 196],
                vec![217, 218, 253, 253, 253],
                vec![209, 253, 253, 253, 253],
                vec![196, 252, 252, 252, 252],
            ]
        );
    }

    #[test]
    fn header_section_is_qts_gradient_with_edge_lines() {
        let body = header_rows(WINDOW, 24);
        let red: Vec<u8> = body.iter().map(|c| c[0]).collect();
        assert_eq!(
            red,
            [
                251, 250, 249, 249, 248, 247, 247, 246, 246, 245, 245, 244, 241, 240, 240, 239,
                239, 238, 238, 237, 237, 235, 230, 171
            ]
        );
    }

    #[test]
    fn horizontal_strip_puts_the_edge_lines_at_each_separator() {
        let px = header_grid(WINDOW, 180, 20, &[59, 119]);
        let col = |x: usize| -> Vec<u8> { (0..20).map(|y| px[y * 180 + x][0]).collect() };
        assert_eq!(
            col(3),
            [
                251, 250, 249, 248, 247, 247, 246, 245, 245, 244, 240, 240, 239, 239, 238, 237,
                237, 236, 230, 171
            ]
        );
        assert_eq!(
            col(58),
            [
                251, 251, 250, 249, 248, 248, 247, 246, 246, 245, 242, 242, 241, 241, 240, 239,
                239, 238, 233, 171
            ]
        );
        assert_eq!(
            col(59),
            [
                212, 211, 210, 209, 208, 208, 207, 207, 207, 206, 202, 202, 202, 202, 201, 200,
                200, 199, 194, 171
            ]
        );
        assert_eq!(col(179), col(3));
    }

    #[test]
    fn vertical_section_has_the_outline_on_its_right_edge() {
        let px = row_header_grid(WINDOW, 40, 25);
        let col = |x: usize, r: std::ops::Range<usize>| -> Vec<u8> {
            r.map(|y| px[y * 40 + x][0]).collect()
        };
        assert_eq!(col(3, 0..9), [251, 250, 249, 249, 248, 248, 247, 246, 246]);
        assert_eq!(
            col(3, 11..25),
            [
                244, 241, 240, 240, 239, 239, 238, 238, 237, 237, 237, 234, 230, 171
            ]
        );
        assert_eq!(col(39, 0..25), vec![171; 25]);
    }

    #[test]
    fn header_gradient_steps_at_the_middle_at_every_height() {
        let red = |h| -> Vec<u8> { header_rows(WINDOW, h).iter().map(|c| c[0]).collect() };
        assert_eq!(
            red(20),
            [
                251, 250, 249, 248, 247, 247, 246, 245, 245, 244, 240, 240, 239, 239, 238, 237,
                237, 236, 230, 171
            ]
        );
    }

    /// silx's options button over window 239 (`_PlotOptionButton.py:16`), read
    /// from its grab: the glyph's pixels (columns 4..=19 of the 24 px box, rows
    /// 6..=17) over the toolbar gradient (245, 244, 243, 242 by row).
    /// Distinct window, button and base colours: Qt 6.12's render of a
    /// vertical `QScrollBar` 100 long, range 60, page 40, value 10.
    #[test]
    fn scroll_bar_reads_window_button_and_base_apart() {
        let palette = ScrollBarPalette {
            window: [53; 3],
            button: [70, 70, 90],
            base: [35; 3],
            window_text: [0; 3],
        };
        let (w, px) = bar_of_100(palette, ControlState::Normal);
        // First, second, run, last pixel of the widget rows 19, 20, 21, 22.
        let rows = [
            (19, [[43; 3], [52; 3], [54; 3], [52; 3]]),
            (20, [[45, 45, 47], [48, 48, 51], [48, 48, 51], [47, 47, 49]]),
            (
                21,
                [[47, 47, 50], [112, 112, 128], [112, 112, 129], [82, 82, 87]],
            ),
            (
                22,
                [[47, 47, 50], [112, 112, 129], [93, 93, 112], [92, 92, 102]],
            ),
        ];
        for (y, [first, second, run, last]) in rows {
            let row = &px[y * w..(y + 1) * w];
            assert_eq!([row[0], row[1], row[13]], [first, second, last], "row {y}");
            assert!(row[2..13].iter().all(|&c| c == run), "row {y}: {row:?}");
        }
    }

    /// The same bar hovered and held, under the light palette and a dark one.
    #[test]
    fn scroll_bar_slider_states_have_qts_pixels() {
        let line = |s: &str| -> Vec<u8> { s.split(' ').map(|v| v.parse().unwrap()).collect() };
        // Widget rows 21 (the slider's second) and 35.
        let cases = [
            (
                239,
                255,
                ControlState::Hovered,
                "185 250 250 250 250 249 249 249 248 248 248 247 247 209",
                "185 251 249 249 249 248 248 248 247 247 247 246 246 221",
            ),
            (
                239,
                255,
                ControlState::Pressed,
                "185 247 247 247 247 247 247 247 247 247 247 247 247 209",
                "185 247 246 246 246 246 246 246 246 246 246 246 246 222",
            ),
            (
                53,
                42,
                ControlState::Hovered,
                "44 94 94 94 93 93 92 91 91 90 89 89 88 74",
                "44 94 73 72 71 71 70 69 69 68 67 67 66 79",
            ),
            (
                53,
                42,
                ControlState::Pressed,
                "43 89 90 90 90 90 90 90 90 90 90 90 90 75",
                "43 90 68 68 68 68 68 68 68 68 68 68 68 80",
            ),
        ];
        for (window, base, state, edge, body) in cases {
            let palette = ScrollBarPalette {
                window: [window; 3],
                button: [window; 3],
                base: [base; 3],
                window_text: [0; 3],
            };
            let (w, px) = bar_of_100(palette, state);
            for (y, expect) in [(21, line(edge)), (35, line(body))] {
                let got: Vec<u8> = px[y * w..(y + 1) * w].iter().map(|c| c[0]).collect();
                // The half covered edge columns may round a level apart.
                let near = got
                    .iter()
                    .zip(&expect)
                    .enumerate()
                    .all(|(x, (g, e))| g.abs_diff(*e) <= u8::from(x == 0 || x == 13));
                assert!(
                    near,
                    "window {window} {state:?} row {y}: {got:?} != {expect:?}"
                );
            }
        }
    }

    /// The outline line along the bar's top or left edge ends in its pen's
    /// square caps: Qt 6.12's render of `QScrollBar`s 100 long (range 60,
    /// page 40, value 10) and 61 long (range 10, page 5, value 10), as
    /// `level` or `levelxcount` runs, the same both ways under the light
    /// palette.
    #[test]
    fn scroll_bar_outline_line_has_qts_pixels() {
        let runs = |s: &str| -> Vec<u8> {
            s.split(' ')
                .flat_map(|run| {
                    let (level, count) = run.split_once('x').unwrap_or((run, "1"));
                    vec![level.parse().unwrap(); count.parse().unwrap()]
                })
                .collect()
        };
        let (both, horizontal): (&[bool], &[bool]) = (&[true, false], &[true]);
        let cases = [
            (
                239,
                both,
                100,
                (7, 28),
                "178 177x13 178 189x5 185 186x28 185 189x36 178 177x13",
            ),
            (
                239,
                both,
                61,
                (7, 26),
                "178 177x13 178 189x5 185 186x26 176 177x13",
            ),
            (
                53,
                horizontal,
                100,
                (7, 28),
                "40x15 45x5 43 44x28 43 45x36 40x14",
            ),
            (53, horizontal, 61, (7, 26), "40x15 45x5 43 44x26 40x14"),
        ];
        for (window, orientations, length, (start, len), expect) in cases {
            let palette = ScrollBarPalette {
                window: [window; 3],
                button: [window; 3],
                base: [if window == 239 { 255 } else { 42 }; 3],
                window_text: [0; 3],
            };
            for &horizontal in orientations {
                let (w, px) = scroll_bar_pixels(
                    palette,
                    ScrollBarOption {
                        horizontal,
                        length,
                        slider: (start, len, ControlState::Normal),
                        buttons: [ControlState::Normal; 2],
                    },
                    palette.window,
                );
                let line: Vec<u8> = if horizontal {
                    px[..w].iter().map(|c| c[0]).collect()
                } else {
                    px.iter().step_by(w).map(|c| c[0]).collect()
                };
                assert_eq!(line, runs(expect), "window {window} {length} {horizontal}");
            }
        }
    }

    /// silx's FitWidget parameter table's horizontal bar, 401 long (range 3,
    /// page 4, value 0) over the 251 of its `QTabWidget` pane
    /// (`tabFrameColor`, qfusionstyle_p_p.h:87), from the widget's grab under
    /// Qt 6.12.
    #[test]
    fn scroll_bar_shows_its_parents_colour_on_its_outer_edge() {
        let runs = |s: &str| -> Vec<u8> {
            s.split(' ')
                .flat_map(|run| {
                    let (level, count) = run.split_once('x').unwrap_or((run, "1"));
                    vec![level.parse().unwrap(); count.parse().unwrap()]
                })
                .collect()
        };
        let rows = [
            "180 177x12 176 177 187x212 186 191x159 179 177x13",
            "192 237 244x11 214 196 254x212 191 220x158 219 188 237 244x11 237",
            "192 243 253x11 226 195 253x212 192 230x158 221 189 243 253x11 243",
            "192 243 252x11 226 195 252x212 192 230x158 221 189 243 252x11 243",
            "192 242 251x7 172 251x3 225 195 251x212 192 230x158 221 189 242 251x4 172 251x6 242",
            "192 242 250x6 172 93 250x3 225 195 250x211 251 192 230x158 221 189 242 250x4 93 172 250x5 242",
            "192 241 249x5 171 93x2 249x3 224 195 249x211 250 191 230x158 221 189 241 249x4 93x2 171 249x4 241",
            "192 240 247x4 170 92x3 247x3 223 194 247x211 248 191 230x158 221 189 240 247x4 92x3 170 247x3 240",
            "192 240 246x4 169 92x3 246x3 223 194 246x211 247 191 230x158 221 189 240 246x4 92x3 169 246x3 240",
            "192 239 245x5 168 91x2 245x3 222 193 245x211 246 191 230x158 221 189 239 245x4 91x2 168 245x4 239",
            "192 239 244x6 167 91 244x3 222 193 244x211 245 191 230x158 221 189 239 244x4 91 167 244x5 239",
            "192 238 243x7 167 243x3 221 193 243x211 244 190 230x158 221 189 238 243x4 167 243x6 238",
            "192 238 242x11 221 193 242x211 244 190 229x158 220 188 238 242x11 238",
            "191 232 236x11 213 182 219x211 208 192 217x158 216 187 232 236x11 232",
        ];
        let palette = ScrollBarPalette {
            window: [239; 3],
            button: [239; 3],
            base: [255; 3],
            window_text: [0; 3],
        };
        let option = ScrollBarOption {
            horizontal: true,
            length: 401,
            slider: (0, 213, ControlState::Normal),
            buttons: [ControlState::Normal; 2],
        };
        let (w, px) = scroll_bar_pixels(palette, option, [251; 3]);
        for (y, row) in rows.into_iter().enumerate() {
            let got: Vec<u8> = px[y * w..(y + 1) * w].iter().map(|c| c[0]).collect();
            assert_eq!(got, runs(row), "row {y}");
        }
    }

    /// A vertical bar 100 long with Qt's slider for range 60, page 40, value
    /// 10.
    fn bar_of_100(palette: ScrollBarPalette, slider: ControlState) -> (usize, Vec<[u8; 3]>) {
        scroll_bar_pixels(
            palette,
            ScrollBarOption {
                horizontal: false,
                length: 100,
                slider: (7, 28, slider),
                buttons: [ControlState::Normal; 2],
            },
            palette.window,
        )
    }

    #[test]
    fn menu_glyph_is_qtawesomes_at_24() {
        let bg = |y: i32| match y {
            ..=8 => 245,
            9..=12 => 244,
            13..=16 => 243,
            _ => 242,
        };
        let mut seen = std::collections::BTreeMap::new();
        for (x, y, a) in menu_glyph(24) {
            let b = bg(y) as u32;
            seen.insert((x, y), div255(b * (255 - u32::from(a))));
        }
        // (row in the box, value of the left edge, interior, right edge)
        let rows = [
            (6, 218, 214, 218),
            (7, 30, 0, 30),
            (8, 108, 87, 108),
            (11, 87, 64, 87),
            (12, 33, 3, 33),
            (15, 160, 148, 160),
            (16, 30, 0, 30),
            (17, 162, 151, 162),
        ];
        for (y, left, mid, right) in rows {
            assert_eq!(seen.get(&(4, y)), Some(&left), "row {y} left");
            assert_eq!(seen.get(&(10, y)), Some(&mid), "row {y} mid");
            assert_eq!(seen.get(&(19, y)), Some(&right), "row {y} right");
        }
        let cells: Vec<i32> = seen.keys().map(|k| k.1).collect();
        assert_eq!(cells.iter().min(), Some(&6));
        assert_eq!(cells.iter().max(), Some(&17));
        assert_eq!(seen.keys().map(|k| k.0).min(), Some(4));
        assert_eq!(seen.keys().map(|k| k.0).max(), Some(19));
    }
}
