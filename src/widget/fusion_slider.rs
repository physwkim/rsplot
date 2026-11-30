//! Qt Fusion's `QSlider`: the one painter behind every slider that mirrors a
//! silx `QSlider` (the stack view's frame slider, the alpha slider).
//!
//! Geometry is Fusion's at 9 pt, measured offscreen: `PM_SliderLength` and
//! `PM_SliderThickness` are 15; without ticks the widget is 15 high, with the
//! groove at y=4 (h 7) and the handle at y=0; with `TicksBelow` it is 20 high,
//! the groove at y=3 and the handle at y=-1, and the ticks fill y=15..19.

use std::collections::HashMap;

use egui::{Color32, Pos2, Rect, Response, Sense, Ui, Vec2, Widget, emath::Numeric};

use crate::widget::palette::QtPalette;
use crate::widget::qt_color::{
    Hsv, button_color, gradient, gray, groove_color, highlighted_outline, over,
};

/// `PM_SliderLength` = `PM_SliderThickness`: the handle is 15x15.
pub(crate) const HANDLE: f32 = 15.0;
/// The groove's thickness (qfusionstyle.cpp:2880).
const GROOVE: f32 = 7.0;
/// `QSlider::sizeHint` length along the track.
pub(crate) const HINT_LENGTH: f32 = 84.0;
/// `PM_SliderTickmarkOffset` (qfusionstyle.cpp:2539).
const TICK_OFFSET: usize = 4;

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
/// at the handle's centre for that value, with whether it is the minimum or
/// the maximum.
pub(crate) fn tick_offsets(len: f32, span: f64, tick_interval: f64) -> Vec<(f32, bool)> {
    if !(tick_interval > 0.0 && span > 0.0) {
        return Vec::new();
    }
    let count = (span / tick_interval + 1e-9).floor() as usize;
    (0..=count)
        .map(|i| {
            let frac = i as f64 * tick_interval / span;
            (
                handle_offset(frac, len) + (HANDLE / 2.0).floor(),
                i == 0 || frac >= 1.0,
            )
        })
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
    tracking: bool,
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
            tracking: true,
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

    /// `QAbstractSlider::setTracking` (default `true`). Without it a dragged
    /// handle moves alone and the value changes on release; a groove page, the
    /// middle button's jump, a key and the wheel still change it at once.
    pub fn tracking(mut self, tracking: bool) -> Self {
        self.tracking = tracking;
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

    /// `pixelPosToRangeValue` (qslider.cpp:66-86): the value of a handle
    /// starting at `start` along the track, snapped to the step.
    fn value_at(&self, start: f32, len: f32) -> f64 {
        let (lo, hi) = self.bounds();
        let travel = (len - HANDLE).max(1.0);
        let t = f64::from((start / travel).clamp(0.0, 1.0));
        self.snap(lo + t * (hi - lo))
    }

    fn fraction(&self, value: f64) -> f64 {
        let (lo, hi) = self.bounds();
        if hi > lo {
            (value - lo) / (hi - lo)
        } else {
            0.0
        }
    }

    /// Where the handle's centre pixel is from its start along the track
    /// (`sr.center() - sr.topLeft()`; a vertical track runs upwards).
    fn centre(&self) -> f32 {
        let half = (HANDLE / 2.0).floor();
        if self.vertical { HANDLE - half } else { half }
    }

    /// `QSlider::mousePressEvent` (qslider.cpp:325-370) with Fusion's buttons:
    /// the middle one sets the position (`SH_Slider_AbsoluteSetButtons`), the
    /// left one holds the handle or pages along the groove
    /// (`SH_Slider_PageSetButtons`, qcommonstyle.cpp:5049-5054). Returns the
    /// value after the press.
    fn press(&self, ui: &Ui, origin: Pos2, frame: &Frame, len: f32, cross: Cross) -> (Press, f64) {
        let before = self.value.to_f64();
        let pressed = |button| {
            ui.input(|i| i.pointer.button_down(button) || i.pointer.button_released(button))
        };
        if pressed(egui::PointerButton::Middle) {
            let held = Press::Handle {
                offset: self.centre(),
                at: None,
            };
            return (held, before);
        }
        if !pressed(egui::PointerButton::Primary) {
            return (Press::Ignored, before);
        }
        let (along, across) = frame.local(origin);
        let grab = along - handle_offset(self.fraction(before), len);
        if (0.0..HANDLE).contains(&grab)
            && (cross.handle_y..cross.handle_y + HANDLE).contains(&across)
        {
            let held = Press::Handle {
                offset: grab,
                at: Some(along),
            };
            return (held, before);
        }
        let target = self.value_at(along - self.centre(), len);
        if !(cross.groove_y..cross.groove_y + GROOVE).contains(&across) || target == before {
            return (Press::Ignored, before);
        }
        let page = (target - before).signum() * PAGE_STEPS * self.step_size();
        let held = Press::Groove {
            target,
            page,
            due: Some(ui.input(|i| i.time) + REPEAT_AFTER),
        };
        (held, self.snap(before + page))
    }

    /// `QAbstractSliderPrivate::scrollByDelta` (qabstractslider.cpp:661-722):
    /// the value after `notches` of the wheel, a whole page of them with Ctrl
    /// or Shift.
    fn scroll(&self, value: f64, notches: f64, by_page: bool, wheel: &mut Wheel) -> f64 {
        let (lo, hi) = self.bounds();
        let steps = if by_page {
            wheel.rest = 0.0;
            (notches * PAGE_STEPS).trunc()
        } else {
            if notches * wheel.rest < 0.0 {
                wheel.rest = 0.0;
            }
            wheel.rest += WHEEL_LINES * notches;
            let whole = wheel.rest.trunc();
            wheel.rest -= whole;
            whole
        }
        .clamp(-PAGE_STEPS, PAGE_STEPS);
        if steps == 0.0 {
            wheel.taken = (wheel.rest > 0.0 && value < hi) || (wheel.rest < 0.0 && value > lo);
            if !wheel.taken {
                wheel.rest = 0.0;
            }
            return value;
        }
        let next = self.snap(value + steps * self.step_size());
        wheel.taken = next != value;
        if !wheel.taken {
            wheel.rest = 0.0;
        }
        next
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

/// `Qt::WA_KeyboardFocusChange` of each window (viewport): whether its last
/// focus change came from the keyboard. Tab and Backtab set it and every other
/// focus change clears it (qapplication.cpp:1527-1533).
// egui has no shortcut that focuses a widget (`ShortcutFocusReason`).
#[derive(Default)]
struct KeyboardFocusChange {
    windows: HashMap<egui::ViewportId, WindowFocus>,
}

#[derive(Default)]
struct WindowFocus {
    focused: Option<egui::Id>,
    tab_pass: Option<u64>,
    from_keyboard: bool,
}

impl KeyboardFocusChange {
    /// Bring the current window up to date and return its flag. Safe to call any
    /// number of times in a pass.
    fn observe(&mut self, ctx: &egui::Context) -> bool {
        let pass = ctx.cumulative_pass_nr();
        let tab = ctx.input(|i| i.key_pressed(egui::Key::Tab));
        let focused = ctx.memory(|m| m.focused());
        let window = self.windows.entry(ctx.viewport_id()).or_default();
        if tab {
            window.tab_pass = Some(pass);
        }
        // egui hands Shift+Tab's focus over one pass after the key.
        let tabbed = window.tab_pass.is_some_and(|at| pass <= at + 1);
        if focused.is_some() {
            if tabbed {
                window.from_keyboard = true;
            } else if focused != window.focused {
                window.from_keyboard = false;
            }
        }
        window.focused = focused;
        window.from_keyboard
    }
}

impl egui::Plugin for KeyboardFocusChange {
    fn debug_name(&self) -> &'static str {
        "fusion keyboard focus"
    }

    fn on_end_pass(&mut self, ui: &mut Ui) {
        self.observe(ui.ctx());
    }
}

/// Whether Fusion outlines `response`: `State_HasFocus` with
/// `State_KeyboardFocusChange` (qfusionstyle.cpp:2349-2350).
fn keyboard_focus(ui: &Ui, response: &Response) -> bool {
    let windows = ui.ctx().plugin_or_default::<KeyboardFocusChange>();
    let from_keyboard = windows.lock().observe(ui.ctx());
    from_keyboard && response.has_focus()
}

/// The mouse press a slider is following (`pressedControl`).
#[derive(Clone, Copy)]
enum Press {
    /// The handle is held: the pointer's offset from the handle's start, and
    /// where along the track it was last applied.
    Handle { offset: f32, at: Option<f32> },
    /// The groove is held: it pages by `page` toward `target`, next when the
    /// clock reaches `due`.
    Groove {
        target: f64,
        page: f64,
        due: Option<f64>,
    },
    /// A press `QSlider` ignores.
    Ignored,
}

/// The wheel's state over a slider: the fraction of a step not yet moved
/// (`offset_accumulated`) and whether the slider took the last event.
#[derive(Clone, Copy, Default)]
struct Wheel {
    rest: f64,
    taken: bool,
}

/// `QApplication::wheelScrollLines`.
const WHEEL_LINES: f64 = 3.0;

/// `setRepeatAction`'s threshold and repeat times in seconds
/// (qabstractslider.h:101).
const REPEAT_AFTER: f64 = 0.5;
const REPEAT_EVERY: f64 = 0.05;

/// Local slider coordinates (along the track `x`, across it `y`) on screen.
struct Frame {
    rect: Rect,
    vertical: bool,
}

impl Frame {
    /// The screen point `p` along and across the track.
    fn local(&self, p: Pos2) -> (f32, f32) {
        if self.vertical {
            (self.rect.bottom() - p.y, p.x - self.rect.left())
        } else {
            (p.x - self.rect.left(), p.y - self.rect.top())
        }
    }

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

/// `QAbstractSlider`'s default `pageStep` in single steps
/// (qabstractslider.cpp:180).
const PAGE_STEPS: f64 = 10.0;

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
        // `sliderPosition`: apart from the value only while an untracked
        // handle is dragged.
        let position_id = response.id.with("position");
        let mut position = ui.data(|d| d.get_temp(position_id)).unwrap_or(before);
        // The held handle moves the position alone.
        let mut dragging = false;
        let frame = Frame {
            rect,
            vertical: self.vertical,
        };
        let press_id = response.id.with("press");
        if let Some(p) = response.interact_pointer_pos() {
            let mut press = match ui.data(|d| d.get_temp::<Press>(press_id)) {
                Some(press) => press,
                None => {
                    response.request_focus();
                    // A drag is only reported past the click threshold.
                    let origin = ui.input(|i| i.pointer.press_origin()).unwrap_or(p);
                    let (press, value) = self.press(ui, origin, &frame, len, cross);
                    position = value;
                    press
                }
            };
            match &mut press {
                Press::Handle { offset, at } => {
                    // A jump (`at` unset) is a `SliderMove` action.
                    dragging = !self.tracking && at.is_some();
                    let pos = frame.local(p).0;
                    if *at != Some(pos) {
                        position = self.value_at(pos - *offset, len);
                        *at = Some(pos);
                    }
                }
                Press::Groove { target, page, due } => {
                    let time = ui.input(|i| i.time);
                    if due.is_some_and(|due| due <= time) {
                        // `setAdjustedSliderPosition`: Fusion stops the slider
                        // at the pointer (`SH_Slider_StopMouseOverSlider`).
                        let next = position + *page;
                        let near = 2.0 * page.abs();
                        if next > *target - near && next < *target + near {
                            position = *target;
                            *due = None;
                        } else {
                            position = self.snap(next);
                            *due = Some(time + REPEAT_EVERY);
                        }
                    }
                    if let Some(due) = *due {
                        let wait = (due - time).max(0.0);
                        ui.ctx()
                            .request_repaint_after(std::time::Duration::from_secs_f64(wait));
                    }
                }
                Press::Ignored => {}
            }
            ui.data_mut(|d| d.insert_temp(press_id, press));
        }
        if !response.is_pointer_button_down_on() {
            ui.data_mut(|d| d.remove::<Press>(press_id));
            dragging = false;
        }
        // The value after this pass; keys and the wheel step from it
        // (`overflowSafeAdd`) and take the position along.
        let mut now = if dragging { before } else { position };
        let mut acted = false;
        if response.hovered() {
            let wheel_id = response.id.with("wheel");
            let mut wheel: Wheel = ui.data(|d| d.get_temp(wheel_id)).unwrap_or_default();
            let line = ui.options(|o| o.input_options.line_scroll_speed);
            ui.input(|i| {
                for event in &i.events {
                    let egui::Event::MouseWheel {
                        unit,
                        delta,
                        modifiers,
                        ..
                    } = event
                    else {
                        continue;
                    };
                    // A horizontal wheel counts the other way.
                    let delta = if delta.y != 0.0 { delta.y } else { -delta.x };
                    let notches = match unit {
                        egui::MouseWheelUnit::Point => delta / line,
                        egui::MouseWheelUnit::Line | egui::MouseWheelUnit::Page => delta,
                    };
                    let by_page = modifiers.ctrl || modifiers.shift || modifiers.command;
                    now = self.scroll(now, f64::from(notches), by_page, &mut wheel);
                    acted |= wheel.taken;
                }
            });
            if wheel.taken {
                // Egui spreads the event over later frames, all of them ours.
                ui.input_mut(|i| i.smooth_scroll_delta = Vec2::ZERO);
            }
            ui.data_mut(|d| d.insert_temp(wheel_id, wheel));
        }
        let keyboard_focus = keyboard_focus(ui, &response);
        if response.has_focus() {
            let arrows = egui::EventFilter {
                horizontal_arrows: true,
                vertical_arrows: true,
                ..Default::default()
            };
            ui.memory_mut(|m| m.set_focus_lock_filter(response.id, arrows));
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
            let (page_down, page_up, home, end) = ui.input(|i| {
                (
                    i.key_pressed(egui::Key::PageDown),
                    i.key_pressed(egui::Key::PageUp),
                    i.key_pressed(egui::Key::Home),
                    i.key_pressed(egui::Key::End),
                )
            });
            if page_down {
                now = self.snap(now - PAGE_STEPS * step);
            }
            if page_up {
                now = self.snap(now + PAGE_STEPS * step);
            }
            if home {
                now = lo;
            }
            if end {
                now = hi;
            }
            acted |= down || up || page_down || page_up || home || end;
        }
        if acted || !dragging {
            position = now;
        }
        if now != before {
            *self.value = N::from_f64(now);
            response.mark_changed();
        }
        let value = self.value.to_f64();
        ui.data_mut(|d| {
            if position != value {
                d.insert_temp(position_id, position);
            } else {
                d.remove::<f64>(position_id);
            }
        });
        let enabled = ui.is_enabled();
        response.widget_info(|| egui::WidgetInfo::slider(enabled, value, self.name.unwrap_or("")));
        if ui.is_rect_visible(rect) {
            let frac = self.fraction(position);
            let ticks = self
                .tick_interval
                .map(|i| tick_offsets(len, hi - lo, i))
                .unwrap_or_default();
            paint(ui, &frame, len, cross, frac, &ticks, keyboard_focus);
        }
        response
    }
}

// Pixel coverage of the shapes Fusion draws, read from Qt's raster engine
// (white pen or brush on black at the alpha Fusion uses, so an entry is the
// effective alpha). `QFusionStyle::drawComplexControl(CC_Slider)`,
// qfusionstyle.cpp:2338-2530, draws rounded rects of radius 1 (groove) and 2
// (handle), whose anti-aliased edge is geometry, independent of colour.
/// Handle coverage of the gradient fill, [row][column].
const HANDLE_FILL: [[u8; 15]; 15] = [
    [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
    [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
    [
        0, 0, 76, 232, 255, 255, 255, 255, 255, 255, 255, 255, 232, 76, 0,
    ],
    [
        0, 0, 232, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 232, 0,
    ],
    [
        0, 0, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 0,
    ],
    [
        0, 0, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 0,
    ],
    [
        0, 0, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 0,
    ],
    [
        0, 0, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 0,
    ],
    [
        0, 0, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 0,
    ],
    [
        0, 0, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 0,
    ],
    [
        0, 0, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 0,
    ],
    [
        0, 0, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 0,
    ],
    [
        0, 0, 232, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 232, 0,
    ],
    [
        0, 0, 76, 232, 255, 255, 255, 255, 255, 255, 255, 255, 232, 76, 0,
    ],
    [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
];

/// Handle coverage of the `outline` pen, [row][column].
const HANDLE_OUTLINE: [[u8; 15]; 15] = [
    [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
    [
        0, 0, 0, 75, 127, 127, 127, 127, 127, 127, 127, 127, 75, 0, 0,
    ],
    [
        0, 0, 155, 183, 128, 128, 128, 128, 128, 128, 128, 128, 184, 151, 0,
    ],
    [0, 75, 183, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 184, 74],
    [0, 127, 128, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 127, 128],
    [0, 127, 128, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 127, 128],
    [0, 127, 128, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 127, 128],
    [0, 127, 128, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 127, 128],
    [0, 127, 128, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 127, 128],
    [0, 127, 128, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 127, 128],
    [0, 127, 128, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 127, 128],
    [0, 127, 128, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 127, 128],
    [0, 75, 184, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 186, 73],
    [
        0, 0, 151, 184, 127, 127, 127, 127, 127, 127, 127, 127, 186, 147, 0,
    ],
    [
        0, 0, 0, 74, 128, 128, 128, 128, 128, 128, 128, 128, 73, 0, 0,
    ],
];

/// Handle alpha of the contrast pen, [row][column].
const HANDLE_CONTRAST: [[u8; 15]; 15] = [
    [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
    [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
    [0, 0, 0, 0, 9, 15, 15, 15, 15, 15, 15, 9, 0, 0, 0],
    [0, 0, 0, 22, 22, 15, 15, 15, 15, 15, 15, 23, 22, 0, 0],
    [0, 0, 9, 22, 0, 0, 0, 0, 0, 0, 0, 0, 22, 9, 0],
    [0, 0, 15, 15, 0, 0, 0, 0, 0, 0, 0, 0, 15, 15, 0],
    [0, 0, 15, 15, 0, 0, 0, 0, 0, 0, 0, 0, 15, 15, 0],
    [0, 0, 15, 15, 0, 0, 0, 0, 0, 0, 0, 0, 15, 15, 0],
    [0, 0, 15, 15, 0, 0, 0, 0, 0, 0, 0, 0, 15, 15, 0],
    [0, 0, 15, 15, 0, 0, 0, 0, 0, 0, 0, 0, 15, 15, 0],
    [0, 0, 15, 15, 0, 0, 0, 0, 0, 0, 0, 0, 15, 15, 0],
    [0, 0, 9, 23, 0, 0, 0, 0, 0, 0, 0, 0, 23, 9, 0],
    [0, 0, 0, 22, 22, 15, 15, 15, 15, 15, 15, 23, 20, 0, 0],
    [0, 0, 0, 0, 9, 15, 15, 15, 15, 15, 15, 9, 0, 0, 0],
    [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
];

/// Groove coverage of the unfilled groove fill, [column][row] for the first four columns.
const A_FILL_LEFT: [[u8; 7]; 4] = [
    [0, 0, 0, 0, 0, 0, 0],
    [0, 18, 123, 128, 123, 18, 0],
    [0, 115, 255, 255, 255, 115, 0],
    [0, 128, 255, 255, 255, 128, 0],
];

/// The same for every column between the ends.
const A_FILL_MID: [u8; 7] = [0, 128, 255, 255, 255, 128, 0];

/// The same for the last three columns.
const A_FILL_RIGHT: [[u8; 7]; 3] = [
    [0, 123, 255, 255, 255, 123, 0],
    [0, 20, 123, 128, 123, 20, 0],
    [0, 0, 0, 0, 0, 0, 0],
];

/// Groove coverage of its `outline` pen, [column][row] for the first four columns.
const A_STROKE_LEFT: [[u8; 7]; 4] = [
    [0, 0, 0, 0, 0, 0, 0],
    [0, 62, 196, 255, 196, 59, 0],
    [0, 196, 0, 0, 0, 196, 0],
    [0, 255, 0, 0, 0, 255, 0],
];

/// The same for every column between the ends.
const A_STROKE_MID: [u8; 7] = [0, 255, 0, 0, 0, 255, 0];

/// The same for the last three columns.
const A_STROKE_RIGHT: [[u8; 7]; 3] = [
    [0, 197, 0, 0, 0, 196, 0],
    [0, 59, 196, 255, 196, 55, 0],
    [0, 0, 0, 0, 0, 0, 0],
];

/// Groove coverage of the highlight fill, [column][row] for the first four columns.
const B_FILL_LEFT: [[u8; 7]; 4] = [
    [0, 0, 0, 0, 0, 0, 0],
    [0, 0, 0, 0, 0, 0, 0],
    [0, 0, 191, 255, 255, 191, 0],
    [0, 0, 255, 255, 255, 255, 0],
];

/// The same for every column between the ends.
const B_FILL_MID: [u8; 7] = [0, 0, 255, 255, 255, 255, 0];

/// Groove coverage of its `grooveOutline` pen, [column][row] for the first four columns.
const B_STROKE_LEFT: [[u8; 7]; 4] = [
    [0, 0, 0, 0, 0, 0, 0],
    [0, 0, 55, 127, 127, 53, 0],
    [0, 55, 191, 128, 128, 191, 53],
    [0, 127, 128, 0, 0, 127, 128],
];

/// The same for every column between the ends.
const B_STROKE_MID: [u8; 7] = [0, 127, 128, 0, 0, 127, 128];

/// Groove alpha of its contrast pen, [column][row] for the first four columns.
const B_CONTRAST_LEFT: [[u8; 7]; 4] = [
    [0, 0, 0, 0, 0, 0, 0],
    [0, 0, 0, 0, 0, 0, 0],
    [0, 0, 0, 6, 6, 0, 0],
    [0, 0, 6, 29, 29, 6, 0],
];

/// The same for every column between the ends.
const B_CONTRAST_MID: [u8; 7] = [0, 0, 15, 15, 15, 15, 0];

/// The handle shadow's three lines (qfusionstyle.cpp:2523-2528) as
/// (column, row, alpha) in the order Qt draws them: bottom, right, corner.
const HANDLE_SHADOW: [(usize, usize, u8); 38] = [
    (3, 13, 2),
    (4, 13, 5),
    (5, 13, 5),
    (6, 13, 5),
    (7, 13, 5),
    (8, 13, 5),
    (9, 13, 5),
    (10, 13, 5),
    (11, 13, 2),
    (3, 14, 3),
    (4, 14, 5),
    (5, 14, 5),
    (6, 14, 5),
    (7, 14, 5),
    (8, 14, 5),
    (9, 14, 5),
    (10, 14, 5),
    (11, 14, 3),
    (13, 5, 2),
    (14, 5, 3),
    (13, 6, 5),
    (14, 6, 5),
    (13, 7, 5),
    (14, 7, 5),
    (13, 8, 5),
    (14, 8, 5),
    (13, 9, 5),
    (14, 9, 5),
    (13, 10, 2),
    (14, 10, 3),
    (14, 9, 2),
    (13, 10, 5),
    (14, 10, 3),
    (12, 11, 5),
    (13, 11, 5),
    (11, 12, 2),
    (12, 12, 5),
    (11, 13, 3),
];

/// Rows 0..7 of a groove layer at column `x` of a slider `len` long.
fn groove_cov(
    left: &[[u8; 7]; 4],
    mid: &[u8; 7],
    right: Option<&[[u8; 7]; 3]>,
    x: usize,
    len: usize,
) -> [u8; 7] {
    match right {
        Some(r) if x + 3 >= len => r[x + 3 - len],
        _ if x < 4 => left[x],
        _ => *mid,
    }
}

/// The (fill, outline pen) coverage of the radius 1 rounded rect of a
/// `QFusionStyle` groove at column `x` of `len` and row `row` of `rows` (7 or
/// more): only the straight middle row repeats with the height.
pub(crate) fn groove_coverage(x: usize, len: usize, row: usize, rows: usize) -> (u8, u8) {
    let r = match row {
        0..3 => row,
        _ if row + 3 >= rows => row + 7 - rows,
        _ => 3,
    };
    (
        groove_cov(&A_FILL_LEFT, &A_FILL_MID, Some(&A_FILL_RIGHT), x, len)[r],
        groove_cov(&A_STROKE_LEFT, &A_STROKE_MID, Some(&A_STROKE_RIGHT), x, len)[r],
    )
}

pub(crate) fn blend(px: &mut [u8; 3], src: [u8; 3], alpha: i32, cov: u8) {
    if cov > 0 {
        *px = over(*px, src, alpha, i32::from(cov));
    }
}

/// Every pixel of the slider, row-major `len` x `cross.thickness`, with the
/// handle `hx` px along the track: the layers of `QFusionStyle`'s `CC_Slider`
/// composed in Qt's order over the Window colour (the unfilled groove, the
/// highlighted groove clipped to the handle, the handle's shadow, outlined
/// gradient, contrast ring and shadow lines), so anti-aliased edge pixels
/// blend exactly as Qt's raster engine does. `ticks` are the (column, is the
/// minimum or maximum) of the marks below the groove. `keyboard_focus` draws
/// every `outline` pen as `highlightedOutline` (qfusionstyle.cpp:2349-2353).
pub(crate) fn slider_pixels(
    colors: &QtPalette,
    len: usize,
    cross: Cross,
    hx: usize,
    ticks: &[(usize, bool)],
    keyboard_focus: bool,
) -> Vec<Color32> {
    let rows = cross.thickness as usize;
    let window = [colors.window.r(), colors.window.g(), colors.window.b()];
    let mut px = vec![window; len * rows];
    let outline = if keyboard_focus {
        highlighted_outline(colors.highlight)
    } else {
        Hsv::of(colors.window).darker(140).rgb8()
    };
    let white = [255; 3];
    let black = [0; 3];

    // The unfilled groove: gradient of `grooveColor` at row / 6.
    let groove = groove_color(colors.button);
    let (first, second) = (groove.darker(110).rgb16(), groove.lighter(110).rgb16());
    // The filled groove: highlight gradient at (row - 0.5) / 6, its pen is
    // `grooveOutline`, the `outline` unless that is lighter than the
    // darkened highlight.
    let highlight = Hsv::of(colors.highlight);
    let dark_highlight = highlight.darker(140).rgb8();
    let groove_outline = if gray(outline) > gray(dark_highlight) {
        dark_highlight
    } else {
        outline
    };
    let (lit_first, lit_second) = (highlight.rgb16(), highlight.lighter(130).rgb16());
    let gy = cross.groove_y as usize;
    // The fill reaches one pixel past the handle's left edge (the clip
    // rectangle is `adjusted(0, 0, 1, 1)`) and two before its end.
    let lit_end = (hx + 2).min(len);
    for r in 0..7 {
        let y = gy + r;
        let unfilled = gradient(first, second, r as f64 / 6.0);
        let lit = gradient(lit_first, lit_second, (r as f64 - 0.5) / 6.0);
        for x in 0..len {
            let p = &mut px[y * len + x];
            let cov = |l, m, rt| groove_cov(l, m, rt, x, len)[r];
            blend(
                p,
                unfilled,
                255,
                cov(&A_FILL_LEFT, &A_FILL_MID, Some(&A_FILL_RIGHT)),
            );
            blend(
                p,
                outline,
                255,
                cov(&A_STROKE_LEFT, &A_STROKE_MID, Some(&A_STROKE_RIGHT)),
            );
            if x < lit_end {
                blend(p, lit, 255, cov(&B_FILL_LEFT, &B_FILL_MID, None));
                blend(
                    p,
                    groove_outline,
                    255,
                    cov(&B_STROKE_LEFT, &B_STROKE_MID, None),
                );
                let alpha = cov(&B_CONTRAST_LEFT, &B_CONTRAST_MID, None);
                blend(p, white, i32::from(alpha), u8::MAX);
            }
        }
    }

    // Ticks in the `outline` pen, from `bottom - extra` to `bottom - 4`
    // (qfusionstyle.cpp:2433-2490); the end marks are a row longer.
    for &(x, end) in ticks {
        let bottom = rows - 1;
        for y in bottom - TICK_OFFSET..=bottom - if end { 1 } else { 2 } {
            if x < len {
                px[y * len + x] = outline;
            }
        }
    }

    // The handle: shadow rectangle, outlined gradient, contrast ring and the
    // three shadow lines, over a 15x15 box at (hx, handle_y).
    let button = button_color(colors.button);
    let (grad_first, grad_second) = (button.lighter(124).rgb16(), button.lighter(102).rgb16());
    for dy in 0..15 {
        let y = cross.handle_y as i32 + dy as i32;
        if y < 0 || y as usize >= rows {
            continue;
        }
        let fill = gradient(grad_first, grad_second, (dy as f64 - 2.5) / 10.0);
        for dx in 0..15 {
            let x = hx + dx;
            if x >= len {
                continue;
            }
            let p = &mut px[y as usize * len + x];
            if (4..=11).contains(&dy) && dx >= 1 {
                blend(p, black, 40, u8::MAX);
            }
            blend(p, fill, 255, HANDLE_FILL[dy][dx]);
            blend(p, outline, 255, HANDLE_OUTLINE[dy][dx]);
            blend(p, white, i32::from(HANDLE_CONTRAST[dy][dx]), u8::MAX);
        }
    }
    for (dx, dy, alpha) in HANDLE_SHADOW {
        let y = cross.handle_y as i32 + dy as i32;
        if y >= 0 && (y as usize) < rows && hx + dx < len {
            blend(
                &mut px[y as usize * len + hx + dx],
                black,
                i32::from(alpha),
                u8::MAX,
            );
        }
    }
    px.into_iter()
        .map(|c| Color32::from_rgb(c[0], c[1], c[2]))
        .collect()
}

/// The groove, ticks and handle: the pixels of [`slider_pixels`] painted in
/// runs, skipping what is the Window colour.
fn paint(
    ui: &Ui,
    f: &Frame,
    len: f32,
    cross: Cross,
    frac: f64,
    ticks: &[(f32, bool)],
    keyboard_focus: bool,
) {
    let colors = QtPalette::of(ui.visuals());
    let bg = colors.window;
    let hx = handle_offset(frac, len);
    let n = len as usize;
    let ticks: Vec<(usize, bool)> = ticks.iter().map(|t| (t.0 as usize, t.1)).collect();
    let px = slider_pixels(&colors, n, cross, hx as usize, &ticks, keyboard_focus);
    paint_pixels(ui, &px, n, bg, |x0, y0, x1| {
        f.rect(x0 as f32, y0 as f32, x1 as f32, y0 as f32 + 1.0)
    });
}

/// The row-major `px`, `width` to a row, as the runs of one colour that differ
/// from `bg`; `rect` places columns `x0..x1` of row `y`.
pub(crate) fn paint_pixels(
    ui: &Ui,
    px: &[Color32],
    width: usize,
    bg: Color32,
    rect: impl Fn(usize, usize, usize) -> Rect,
) {
    // A mesh, not rect shapes: the tessellator feathers a 1 px rect away.
    let mut mesh = egui::Mesh::default();
    for (y, row) in px.chunks_exact(width.max(1)).enumerate() {
        let mut x = 0;
        while x < width {
            let c = row[x];
            let mut end = x + 1;
            while end < width && row[end] == c {
                end += 1;
            }
            if c != bg {
                mesh.add_colored_rect(rect(x, y, end), c);
            }
            x = end;
        }
    }
    ui.painter().add(mesh);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Column `x` of a 100 px slider with the handle at `hx`, rows `ys`.
    fn column(colors: &QtPalette, hx: usize, x: usize, ys: std::ops::Range<usize>) -> Vec<Color32> {
        let px = slider_pixels(colors, 100, cross(false), hx, &[], false);
        ys.map(|y| px[y * 100 + x]).collect()
    }

    /// Rows 1 to 6 of the filled groove, left of the handle.
    fn fill_rows(window: Color32, highlight: Color32) -> [Color32; 6] {
        let colors = QtPalette {
            window,
            button: Color32::from_gray(239),
            highlight,
        };
        column(&colors, 60, 30, 5..11).try_into().unwrap()
    }

    /// Rows 2 to 4 of the unfilled groove, right of the handle.
    fn groove_rows(button: Color32) -> [Color32; 3] {
        let colors = QtPalette {
            window: Color32::from_gray(239),
            button,
            highlight: Color32::from_rgb(48, 140, 198),
        };
        column(&colors, 0, 60, 6..9).try_into().unwrap()
    }

    /// Handle rows 3 to 12 across its interior.
    fn handle_rows(button: Color32) -> [Color32; 10] {
        let colors = QtPalette {
            window: Color32::from_gray(239),
            button,
            highlight: Color32::from_rgb(48, 140, 198),
        };
        column(&colors, 0, 7, 3..13).try_into().unwrap()
    }

    /// The screen shows [`slider_pixels`] one for one, the 1 px runs of the
    /// handle's ring and corners included.
    #[test]
    fn the_painted_slider_is_slider_pixels() {
        use egui_kittest::wgpu::{WgpuTestRenderer, create_render_state, default_wgpu_setup};
        let rs = create_render_state(default_wgpu_setup(), Default::default());
        let rect = std::rc::Rc::new(std::cell::Cell::new(Rect::NOTHING));
        let shown = rect.clone();
        let mut value = 0;
        let mut h = egui_kittest::Harness::builder()
            .with_size(egui::vec2(120.0, 40.0))
            .with_pixels_per_point(1.0)
            .renderer(WgpuTestRenderer::from_render_state(rs))
            .build_ui(move |ui| {
                let slider = FusionSlider::new(&mut value, 0..=9).length(92.0);
                shown.set(ui.add(slider).rect);
            });
        h.ctx.set_visuals(crate::widget::palette::fusion_visuals());
        h.run();
        let img = h.render().expect("headless wgpu render");
        let colors = QtPalette::of(&h.ctx.global_style().visuals);
        let want = slider_pixels(&colors, 92, cross(false), 0, &[], false);
        let min = rect.get().min;
        for (i, c) in want.iter().enumerate() {
            let (x, y) = (i % 92, i / 92);
            let got = img.get_pixel(min.x as u32 + x as u32, min.y as u32 + y as u32);
            assert_eq!(got.0[..3], [c.r(), c.g(), c.b()], "pixel ({x}, {y})");
        }
    }

    /// Tab focus draws Fusion's `outline` as `highlightedOutline`
    /// (qfusionstyle.cpp:2349-2352): groove, ticks and handle ring, read from a
    /// focused `QSlider` (100 px, value 37, ticks every 50) for Fusion's
    /// Highlight and for one light enough to hit the HSL clamp at 160.
    #[test]
    fn keyboard_focus_draws_the_highlighted_outline() {
        use egui_kittest::wgpu::{WgpuTestRenderer, create_render_state, default_wgpu_setup};
        type Pixel = (u32, u32, [u8; 3]);
        let blue: [Pixel; 9] = [
            (70, 4, [38, 112, 158]),
            (70, 8, [38, 112, 158]),
            (10, 4, [36, 106, 149]),
            (38, 0, [139, 176, 199]),
            (38, 12, [146, 179, 201]),
            (32, 6, [47, 125, 174]),
            (33, 6, [151, 185, 207]),
            (7, 15, [38, 112, 158]),
            (7, 18, [38, 112, 158]),
        ];
        let sand: [Pixel; 9] = [
            (70, 4, [213, 174, 107]),
            (70, 8, [213, 174, 107]),
            (10, 4, [193, 156, 92]),
            (38, 0, [226, 207, 173]),
            (38, 12, [226, 209, 177]),
            (32, 6, [210, 176, 113]),
            (33, 6, [233, 215, 183]),
            (7, 15, [213, 174, 107]),
            (7, 18, [213, 174, 107]),
        ];
        for (highlight, want) in [([48, 140, 198], blue), ([241, 194, 107], sand)] {
            let rs = create_render_state(default_wgpu_setup(), Default::default());
            let rect = std::rc::Rc::new(std::cell::Cell::new(Rect::NOTHING));
            let shown = rect.clone();
            let mut value = 37;
            let mut h = egui_kittest::Harness::builder()
                .with_size(egui::vec2(120.0, 40.0))
                .with_pixels_per_point(1.0)
                .renderer(WgpuTestRenderer::from_render_state(rs))
                .build_ui(move |ui| {
                    let slider = FusionSlider::new(&mut value, 0..=100)
                        .ticks_below(50.0)
                        .length(100.0);
                    shown.set(ui.add(slider).rect);
                });
            let mut visuals = crate::widget::palette::fusion_visuals();
            let [r, g, b] = highlight;
            visuals.selection.bg_fill = Color32::from_rgb(r, g, b);
            h.ctx.set_visuals(visuals);
            h.run();
            let min = rect.get().min;
            let read = |h: &mut egui_kittest::Harness<'_>| {
                let img = h.render().expect("headless wgpu render");
                want.map(|(x, y, _)| {
                    let p = img.get_pixel(min.x as u32 + x, min.y as u32 + y);
                    (x, y, [p.0[0], p.0[1], p.0[2]])
                })
            };
            let unfocused = read(&mut h);
            assert_eq!(unfocused[0].2, [171; 3], "{highlight:?} without focus");
            h.key_press(egui::Key::Tab);
            h.run();
            let focused = read(&mut h);
            for (got, want) in focused.iter().zip(want) {
                assert!(
                    got.2.iter().zip(want.2).all(|(a, b)| a.abs_diff(b) <= 1),
                    "{highlight:?} at ({}, {}): {:?} for {:?}",
                    want.0,
                    want.1,
                    got.2,
                    want.2
                );
            }
        }
    }

    /// A focused `QSlider` takes the arrow keys itself: they step the value
    /// and focus stays (qabstractslider.cpp `keyPressEvent`).
    #[test]
    fn arrow_keys_step_a_focused_slider_and_keep_focus() {
        use egui_kittest::kittest::Queryable;
        let mut h = egui_kittest::Harness::new_ui_state(
            |ui, value: &mut i32| {
                ui.horizontal(|ui| {
                    ui.add(FusionSlider::new(value, 0..=9).name("frame"));
                    let _ = ui.button("beside");
                });
                let _ = ui.button("below");
            },
            4,
        );
        h.key_press(egui::Key::Tab);
        h.run();
        for (key, want) in [
            (egui::Key::ArrowRight, 5),
            (egui::Key::ArrowRight, 6),
            (egui::Key::ArrowDown, 5),
            (egui::Key::ArrowLeft, 4),
            (egui::Key::ArrowUp, 5),
        ] {
            h.key_press(key);
            h.run();
            assert_eq!(*h.state(), want, "{key:?}");
            assert!(h.get_by_label("frame").is_focused(), "{key:?} moved focus");
        }
    }

    /// `QAbstractSlider::keyPressEvent` (qabstractslider.cpp:765-776): the page
    /// keys step by `pageStep` (10) and Home/End go to the ends.
    #[test]
    fn page_and_home_end_keys_move_a_focused_slider() {
        let mut h = egui_kittest::Harness::new_ui_state(
            |ui, value: &mut i32| {
                ui.add(FusionSlider::new(value, 0..=99));
            },
            40,
        );
        h.key_press(egui::Key::Tab);
        h.run();
        for (key, want) in [
            (egui::Key::PageUp, 50),
            (egui::Key::PageDown, 40),
            (egui::Key::End, 99),
            (egui::Key::Home, 0),
            (egui::Key::PageDown, 0),
        ] {
            h.key_press(key);
            h.run();
            assert_eq!(*h.state(), want, "{key:?}");
        }
    }

    /// A 114 px slider of 0..=99 at `value`: one value per pixel of the
    /// handle's travel. Returns it with its left centre.
    fn pixel_slider(value: i32) -> (egui_kittest::Harness<'static, i32>, Pos2) {
        use egui_kittest::kittest::Queryable;
        let mut h = egui_kittest::Harness::builder()
            .with_step_dt(0.02)
            .build_ui_state(
                |ui, value: &mut i32| {
                    ui.add(FusionSlider::new(value, 0..=99).length(114.0).name("px"));
                },
                value,
            );
        h.run();
        let left = h.get_by_label("px").rect().left_center();
        (h, left)
    }

    /// `QSlider` drags its handle by the point it was grabbed at
    /// (qslider.cpp:373-374, 390); the press alone moves nothing.
    #[test]
    fn a_grabbed_handle_keeps_the_grab_offset() {
        let (mut h, left) = pixel_slider(10);
        let at = |x: f32| left + Vec2::new(x, 0.0);
        h.drag_at(at(22.0));
        h.run_steps(2);
        assert_eq!(*h.state(), 10, "press");
        for (x, want) in [(52.0, 40), (13.0, 1), (0.0, 0), (112.0, 99), (62.0, 50)] {
            h.hover_at(at(x));
            h.run_steps(2);
            assert_eq!(*h.state(), want, "at {x}");
        }
        h.drop_at(at(62.0));
        h.run_steps(2);
        assert_eq!(*h.state(), 50);
    }

    fn press(h: &mut egui_kittest::Harness<'static, i32>, pos: Pos2, button: egui::PointerButton) {
        h.hover_at(pos);
        h.event(egui::Event::PointerButton {
            pos,
            button,
            pressed: true,
            modifiers: egui::Modifiers::NONE,
        });
        h.run_steps(2);
    }

    /// A left press on the groove pages toward the pointer: one page at once,
    /// again after 500 ms and every 50 ms (qabstractslider.h:101), until a
    /// page comes within two of the pressed value, which it then takes
    /// (qabstractslider_p.h:75-86).
    #[test]
    fn a_left_press_on_the_groove_pages_to_the_pointer() {
        let (mut h, left) = pixel_slider(0);
        press(
            &mut h,
            left + Vec2::new(62.0, 0.0),
            egui::PointerButton::Primary,
        );
        assert_eq!(*h.state(), 10, "one page at the press");
        let start = h.ctx.input(|i| i.time);
        let mut seen = vec![(10, 0.0)];
        for _ in 0..80 {
            h.run_steps(1);
            let v = *h.state();
            if v != seen.last().unwrap().0 {
                seen.push((v, h.ctx.input(|i| i.time) - start));
            }
        }
        let values: Vec<i32> = seen.iter().map(|s| s.0).collect();
        assert_eq!(values, [10, 20, 30, 55]);
        let dt = f64::from(h.ctx.input(|i| i.predicted_dt));
        assert!((0.5 - 3.0 * dt..0.5 + dt).contains(&seen[1].1), "{seen:?}");
        assert!(seen[2].1 - seen[1].1 < 0.05 + 2.0 * dt, "{seen:?}");
    }

    /// A click pages once, down as well as up.
    #[test]
    fn a_groove_click_moves_one_page() {
        let (mut h, left) = pixel_slider(50);
        for (x, want) in [(100.0, 60), (5.0, 50)] {
            press(
                &mut h,
                left + Vec2::new(x, 0.0),
                egui::PointerButton::Primary,
            );
            h.drop_at(left + Vec2::new(x, 0.0));
            h.run_steps(40);
            assert_eq!(*h.state(), want, "at {x}");
        }
    }

    /// The middle button puts the handle's centre under the pointer and drags
    /// it (qslider.cpp:333-344); a left press beside the groove and a right
    /// press do nothing.
    #[test]
    fn only_the_middle_button_jumps_to_the_pointer() {
        let (mut h, left) = pixel_slider(0);
        let at = |x: f32, y: f32| left + Vec2::new(x, y);
        for (pos, button) in [
            (at(62.0, -6.0), egui::PointerButton::Primary),
            (at(62.0, 0.0), egui::PointerButton::Secondary),
        ] {
            press(&mut h, pos, button);
            h.run_steps(40);
            assert_eq!(*h.state(), 0, "{button:?}");
            h.event(egui::Event::PointerButton {
                pos,
                button,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            });
            h.run_steps(2);
        }
        press(&mut h, at(62.0, -6.0), egui::PointerButton::Middle);
        assert_eq!(*h.state(), 55);
        h.hover_at(at(82.0, -6.0));
        h.run_steps(2);
        assert_eq!(*h.state(), 75);
    }

    /// `setTracking(false)` over [`pixel_slider`]'s geometry. The state is
    /// the value and the values the response reported.
    fn untracked_slider(value: i32) -> (egui_kittest::Harness<'static, (i32, Vec<i32>)>, Pos2) {
        use egui_kittest::kittest::Queryable;
        let mut h = egui_kittest::Harness::builder()
            .with_step_dt(0.02)
            .build_ui_state(
                |ui, state: &mut (i32, Vec<i32>)| {
                    let slider = FusionSlider::new(&mut state.0, 0..=99)
                        .tracking(false)
                        .length(114.0)
                        .name("px");
                    if ui.add(slider).changed() {
                        state.1.push(state.0);
                    }
                },
                (value, Vec::new()),
            );
        h.run();
        let left = h.get_by_label("px").rect().left_center();
        (h, left)
    }

    fn button<S>(
        h: &mut egui_kittest::Harness<'static, S>,
        pos: Pos2,
        button: egui::PointerButton,
        pressed: bool,
    ) {
        h.hover_at(pos);
        h.event(egui::Event::PointerButton {
            pos,
            button,
            pressed,
            modifiers: egui::Modifiers::NONE,
        });
        h.run_steps(2);
    }

    /// Without tracking a held handle changes the value on release only
    /// (qabstractslider.cpp:456-461, :418-433), and not at all when it is
    /// brought back.
    #[test]
    fn an_untracked_handle_drag_changes_the_value_on_release() {
        use egui::PointerButton::Primary;
        let (mut h, left) = untracked_slider(10);
        let at = |x: f32| left + Vec2::new(x, 0.0);
        for (to, want) in [(52.0, vec![40]), (22.0, vec![40])] {
            let from = h.state().0 as f32 + 12.0;
            button(&mut h, at(from), Primary, true);
            h.hover_at(at(82.0));
            h.run_steps(2);
            h.hover_at(at(if to == 22.0 { from } else { to }));
            h.run_steps(2);
            assert_eq!(h.state().1.len(), usize::from(to == 22.0), "dragging");
            button(
                &mut h,
                at(if to == 22.0 { from } else { to }),
                Primary,
                false,
            );
            assert_eq!(h.state().1, want);
        }
    }

    /// Paging along the groove and the middle button's jump are slider actions
    /// and change the value at once (qslider.cpp:338-340, 359-361); the drag
    /// that follows the jump does not.
    #[test]
    fn an_untracked_slider_pages_and_jumps_at_once() {
        use egui::PointerButton::{Middle, Primary};
        let (mut h, left) = untracked_slider(0);
        let at = |x: f32| left + Vec2::new(x, 0.0);
        button(&mut h, at(62.0), Primary, true);
        assert_eq!(h.state().1, [10], "page");
        button(&mut h, at(62.0), Primary, false);
        button(&mut h, at(62.0), Middle, true);
        assert_eq!(h.state().1, [10, 55], "jump");
        h.hover_at(at(82.0));
        h.run_steps(2);
        assert_eq!(h.state().1, [10, 55], "dragging");
        button(&mut h, at(82.0), Middle, false);
        assert_eq!(h.state().1, [10, 55, 75]);
    }

    /// A key steps from the value, not the dragged position, and applies at
    /// once (qabstractslider_p.h:66-68, qabstractslider.cpp:572-601).
    #[test]
    fn a_key_during_an_untracked_drag_steps_from_the_value() {
        use egui::PointerButton::Primary;
        let (mut h, left) = untracked_slider(10);
        let at = |x: f32| left + Vec2::new(x, 0.0);
        button(&mut h, at(22.0), Primary, true);
        h.hover_at(at(52.0));
        h.run_steps(2);
        h.key_press(egui::Key::ArrowRight);
        h.run_steps(2);
        assert_eq!(h.state().1, [11]);
        button(&mut h, at(52.0), Primary, false);
        assert_eq!(h.state().1, [11]);
    }

    fn wheel(
        h: &mut egui_kittest::Harness<'_, (i32, f32)>,
        delta: Vec2,
        modifiers: egui::Modifiers,
    ) {
        use egui_kittest::kittest::Queryable;
        let centre = h.get_by_label("px").rect().center();
        h.hover_at(centre);
        h.run_steps(2);
        h.event(egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Line,
            delta,
            phase: egui::TouchPhase::Move,
            modifiers,
        });
        h.run_steps(30);
    }

    /// `QAbstractSlider::scrollByDelta` (qabstractslider.cpp:661-722): a notch
    /// is three single steps, Ctrl or Shift a page, fractions accumulate, one
    /// event moves a page at most, and a slider at its end lets the wheel pass
    /// to the scroll area around it.
    #[test]
    fn the_wheel_steps_the_slider_under_the_pointer() {
        use egui::Modifiers;
        let mut h = egui_kittest::Harness::builder()
            .with_step_dt(0.02)
            .build_ui_state(
                |ui, state: &mut (i32, f32)| {
                    let out = egui::ScrollArea::vertical()
                        .max_height(60.0)
                        .show(ui, |ui| {
                            ui.add_space(20.0);
                            ui.add(FusionSlider::new(&mut state.0, 0..=99).name("px"));
                            ui.add_space(500.0);
                        });
                    state.1 = out.state.offset.y;
                },
                (50, 0.0),
            );
        h.run();
        let none = Modifiers::NONE;
        for (delta, modifiers, want) in [
            (Vec2::new(0.0, 1.0), none, 53),
            (Vec2::new(0.0, -1.0), none, 50),
            (Vec2::new(1.0, 0.0), none, 47),
            (Vec2::new(0.0, 1.0), Modifiers::CTRL, 57),
            (Vec2::new(0.0, -1.0), Modifiers::SHIFT, 47),
            (Vec2::new(0.0, 9.0), none, 57),
            (Vec2::new(0.0, 0.125), none, 57),
            (Vec2::new(0.0, 0.125), none, 57),
            (Vec2::new(0.0, 0.125), none, 58),
        ] {
            wheel(&mut h, delta, modifiers);
            assert_eq!(h.state().0, want, "{delta:?} {modifiers:?}");
            assert_eq!(h.state().1, 0.0, "{delta:?} scrolled the area");
        }
        h.state_mut().0 = 0;
        wheel(&mut h, Vec2::new(0.0, -1.0), none);
        assert_eq!(h.state().0, 0);
        assert!(h.state().1 > 0.0, "the area takes the wheel at the end");
    }

    /// `QSlider`'s `StrongFocus` (qslider.cpp:47): a click focuses it for the
    /// keys, and Fusion keeps the plain outline until the focus comes from the
    /// keyboard (qfusionstyle.cpp:2349-2352).
    #[test]
    fn a_click_focuses_the_slider_without_the_focus_outline() {
        let (mut h, left) = pixel_slider(10);
        h.ctx.set_visuals(crate::widget::palette::fusion_visuals());
        h.run();
        let plain = h.render().expect("headless wgpu render");
        let grab = left + Vec2::new(17.0, 0.0);
        press(&mut h, grab, egui::PointerButton::Primary);
        h.drop_at(grab);
        h.run_steps(3);
        h.event(egui::Event::PointerGone);
        h.run_steps(2);
        assert_eq!(h.render().expect("render"), plain, "after the click");
        h.key_press(egui::Key::ArrowRight);
        h.run_steps(2);
        assert_eq!(*h.state(), 11);

        let (mut h, _) = pixel_slider(10);
        h.ctx.set_visuals(crate::widget::palette::fusion_visuals());
        h.run();
        h.key_press(egui::Key::Tab);
        h.run_steps(2);
        assert_ne!(h.render().expect("render"), plain, "keyboard focus");
    }

    /// `State_KeyboardFocusChange` follows how the focus last moved
    /// (qapplication.cpp:1527-1533): only Tab, Backtab and shortcuts set it, so
    /// a focus the program gives draws no outline.
    #[test]
    fn only_a_focus_from_the_keyboard_is_outlined() {
        use egui_kittest::kittest::Queryable;
        let mut h = egui_kittest::Harness::new_ui_state(
            |ui, state: &mut (i32, i32, bool)| {
                let first = ui.add(FusionSlider::new(&mut state.0, 0..=99).name("first"));
                ui.add(FusionSlider::new(&mut state.1, 0..=99).name("second"));
                if std::mem::take(&mut state.2) {
                    first.request_focus();
                }
            },
            (10, 10, false),
        );
        h.ctx.set_visuals(crate::widget::palette::fusion_visuals());
        h.run();
        let plain = h.render().expect("headless wgpu render");

        h.state_mut().2 = true;
        h.run_steps(3);
        assert!(h.get_by_label("first").is_focused());
        assert!(h.render().expect("render") == plain, "program focus");

        for (modifiers, name) in [
            (egui::Modifiers::NONE, "second"),
            (egui::Modifiers::SHIFT, "first"),
        ] {
            h.key_press_modifiers(modifiers, egui::Key::Tab);
            h.run_steps(3);
            assert!(h.get_by_label(name).is_focused(), "{name}");
            assert!(h.render().expect("render") != plain, "Tab to {name}");
        }

        // `first` was reached with Tab before: the window forgets that.
        h.key_press(egui::Key::Tab);
        h.run_steps(3);
        h.state_mut().2 = true;
        h.run_steps(3);
        assert!(h.get_by_label("first").is_focused());
        assert!(h.render().expect("render") == plain, "program focus again");
    }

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
    /// 129 and 142, each at the handle's centre; the first and the last are
    /// the minimum and maximum.
    #[test]
    fn ticks_sit_at_the_handle_centre_for_each_interval() {
        let ticks = tick_offsets(150.0, 100.0, 10.0);
        let at: Vec<f32> = ticks.iter().map(|t| t.0).collect();
        assert_eq!(
            at,
            [
                7.0, 21.0, 34.0, 48.0, 61.0, 75.0, 88.0, 102.0, 115.0, 129.0, 142.0
            ]
        );
        let ends: Vec<usize> = (0..ticks.len()).filter(|i| ticks[*i].1).collect();
        assert_eq!(ends, [0, 10]);
        assert_eq!(tick_offsets(150.0, 100.0, 0.0).len(), 0);
        // An interval that does not divide the span leaves the maximum bare.
        let uneven = tick_offsets(150.0, 100.0, 30.0);
        assert_eq!(uneven.iter().filter(|t| t.1).count(), 1);
    }

    /// Fusion's tick rule (qfusionstyle.cpp:2433-2490) read from a
    /// `TicksBelow` slider over several Windows: the pen is `outline`
    /// (Window.darker(140)), and a tick runs from `bottom - extra` up to
    /// `bottom - 4` with extra 2, or 1 at the minimum and maximum, so the
    /// inner ticks are 3 rows (15..17) and the end ones 4 (15..18).
    #[test]
    fn ticks_are_the_outline_colour_and_one_row_shorter_inside() {
        let rgb = Color32::from_rgb;
        for (window, outline) in [
            (Color32::from_gray(239), Color32::from_gray(171)),
            (Color32::from_gray(100), Color32::from_gray(71)),
            (rgb(60, 253, 230), rgb(43, 181, 164)),
        ] {
            let colors = QtPalette {
                window,
                button: Color32::from_gray(239),
                highlight: rgb(48, 140, 198),
            };
            let ticks = [(7, true), (21, false), (142, true)];
            let px = slider_pixels(&colors, 150, cross(true), 68, &ticks, false);
            let rows = |x: usize| -> Vec<usize> {
                (14..20).filter(|y| px[y * 150 + x] == outline).collect()
            };
            assert_eq!(rows(7), [15, 16, 17, 18], "{window:?} minimum");
            assert_eq!(rows(21), [15, 16, 17], "{window:?} inner");
            assert_eq!(rows(142), [15, 16, 17, 18], "{window:?} maximum");
            assert_eq!(rows(14), Vec::<usize>::new(), "{window:?} between");
        }
    }

    /// A handle's start picks the value, snapped to the step from the range
    /// start and clamped to the range; a press off the handle puts its centre
    /// pixel under the pointer.
    #[test]
    fn the_handle_start_picks_the_value() {
        let mut v = 0.0_f64;
        let plain = FusionSlider::new(&mut v, 0.0..=100.0);
        assert_eq!(plain.value_at(0.0, 150.0), 0.0);
        assert_eq!(plain.value_at(135.0, 150.0), 100.0);
        assert_eq!(plain.value_at(300.0, 150.0), 100.0);
        assert_eq!(plain.centre(), 7.0);
        assert_eq!(plain.vertical().centre(), 8.0);
        let mut v = 0.0_f64;
        let stepped = FusionSlider::new(&mut v, 3.0..=103.0).step(5.0);
        assert_eq!(stepped.value_at(67.5, 150.0), 53.0);
        let mut n = 0_u8;
        let integral = FusionSlider::new(&mut n, 0..=255);
        assert_eq!(integral.value_at(67.5, 150.0), 128.0);
    }

    /// A grey-on-grey slider (Window = Button = 239, a grey Highlight, 100 px,
    /// value 37 so the handle sits at x=31) read from a Fusion `QSlider`'s
    /// pixels: the groove's left and right end columns and the whole 15x15
    /// handle, ring, corners and shadow included. The anti-aliased edge
    /// pixels are within 1 of Qt's raster (2 on the right end), the rest exact.
    #[test]
    fn the_handle_ring_and_groove_ends_are_fusions_rounded_rects() {
        let grey = Color32::from_gray(239);
        let colors = QtPalette {
            window: grey,
            button: grey,
            highlight: Color32::from_gray(145),
        };
        let (len, hx) = (100, 31);
        let px = slider_pixels(&colors, len, cross(false), hx, &[], false);
        let at = |x: usize, y: usize| px[y * len + x].r();
        let left: [[u8; 4]; 15] = [
            [239, 239, 239, 239],
            [239, 239, 239, 239],
            [239, 239, 239, 239],
            [239, 239, 239, 239],
            [239, 239, 239, 239],
            [239, 220, 166, 138],
            [239, 166, 121, 133],
            [239, 138, 136, 173],
            [239, 145, 140, 180],
            [239, 198, 123, 144],
            [239, 239, 211, 171],
            [239, 239, 239, 239],
            [239, 239, 239, 239],
            [239, 239, 239, 239],
            [239, 239, 239, 239],
        ];
        let handle: [[u8; 15]; 15] = [
            [
                239, 239, 239, 239, 239, 239, 239, 239, 239, 239, 239, 239, 239, 239, 239,
            ],
            [
                239, 239, 239, 219, 205, 205, 205, 205, 205, 205, 205, 205, 219, 239, 239,
            ],
            [
                239, 239, 200, 195, 214, 215, 215, 215, 215, 215, 215, 214, 195, 201, 239,
            ],
            [
                239, 219, 195, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 194, 220,
            ],
            [
                239, 186, 214, 254, 254, 254, 254, 254, 254, 254, 254, 254, 254, 214, 187,
            ],
            [
                138, 143, 215, 253, 253, 253, 253, 253, 253, 253, 253, 253, 253, 213, 156,
            ],
            [
                137, 143, 215, 252, 252, 252, 252, 252, 252, 252, 252, 252, 252, 210, 171,
            ],
            [
                168, 156, 214, 251, 251, 251, 251, 251, 251, 251, 251, 251, 251, 210, 174,
            ],
            [
                175, 159, 214, 250, 250, 250, 250, 250, 250, 250, 250, 250, 250, 209, 176,
            ],
            [
                148, 148, 213, 249, 249, 249, 249, 249, 249, 249, 249, 249, 249, 209, 154,
            ],
            [
                171, 157, 213, 248, 248, 248, 248, 248, 248, 248, 248, 248, 248, 206, 183,
            ],
            [
                239, 186, 211, 248, 247, 247, 247, 247, 247, 247, 247, 247, 243, 207, 187,
            ],
            [
                239, 219, 192, 246, 247, 247, 247, 247, 247, 247, 247, 245, 241, 191, 220,
            ],
            [
                239, 239, 199, 189, 206, 207, 207, 207, 207, 207, 207, 206, 191, 201, 239,
            ],
            [
                239, 239, 239, 217, 201, 201, 201, 201, 201, 201, 201, 203, 220, 239, 239,
            ],
        ];
        let right: [[u8; 3]; 15] = [
            [239, 239, 239],
            [239, 239, 239],
            [239, 239, 239],
            [239, 239, 239],
            [239, 239, 239],
            [182, 220, 239],
            [210, 183, 239],
            [217, 171, 239],
            [224, 185, 239],
            [185, 223, 239],
            [239, 239, 239],
            [239, 239, 239],
            [239, 239, 239],
            [239, 239, 239],
            [239, 239, 239],
        ];
        for y in 0..15 {
            for (i, want) in left[y].into_iter().enumerate() {
                assert!(at(i, y).abs_diff(want) <= 1, "left ({i}, {y})");
            }
            for (i, want) in handle[y].into_iter().enumerate() {
                assert!(at(hx + i, y).abs_diff(want) <= 1, "handle ({i}, {y})");
            }
            for (i, want) in right[y].into_iter().enumerate() {
                assert!(at(len - 3 + i, y).abs_diff(want) <= 2, "right ({i}, {y})");
            }
        }
    }

    /// The same for coloured palettes (Button 68/32/130, Window 60/253/230,
    /// Highlight 241/194/107): the handle's top-left corner and the groove's
    /// left end, where the ring blends the Window and the outline is
    /// `Window.darker(140)`.
    #[test]
    fn the_ring_and_ends_follow_the_palette_colours() {
        let rgb = Color32::from_rgb;
        let colors = QtPalette {
            window: rgb(60, 253, 230),
            button: rgb(68, 32, 130),
            highlight: rgb(241, 194, 107),
        };
        let (len, hx) = (100, 31);
        let px = slider_pixels(&colors, len, cross(false), hx, &[], false);
        let at = |x: usize, y: usize| px[y * len + x];
        let corner: [[[u8; 3]; 5]; 4] = [
            [
                [60, 253, 230],
                [60, 253, 230],
                [60, 253, 230],
                [55, 232, 210],
                [51, 217, 197],
            ],
            [
                [60, 253, 230],
                [60, 253, 230],
                [57, 189, 185],
                [64, 158, 173],
                [90, 137, 181],
            ],
            [
                [60, 253, 230],
                [55, 232, 210],
                [63, 158, 173],
                [134, 97, 198],
                [135, 98, 197],
            ],
            [
                [60, 253, 230],
                [47, 197, 179],
                [88, 136, 179],
                [132, 97, 194],
                [121, 82, 188],
            ],
        ];
        for (j, row) in corner.iter().enumerate() {
            for (i, want) in row.iter().enumerate() {
                let c = at(hx + i, 1 + j);
                assert!(
                    [c.r(), c.g(), c.b()]
                        .iter()
                        .zip(want)
                        .all(|(a, b)| a.abs_diff(*b) <= 1),
                    "corner ({i}, {}): {c:?} for {want:?}",
                    1 + j
                );
            }
        }
        let left: [[[u8; 3]; 4]; 7] = [
            [
                [60, 253, 230],
                [60, 253, 230],
                [60, 253, 230],
                [60, 253, 230],
            ],
            [
                [60, 253, 230],
                [58, 224, 208],
                [47, 178, 168],
                [43, 181, 164],
            ],
            [
                [60, 253, 230],
                [48, 177, 168],
                [83, 177, 155],
                [147, 193, 146],
            ],
            [
                [60, 253, 230],
                [43, 181, 164],
                [148, 195, 151],
                [247, 213, 148],
            ],
            [
                [60, 253, 230],
                [46, 178, 167],
                [149, 198, 156],
                [249, 217, 157],
            ],
            [
                [60, 253, 230],
                [55, 218, 201],
                [83, 188, 163],
                [150, 200, 162],
            ],
            [
                [60, 253, 230],
                [60, 253, 230],
                [57, 238, 216],
                [52, 217, 197],
            ],
        ];
        for (j, row) in left.iter().enumerate() {
            for (i, want) in row.iter().enumerate() {
                let c = at(i, 4 + j);
                assert!(
                    [c.r(), c.g(), c.b()]
                        .iter()
                        .zip(want)
                        .all(|(a, b)| a.abs_diff(*b) <= 1),
                    "left ({i}, {}): {c:?} for {want:?}",
                    4 + j
                );
            }
        }
    }
}
