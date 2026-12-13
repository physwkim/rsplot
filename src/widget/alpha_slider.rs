//! Alpha (opacity) slider.
//!
//! [`AlphaSlider`] mirrors silx `BaseAlphaSlider` (`AlphaSlider.py:86-156`): a
//! slider whose state is an integer in `0..=255`, exposing the corresponding
//! opacity as a float in `[0.0, 1.0]` with a step of `1/255`. silx's concrete
//! subclasses bind the value to a specific plot item:
//! [`ActiveImageAlphaSlider`] (silx `ActiveImageAlphaSlider`, the active image)
//! and [`NamedItemAlphaSlider`] (silx `NamedItemAlphaSlider`, with its image
//! and scatter forms) drive a [`PlotWidget`]'s per-item alpha through
//! [`set_item_alpha`](PlotWidget::set_item_alpha). The bindings disable when
//! the item is absent, mirroring silx's "no item → disabled" rule.

use crate::widget::palette::FusionEnabled;
use egui::Response;

use crate::widget::fusion_slider::FusionSlider;

use crate::core::backend::ItemHandle;
use crate::widget::high_level::{PlotItemKind, PlotWidget};

/// Orientation of the slider track.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum AlphaSliderOrientation {
    /// Track runs left→right.
    Horizontal,
    /// Track runs bottom→top: a `QSlider`'s default (qslider.cpp:254-257),
    /// which silx's alpha slider keeps (AlphaSlider.py:111).
    #[default]
    Vertical,
}

/// A 0..=255 integer opacity slider, exposing alpha as both `u8` and `f32`.
///
/// The integer is the canonical state (silx stores `0..255` and emits it from
/// `valueChanged`); the float opacity is `value / 255` (silx
/// `BaseAlphaSlider.getAlpha`). Setters accept either form and clamp into range.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AlphaSlider {
    /// Opacity as a `0..=255` integer (silx's internal slider state).
    value: u8,
    /// Track orientation.
    pub orientation: AlphaSliderOrientation,
}

impl Default for AlphaSlider {
    /// Fully opaque (silx initializes a slider with no item to 255).
    fn default() -> Self {
        Self {
            value: 255,
            orientation: AlphaSliderOrientation::default(),
        }
    }
}

impl AlphaSlider {
    /// A slider at integer opacity `value` (`0..=255`).
    pub fn new(value: u8) -> Self {
        Self {
            value,
            orientation: AlphaSliderOrientation::default(),
        }
    }

    /// A slider at float opacity `alpha` (`[0.0, 1.0]`); see [`Self::set_alpha`]
    /// for the conversion.
    pub fn from_alpha(alpha: f32) -> Self {
        let mut s = Self::default();
        s.set_alpha(alpha);
        s
    }

    /// Set the track orientation (builder form).
    pub fn with_orientation(mut self, orientation: AlphaSliderOrientation) -> Self {
        self.orientation = orientation;
        self
    }

    /// The opacity as a `0..=255` integer (silx `QSlider.value`).
    pub fn value(&self) -> u8 {
        self.value
    }

    /// Set the opacity from a `0..=255` integer.
    pub fn set_value(&mut self, value: u8) {
        self.value = value;
    }

    /// The opacity as a float in `[0.0, 1.0]`, `value / 255` (silx
    /// `BaseAlphaSlider.getAlpha`).
    pub fn alpha(&self) -> f32 {
        alpha_from_u8(self.value)
    }

    /// Set the opacity from a float in `[0.0, 1.0]`. The float is clamped into
    /// range and converted to the nearest integer, mirroring silx's
    /// `round(255 * alpha)` when seeding the slider from an item's alpha.
    pub fn set_alpha(&mut self, alpha: f32) {
        self.value = u8_from_alpha(alpha);
    }

    /// Show the slider; returns its [`egui::Response`]. When the value changes
    /// the response reports `changed()`, matching silx's `valueChanged` signal.
    pub fn ui(&mut self, ui: &mut egui::Ui) -> Response {
        // A bare Fusion track, as silx's QSlider: no text label, no value box.
        let slider = FusionSlider::new(&mut self.value, 0..=255);
        match self.orientation {
            AlphaSliderOrientation::Horizontal => ui.add(slider),
            AlphaSliderOrientation::Vertical => ui.add(slider.vertical()),
        }
    }
}

/// Convert a `0..=255` integer opacity to a float in `[0.0, 1.0]`: `value / 255`
/// (silx `BaseAlphaSlider.getAlpha`).
fn alpha_from_u8(value: u8) -> f32 {
    value as f32 / 255.0
}

/// Convert a float opacity in `[0.0, 1.0]` to a `0..=255` integer: clamp then
/// `round(255 * alpha)` (silx `round(255 * alpha)`).
fn u8_from_alpha(alpha: f32) -> u8 {
    let clamped = alpha.clamp(0.0, 1.0);
    (f64::from(clamped) * 255.0).round_ties_even() as u8
}

/// An [`AlphaSlider`] bound to a [`PlotWidget`]'s **active image** (silx
/// `ActiveImageAlphaSlider`, `AlphaSlider.py:158-193`).
///
/// Like silx's slider it holds the plot's active image as its target
/// (`getItem() = getActiveImage()`): the slider seeds from the bound image's
/// alpha and writes every change back through
/// [`PlotWidget::set_active_image_alpha`]. With no scalar active image present
/// the slider disables (silx disables when `getItem()` is `None`).
///
/// Immediate-mode binding: the host calls [`show`](Self::show) each frame with
/// the plot, instead of silx connecting to `sigActiveImageChanged`. As in
/// silx, only the first `show` (the constructor) seeds from the active image;
/// when the active image later changes, the slider keeps its value and
/// applies it to the newly activated image (`_activeImageChanged` →
/// `_updateItem`).
#[derive(Clone, Debug, Default)]
pub struct ActiveImageAlphaSlider {
    slider: AlphaSlider,
    /// The active image last seen, so a change of active image is detected
    /// (silx `_activeImageChanged`).
    bound: Option<ItemHandle>,
    /// Whether the constructor-time seeding (first `show`) has happened.
    seeded: bool,
}

impl ActiveImageAlphaSlider {
    /// A new active-image alpha slider (unbound until [`show`](Self::show) sees a
    /// plot with a scalar active image).
    pub fn new() -> Self {
        Self::default()
    }

    /// Set the track orientation (builder form), forwarded to the inner slider.
    pub fn with_orientation(mut self, orientation: AlphaSliderOrientation) -> Self {
        self.slider.orientation = orientation;
        self
    }

    /// The current opacity as a float in `[0.0, 1.0]` (silx `getAlpha`).
    pub fn alpha(&self) -> f32 {
        self.slider.alpha()
    }

    /// The current opacity as a `0..=255` integer (silx slider value).
    pub fn value(&self) -> u8 {
        self.slider.value()
    }

    /// Show the slider bound to `plot`'s active image; returns its [`Response`].
    ///
    /// Seeds from the active image's alpha on the first call, disables when
    /// there is no scalar active image, applies the slider's value to a newly
    /// activated image, and on a value change applies the new opacity to
    /// the active image (silx `_updateItem` → `item.setAlpha`).
    pub fn show(&mut self, ui: &mut egui::Ui, plot: &mut PlotWidget) -> Response {
        let item = plot.active_image_handle();
        if item != self.bound {
            self.bound = item;
            if item.is_some() && self.seeded {
                plot.set_active_image_alpha(self.slider.alpha());
            }
        }
        if !self.seeded {
            self.seeded = true;
            if let Some(alpha) = plot.active_image_alpha() {
                self.slider.set_alpha(alpha);
            }
        }
        let enabled = item.is_some();
        let response = ui.fusion_enabled_ui(enabled, |ui| self.slider.ui(ui)).inner;
        if enabled && response.changed() {
            plot.set_active_image_alpha(self.slider.alpha());
        }
        response
    }
}

/// An [`AlphaSlider`] bound to the item of a given kind and legend (silx
/// `NamedItemAlphaSlider`, `AlphaSlider.py:196-285`): an image, scatter, curve
/// or histogram, whatever carries an alpha in the plot.
///
/// The slider disables while no item of that kind and legend exists, and seeds
/// from the item once, on its first look (silx `__init__`); later retargeting
/// or item adds only enable or disable it. [`NamedImageAlphaSlider`] and
/// [`NamedScatterAlphaSlider`] are the silx subclasses fixed to one kind; build
/// them with [`image`](Self::image) and [`scatter`](Self::scatter).
#[derive(Clone, Debug)]
pub struct NamedItemAlphaSlider {
    slider: AlphaSlider,
    /// Kind of the controlled item (silx `_item_kind`).
    kind: PlotItemKind,
    /// Legend of the controlled item (silx `_item_legend`).
    legend: String,
    /// The resolved item handle the slider is currently seeded from, so a
    /// change of target (new legend, item add/remove) triggers a re-seed.
    bound: Option<ItemHandle>,
    /// Whether the constructor-time seeding (first `show`) has happened.
    seeded: bool,
}

/// silx `NamedImageAlphaSlider`: a [`NamedItemAlphaSlider`] on an image.
pub type NamedImageAlphaSlider = NamedItemAlphaSlider;
/// silx `NamedScatterAlphaSlider`: a [`NamedItemAlphaSlider`] on a scatter.
pub type NamedScatterAlphaSlider = NamedItemAlphaSlider;

impl NamedItemAlphaSlider {
    /// A slider controlling the opacity of the `kind` item with `legend`.
    pub fn new(kind: PlotItemKind, legend: impl Into<String>) -> Self {
        Self {
            slider: AlphaSlider::default(),
            kind,
            legend: legend.into(),
            bound: None,
            seeded: false,
        }
    }

    /// silx `NamedImageAlphaSlider(legend=...)`.
    pub fn image(legend: impl Into<String>) -> Self {
        Self::new(PlotItemKind::Image, legend)
    }

    /// silx `NamedScatterAlphaSlider(legend=...)`.
    pub fn scatter(legend: impl Into<String>) -> Self {
        Self::new(PlotItemKind::Scatter, legend)
    }

    /// Track the resolved target; seed the slider value from `alpha` on the
    /// first look only.
    fn rebind(&mut self, item: Option<ItemHandle>, alpha: Option<f32>) {
        self.bound = item;
        if !std::mem::replace(&mut self.seeded, true)
            && let Some(alpha) = alpha
        {
            self.slider.set_alpha(alpha);
        }
    }

    /// Set the track orientation (builder form), forwarded to the inner slider.
    pub fn with_orientation(mut self, orientation: AlphaSliderOrientation) -> Self {
        self.slider.orientation = orientation;
        self
    }

    /// The legend of the controlled item (silx `getLegend`).
    pub fn legend(&self) -> &str {
        &self.legend
    }

    /// Associate a different item of the same kind with the slider (silx
    /// `setLegend`).
    pub fn set_legend(&mut self, legend: impl Into<String>) {
        self.legend = legend.into();
    }

    /// The kind of the controlled item (silx `getItemKind`).
    pub fn item_kind(&self) -> PlotItemKind {
        self.kind
    }

    /// Associate an item of another kind, with the same legend, with the
    /// slider (silx `setItemKind`).
    pub fn set_item_kind(&mut self, kind: PlotItemKind) {
        self.kind = kind;
    }

    /// The current opacity as a float in `[0.0, 1.0]` (silx `getAlpha`).
    pub fn alpha(&self) -> f32 {
        self.slider.alpha()
    }

    /// The current opacity as a `0..=255` integer (silx slider value).
    pub fn value(&self) -> u8 {
        self.slider.value()
    }

    /// Show the slider bound to the item named by [`item_kind`](Self::item_kind)
    /// and [`legend`](Self::legend) in `plot`; returns its [`Response`].
    /// Disables when no such item exists, and applies a value change to the
    /// item (silx `_updateItem` → `item.setAlpha`).
    pub fn show(&mut self, ui: &mut egui::Ui, plot: &mut PlotWidget) -> Response {
        // silx kind "image" is every image item: data, RGBA, mask, complex.
        let item = match self.kind {
            PlotItemKind::Image => plot.image_by_legend(&self.legend),
            kind => plot.item_by_legend_and_kind(&self.legend, kind),
        }
        .filter(|&handle| plot.item_alpha(handle).is_some());
        if item != self.bound || !self.seeded {
            self.rebind(item, item.and_then(|h| plot.item_alpha(h)));
        }
        let enabled = item.is_some();
        let response = ui.fusion_enabled_ui(enabled, |ui| self.slider.ui(ui)).inner;
        if enabled
            && response.changed()
            && let Some(handle) = item
        {
            plot.set_item_alpha(handle, self.slider.alpha());
        }
        response
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn alpha_to_u8_follows_python_round_on_float64() {
        // Python: round(255 * 0.6098039150238037) == 155 (float64 product);
        // an f32 product rounded half away from zero gives 156.
        assert_eq!(u8_from_alpha(0.609_803_9), 155);
        assert_eq!(u8_from_alpha(0.5), 128);
    }

    use super::*;

    // --- u8 <-> f32 conversion boundaries --------------------------------

    #[test]
    fn alpha_from_u8_at_boundaries() {
        assert_eq!(alpha_from_u8(0), 0.0);
        assert_eq!(alpha_from_u8(255), 1.0);
        // 128 / 255 ~= 0.50196.
        assert!((alpha_from_u8(128) - 128.0 / 255.0).abs() < 1e-7);
    }

    #[test]
    fn u8_from_alpha_at_boundaries() {
        assert_eq!(u8_from_alpha(0.0), 0);
        assert_eq!(u8_from_alpha(1.0), 255);
        // round(255 * 0.5) = round(127.5) = 128 (round-half-away-from-zero).
        assert_eq!(u8_from_alpha(0.5), 128);
    }

    #[test]
    fn u8_from_alpha_clamps_out_of_range() {
        assert_eq!(u8_from_alpha(-0.5), 0);
        assert_eq!(u8_from_alpha(2.0), 255);
        // NaN clamps via f32::clamp's NaN handling to the low bound.
        assert_eq!(u8_from_alpha(f32::NAN), 0);
    }

    #[test]
    fn u8_from_alpha_rounds_to_nearest() {
        // round(255 * 0.4980) = round(126.99) = 127.
        assert_eq!(u8_from_alpha(0.498), 127);
        // round(255 * 0.502) = round(128.01) = 128.
        assert_eq!(u8_from_alpha(0.502), 128);
    }

    #[test]
    fn named_slider_seeds_once_and_keeps_its_value_when_an_image_appears_later() {
        let mut s = NamedItemAlphaSlider::image("img");
        // Constructed while the image does not exist: stays opaque, disabled.
        s.rebind(None, None);
        assert_eq!(s.value(), 255);
        // The image is added later with alpha 0.2: silx only enables the slider.
        s.rebind(Some(7), Some(0.2));
        assert_eq!(s.value(), 255);
    }

    #[test]
    fn named_slider_seeds_from_an_existing_image() {
        let mut s = NamedItemAlphaSlider::image("img");
        s.rebind(Some(7), Some(0.2));
        assert_eq!(s.value(), 51);
    }

    // --- widget value/setters --------------------------------------------

    #[test]
    fn default_is_fully_opaque() {
        let s = AlphaSlider::default();
        assert_eq!(s.value(), 255);
        assert_eq!(s.alpha(), 1.0);
        assert_eq!(s.orientation, AlphaSliderOrientation::Vertical);
    }

    #[test]
    fn new_sets_integer_value() {
        let s = AlphaSlider::new(0);
        assert_eq!(s.value(), 0);
        assert_eq!(s.alpha(), 0.0);
    }

    #[test]
    fn from_alpha_rounds_to_integer() {
        // round(255 * 0.5) = 128.
        let s = AlphaSlider::from_alpha(0.5);
        assert_eq!(s.value(), 128);
        // Clamps out-of-range alpha.
        assert_eq!(AlphaSlider::from_alpha(2.0).value(), 255);
        assert_eq!(AlphaSlider::from_alpha(-1.0).value(), 0);
    }

    #[test]
    fn set_value_and_set_alpha_round_trip_at_boundaries() {
        let mut s = AlphaSlider::new(0);

        s.set_value(255);
        assert_eq!(s.value(), 255);
        assert_eq!(s.alpha(), 1.0);

        s.set_value(128);
        assert_eq!(s.value(), 128);
        assert!((s.alpha() - 128.0 / 255.0).abs() < 1e-7);

        s.set_alpha(0.0);
        assert_eq!(s.value(), 0);

        s.set_alpha(1.0);
        assert_eq!(s.value(), 255);
    }

    #[test]
    fn with_orientation_sets_vertical() {
        let s = AlphaSlider::default().with_orientation(AlphaSliderOrientation::Vertical);
        assert_eq!(s.orientation, AlphaSliderOrientation::Vertical);
    }

    // silx's QSlider has neither a text label nor a value box.
    #[test]
    fn the_slider_shows_no_label_and_no_value_box() {
        use egui_kittest::kittest::Queryable;
        for orientation in [
            AlphaSliderOrientation::Horizontal,
            AlphaSliderOrientation::Vertical,
        ] {
            let mut slider = AlphaSlider::new(10).with_orientation(orientation);
            let h = egui_kittest::Harness::builder()
                .with_accessibility_check(false)
                .build_ui(|ui| {
                    slider.ui(ui);
                });
            assert_eq!(
                h.query_all_by_role(egui::accesskit::Role::SpinButton)
                    .count(),
                0,
                "{orientation:?}: value box"
            );
            assert!(
                h.query_by_label("alpha").is_none(),
                "{orientation:?}: label"
            );
        }
    }

    /// silx's `QSlider` is Fusion's: 84 long (`sizeHint`) and 15 thick.
    #[test]
    fn the_slider_is_a_fusion_qslider_of_size_hint() {
        use egui_kittest::kittest::Queryable;
        for (orientation, size) in [
            (AlphaSliderOrientation::Horizontal, egui::vec2(84.0, 15.0)),
            (AlphaSliderOrientation::Vertical, egui::vec2(15.0, 84.0)),
        ] {
            let mut slider = AlphaSlider::new(10).with_orientation(orientation);
            let h = egui_kittest::Harness::builder()
                .with_accessibility_check(false)
                .build_ui(|ui| {
                    slider.ui(ui);
                });
            let rect = h.get_by_role(egui::accesskit::Role::Slider).rect();
            assert_eq!(rect.size(), size, "{orientation:?}");
        }
    }
}
