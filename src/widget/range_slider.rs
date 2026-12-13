//! Two-handle range slider (silx `silx.gui.widgets.RangeSlider`).
//!
//! The model (range, handle values, optional position count) and the pixel
//! geometry follow silx integer-for-integer, including the optional groove
//! pixmap (`setGroovePixmap*`).

use egui::{Color32, Rect, Response, Sense, Ui, pos2, vec2};

use crate::core::colormap::{Colormap, ColormapName};
use crate::widget::fusion_slider::{blend, groove_coverage, paint_pixels};
use crate::widget::icons;
use crate::widget::palette::QtPalette;
use crate::widget::qt_color::{Hsv, gradient, groove_color, over};

/// silx `RangeSlider._SLIDER_WIDTH`: width of one handle, in pixels.
const SLIDER_WIDTH: i32 = 10;
/// The buttons whose being down makes `QMouseEvent::buttons` more than the
/// left one.
const OTHER_BUTTONS: [egui::PointerButton; 4] = [
    egui::PointerButton::Secondary,
    egui::PointerButton::Middle,
    egui::PointerButton::Extra1,
    egui::PointerButton::Extra2,
];
/// silx `setMinimumSize` / `setMaximumHeight`.
const MIN_WIDTH: i32 = 50;
const HEIGHT: i32 = 20;
/// silx `sizeHint` width.
const SIZE_HINT_WIDTH: i32 = 200;
/// silx `RangeSlider._PIXMAP_VOFFSET`: vertical groove pixmap offset.
const PIXMAP_VOFFSET: i32 = 7;
/// silx `drawRangeSliderBackground`'s `backgroundRect` height.
const GROOVE_HEIGHT: usize = 8;

/// Antialiased (fill, pen) coverage of the first three columns of Fusion's
/// radius 2 progress groove, rows 0 to 2 then the last three, read from Qt's
/// raster engine (white on black).
const PROGRESS_LEFT: [[[u8; 6]; 2]; 3] = [
    [[0, 52, 125, 125, 51, 0], [0, 139, 191, 191, 135, 0]],
    [[52, 253, 255, 255, 253, 52], [139, 155, 0, 0, 156, 137]],
    [[125, 255, 255, 255, 255, 125], [191, 0, 0, 0, 0, 191]],
];
/// The same for the last three columns.
const PROGRESS_RIGHT: [[[u8; 6]; 2]; 3] = [
    [[125, 255, 255, 255, 255, 125], [191, 0, 0, 0, 0, 191]],
    [[51, 253, 255, 255, 253, 51], [135, 156, 0, 0, 157, 133]],
    [[0, 52, 125, 125, 51, 0], [0, 137, 191, 191, 133, 0]],
];
/// The same for the columns between.
const PROGRESS_MID: [[u8; 6]; 2] = [[128, 255, 255, 255, 255, 128], [255, 0, 0, 0, 0, 255]];

/// (fill, pen) coverage at column `x` of `len` and row `y` of `rows`.
fn progress_coverage(x: usize, len: usize, y: usize, rows: usize) -> (u8, u8) {
    let [fill, pen] = match x {
        _ if x + 3 >= len => PROGRESS_RIGHT[x + 3 - len],
        0..3 => PROGRESS_LEFT[x],
        _ => PROGRESS_MID,
    };
    match y {
        0..3 => (fill[y], pen[y]),
        _ if y + 3 >= rows => (fill[y + 6 - rows], pen[y + 6 - rows]),
        // The straight sides: half covered in the first and last columns.
        _ if x == 0 || x + 1 == len => (128, 255),
        _ => (255, 0),
    }
}

/// The uploaded groove pixmap (`TextureHandle` has no `Debug`).
#[derive(Clone)]
struct GrooveTexture(egui::TextureHandle);

impl std::fmt::Debug for GrooveTexture {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("GrooveTexture")
    }
}

/// The two handles.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Handle {
    First,
    Second,
}

/// A rejected range (silx raises `ValueError`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RangeSliderError {
    /// `min` and `max` are equal.
    EqualMinMax,
    /// A position count must be higher than 1.
    PositionCount,
}

impl std::fmt::Display for RangeSliderError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::EqualMinMax => f.write_str("min and max must be different"),
            Self::PositionCount => f.write_str("Position count must be higher than 1"),
        }
    }
}

impl std::error::Error for RangeSliderError {}

/// silx `RangeSlider`: a slider with two handles selecting a sub-range
/// `[first, second]` of `[minimum, maximum]`.
#[derive(Clone, Debug)]
pub struct RangeSlider {
    position_count: Option<u32>,
    first: f64,
    second: f64,
    min: f64,
    max: f64,
    /// Widget width in pixels; with no position count the positions are
    /// pixel columns (silx `__getCurrentPositionCount`).
    width: i32,
    moving: Option<Handle>,
    focus: Option<Handle>,
    /// silx `__pixmap`: the image shown in the groove, if any.
    pixmap: Option<egui::ColorImage>,
    /// The uploaded form of [`Self::pixmap`], made on first draw.
    texture: Option<GrooveTexture>,
}

impl Default for RangeSlider {
    fn default() -> Self {
        Self::new()
    }
}

impl RangeSlider {
    /// Range `[0, 1]` with both handles at the ends.
    pub fn new() -> Self {
        Self {
            position_count: None,
            first: 0.0,
            second: 1.0,
            min: 0.0,
            max: 1.0,
            width: SIZE_HINT_WIDTH,
            moving: None,
            focus: None,
            pixmap: None,
            texture: None,
        }
    }

    // ---- groove pixmap ----

    /// silx `getGroovePixmap`.
    pub fn groove_pixmap(&self) -> Option<&egui::ColorImage> {
        self.pixmap.as_ref()
    }

    /// silx `setGroovePixmap`; `None` unsets it.
    pub fn set_groove_pixmap(&mut self, pixmap: Option<egui::ColorImage>) {
        self.pixmap = pixmap;
        self.texture = None;
    }

    /// silx `setGroovePixmapFromProfile`: one pixel per profile value, coloured
    /// by `colormap` (default: autoscaled gray). `None` or an empty profile
    /// unsets the pixmap. (silx calls the nonexistent `setSliderPixmap` there
    /// and raises; unsetting is its evident intent.)
    pub fn set_groove_pixmap_from_profile(
        &mut self,
        profile: Option<&[f64]>,
        colormap: Option<&Colormap>,
    ) {
        let Some(profile) = profile.filter(|p| !p.is_empty()) else {
            self.set_groove_pixmap(None);
            return;
        };
        let default;
        let colormap = match colormap {
            Some(colormap) => colormap,
            None => {
                default = Colormap::autoscale(ColormapName::Gray);
                &default
            }
        };
        let pixels = colormap
            .apply_to_data(profile, None)
            .into_iter()
            .map(|[r, g, b, _]| Color32::from_rgb(r, g, b))
            .collect();
        self.set_groove_pixmap(Some(egui::ColorImage::new([profile.len(), 1], pixels)));
    }

    /// silx `__pixMapRect`: the inclusive `(left, top, right, bottom)` the
    /// pixmap frame encloses.
    fn pixmap_rect(&self) -> (i32, i32, i32, i32) {
        let (l, r) = self.slider_area();
        (l, PIXMAP_VOFFSET, r - 1, HEIGHT - 1 - PIXMAP_VOFFSET)
    }

    // ---- model ----

    fn current_position_count(&self) -> i64 {
        match self.position_count {
            Some(n) => i64::from(n),
            None => i64::from((self.width - SLIDER_WIDTH).max(2)),
        }
    }

    fn position_to_value(&self, position: i64) -> f64 {
        let max_pos = (self.current_position_count() - 1) as f64;
        self.min + (self.max - self.min) * position as f64 / max_pos
    }

    /// silx `int(0.5 + maxPos * (v - min) / (max - min))` (truncating).
    fn value_to_position(&self, value: f64) -> i64 {
        let max_pos = (self.current_position_count() - 1) as f64;
        (0.5 + max_pos * (value - self.min) / (self.max - self.min)) as i64
    }

    /// silx `getPositionCount`.
    pub fn position_count(&self) -> Option<u32> {
        self.position_count
    }

    /// silx `setPositionCount`: `None` allows any value; the handle values
    /// are adjusted.
    pub fn set_position_count(&mut self, count: Option<u32>) -> Result<(), RangeSliderError> {
        if count != self.position_count {
            if count.is_some_and(|n| n <= 1) {
                return Err(RangeSliderError::PositionCount);
            }
            self.position_count = count;
            self.apply_values(self.first, self.second);
        }
        Ok(())
    }

    /// silx `getMinimum`.
    pub fn minimum(&self) -> f64 {
        self.min
    }

    /// silx `getMaximum`.
    pub fn maximum(&self) -> f64 {
        self.max
    }

    /// silx `getRange`.
    pub fn range(&self) -> (f64, f64) {
        (self.min, self.max)
    }

    /// silx `setMinimum`: raises the maximum when it would be lower.
    pub fn set_minimum(&mut self, minimum: f64) -> Result<(), RangeSliderError> {
        if minimum == self.max {
            return Err(RangeSliderError::EqualMinMax);
        }
        if minimum != self.min {
            if minimum > self.max {
                self.max = minimum;
            }
            self.min = minimum;
            self.apply_values(self.first, self.second);
        }
        Ok(())
    }

    /// silx `setMaximum`: lowers the minimum when it would be higher.
    pub fn set_maximum(&mut self, maximum: f64) -> Result<(), RangeSliderError> {
        if maximum == self.min {
            return Err(RangeSliderError::EqualMinMax);
        }
        if maximum != self.max {
            if maximum < self.min {
                self.min = maximum;
            }
            self.max = maximum;
            self.apply_values(self.first, self.second);
        }
        Ok(())
    }

    /// silx `setRange`: the handle values are clipped to the new range.
    pub fn set_range(&mut self, minimum: f64, maximum: f64) -> Result<(), RangeSliderError> {
        if minimum == maximum {
            return Err(RangeSliderError::EqualMinMax);
        }
        if minimum != self.min || maximum != self.max {
            self.min = minimum;
            self.max = maximum.max(minimum);
            self.apply_values(self.first, self.second);
        }
        Ok(())
    }

    fn clip_first(&self, value: f64, max: f64) -> f64 {
        let value = value.max(self.min).min(max);
        if self.position_count.is_some() {
            self.position_to_value(self.value_to_position(value))
        } else {
            value
        }
    }

    fn clip_second(&self, value: f64) -> f64 {
        let value = value.max(self.first).min(self.max);
        if self.position_count.is_some() {
            self.position_to_value(self.value_to_position(value))
        } else {
            value
        }
    }

    /// silx `getFirstValue`.
    pub fn first_value(&self) -> f64 {
        self.first
    }

    /// silx `getSecondValue`.
    pub fn second_value(&self) -> f64 {
        self.second
    }

    /// silx `getValues`.
    pub fn values(&self) -> (f64, f64) {
        (self.first, self.second)
    }

    /// silx `setFirstValue`; returns whether the value changed.
    pub fn set_first_value(&mut self, value: f64) -> bool {
        let value = self.clip_first(value, self.second);
        let changed = value != self.first;
        self.first = value;
        changed
    }

    /// silx `setSecondValue`; returns whether the value changed.
    pub fn set_second_value(&mut self, value: f64) -> bool {
        let value = self.clip_second(value);
        let changed = value != self.second;
        self.second = value;
        changed
    }

    /// silx `setValues`: first is clipped to `[minimum, maximum]`, second to
    /// `[first, maximum]`; returns whether either changed.
    pub fn set_values(&mut self, first: f64, second: f64) -> bool {
        self.apply_values(first, second)
    }

    /// silx `__setValues`.
    fn apply_values(&mut self, first: f64, second: f64) -> bool {
        let first = self.clip_first(first, self.max);
        // `clip_second` reads the current `first`, as silx does.
        let second = self.clip_second(second);
        let changed = (self.first, self.second) != (first, second);
        self.first = first;
        self.second = second;
        changed
    }

    /// silx `getFirstPosition`.
    pub fn first_position(&self) -> i64 {
        self.value_to_position(self.first)
    }

    /// silx `getSecondPosition`.
    pub fn second_position(&self) -> i64 {
        self.value_to_position(self.second)
    }

    /// silx `getPositions`.
    pub fn positions(&self) -> (i64, i64) {
        (self.first_position(), self.second_position())
    }

    /// silx `setFirstPosition`.
    pub fn set_first_position(&mut self, position: i64) -> bool {
        self.set_first_value(self.position_to_value(position))
    }

    /// silx `setSecondPosition`.
    pub fn set_second_position(&mut self, position: i64) -> bool {
        self.set_second_value(self.position_to_value(position))
    }

    /// silx `setPositions`.
    pub fn set_positions(&mut self, first: i64, second: i64) -> bool {
        self.set_values(
            self.position_to_value(first),
            self.position_to_value(second),
        )
    }

    // ---- geometry (silx integer QRects: (left, right) inclusive) ----

    /// silx `__drawArea`: `(left, right)`.
    fn draw_area(&self) -> (i32, i32) {
        (SLIDER_WIDTH, self.width - 1 - SLIDER_WIDTH)
    }

    /// silx `__sliderAreaRect`: `(left, right)`.
    fn slider_area(&self) -> (i32, i32) {
        let (l, r) = self.draw_area();
        (l + SLIDER_WIDTH / 2, r - SLIDER_WIDTH / 2 + 1)
    }

    /// silx `__sliderRect`: the handle's `(left, right)`.
    fn handle_x(&self, handle: Handle) -> (i32, i32) {
        let (offset, position) = match handle {
            Handle::First => (-SLIDER_WIDTH, self.first_position()),
            Handle::Second => (0, self.second_position()),
        };
        let (l, r) = self.slider_area();
        let max_pos = self.current_position_count() - 1;
        let x_offset = ((r - l) as i64 * position / max_pos) as i32;
        let x = l + x_offset + offset;
        (x, x + SLIDER_WIDTH - 1)
    }

    /// silx `__xPixelToPosition`.
    fn x_to_position(&self, x: i32) -> i64 {
        let (l, r) = self.slider_area();
        let max_pos = (self.current_position_count() - 1) as f64;
        let position = max_pos * f64::from(x - l) / f64::from(r - l);
        (position + 0.5) as i64
    }

    fn handle_at(&self, x: i32) -> Option<Handle> {
        [Handle::First, Handle::Second].into_iter().find(|&h| {
            let (l, r) = self.handle_x(h);
            (l..=r).contains(&x)
        })
    }

    /// silx `mouseMoveEvent` for the pointer at widget-local `x`.
    fn drag_to(&mut self, x: i32) -> bool {
        let delta = SLIDER_WIDTH / 2;
        match self.moving {
            Some(Handle::First) => {
                let p = self.x_to_position(x + delta);
                self.set_first_position(p)
            }
            Some(Handle::Second) => {
                let p = self.x_to_position(x - delta);
                self.set_second_position(p)
            }
            None => false,
        }
    }

    /// silx `keyPressEvent` Left/Down (`-1`) and Right/Up (`+1`).
    fn step_focused(&mut self, step: i64) -> bool {
        match self.focus {
            Some(Handle::First) => self.set_first_position(self.first_position() + step),
            Some(Handle::Second) => self.set_second_position(self.second_position() + step),
            None => false,
        }
    }

    // ---- widget ----

    /// Draw the slider across the available width (silx `sizeHint` when that
    /// is unbounded) and handle the pointer and keys.
    /// The response is marked changed when the user moved a handle.
    pub fn show(&mut self, ui: &mut Ui) -> Response {
        let available = ui.available_width();
        let width = if available.is_finite() {
            (available as i32).max(MIN_WIDTH)
        } else {
            SIZE_HINT_WIDTH
        };
        self.width = width;
        let (id, rect) = ui.allocate_space(vec2(width as f32, HEIGHT as f32));
        // silx `ClickFocus`: a focus stop only while a click's focus is on it,
        // so `Tab` never arrives here but still leads on.
        let mut sense = Sense::CLICK | Sense::DRAG;
        if ui.memory(|m| m.has_focus(id)) {
            sense |= Sense::focusable_noninteractive();
        }
        let mut response = ui.interact(rect, id, sense);
        let enabled = ui.is_enabled();
        if self.texture.is_none()
            && let Some(image) = &self.pixmap
        {
            self.texture = Some(GrooveTexture(ui.ctx().load_texture(
                "rsplot-range-slider-groove",
                image.clone(),
                egui::TextureOptions::NEAREST,
            )));
        }
        let local_x = |p: egui::Pos2| (p.x - rect.left()).floor() as i32;
        let mut changed = false;

        if enabled {
            // In event order: silx moves a handle in `mouseMoveEvent` only,
            // never on the press, and the release ends the drag.
            let events = ui.input(|i| i.events.clone());
            // Whether each other button is down: what its first event of this
            // pass changes, else what it is now.
            let mut others = OTHER_BUTTONS.map(|other| {
                let first = events.iter().find_map(|event| match event {
                    egui::Event::PointerButton {
                        button, pressed, ..
                    } if *button == other => Some(!pressed),
                    _ => None,
                });
                first.unwrap_or_else(|| ui.input(|i| i.pointer.button_down(other)))
            });
            for event in events {
                match event {
                    egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed: true,
                        ..
                    } if response.hover_pos().is_some() && others == [false; 4] => {
                        let picked = self.handle_at(local_x(pos));
                        self.moving = picked;
                        self.focus = picked;
                        if picked.is_some() {
                            response.request_focus();
                            // The focused id needs its accessibility node
                            // in this pass already.
                            ui.interact(rect, id, Sense::focusable_noninteractive());
                        }
                    }
                    egui::Event::PointerMoved(pos) => changed |= self.drag_to(local_x(pos)),
                    egui::Event::PointerButton {
                        button: egui::PointerButton::Primary,
                        pressed: false,
                        ..
                    } => self.moving = None,
                    egui::Event::PointerButton {
                        button, pressed, ..
                    } => {
                        if let Some(at) = OTHER_BUTTONS.iter().position(|&b| b == button) {
                            others[at] = pressed;
                        }
                    }
                    _ => {}
                }
            }
            // A release egui reports without its event, as on focus loss.
            if !ui.input(|i| i.pointer.primary_down()) {
                self.moving = None;
            }
            if response.has_focus() && self.focus.is_some() {
                // Accepted keys, not egui's focus navigation.
                let arrows = egui::EventFilter {
                    horizontal_arrows: true,
                    vertical_arrows: true,
                    ..Default::default()
                };
                ui.memory_mut(|m| m.set_focus_lock_filter(response.id, arrows));
                let mut steps = Vec::new();
                ui.input_mut(|i| {
                    i.events.retain(|event| {
                        let egui::Event::Key {
                            key,
                            pressed: true,
                            modifiers,
                            ..
                        } = event
                        else {
                            return true;
                        };
                        let step = match key {
                            egui::Key::ArrowLeft | egui::Key::ArrowDown => -1,
                            egui::Key::ArrowRight | egui::Key::ArrowUp => 1,
                            _ => return true,
                        };
                        if modifiers.is_none() {
                            steps.push(step);
                        }
                        !modifiers.is_none()
                    });
                });
                for step in steps {
                    changed |= self.step_focused(step);
                }
            } else if self.focus.is_some() && self.moving.is_none() {
                self.focus = None; // silx focusOutEvent
            }
        }
        if changed {
            response.mark_changed();
        }
        if ui.is_rect_visible(rect) {
            self.paint(ui, rect, &response, enabled);
        }
        response
    }

    fn paint(&self, ui: &Ui, rect: Rect, response: &Response, enabled: bool) {
        if self.pixmap.is_some() {
            self.paint_groove_pixmap(ui, rect, enabled);
        } else {
            self.paint_background(ui, rect);
        }
        self.paint_handles(ui, rect, response, enabled);
    }

    /// silx `paintEvent` with a groove pixmap: a progress-bar groove, a
    /// one-pixel frame, and (enabled only) the pixmap itself.
    fn paint_groove_pixmap(&self, ui: &Ui, rect: Rect, enabled: bool) {
        let (dl, dr) = self.draw_area();
        self.paint_progress_groove(ui, rect);
        let painter = ui.painter();
        let (l, t, r, b) = self.pixmap_rect();
        let frame = Rect::from_min_max(
            pos2(
                rect.left() + (l - 1) as f32 + 0.5,
                rect.top() + (t - 1) as f32 + 0.5,
            ),
            pos2(
                rect.left() + (r + 1) as f32 + 0.5,
                rect.top() + (b + 2) as f32 + 0.5,
            ),
        );
        let color = if enabled {
            Color32::BLACK
        } else {
            Color32::GRAY
        };
        painter.rect_stroke(
            frame,
            0.0,
            egui::Stroke::new(1.0, color),
            egui::StrokeKind::Middle,
        );
        if enabled && let Some(texture) = &self.texture {
            let target = Rect::from_min_max(
                pos2(
                    rect.left() + (dl + SLIDER_WIDTH / 2) as f32,
                    rect.top() + PIXMAP_VOFFSET as f32,
                ),
                pos2(
                    rect.left() + (dr - SLIDER_WIDTH / 2 + 1) as f32,
                    rect.top() + (HEIGHT - PIXMAP_VOFFSET + 1) as f32,
                ),
            );
            painter.image(
                texture.0.id(),
                target,
                Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
                Color32::WHITE,
            );
        }
    }

    /// Fusion's `CE_ProgressBarGroove` (qfusionstyle.cpp:1122-1141) over
    /// the draw area: a Base rounded rect of radius 2 in the outline pen and
    /// the `topShadow` row inside it.
    fn paint_progress_groove(&self, ui: &Ui, rect: Rect) {
        let colors = QtPalette::of(ui.visuals());
        let (dl, dr) = self.draw_area();
        let len = (dr - dl + 1).max(0) as usize;
        let rows = HEIGHT as usize;
        let window = [colors.window.r(), colors.window.g(), colors.window.b()];
        let base = ui.visuals().extreme_bg_color;
        let base = [base.r(), base.g(), base.b()];
        let outline = Hsv::of(colors.window).darker(140).rgb8();
        let mut px = vec![window; len * rows];
        for y in 0..rows {
            for x in 0..len {
                let p = &mut px[y * len + x];
                let (fill_cov, pen_cov) = progress_coverage(x, len, y, rows);
                blend(p, base, 255, fill_cov);
                blend(p, outline, 255, pen_cov);
                if y == 1 && (1..len - 1).contains(&x) {
                    blend(p, [0; 3], 18, u8::MAX);
                }
            }
        }
        let px: Vec<Color32> = px
            .into_iter()
            .map(|c| Color32::from_rgb(c[0], c[1], c[2]))
            .collect();
        let min = rect.min + vec2(dl as f32, 0.0);
        paint_pixels(ui, &px, len, colors.window, |x0, y, x1| {
            Rect::from_min_max(
                min + vec2(x0 as f32, y as f32),
                min + vec2(x1 as f32, y as f32 + 1.0),
            )
        });
    }

    /// silx `drawRangeSliderBackground`: the 8 px groove centred on the draw
    /// area, then the highlight from one handle's centre to the other's. The
    /// handles cover both ends of that band, so only its rows are painted.
    fn paint_background(&self, ui: &Ui, rect: Rect) {
        let colors = QtPalette::of(ui.visuals());
        let (dl, dr) = self.draw_area();
        let len = (dr - dl + 1).max(0) as usize;
        let window = [colors.window.r(), colors.window.g(), colors.window.b()];
        let outline = Hsv::of(colors.window).darker(140).rgb8();
        let groove = groove_color(colors.button);
        let (first, second) = (groove.darker(110).rgb16(), groove.lighter(110).rgb16());
        let highlight = Hsv::of(colors.highlight);
        let pen = highlight.rgb8();
        let (lit_first, lit_second) = (highlight.rgb16(), highlight.lighter(130).rgb16());
        let centre = |handle| self.handle_x(handle).0 + (SLIDER_WIDTH - 1) / 2 - dl;
        let band = centre(Handle::First) + 1..centre(Handle::Second);

        let mut px = vec![window; len * GROOVE_HEIGHT];
        for y in 0..GROOVE_HEIGHT {
            // Both gradients run from the groove rect's top to its bottom.
            let t = y as f64 / (GROOVE_HEIGHT - 1) as f64;
            let fill = gradient(first, second, t);
            let lit = gradient(lit_first, lit_second, t);
            for x in 0..len {
                let p = &mut px[y * len + x];
                let (fill_cov, pen_cov) = groove_coverage(x, len, y, GROOVE_HEIGHT);
                blend(p, fill, 255, fill_cov);
                blend(p, outline, 255, pen_cov);
                if band.contains(&(x as i32)) {
                    match y {
                        1 | 6 => *p = pen,
                        2 | 5 => *p = over(lit, [255; 3], 30, 255),
                        3 | 4 => *p = lit,
                        _ => {}
                    }
                }
            }
        }
        let px: Vec<Color32> = px
            .into_iter()
            .map(|c| Color32::from_rgb(c[0], c[1], c[2]))
            .collect();
        // `QRect::moveCenter` on the draw area's centre row.
        let top = (HEIGHT - 1) / 2 - (GROOVE_HEIGHT as i32 - 1) / 2;
        let min = rect.min + vec2(dl as f32, top as f32);
        paint_pixels(ui, &px, len, colors.window, |x0, y, x1| {
            Rect::from_min_max(
                min + vec2(x0 as f32, y as f32),
                min + vec2(x1 as f32, y as f32 + 1.0),
            )
        });
    }

    fn paint_handles(&self, ui: &Ui, rect: Rect, response: &Response, enabled: bool) {
        let x_at = |x: i32| rect.left() + x as f32;
        let hover_x = response
            .hover_pos()
            .map(|p| (p.x - rect.left()).floor() as i32);
        for (handle, icon) in [(Handle::First, "previous"), (Handle::Second, "next")] {
            let (l, r) = self.handle_x(handle);
            let h_rect =
                Rect::from_min_max(pos2(x_at(l), rect.top()), pos2(x_at(r + 1), rect.bottom()));
            let hovered = enabled
                && (self.moving == Some(handle)
                    || (self.moving.is_none() && hover_x.is_some_and(|x| (l..=r).contains(&x))));
            // silx never sets `State_Sunken`, not even on the moving handle,
            // and `ClickFocus` never shows Fusion's keyboard focus outline.
            icons::paint_button_panel(ui, h_rect, enabled, hovered);
            // `iconSize` 7x14 holds a 7 px square, which `CE_PushButtonLabel`
            // places by integer division.
            let side = (h_rect.width().min(h_rect.height()) * 0.7).floor();
            let margin = |extent: f32| ((extent - side) / 2.0).floor();
            let icon_min = h_rect.min + vec2(margin(h_rect.width()), margin(h_rect.height()));
            let mode = if enabled {
                icons::IconMode::Normal
            } else {
                icons::IconMode::Disabled
            };
            icons::paint_icon(
                ui,
                Rect::from_min_size(icon_min, vec2(side, side)),
                icon,
                mode,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::widget::palette::FusionEnabled;

    /// silx `paintEvent` draws both handles with `CE_PushButton`, idle ones
    /// too: columns 0 and 1 of a handle in silx's grab (Fusion, window 239).
    #[test]
    fn idle_handles_are_fusion_push_buttons() {
        let img = render(slider(0.0, 1.0), true);
        let edge: [u8; 20] = [
            239, 203, 190, 171, 171, 171, 171, 171, 171, 171, 171, 171, 171, 171, 171, 171, 171,
            188, 203, 239,
        ];
        let inner: [u8; 20] = [
            203, 204, 252, 251, 251, 250, 249, 248, 247, 246, 245, 244, 244, 243, 242, 241, 240,
            238, 197, 202,
        ];
        for left in [5, 185] {
            assert_eq!(column(&img, left, 0..20), edge.map(|v| [v; 3]));
            assert_eq!(column(&img, left + 1, 0..20), inner.map(|v| [v; 3]));
        }
    }

    /// `CE_PushButtonLabel` centres the 7 px icon by integer division
    /// (qcommonstyle.cpp, `iconRect`): one handle row of each arrow in silx's
    /// grab, where the first handle is at x 5 and the second at x 185.
    #[test]
    fn handle_icons_are_centred_by_integer_division() {
        let img = render(slider(0.0, 1.0), true);
        let dark = |left: usize| {
            let pixels = (left + 1..left + 9)
                .flat_map(|x| (5..15).map(move |y| (x, y)))
                .filter(|&(x, y)| img[y * 200 + x][0] < 60);
            let xs: Vec<usize> = pixels.clone().map(|(x, _)| x - left).collect();
            let ys: Vec<usize> = pixels.map(|(_, y)| y).collect();
            (
                xs.iter().copied().min().zip(xs.iter().copied().max()),
                ys.iter().copied().min().zip(ys.iter().copied().max()),
            )
        };
        assert_eq!(dark(5), (Some((3, 5)), Some((8, 10))));
        assert_eq!(dark(185), (Some((3, 5)), Some((8, 10))));
    }

    /// silx `drawRangeSliderBackground` rows 6 to 13 in silx's grabs: the
    /// antialiased ends, the outlined groove and the highlight band.
    #[test]
    fn the_groove_is_silx_rounded_gradient_and_highlight_band() {
        let gray = |v: [u8; 8]| v.map(|v| [v; 3]).to_vec();
        let blue = [
            [239, 239, 239],
            [48, 140, 198],
            [77, 164, 219],
            [55, 158, 222],
            [57, 164, 231],
            [83, 179, 241],
            [48, 140, 198],
            [239, 239, 239],
        ];
        let off = [239, 145, 169, 164, 170, 185, 145, 239];
        for (enabled, band) in [(true, blue.to_vec()), (false, gray(off))] {
            let mut s = slider(0.0, 1.0);
            s.set_values(0.2, 0.8);
            let img = render(s, enabled);
            for (x, want) in [
                (10, [239; 8]),
                (11, [239, 220, 183, 171, 171, 185, 222, 239]),
                (12, [239, 182, 208, 214, 220, 226, 185, 239]),
                (25, [239, 171, 208, 214, 220, 226, 171, 239]),
                (187, [239, 182, 208, 214, 220, 226, 186, 239]),
                (188, [239, 220, 183, 171, 171, 185, 223, 239]),
                (189, [239; 8]),
            ] {
                // Qt's coverage of the corner pixels differs by up to 8/255
                // with the groove's width: one grey level.
                let corner = [11, 12, 187, 188].contains(&x);
                let tolerance = u8::from(corner);
                let got = column(&img, x, 6..14);
                assert!(
                    got.iter()
                        .zip(gray(want))
                        .all(|(g, w)| g[0].abs_diff(w[0]) <= tolerance),
                    "column {x} {enabled}: {got:?} {want:?}"
                );
            }
            assert_eq!(column(&img, 100, 6..14), band, "band {enabled}");
        }
    }

    /// silx draws the pixmap over `CE_ProgressBarGroove`: radius 2 corners
    /// and the inner shadow row. Rows 0 to 2 and 17 to 19 of silx's grab.
    #[test]
    fn the_pixmap_sits_in_a_fusion_progress_groove() {
        let mut s = slider(0.0, 1.0);
        s.set_values(0.2, 0.8);
        s.set_groove_pixmap_from_profile(Some(&[0.0, 1.0]), None);
        let img = render(s, true);
        for (x, top, bottom) in [
            (10, [239, 203, 190], [190, 205, 239]),
            (11, [203, 191, 255], [255, 204, 204]),
            (12, [190, 237, 255], [255, 255, 190]),
            (13, [171, 237, 255], [255, 255, 171]),
            (186, [171, 237, 255], [255, 255, 171]),
            (187, [190, 237, 255], [255, 255, 190]),
            (188, [205, 190, 255], [255, 203, 205]),
            (189, [239, 204, 190], [190, 205, 239]),
        ] {
            let got = [column(&img, x, 0..3), column(&img, x, 17..20)].concat();
            let want = [top, bottom].concat();
            assert!(
                got.iter().zip(&want).all(|(g, &w)| g[0].abs_diff(w) <= 2),
                "column {x}: {got:?} {want:?}"
            );
        }
    }

    /// `slider` shown 200 px wide at the window origin, rendered.
    fn render(mut slider: RangeSlider, enabled: bool) -> Vec<[u8; 3]> {
        use egui_kittest::wgpu::WgpuTestRenderer;
        let rs = crate::test_util::render_state();
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .with_size(vec2(200.0, 20.0))
            .with_pixels_per_point(1.0)
            .renderer(WgpuTestRenderer::from_render_state(rs))
            .build_ui(move |ui| {
                let rect = Rect::from_min_size(egui::Pos2::ZERO, vec2(200.0, 20.0));
                ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
                    ui.fusion_enabled_ui(enabled, |ui| slider.show(ui));
                });
            });
        h.ctx.set_visuals(crate::widget::palette::fusion_visuals());
        h.run();
        let img = h.render().expect("headless wgpu render");
        img.pixels().map(|p| [p.0[0], p.0[1], p.0[2]]).collect()
    }

    fn column(pixels: &[[u8; 3]], x: usize, ys: std::ops::Range<usize>) -> Vec<[u8; 3]> {
        ys.map(|y| pixels[y * 200 + x]).collect()
    }

    #[test]
    fn groove_pixmap_from_profile_colours_one_pixel_per_value() {
        let mut s = RangeSlider::new();
        assert!(s.groove_pixmap().is_none());
        s.set_groove_pixmap_from_profile(Some(&[0.0, 5.0, 10.0]), None);
        let image = s.groove_pixmap().expect("pixmap set");
        assert_eq!(image.resolution(), [3, 1]);
        let gray = |c: Color32| c.r();
        assert_eq!(gray(image.pixels()[0]), 0);
        assert_eq!(gray(image.pixels()[2]), 255);
        assert!(gray(image.pixels()[1]) > 100 && gray(image.pixels()[1]) < 160);
        // None and an empty profile unset it.
        s.set_groove_pixmap_from_profile(Some(&[]), None);
        assert!(s.groove_pixmap().is_none());
        s.set_groove_pixmap_from_profile(Some(&[1.0, 2.0]), None);
        s.set_groove_pixmap_from_profile(None, None);
        assert!(s.groove_pixmap().is_none());
        s.set_groove_pixmap(Some(egui::ColorImage::filled([2, 2], Color32::RED)));
        assert_eq!(s.groove_pixmap().unwrap().resolution(), [2, 2]);
        s.set_groove_pixmap(None);
        assert!(s.groove_pixmap().is_none());
    }

    // silx __pixMapRect: the slider area less 7px above and below, 1px right.
    #[test]
    fn pixmap_rect_follows_the_slider_area() {
        let s = RangeSlider::new();
        // width 200: draw area (10, 189), slider area (15, 185).
        assert_eq!(s.pixmap_rect(), (15, 7, 184, 12));
    }

    // The pixmap is uploaded and drawn, enabled and disabled, without a panic.
    #[test]
    fn shows_with_a_groove_pixmap() {
        for enabled in [true, false] {
            let mut s = RangeSlider::new();
            s.set_groove_pixmap_from_profile(Some(&[0.0, 1.0, 2.0, 3.0]), None);
            let mut harness = egui_kittest::Harness::builder()
                .with_accessibility_check(false)
                .build_ui(|ui| {
                    ui.fusion_enabled_ui(enabled, |ui| s.show(ui));
                });
            harness.run();
            drop(harness);
            assert!(s.texture.is_some());
        }
    }

    fn slider(min: f64, max: f64) -> RangeSlider {
        let mut s = RangeSlider::new();
        s.set_range(min, max).unwrap();
        s.set_values(min, max);
        s
    }

    #[test]
    fn range_clips_the_handle_values_and_rejects_equal_bounds() {
        let mut s = RangeSlider::new();
        s.set_range(2.0, 6.0).unwrap();
        s.set_values(3.0, 4.0);
        s.set_range(3.5, 10.0).unwrap();
        assert_eq!(s.values(), (3.5, 4.0));
        assert_eq!(s.set_range(1.0, 1.0), Err(RangeSliderError::EqualMinMax));
        assert_eq!(s.set_minimum(10.0), Err(RangeSliderError::EqualMinMax));
        assert_eq!(s.range(), (3.5, 10.0));
    }

    #[test]
    fn minimum_above_maximum_raises_the_maximum() {
        let mut s = slider(0.0, 1.0);
        s.set_minimum(5.0).unwrap();
        assert_eq!(s.range(), (5.0, 5.0));
        let mut s = slider(0.0, 1.0);
        s.set_maximum(-2.0).unwrap();
        assert_eq!(s.range(), (-2.0, -2.0));
    }

    #[test]
    fn handles_cannot_cross() {
        let mut s = slider(0.0, 10.0);
        s.set_first_value(4.0);
        s.set_second_value(2.0);
        assert_eq!(s.values(), (4.0, 4.0));
        s.set_second_value(8.0);
        s.set_first_value(9.0);
        assert_eq!(s.values(), (8.0, 8.0));
    }

    #[test]
    fn position_count_snaps_values_to_steps() {
        let mut s = slider(0.0, 10.0);
        s.set_position_count(Some(11)).unwrap();
        s.set_values(2.4, 7.6);
        assert_eq!(s.values(), (2.0, 8.0));
        assert_eq!(s.positions(), (2, 8));
        assert_eq!(
            s.set_position_count(Some(1)),
            Err(RangeSliderError::PositionCount)
        );
    }

    #[test]
    fn positions_are_pixel_columns_without_a_count() {
        // Width 200 -> 190 positions (silx `width - _SLIDER_WIDTH`).
        let mut s = slider(0.0, 189.0);
        s.set_positions(10, 100);
        assert_eq!(s.values(), (10.0, 100.0));
        assert_eq!(s.positions(), (10, 100));
    }

    #[test]
    fn handle_geometry_matches_silx_rects() {
        // width 200: slider area is x 15..=185; the first handle sits left of
        // its position, the second right of it.
        let s = slider(0.0, 1.0);
        assert_eq!(s.slider_area(), (15, 185));
        assert_eq!(s.handle_x(Handle::First), (5, 14));
        assert_eq!(s.handle_x(Handle::Second), (185, 194));
    }

    #[test]
    fn dragging_a_handle_moves_it_by_half_a_handle_offset() {
        let mut s = slider(0.0, 189.0);
        s.moving = Some(Handle::First);
        // Pointer at x = 60 -> position of pixel 65.
        assert!(s.drag_to(60));
        assert_eq!(s.first_position(), s.x_to_position(65));
        s.moving = Some(Handle::Second);
        s.drag_to(150);
        assert_eq!(s.second_position(), s.x_to_position(145));
    }

    #[test]
    fn handle_hit_test_picks_first_then_second() {
        let s = slider(0.0, 1.0);
        assert_eq!(s.handle_at(10), Some(Handle::First));
        assert_eq!(s.handle_at(190), Some(Handle::Second));
        assert_eq!(s.handle_at(100), None);
    }

    #[test]
    fn arrow_keys_step_the_focused_handle_by_one_position() {
        let mut s = slider(0.0, 189.0);
        s.set_positions(50, 100);
        s.focus = Some(Handle::Second);
        s.step_focused(-1);
        assert_eq!(s.positions(), (50, 99));
        s.focus = Some(Handle::First);
        s.step_focused(1);
        assert_eq!(s.positions(), (51, 99));
    }

    #[test]
    fn pointer_drag_and_arrow_keys_move_a_handle() {
        let s = std::rc::Rc::new(std::cell::RefCell::new(slider(0.0, 189.0)));
        let origin = std::rc::Rc::new(std::cell::Cell::new(egui::Pos2::ZERO));
        let (s2, o2) = (s.clone(), origin.clone());
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .with_size(vec2(300.0, 60.0))
            .build_ui(move |ui| {
                let r = ui
                    .allocate_ui(vec2(200.0, 20.0), |ui| s2.borrow_mut().show(ui))
                    .inner;
                o2.set(r.rect.min);
            });
        h.run();
        let at = |x: f32| origin.get() + vec2(x, 10.0);
        let button = |pressed| egui::Event::PointerButton {
            pos: at(190.0),
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        h.event(egui::Event::PointerMoved(at(190.0)));
        h.run();
        h.event(button(true));
        h.run();
        h.event(egui::Event::PointerMoved(at(120.0)));
        h.run();
        let moved = s.borrow().second_position();
        assert_eq!(moved, s.borrow().x_to_position(115));
        h.event(button(false));
        h.run();
        h.key_press(egui::Key::ArrowLeft);
        h.run();
        assert_eq!(s.borrow().second_position(), moved - 1);
        assert_eq!(s.borrow().first_position(), 0);
    }

    type Shared = std::rc::Rc<std::cell::RefCell<RangeSlider>>;

    /// `slider` shown 200 px wide at the window origin, between two buttons.
    fn harness(slider: RangeSlider) -> (Shared, egui_kittest::Harness<'static>) {
        let s = std::rc::Rc::new(std::cell::RefCell::new(slider));
        let shown = s.clone();
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .with_size(vec2(300.0, 100.0))
            .build_ui(move |ui| {
                let rect = Rect::from_min_size(pos2(0.0, 30.0), vec2(200.0, 20.0));
                ui.put(
                    Rect::from_min_size(pos2(0.0, 0.0), vec2(200.0, 20.0)),
                    egui::Button::new("a"),
                );
                ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
                    shown.borrow_mut().show(ui)
                });
                ui.put(
                    Rect::from_min_size(pos2(0.0, 60.0), vec2(200.0, 20.0)),
                    egui::Button::new("b"),
                );
            });
        h.run();
        (s, h)
    }

    fn button(x: f32, pressed: bool) -> egui::Event {
        egui::Event::PointerButton {
            pos: pos2(x, 40.0),
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        }
    }

    /// silx moves a handle in `mouseMoveEvent` only: a press leaves it alone.
    #[test]
    fn a_press_on_a_handle_does_not_move_it() {
        let (s, mut h) = harness(slider(0.0, 189.0));
        s.borrow_mut().set_positions(50, 100);
        h.run();
        // The left edge of the second handle, 5 px off its centre.
        let x = s.borrow().handle_x(Handle::Second).0 as f32;
        h.event(egui::Event::PointerMoved(pos2(x, 40.0)));
        h.event(button(x, true));
        h.run();
        assert_eq!(s.borrow().positions(), (50, 100));
        h.event(button(x, false));
        h.run();
        assert_eq!(s.borrow().positions(), (50, 100));
    }

    /// The move that precedes a release in one frame still reaches the handle,
    /// and a move after it does not.
    #[test]
    fn a_release_ends_the_drag_after_the_moves_before_it() {
        let (s, mut h) = harness(slider(0.0, 189.0));
        h.event(egui::Event::PointerMoved(pos2(190.0, 40.0)));
        h.event(button(190.0, true));
        h.run();
        h.event(egui::Event::PointerMoved(pos2(120.0, 40.0)));
        h.event(button(120.0, false));
        h.event(egui::Event::PointerMoved(pos2(60.0, 40.0)));
        h.run();
        let want = s.borrow().x_to_position(115);
        assert_eq!(s.borrow().second_position(), want);
    }

    /// silx `mousePressEvent` picks a handle only when `event.buttons()` is the
    /// left button alone (`RangeSlider.py:469`).
    #[test]
    fn a_press_while_another_button_is_held_is_ignored() {
        use egui::PointerButton::{Middle, Primary, Secondary};
        let other = |button, pressed| egui::Event::PointerButton {
            pos: pos2(190.0, 40.0),
            button,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        for held in [Secondary, Middle] {
            // The other button goes down a frame earlier, and in the same one.
            for apart in [true, false] {
                let (s, mut h) = harness(slider(0.0, 189.0));
                h.event(egui::Event::PointerMoved(pos2(190.0, 40.0)));
                h.event(other(held, true));
                if apart {
                    h.run();
                }
                h.event(other(Primary, true));
                h.run();
                h.event(egui::Event::PointerMoved(pos2(120.0, 40.0)));
                h.run();
                assert_eq!(s.borrow().positions(), (0, 189), "{held:?} {apart}");
            }
        }
        // Released again before the left press, it counts no more.
        let (s, mut h) = harness(slider(0.0, 189.0));
        h.event(egui::Event::PointerMoved(pos2(190.0, 40.0)));
        h.event(other(Secondary, true));
        h.event(other(Secondary, false));
        h.event(other(Primary, true));
        h.run();
        h.event(egui::Event::PointerMoved(pos2(120.0, 40.0)));
        h.run();
        let want = s.borrow().x_to_position(115);
        assert_eq!(s.borrow().second_position(), want);
    }

    /// silx `keyPressEvent`: with `NoModifier` only, once per key event, and
    /// accepted, so the arrows do not move the focus.
    #[test]
    fn the_arrows_step_the_handle_and_keep_the_focus() {
        use egui::{Key, Modifiers};
        let (s, mut h) = harness(slider(0.0, 189.0));
        s.borrow_mut().set_positions(50, 100);
        h.run();
        let x = s.borrow().handle_x(Handle::Second).0 as f32 + 4.0;
        h.event(egui::Event::PointerMoved(pos2(x, 40.0)));
        h.event(button(x, true));
        h.event(button(x, false));
        h.run();
        for key in [Key::ArrowDown, Key::ArrowDown, Key::ArrowUp, Key::ArrowLeft] {
            h.key_press(key);
            h.run();
        }
        assert_eq!(s.borrow().positions(), (50, 98));
        h.key_press_modifiers(Modifiers::SHIFT, Key::ArrowRight);
        h.run();
        assert_eq!(s.borrow().positions(), (50, 98));
        h.key_press(Key::ArrowRight);
        h.key_press(Key::ArrowRight);
        h.run();
        assert_eq!(s.borrow().positions(), (50, 100));
    }

    /// silx `setFocusPolicy(Qt.ClickFocus)`: `Tab` passes the slider by, and
    /// leaves it for its neighbours once a click has focused it.
    #[test]
    fn tab_does_not_reach_the_slider() {
        use egui::{Key, Modifiers};
        let s = std::rc::Rc::new(std::cell::RefCell::new(slider(0.0, 189.0)));
        let ids = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let slider_rect = std::sync::Arc::new(std::sync::Mutex::new(Rect::NOTHING));
        let (slider_in, ids_in) = (s.clone(), ids.clone());
        let slider_in_rect = slider_rect.clone();
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .with_size(egui::vec2(300.0, 100.0))
            .build_ui(move |ui| {
                let above = ui.button("above").id;
                let slider = slider_in.borrow_mut().show(ui);
                let below = ui.button("below").id;
                *ids_in.borrow_mut() = vec![above, slider.id, below];
                *slider_in_rect.lock().unwrap() = slider.rect;
            });
        h.run();
        let focused = |h: &egui_kittest::Harness| {
            let at = h.ctx.memory(|m| m.focused());
            ids.borrow().iter().position(|&id| Some(id) == at)
        };
        let tab = |h: &mut egui_kittest::Harness, modifiers| {
            h.key_press_modifiers(modifiers, Key::Tab);
            h.run();
        };
        let mut seen = Vec::new();
        for modifiers in [Modifiers::NONE, Modifiers::NONE, Modifiers::SHIFT] {
            tab(&mut h, modifiers);
            seen.push(focused(&h));
        }
        assert_eq!(seen, [Some(0), Some(2), Some(0)]);

        for (modifiers, neighbour) in [(Modifiers::NONE, 2), (Modifiers::SHIFT, 0)] {
            let rect = *slider_rect.lock().unwrap();
            let handle = s.borrow().handle_x(Handle::Second).0 as f32 + 4.0;
            let at = pos2(rect.left() + handle, rect.center().y);
            h.hover_at(at);
            h.drag_at(at);
            h.drop_at(at);
            h.run();
            assert_eq!(focused(&h), Some(1));
            tab(&mut h, modifiers);
            assert_eq!(focused(&h), Some(neighbour));
        }
    }

    /// silx `setMinimumSize(50, 20)` / `sizeHint` 200: in a layout a
    /// `QWidget` grows with the available width, it is not capped at the hint.
    #[test]
    fn the_slider_grows_with_the_available_width() {
        let width = std::rc::Rc::new(std::cell::Cell::new(0.0));
        let w = width.clone();
        let mut s = RangeSlider::new();
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .with_size(egui::vec2(600.0, 100.0))
            .build_ui(move |ui| {
                w.set(s.show(ui).rect.width());
            });
        h.run();
        assert!(width.get() > 500.0, "width {}", width.get());
    }

    /// silx `drawRangeSliderBackground` draws the selected-range band whatever
    /// the enabled state; only the style fades it.
    #[test]
    fn a_disabled_slider_still_draws_the_selected_range() {
        let rects = |enabled: bool| {
            let ctx = egui::Context::default();
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(300.0, 60.0))),
                ..Default::default()
            };
            let mut s = RangeSlider::new();
            let mut out = ctx.run_ui(input, |ui| {
                ui.fusion_enabled_ui(enabled, |ui| {
                    s.show(ui);
                });
            });
            out.textures_delta.clear();
            out.shapes
                .iter()
                .filter(|c| matches!(c.shape, egui::Shape::Rect(_)))
                .count()
        };
        assert_eq!(rects(false), rects(true));
    }
}
