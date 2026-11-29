//! Qt Fusion's `QSlider`: the one painter behind every slider that mirrors a
//! silx `QSlider` (the stack view's frame slider, the alpha slider).
//!
//! Geometry is Fusion's at 9 pt, measured offscreen: `PM_SliderLength` and
//! `PM_SliderThickness` are 15; without ticks the widget is 15 high, with the
//! groove at y=4 (h 7) and the handle at y=0; with `TicksBelow` it is 20 high,
//! the groove at y=3 and the handle at y=-1, and the ticks fill y=15..19.

use egui::{Color32, Pos2, Rect, Response, Sense, Ui, Vec2, Widget, emath::Numeric};

use crate::widget::icons::scaled;
use crate::widget::qt_color::{Hsv, button_color, gradient, gray, groove_color, over};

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

/// Rows 1 to 6 (from the groove top) of the groove's filled part, as
/// `QFusionStyle::drawComplexControl(CC_Slider)` paints them
/// (qfusionstyle.cpp:2338-2418) over the unfilled groove, whose outline is
/// `Window.darker(140)`: the highlight gradient from `highlight` to
/// `.lighter(130)` over rows 2 to 5 (t = (row - 0.5) / 6), `grooveOutline`
/// at half coverage on rows 1, 2, 5 and 6 and the white contrast line
/// (alpha 30) on rows 2 to 5. Half coverage is 127 or 128 as the pen's
/// anti-aliased edge falls (probed: 127 on rows 1 and 5 and the contrast of
/// rows 2 and 4, 128 on rows 2 and 6 and the contrast of rows 3 and 5).
fn fill_rows(window: Color32, highlight: Color32) -> [Color32; 6] {
    let outline = Hsv::of(window).darker(140);
    let highlight_hsv = Hsv::of(highlight);
    let dark_highlight = highlight_hsv.darker(140).rgb8();
    // `grooveOutline`: the outline, unless it is lighter than the darkened
    // highlight (qfusionstyle_p_p.h).
    let groove_outline = if gray(outline.rgb8()) > gray(dark_highlight) {
        dark_highlight
    } else {
        outline.rgb8()
    };
    let (first, second) = (highlight_hsv.rgb16(), highlight_hsv.lighter(130).rgb16());
    let white = [255; 3];
    // Pen coverage per row; 0 where the pen does not reach.
    let outline_cov = [127, 128, 0, 0, 127, 128];
    let contrast_cov = [0, 127, 128, 127, 128, 0];
    std::array::from_fn(|i| {
        let row = i + 1;
        let mut c = match row {
            1 => outline.rgb8(),
            6 => [window.r(), window.g(), window.b()],
            r => gradient(first, second, (r as f64 - 0.5) / 6.0),
        };
        if outline_cov[i] > 0 {
            c = over(c, groove_outline, 255, outline_cov[i]);
        }
        if contrast_cov[i] > 0 {
            c = over(c, white, 30, contrast_cov[i]);
        }
        Color32::from_rgb(c[0], c[1], c[2])
    })
}

/// The three inner rows (2 to 4 from the groove top) of the unfilled groove
/// for a Button colour, as `QFusionStyle::drawComplexControl(CC_Slider)`
/// paints them (qfusionstyle.cpp:2356-2373, qfusionstyle_p_p.h:93-99): a
/// top-down gradient from `grooveColor.darker(110)` to `.lighter(110)` read
/// at row/6, where `grooveColor` keeps the button colour's hue and
/// saturation at 0.9 of its value. Colour maths and the gradient table are
/// `qt_color`'s.
fn groove_rows(button: Color32) -> [Color32; 3] {
    let groove = groove_color(button);
    let (first, second) = (groove.darker(110).rgb16(), groove.lighter(110).rgb16());
    [2.0, 3.0, 4.0].map(|row| {
        let c = gradient(first, second, row / 6.0);
        Color32::from_rgb(c[0], c[1], c[2])
    })
}

/// Handle rows 3 to 12 (the ink rows 2 to 11) across x 2..12: the
/// `qt_fusion_gradient` from `buttonColor.lighter(124)` to `.lighter(102)`
/// over `gradRect` (y 2..12 of the handle, qfusionstyle.cpp:112-146,
/// 2377-2395), read at row 2.5 + i, with the contrast pen (alpha 30) over
/// the first row and the last (coverage 128 and 127).
fn handle_rows(button: Color32) -> [Color32; 10] {
    let button = button_color(button);
    let (first, second) = (button.lighter(124).rgb16(), button.lighter(102).rgb16());
    std::array::from_fn(|i| {
        let row = 3 + i;
        let mut c = gradient(first, second, (row as f64 - 2.5) / 10.0);
        match row {
            3 => c = over(c, [255; 3], 30, 128),
            12 => c = over(c, [255; 3], 30, 127),
            _ => {}
        }
        Color32::from_rgb(c[0], c[1], c[2])
    })
}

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
    for (row, c) in [2.0, 3.0, 4.0].into_iter().zip(groove_rows(button)) {
        unfilled.rect_filled(f.rect(2.0, gy + row, len - 2.0, gy + row + 1.0), 0.0, c);
    }
    // Filled to the handle's centre, the handle covers the rest.
    let centre = handle_x + HANDLE / 2.0;
    let rows = fill_rows(bg, ui.visuals().selection.bg_fill);
    let filled = bar(centre, rows[4]);
    for (row, c) in (1..).zip(rows) {
        let row = row as f32;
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
    for (i, c) in handle_rows(ui.visuals().widgets.inactive.weak_bg_fill)
        .into_iter()
        .enumerate()
    {
        let row = 2.0 + i as f32;
        run(2.0, row, 12.0, row + 1.0, c);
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
        let rows = fill_rows(Color32::from_gray(239), Color32::from_gray(145));
        for c in rows {
            assert!(c.r() == c.g() && c.g() == c.b(), "{c:?} is not grey");
        }
        assert_ne!(
            rows,
            fill_rows(Color32::from_gray(239), Color32::from_rgb(48, 140, 198))
        );
        assert_eq!(rows[3], Color32::from_gray(0xaf));
    }

    /// Rows 1 to 6 of the filled groove read from `QSlider` pixel columns
    /// (Button 239) for the Highlights and Windows below.
    #[test]
    fn the_filled_groove_is_fusions_highlight_gradient_and_outline() {
        let rgb = Color32::from_rgb;
        let blue = rgb(48, 140, 198);
        let grey = Color32::from_gray(145);
        let g = Color32::from_gray;
        for (window, highlight, want) in [
            (
                g(239),
                blue,
                [
                    rgb(103, 136, 156),
                    rgb(55, 133, 182),
                    rgb(67, 163, 224),
                    rgb(69, 169, 232),
                    rgb(59, 143, 195),
                    rgb(136, 169, 190),
                ],
            ),
            (
                g(100),
                blue,
                [
                    g(71),
                    rgb(73, 119, 149),
                    rgb(67, 163, 224),
                    rgb(69, 169, 232),
                    rgb(76, 129, 162),
                    g(86),
                ],
            ),
            (
                g(20),
                blue,
                [
                    g(14),
                    rgb(46, 92, 121),
                    rgb(67, 163, 224),
                    rgb(69, 169, 232),
                    rgb(50, 103, 135),
                    g(17),
                ],
            ),
            (
                g(239),
                grey,
                [g(138), g(137), g(168), g(175), g(148), g(171)],
            ),
            (g(100), grey, [g(71), g(122), g(168), g(175), g(132), g(86)]),
            (g(20), grey, [g(14), g(95), g(168), g(175), g(105), g(17)]),
            (
                rgb(230, 235, 240),
                rgb(200, 30, 60),
                [
                    rgb(153, 94, 107),
                    rgb(183, 40, 66),
                    rgb(225, 49, 80),
                    rgb(233, 51, 83),
                    rgb(196, 43, 71),
                    rgb(187, 128, 142),
                ],
            ),
        ] {
            assert_eq!(
                fill_rows(window, highlight),
                want,
                "{window:?} {highlight:?}"
            );
        }
    }

    /// Measured from Fusion `QSlider`s with Window and Button set apart: the
    /// unfilled inner rows follow Button alone (Window 236 over Button 239 is
    /// silx's mask dock).
    #[test]
    fn the_groove_greys_follow_the_button_and_the_window_apart() {
        let grey = |v: [u8; 3]| v.map(Color32::from_gray);
        assert_eq!(groove_rows(Color32::from_gray(239)), grey([210, 217, 224]));
        assert_eq!(groove_rows(Color32::from_gray(236)), grey([208, 215, 222]));
        assert_eq!(groove_rows(Color32::from_gray(200)), grey([176, 182, 188]));
        assert_eq!(groove_rows(Color32::from_gray(60)), grey([62, 64, 66]));
        // Probed ends and mid points of Button 0..255 in Fusion.
        for (button, rows) in [
            (0, [0, 0, 0]),
            (2, [2, 2, 2]),
            (10, [11, 11, 11]),
            (100, [98, 101, 105]),
            (150, [137, 142, 146]),
            (255, [223, 230, 237]),
        ] {
            assert_eq!(
                groove_rows(Color32::from_gray(button)),
                grey(rows),
                "{button}"
            );
        }
    }

    /// Handle rows 3 to 12 read from `QSlider` pixel columns for each Button.
    #[test]
    fn the_handle_gradient_follows_the_button() {
        let rgb = Color32::from_rgb;
        let col = |rows: [[u8; 3]; 10]| rows.map(|c| rgb(c[0], c[1], c[2]));
        let grey = |v: [u8; 10]| col(v.map(|v| [v; 3]));
        assert_eq!(
            handle_rows(Color32::from_gray(239)),
            grey([255, 254, 253, 252, 251, 250, 249, 248, 247, 247])
        );
        assert_eq!(
            handle_rows(Color32::from_gray(150)),
            grey([197, 190, 186, 183, 179, 176, 172, 169, 165, 167])
        );
        assert_eq!(
            handle_rows(Color32::from_gray(60)),
            grey([98, 87, 85, 84, 82, 81, 79, 77, 76, 85])
        );
        assert_eq!(handle_rows(Color32::from_gray(255)), grey([255; 10]));
        // Coloured Buttons keep their hue through the gradient.
        assert_eq!(
            handle_rows(Color32::from_rgb(200, 100, 50)),
            col([
                [253, 173, 134],
                [250, 165, 123],
                [247, 162, 120],
                [244, 159, 117],
                [240, 156, 114],
                [237, 153, 111],
                [234, 150, 108],
                [231, 147, 105],
                [227, 144, 102],
                [226, 148, 108]
            ])
        );
    }

    /// A coloured Button keeps its hue and saturation in the groove, read
    /// from `QSlider` pixel columns.
    #[test]
    fn the_groove_follows_the_buttons_hue() {
        let rgb = Color32::from_rgb;
        for (button, rows) in [
            (
                (200, 100, 50),
                [rgb(191, 119, 84), rgb(197, 123, 86), rgb(203, 127, 89)],
            ),
            (
                (30, 200, 90),
                [rgb(70, 191, 112), rgb(72, 197, 116), rgb(74, 203, 119)],
            ),
            (
                (80, 57, 190),
                [rgb(107, 90, 191), rgb(111, 93, 197), rgb(114, 96, 203)],
            ),
        ] {
            assert_eq!(
                groove_rows(rgb(button.0, button.1, button.2)),
                rows,
                "{button:?}"
            );
        }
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
