//! `QColor` and the raster engine's blend, as the Fusion style paints with
//! them: 16 bit HSV with `float` conversions (qcolor.cpp), the 1024 entry
//! gradient table (qpaintengine_raster.cpp) and `BYTE_MUL` coverage blending
//! (qdrawhelper_p.h).

use egui::Color32;

/// `QColor`'s HSV: hue in hundredths of a degree (`ACHROMATIC` for grey),
/// saturation and value 16 bit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hsv {
    hue: i32,
    sat: i32,
    val: i32,
}

const ACHROMATIC: i32 = 65535;

/// `QRgba64::div_257`: a 16 bit channel to 8 bit, rounded.
pub fn div_257(x: i32) -> i32 {
    ((x + 128) - ((x + 128) >> 8)) >> 8
}

/// `qRound(float)`.
fn q_round(x: f32) -> i32 {
    if x >= 0.0 {
        (x + 0.5) as i32
    } else {
        (x - 0.5) as i32
    }
}

pub fn rgb16(c: Color32) -> [i32; 3] {
    [c.r(), c.g(), c.b()].map(|v| i32::from(v) * 257)
}

pub fn rgb8(c: [i32; 3]) -> [u8; 3] {
    c.map(|v| div_257(v) as u8)
}

/// `QColor::toHsv` (qcolor.cpp:2146-2200).
fn to_hsv(c: [i32; 3]) -> Hsv {
    let [r, g, b] = c;
    let (max, min) = (r.max(g).max(b), r.min(g).min(b));
    if max == min {
        return Hsv {
            hue: ACHROMATIC,
            sat: 0,
            val: max,
        };
    }
    let chroma = (max - min) as f32;
    let sat = q_round(chroma / max as f32 * 65535.0);
    let mut hue = if max == r {
        let h = (g - b) as f32 / chroma;
        if h < 0.0 { h + 6.0 } else { h }
    } else if max == g {
        2.0 + (b - r) as f32 / chroma
    } else {
        4.0 + (r - g) as f32 / chroma
    };
    hue *= 6000.0;
    Hsv {
        hue: q_round(hue),
        sat,
        val: max,
    }
}

/// `QColor::toRgb` from HSV (qcolor.cpp:2216-2290), 16 bit channels.
fn to_rgb16(c: Hsv) -> [i32; 3] {
    if c.sat == 0 || c.hue == ACHROMATIC {
        return [c.val; 3];
    }
    let h = if c.hue == 36000 {
        0.0
    } else {
        c.hue as f32 / 6000.0
    };
    let (s, v) = (c.sat as f32 / 65535.0, c.val as f32 / 65535.0);
    let i = h as i32;
    let f = h - i as f32;
    let p = v * (1.0 - s);
    let r = |x: f32| q_round(x * 65535.0);
    if i & 1 == 1 {
        let q = v * (1.0 - s * f);
        match i {
            1 => [r(q), r(v), r(p)],
            3 => [r(p), r(q), r(v)],
            _ => [r(v), r(p), r(q)],
        }
    } else {
        let t = v * (1.0 - s * (1.0 - f));
        match i {
            0 => [r(v), r(t), r(p)],
            2 => [r(p), r(v), r(t)],
            _ => [r(t), r(p), r(v)],
        }
    }
}

/// `QColor::lighter(factor)` for `factor >= 100` (qcolor.cpp:2942-2970).
fn lighter_hsv(c: Hsv, factor: i32) -> Hsv {
    let (mut sat, mut val) = (c.sat, factor * c.val / 100);
    if val > 65535 {
        sat = (sat - (val - 65535)).max(0);
        val = 65535;
    }
    Hsv { sat, val, ..c }
}

/// `QColor::darker(factor)` for `factor >= 100` (qcolor.cpp:2972-2999).
fn darker_hsv(c: Hsv, factor: i32) -> Hsv {
    Hsv {
        val: c.val * 100 / factor,
        ..c
    }
}

impl Hsv {
    pub fn of(c: Color32) -> Self {
        to_hsv(rgb16(c))
    }

    /// `QColor::lighter(factor)`, `factor >= 100`.
    pub fn lighter(self, factor: i32) -> Self {
        lighter_hsv(self, factor)
    }

    /// `QColor::darker(factor)`, `factor >= 100`.
    pub fn darker(self, factor: i32) -> Self {
        darker_hsv(self, factor)
    }

    /// The colour's 16 bit channels, as the gradient table takes its stops.
    pub fn rgb16(self) -> [i32; 3] {
        to_rgb16(self)
    }

    pub fn rgb8(self) -> [u8; 3] {
        rgb8(to_rgb16(self))
    }
}

/// A linear two stop gradient sampled the way the raster engine does:
/// 16 bit stops, the 1024 entry table and the fixed point lookup at `t`
/// (qpaintengine_raster.cpp:4269-4350, qdrawhelper.cpp:3527-3541).
pub fn gradient(first: [i32; 3], second: [i32; 3], t: f64) -> [u8; 3] {
    let index = ((((t * 1023.0 * 256.0) as i64) + 128) >> 8).clamp(0, 1023);
    let at = |a: i32, b: i32| {
        let (a, b) = (i64::from(a), i64::from(b));
        let delta = (((b - a) << 16) as f64 * (1.0 / 1023.0)).round() as i64;
        let v = match index {
            0 => a,
            1023 => b,
            i => (((a << 16) + (1 << 15) + i * delta) >> 16).min(65535),
        };
        div_257(v as i32) as u8
    };
    [
        at(first[0], second[0]),
        at(first[1], second[1]),
        at(first[2], second[2]),
    ]
}

/// `QFusionStyle`'s `tabFrameColor(palette)` (qfusionstyle_p_p.h:87-91).
pub fn tab_frame_color(window: Color32) -> Hsv {
    button_color(window).lighter(104)
}

/// `QGradientCache::generateGradientColorTable` (qpaintengine_raster.cpp:
/// 4269-4457) for opaque stops of 16 bit channels at `0 <= position <= 1`:
/// the 1024 entry table (`GRADIENT_STOPTABLE_SIZE`, qdrawhelper_p.h:268).
fn gradient_table(stops: &[(f64, [i32; 3])]) -> Vec<[i32; 3]> {
    const SIZE: usize = 1024;
    let mut table = vec![stops[0].1; SIZE];
    let round = |x: f64| x.round() as i64;
    if let [(first_stop, first), (second_stop, second)] = *stops {
        let first_index = round(first_stop * (SIZE - 1) as f64) as usize;
        let second_index = round(second_stop * (SIZE - 1) as f64) as usize;
        for c in 0..3 {
            let (a, b) = (i64::from(first[c]) << 16, i64::from(second[c]) << 16);
            let delta = round((b - a) as f64 / (second_index - first_index) as f64);
            let mut value = a + (1 << 15);
            for (i, entry) in table.iter_mut().enumerate() {
                entry[c] = if i <= first_index {
                    first[c]
                } else if i < second_index {
                    value += delta;
                    (value >> 16) as i32
                } else {
                    second[c]
                };
            }
        }
        return table;
    }
    let (begin, end) = (stops[0].0, stops[stops.len() - 1].0);
    let incr = 1.0 / SIZE as f64;
    let mut dpos = 1.5 * incr;
    let mut pos = 1;
    while dpos <= begin {
        table[pos] = table[pos - 1];
        pos += 1;
        dpos += incr;
    }
    let mut stop = 0;
    if dpos < end {
        while dpos > stops[stop + 1].0 {
            stop += 1;
        }
        let scale = |stop: usize| {
            let diff = stops[stop + 1].0 - stops[stop].0;
            if diff == 0.0 { 0.0 } else { 256.0 / diff }
        };
        let mut c = scale(stop);
        let mut t = (dpos - stops[stop].0) * c;
        loop {
            let dist = round(t) as i32;
            let (current, next) = (stops[stop].1, stops[stop + 1].1);
            // `interpolate256`: each term is truncated by `multiplyAlpha256`.
            table[pos] =
                [0, 1, 2].map(|k| ((current[k] * (256 - dist)) >> 8) + ((next[k] * dist) >> 8));
            pos += 1;
            dpos += incr;
            if dpos >= end {
                break;
            }
            t += incr * c;
            let mut skip = 0;
            while dpos > stops[stop + skip + 1].0 {
                skip += 1;
            }
            if skip != 0 {
                stop += skip;
                c = scale(stop);
                t = (dpos - stops[stop].0) * c;
            }
        }
    }
    let last = stops[stops.len() - 1].1;
    table[pos..].fill(last);
    table
}

/// Row `y` (from the top of the gradient rectangle) of a vertical linear
/// gradient from the rectangle's top to `y = span`, as
/// `blend_vertical_gradient_argb` fetches it at the pixel centre
/// (qdrawhelper.cpp:5160-5222, `qt_gradient_pixel_fixed` 3389). The brush is
/// painted under `translate(0.5, 0.5)`, so the centre falls on `y`.
fn vertical_row(table: &[[i32; 3]], y: usize, span: u32) -> Color32 {
    let step = (1.0 / f64::from(span) * 1023.0 * 256.0) as i64;
    let index = (((step * y as i64) + 128) >> 8).clamp(0, 1023) as usize;
    let [r, g, b] = rgb8(table[index]);
    Color32::from_rgb(r, g, b)
}

/// The colour of row `y` of a Fusion tab `height` px high
/// (`CE_TabBarTabShape`, qfusionstyle.cpp:1636-1646): selected, the tab
/// frame colour `lighter(104)` to itself; otherwise `darker(108)` down to 0.85
/// and then `darker(116)`. The gradient runs from `rect.topLeft()` to
/// `rect.bottomLeft()`, `height - 1` rows.
pub fn tab_fill_rows(window: Color32, selected: bool, height: u32) -> impl Fn(usize) -> Color32 {
    let frame = tab_frame_color(window);
    let table = if selected {
        gradient_table(&[(0.0, frame.lighter(104).rgb16()), (1.0, frame.rgb16())])
    } else {
        let flat = frame.darker(108).rgb16();
        gradient_table(&[(0.0, flat), (0.85, flat), (1.0, frame.darker(116).rgb16())])
    };
    move |y| vertical_row(&table, y, height - 1)
}

/// `BYTE_MUL`.
fn byte_mul(x: i32, a: i32) -> i32 {
    let t = x * a;
    (t + (t >> 8) + 0x80) >> 8
}

/// A source colour of alpha `alpha` painted at coverage `cov` (0..=255) over
/// an opaque destination (the solid blend of qdrawhelper.cpp).
pub fn over(dst: [u8; 3], src: [u8; 3], alpha: i32, cov: i32) -> [u8; 3] {
    let a = byte_mul(alpha, cov);
    let mut out = [0; 3];
    for i in 0..3 {
        let premul = byte_mul(byte_mul(i32::from(src[i]), alpha), cov);
        out[i] = (premul + byte_mul(i32::from(dst[i]), 255 - a)) as u8;
    }
    out
}

/// `qGray`.
pub fn gray(c: [u8; 3]) -> i32 {
    (i32::from(c[0]) * 11 + i32::from(c[1]) * 16 + i32::from(c[2]) * 5) / 32
}

/// `QColor::setHsv` with 8 bit components (hue -1 for grey).
fn from_hsv8(hue: i32, sat: i32, val: i32) -> Hsv {
    Hsv {
        hue: if hue < 0 { ACHROMATIC } else { hue % 360 * 100 },
        sat: sat * 257,
        val: val * 257,
    }
}

/// `QColor::hue()`, `saturation()` and `value()`: 8 bit, hue -1 for grey.
fn hsv8(c: Hsv) -> (i32, i32, i32) {
    let hue = if c.hue == ACHROMATIC { -1 } else { c.hue / 100 };
    (hue, div_257(c.sat), div_257(c.val))
}

/// `QColor::toRgb` from `setHsl` with 8 bit components (qcolor.cpp:1379-1391,
/// 2287-2335), 16 bit channels.
fn hsl8_to_rgb16(hue: i32, sat: i32, lightness: i32) -> [i32; 3] {
    if sat == 0 || hue < 0 {
        return [lightness * 257; 3];
    }
    if lightness == 0 {
        return [0; 3];
    }
    let h = (hue % 360 * 100) as f32 / 36000.0;
    let (s, l) = (
        (sat * 257) as f32 / 65535.0,
        (lightness * 257) as f32 / 65535.0,
    );
    let high = if l < 0.5 {
        l * (1.0 + s)
    } else {
        l + s - l * s
    };
    let low = 2.0 * l - high;
    [h + 1.0 / 3.0, h, h - 1.0 / 3.0].map(|t| {
        let t = if t < 0.0 {
            t + 1.0
        } else if t > 1.0 {
            t - 1.0
        } else {
            t
        };
        let v = if t * 6.0 < 1.0 {
            low + (high - low) * t * 6.0
        } else if t * 2.0 < 1.0 {
            high
        } else if t * 3.0 < 2.0 {
            low + (high - low) * (2.0 / 3.0 - t) * 6.0
        } else {
            low
        };
        let v = q_round(v * 65535.0);
        if v == 1 { 0 } else { v }
    })
}

/// `QFusionStyle`'s `highlightedOutline(palette)` (qfusionstyle_p_p.h:80-85):
/// the highlight `darker(125)`, and over a value of 160 its hue and HSV
/// saturation taken as HSL at lightness 160.
pub fn highlighted_outline(highlight: Color32) -> [u8; 3] {
    let dark = Hsv::of(highlight).darker(125);
    let (hue, sat, val) = hsv8(dark);
    if val > 160 {
        rgb8(hsl8_to_rgb16(hue, sat, 160))
    } else {
        dark.rgb8()
    }
}

/// `QFusionStyle`'s `buttonColor(palette)` (qfusionstyle_p_p.h:93-99).
pub fn button_color(button: Color32) -> Hsv {
    let [r, g, b] = [button.r(), button.g(), button.b()];
    let lit = Hsv::of(button).lighter(100 + ((180 - gray([r, g, b])) / 6).max(1));
    let (hue, sat, val) = hsv8(to_hsv(to_rgb16(lit)));
    from_hsv8(hue, (sat as f64 * 0.75) as i32, val)
}

/// The slider's `grooveColor` (qfusionstyle.cpp:2356): the button colour's hue
/// and saturation at 0.9 of its value.
pub fn groove_color(button: Color32) -> Hsv {
    let (hue, sat, val) = hsv8(button_color(button));
    from_hsv8(hue, sat.min(255), ((val as f64 * 0.9) as i32).min(255))
}
