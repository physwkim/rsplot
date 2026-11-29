//! Qt Fusion's `QSlider`: the one painter behind every slider that mirrors a
//! silx `QSlider` (the stack view's frame slider, the alpha slider).
//!
//! Geometry is Fusion's at 9 pt, measured offscreen: `PM_SliderLength` and
//! `PM_SliderThickness` are 15; without ticks the widget is 15 high, with the
//! groove at y=4 (h 7) and the handle at y=0; with `TicksBelow` it is 20 high,
//! the groove at y=3 and the handle at y=-1, and the ticks fill y=15..19.

use egui::{Color32, Pos2, Rect, Response, Sense, Ui, Vec2, Widget, emath::Numeric};

use crate::widget::icons::scaled;

/// `PM_SliderLength` = `PM_SliderThickness`: the handle is 15x15.
pub(crate) const HANDLE: f32 = 15.0;
/// `QSlider::sizeHint` length along the track.
pub(crate) const HINT_LENGTH: f32 = 84.0;
const TICK_TOP: f32 = 15.0;
const TICK_LENGTH: f32 = 4.0;

/// Where the groove and the handle sit across the slider, and its thickness.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Cross {
    pub thickness: f32,
    pub groove_y: f32,
    pub handle_y: f32,
}

/// The cross-axis layout of a slider without or with `TicksBelow`.
pub(crate) fn cross(ticks_below: bool) -> Cross {
    if ticks_below {
        Cross {
            thickness: 20.0,
            groove_y: 3.0,
            handle_y: -1.0,
        }
    } else {
        Cross {
            thickness: 15.0,
            groove_y: 4.0,
            handle_y: 0.0,
        }
    }
}

/// `sliderPositionFromValue`: the handle's offset along a track `len` long,
/// the fraction of the travel rounded half up.
pub(crate) fn handle_offset(frac: f64, len: f32) -> f32 {
    let travel = f64::from((len - HANDLE).max(0.0));
    (frac.clamp(0.0, 1.0) * travel + 0.5).floor() as f32
}

/// The offsets of the tick marks, `tick_interval` apart in value units, each
/// at the handle's centre for that value.
pub(crate) fn tick_offsets(len: f32, span: f64, tick_interval: f64) -> Vec<f32> {
    if !(tick_interval > 0.0 && span > 0.0) {
        return Vec::new();
    }
    let count = (span / tick_interval + 1e-9).floor() as usize;
    (0..=count)
        .map(|i| handle_offset(i as f64 * tick_interval / span, len) + (HANDLE / 2.0).floor())
        .collect()
}

/// A Fusion `QSlider` over `range`: a 7 px groove filled with the highlight up
/// to the handle, and a round white 15x15 handle. Add it with
/// [`Ui::add`]; the response reports `changed()` when the user moves it, and
/// a disabled `Ui` draws it faded and ignores input.
pub struct FusionSlider<'a, N: Numeric> {
    value: &'a mut N,
    range: std::ops::RangeInclusive<N>,
    step: Option<f64>,
    tick_interval: Option<f64>,
    vertical: bool,
    length: Option<f32>,
    name: Option<&'a str>,
}

impl<'a, N: Numeric> FusionSlider<'a, N> {
    /// A horizontal slider of `value` over `range`, without ticks.
    pub fn new(value: &'a mut N, range: std::ops::RangeInclusive<N>) -> Self {
        Self {
            value,
            range,
            step: None,
            tick_interval: None,
            vertical: false,
            length: None,
            name: None,
        }
    }

    /// Snap the value to multiples of `step` from the range start (`QSlider`'s
    /// `singleStep`, which also moves it per arrow key). Integer values
    /// default to 1.
    pub fn step(mut self, step: f64) -> Self {
        self.step = Some(step);
        self
    }

    /// `QSlider::TicksBelow` with a mark every `interval` in value units
    /// (`tickInterval`, or the page step when it is 0).
    pub fn ticks_below(mut self, interval: f64) -> Self {
        self.tick_interval = Some(interval);
        self
    }

    /// A vertical slider: the minimum at the bottom, ticks to the right.
    pub fn vertical(mut self) -> Self {
        self.vertical = true;
        self
    }

    /// The length along the track (default: `QSlider::sizeHint`'s 84).
    pub fn length(mut self, length: f32) -> Self {
        self.length = Some(length);
        self
    }

    /// The accessible name.
    pub fn name(mut self, name: &'a str) -> Self {
        self.name = Some(name);
        self
    }

    fn bounds(&self) -> (f64, f64) {
        (self.range.start().to_f64(), self.range.end().to_f64())
    }

    /// The value `pos` along the track picks, snapped to the step.
    fn value_at(&self, pos: f32, len: f32) -> f64 {
        let (lo, hi) = self.bounds();
        let travel = (len - HANDLE).max(1.0);
        let t = f64::from(((pos - HANDLE / 2.0) / travel).clamp(0.0, 1.0));
        self.snap(lo + t * (hi - lo))
    }

    fn step_size(&self) -> f64 {
        let (lo, hi) = self.bounds();
        self.step
            .unwrap_or(if N::INTEGRAL { 1.0 } else { (hi - lo) / 100.0 })
    }

    fn snap(&self, v: f64) -> f64 {
        let (lo, hi) = self.bounds();
        let step = self.step_size();
        let v = if step > 0.0 {
            lo + ((v - lo) / step).round() * step
        } else {
            v
        };
        v.clamp(lo, hi)
    }
}

/// Local slider coordinates (along the track `x`, across it `y`) on screen.
struct Frame {
    rect: Rect,
    vertical: bool,
}

impl Frame {
    fn rect(&self, x0: f32, y0: f32, x1: f32, y1: f32) -> Rect {
        let o = self.rect.min;
        if self.vertical {
            let len = self.rect.height();
            Rect::from_min_max(
                Pos2::new(o.x + y0, o.y + len - x1),
                Pos2::new(o.x + y1, o.y + len - x0),
            )
        } else {
            Rect::from_min_max(Pos2::new(o.x + x0, o.y + y0), Pos2::new(o.x + x1, o.y + y1))
        }
    }
}

impl<N: Numeric> Widget for FusionSlider<'_, N> {
    fn ui(self, ui: &mut Ui) -> Response {
        let len = self.length.unwrap_or(HINT_LENGTH);
        let cross = cross(self.tick_interval.is_some());
        let size = if self.vertical {
            Vec2::new(cross.thickness, len)
        } else {
            Vec2::new(len, cross.thickness)
        };
        let (rect, mut response) = ui.allocate_exact_size(size, Sense::click_and_drag());
        let (lo, hi) = self.bounds();
        let before = self.value.to_f64();
        let mut now = before;
        if let Some(p) = response.interact_pointer_pos() {
            let pos = if self.vertical {
                rect.bottom() - p.y
            } else {
                p.x - rect.left()
            };
            now = self.value_at(pos, len);
        }
        if response.has_focus() {
            let (down, up) = ui.input(|i| {
                (
                    i.key_pressed(egui::Key::ArrowLeft) || i.key_pressed(egui::Key::ArrowDown),
                    i.key_pressed(egui::Key::ArrowRight) || i.key_pressed(egui::Key::ArrowUp),
                )
            });
            let step = self.step_size();
            if down {
                now = self.snap(now - step);
            }
            if up {
                now = self.snap(now + step);
            }
        }
        if now != before {
            *self.value = N::from_f64(now);
            response.mark_changed();
        }
        let shown = self.value.to_f64();
        let enabled = ui.is_enabled();
        response.widget_info(|| egui::WidgetInfo::slider(enabled, shown, self.name.unwrap_or("")));
        if ui.is_rect_visible(rect) {
            let frac = if hi > lo {
                (shown - lo) / (hi - lo)
            } else {
                0.0
            };
            let ticks = self
                .tick_interval
                .map(|i| tick_offsets(len, hi - lo, i))
                .unwrap_or_default();
            paint(
                ui,
                &Frame {
                    rect,
                    vertical: self.vertical,
                },
                len,
                cross,
                frac,
                &ticks,
            );
        }
        response
    }
}

/// The groove's filled part: its outline and the rows (offset from the groove
/// top) painted inside it. Measured from `QSlider` in Fusion, enabled and
/// disabled, over Window and Button greys: the disabled highlight is a pure
/// grey, rows 2 to 4 and the outline are fixed, and rows 1 and 6 blend with
/// the Window colour (0.36 and 0.5 of its offset from 239).
fn fill_colors(enabled: bool, window: Color32) -> (Color32, [(f32, Color32); 5]) {
    let rgb = Color32::from_rgb;
    let w = i32::from(window.r()) - 239;
    let blend = |base: [u8; 3], num: i32| {
        let shift = ((w * num) as f32 / 100.0 + 0.5).floor() as i32;
        let c = |v: u8| (i32::from(v) + shift).clamp(0, 255) as u8;
        rgb(c(base[0]), c(base[1]), c(base[2]))
    };
    if enabled {
        (
            rgb(59, 143, 195),
            [
                (1.0, blend([103, 136, 156], 36)),
                (2.0, rgb(55, 133, 182)),
                (3.0, rgb(67, 163, 224)),
                (4.0, rgb(69, 169, 232)),
                (6.0, blend([136, 169, 190], 50)),
            ],
        )
    } else {
        (
            rgb(148, 148, 148),
            [
                (1.0, blend([138; 3], 36)),
                (2.0, rgb(137, 137, 137)),
                (3.0, rgb(168, 168, 168)),
                (4.0, rgb(175, 175, 175)),
                (6.0, blend([171; 3], 50)),
            ],
        )
    }
}

/// The three inner rows of the unfilled groove for a Button grey, measured
/// from `QSlider` in Fusion for Button 0 to 255 (Fusion's `buttonColor`
/// lightens and desaturates it first, so no single factor fits).
fn groove_rows(button: Color32) -> [u8; 3] {
    GROOVE_ROWS[usize::from(button.r())]
}

const GROOVE_ROWS: [[u8; 3]; 256] = [
    [0, 0, 0],
    [0, 0, 0],
    [2, 2, 2],
    [3, 3, 3],
    [4, 4, 4],
    [5, 5, 5],
    [7, 7, 7],
    [8, 8, 8],
    [9, 9, 9],
    [10, 10, 10],
    [11, 11, 11],
    [12, 12, 12],
    [13, 13, 13],
    [15, 15, 16],
    [16, 16, 17],
    [17, 17, 18],
    [18, 18, 19],
    [18, 19, 20],
    [19, 20, 21],
    [20, 21, 22],
    [21, 22, 23],
    [22, 23, 24],
    [24, 25, 26],
    [25, 26, 27],
    [26, 27, 28],
    [26, 27, 28],
    [27, 28, 29],
    [29, 30, 31],
    [30, 31, 32],
    [31, 32, 33],
    [32, 33, 34],
    [33, 34, 35],
    [35, 36, 37],
    [35, 36, 37],
    [36, 37, 38],
    [37, 38, 39],
    [39, 40, 41],
    [40, 41, 42],
    [41, 42, 44],
    [42, 43, 45],
    [43, 44, 46],
    [44, 45, 47],
    [45, 46, 48],
    [45, 46, 48],
    [47, 48, 50],
    [48, 49, 51],
    [49, 50, 52],
    [50, 51, 53],
    [52, 53, 55],
    [52, 53, 55],
    [53, 54, 56],
    [53, 55, 57],
    [54, 56, 58],
    [55, 57, 59],
    [56, 58, 60],
    [57, 59, 61],
    [58, 60, 62],
    [59, 61, 63],
    [61, 63, 65],
    [61, 63, 65],
    [62, 64, 66],
    [63, 65, 67],
    [64, 66, 68],
    [65, 67, 69],
    [66, 68, 70],
    [67, 69, 72],
    [69, 71, 74],
    [69, 71, 74],
    [70, 72, 75],
    [70, 72, 75],
    [72, 74, 77],
    [73, 75, 78],
    [74, 76, 79],
    [74, 76, 79],
    [76, 78, 81],
    [77, 79, 82],
    [78, 80, 83],
    [79, 81, 84],
    [79, 81, 84],
    [80, 82, 85],
    [81, 83, 86],
    [82, 84, 87],
    [83, 85, 88],
    [84, 86, 89],
    [85, 87, 90],
    [86, 88, 91],
    [87, 89, 92],
    [88, 90, 93],
    [88, 90, 93],
    [89, 91, 94],
    [89, 92, 95],
    [90, 93, 96],
    [91, 94, 97],
    [92, 95, 98],
    [93, 96, 99],
    [94, 97, 101],
    [95, 98, 102],
    [96, 99, 103],
    [96, 99, 103],
    [97, 100, 104],
    [98, 101, 105],
    [99, 102, 106],
    [100, 103, 107],
    [100, 103, 107],
    [101, 104, 108],
    [103, 106, 110],
    [104, 107, 111],
    [105, 108, 112],
    [105, 108, 112],
    [105, 108, 112],
    [106, 110, 113],
    [107, 111, 114],
    [108, 112, 115],
    [109, 113, 116],
    [111, 115, 118],
    [110, 114, 117],
    [112, 116, 119],
    [113, 117, 120],
    [114, 118, 121],
    [114, 118, 121],
    [115, 119, 122],
    [115, 119, 122],
    [116, 120, 123],
    [117, 121, 124],
    [118, 122, 125],
    [119, 123, 126],
    [120, 124, 127],
    [120, 124, 127],
    [121, 125, 129],
    [122, 126, 130],
    [123, 127, 131],
    [123, 127, 131],
    [125, 129, 133],
    [124, 128, 132],
    [125, 129, 133],
    [125, 130, 134],
    [127, 132, 136],
    [128, 133, 137],
    [129, 134, 138],
    [128, 133, 137],
    [129, 134, 138],
    [130, 135, 139],
    [131, 136, 140],
    [132, 137, 141],
    [133, 138, 142],
    [132, 137, 141],
    [133, 138, 142],
    [134, 139, 143],
    [135, 140, 144],
    [136, 141, 145],
    [137, 142, 146],
    [137, 142, 146],
    [138, 143, 147],
    [139, 144, 148],
    [140, 145, 149],
    [140, 145, 149],
    [141, 146, 150],
    [141, 146, 150],
    [142, 147, 151],
    [143, 148, 152],
    [144, 149, 153],
    [145, 150, 154],
    [146, 151, 155],
    [145, 150, 154],
    [146, 151, 155],
    [147, 152, 156],
    [148, 153, 158],
    [149, 154, 159],
    [149, 154, 159],
    [149, 154, 159],
    [150, 155, 160],
    [151, 156, 161],
    [152, 157, 162],
    [153, 158, 163],
    [154, 159, 164],
    [155, 160, 165],
    [156, 161, 166],
    [157, 162, 167],
    [158, 163, 168],
    [158, 163, 168],
    [159, 164, 169],
    [160, 165, 170],
    [160, 166, 171],
    [161, 167, 172],
    [162, 168, 173],
    [163, 169, 174],
    [164, 170, 175],
    [165, 171, 176],
    [166, 172, 177],
    [166, 172, 177],
    [167, 173, 178],
    [168, 174, 179],
    [169, 175, 180],
    [170, 176, 181],
    [171, 177, 182],
    [172, 178, 183],
    [173, 179, 184],
    [174, 180, 186],
    [175, 181, 187],
    [175, 181, 187],
    [176, 182, 188],
    [177, 183, 189],
    [178, 184, 190],
    [179, 185, 191],
    [180, 186, 192],
    [181, 187, 193],
    [182, 188, 194],
    [183, 189, 195],
    [184, 190, 196],
    [184, 190, 196],
    [185, 191, 197],
    [186, 192, 198],
    [187, 193, 199],
    [188, 194, 200],
    [189, 195, 201],
    [190, 196, 202],
    [191, 197, 203],
    [192, 198, 204],
    [193, 199, 205],
    [193, 199, 205],
    [194, 200, 206],
    [195, 201, 207],
    [196, 202, 208],
    [196, 203, 209],
    [197, 204, 210],
    [198, 205, 211],
    [199, 206, 212],
    [200, 207, 213],
    [201, 208, 215],
    [201, 208, 215],
    [202, 209, 216],
    [203, 210, 217],
    [204, 211, 218],
    [205, 212, 219],
    [206, 213, 220],
    [207, 214, 221],
    [208, 215, 222],
    [209, 216, 223],
    [210, 217, 224],
    [210, 217, 224],
    [211, 218, 225],
    [212, 219, 226],
    [213, 220, 227],
    [214, 221, 228],
    [215, 222, 229],
    [216, 223, 230],
    [217, 224, 231],
    [218, 225, 232],
    [219, 226, 233],
    [219, 226, 233],
    [220, 227, 234],
    [222, 229, 236],
    [223, 230, 237],
    [223, 230, 237],
    [223, 230, 237],
    [223, 230, 237],
];

/// The groove, ticks and handle, with greys scaled from the panel colour
/// (Fusion's `darker`/`lighter` of the window colour; values are for 239).
fn paint(ui: &Ui, f: &Frame, len: f32, cross: Cross, frac: f64, ticks: &[f32]) {
    let bg = ui.visuals().panel_fill;
    let g = |v: u32| scaled(bg, v, 239);
    let painter = ui.painter();
    let fill = |x0: f32, y0: f32, x1: f32, y1: f32, color: Color32| {
        painter.rect_filled(f.rect(x0, y0, x1, y1), 0.0, color);
    };
    let handle_x = handle_offset(frac, len);
    let gy = cross.groove_y;

    // The groove: an outlined rounded bar, 5 rows from gy+1.
    let bar = |clip_right: f32, outline: Color32| {
        let painter = painter.with_clip_rect(f.rect(0.0, 0.0, clip_right, cross.thickness));
        painter.rect_filled(f.rect(1.0, gy + 1.0, len - 1.0, gy + 6.0), 2.0, outline);
        painter
    };
    let unfilled = bar(len, g(171));
    let button = ui.visuals().widgets.inactive.weak_bg_fill;
    for (row, v) in [2.0, 3.0, 4.0].into_iter().zip(groove_rows(button)) {
        unfilled.rect_filled(
            f.rect(2.0, gy + row, len - 2.0, gy + row + 1.0),
            0.0,
            Color32::from_gray(v),
        );
    }
    // Filled to the handle's centre, the handle covers the rest.
    let centre = handle_x + HANDLE / 2.0;
    let (outline, rows) = fill_colors(ui.is_enabled(), bg);
    let filled = bar(centre, outline);
    for (row, c) in rows {
        filled.rect_filled(f.rect(2.0, gy + row, len - 2.0, gy + row + 1.0), 0.0, c);
    }

    for x in ticks {
        fill(*x, TICK_TOP, *x + 1.0, TICK_TOP + TICK_LENGTH, g(171));
    }

    // The handle: a 14x14 ink at (+1, +1) of its 15x15 box, a translucent
    // outer ring, an opaque inner ring and a white gradient.
    let (hx, hy) = (handle_x + 1.0, cross.handle_y + 1.0);
    let px = |u: f32, v: f32, c: Color32| fill(hx + u, hy + v, hx + u + 1.0, hy + v + 1.0, c);
    let run = |u0: f32, v0: f32, u1: f32, v1: f32, c: Color32| {
        fill(hx + u0, hy + v0, hx + u1, hy + v1, c);
    };
    let edge = Color32::from_rgba_unmultiplied(g(147).r(), g(147).g(), g(147).b(), 147);
    let faint = Color32::from_rgba_unmultiplied(g(147).r(), g(147).g(), g(147).b(), 51);
    run(0.0, 3.0, 1.0, 11.0, edge);
    run(13.0, 3.0, 14.0, 11.0, edge);
    for u in [0.0, 13.0] {
        px(u, 2.0, faint);
        px(u, 11.0, faint);
    }
    run(3.0, 0.0, 11.0, 1.0, g(205));
    run(3.0, 13.0, 11.0, 14.0, g(201));
    px(2.0, 0.0, g(219));
    px(11.0, 0.0, g(219));
    px(2.0, 13.0, g(218));
    px(11.0, 13.0, g(218));
    run(3.0, 1.0, 11.0, 2.0, g(215));
    run(3.0, 12.0, 11.0, 13.0, g(207));
    run(1.0, 3.0, 2.0, 11.0, g(214));
    run(12.0, 3.0, 13.0, 11.0, g(210));
    for (u, v) in [
        (2.0, 1.0),
        (1.0, 2.0),
        (11.0, 1.0),
        (12.0, 2.0),
        (2.0, 12.0),
        (1.0, 11.0),
        (11.0, 12.0),
        (12.0, 11.0),
    ] {
        px(u, v, g(195));
    }
    for (u, v) in [(1.0, 1.0), (12.0, 1.0), (1.0, 12.0), (12.0, 12.0)] {
        px(u, v, g(200));
    }
    for (i, v) in [255, 254, 253, 252, 251, 250, 249, 248, 248, 247]
        .into_iter()
        .enumerate()
    {
        let row = 2.0 + i as f32;
        run(2.0, row, 12.0, row + 1.0, Color32::from_gray(v));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Measured: the widget is 15 high without ticks (groove y=4, handle y=0)
    /// and 20 with `TicksBelow` (groove y=3, handle y=-1).
    #[test]
    fn the_cross_layout_is_fusions() {
        assert_eq!(
            cross(false),
            Cross {
                thickness: 15.0,
                groove_y: 4.0,
                handle_y: 0.0
            }
        );
        assert_eq!(
            cross(true),
            Cross {
                thickness: 20.0,
                groove_y: 3.0,
                handle_y: -1.0
            }
        );
    }

    /// Measured at 98/100 in 84 px and at 0/100 and 50/100 in 150 px: 68, 0, 68
    /// (a .5 offset rounds up).
    #[test]
    fn the_handle_offset_is_the_rounded_fraction_of_the_travel() {
        assert_eq!(handle_offset(0.98, 84.0), 68.0);
        assert_eq!(handle_offset(0.0, 150.0), 0.0);
        assert_eq!(handle_offset(0.5, 150.0), 68.0);
        assert_eq!(handle_offset(1.0, 150.0), 135.0);
    }

    /// Measured from a disabled Fusion `QSlider` (84 and 150 px, values 0, 50
    /// and 98): no blue left of the handle, the fill rows are greys.
    #[test]
    fn a_disabled_slider_fills_with_grey_not_the_highlight() {
        let (outline, rows) = fill_colors(false, Color32::from_gray(239));
        for c in std::iter::once(outline).chain(rows.map(|(_, c)| c)) {
            assert!(c.r() == c.g() && c.g() == c.b(), "{c:?} is not grey");
        }
        assert_ne!(
            fill_colors(false, Color32::from_gray(239)),
            fill_colors(true, Color32::from_gray(239))
        );
        assert_eq!(rows[3].1, Color32::from_gray(0xaf));
    }

    /// Measured from Fusion `QSlider`s with Window and Button set apart: the
    /// unfilled inner rows follow Button alone, and the filled rows' blend
    /// follows Window alone (Window 236 over Button 239 is silx's mask dock).
    #[test]
    fn the_groove_greys_follow_the_button_and_the_window_apart() {
        assert_eq!(groove_rows(Color32::from_gray(239)), [210, 217, 224]);
        assert_eq!(groove_rows(Color32::from_gray(236)), [208, 215, 222]);
        assert_eq!(groove_rows(Color32::from_gray(200)), [176, 182, 188]);
        assert_eq!(groove_rows(Color32::from_gray(60)), [62, 64, 66]);
        let at = |en, w: u8, i: usize| fill_colors(en, Color32::from_gray(w)).1[i].1;
        assert_eq!(at(true, 236, 0), Color32::from_rgb(102, 135, 155));
        assert_eq!(at(true, 236, 4), Color32::from_rgb(135, 168, 189));
        assert_eq!(at(true, 200, 0), Color32::from_rgb(89, 122, 142));
        assert_eq!(at(true, 200, 4), Color32::from_rgb(117, 150, 171));
        assert_eq!(at(false, 236, 0), Color32::from_gray(137));
        assert_eq!(at(false, 250, 4), Color32::from_gray(177));
    }

    /// Measured ticks of a 0..100 slider with the default interval (the page
    /// step, 10) in 150 px: 11 marks at 7, 21, 34, 48, 61, 75, 88, 102, 115,
    /// 129 and 142, each at the handle's centre.
    #[test]
    fn ticks_sit_at_the_handle_centre_for_each_interval() {
        assert_eq!(
            tick_offsets(150.0, 100.0, 10.0),
            [
                7.0, 21.0, 34.0, 48.0, 61.0, 75.0, 88.0, 102.0, 115.0, 129.0, 142.0
            ]
        );
        assert_eq!(tick_offsets(150.0, 100.0, 0.0).len(), 0);
    }

    /// The value under the pointer is the handle's centre, snapped to the step
    /// from the range start and clamped to the range.
    #[test]
    fn the_pointer_picks_the_value_under_the_handle_centre() {
        let mut v = 0.0_f64;
        let plain = FusionSlider::new(&mut v, 0.0..=100.0);
        assert_eq!(plain.value_at(7.5, 150.0), 0.0);
        assert_eq!(plain.value_at(142.5, 150.0), 100.0);
        assert_eq!(plain.value_at(300.0, 150.0), 100.0);
        let mut v = 0.0_f64;
        let stepped = FusionSlider::new(&mut v, 3.0..=103.0).step(5.0);
        assert_eq!(stepped.value_at(75.0, 150.0), 53.0);
        let mut n = 0_u8;
        let integral = FusionSlider::new(&mut n, 0..=255);
        assert_eq!(integral.value_at(75.0, 150.0), 128.0);
    }
}
