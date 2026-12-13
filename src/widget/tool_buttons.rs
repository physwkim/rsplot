//! Standalone plot toolbar buttons (silx `PlotToolButtons`): dropdown buttons
//! that package a single piece of plot state behind a popup menu.
//!
//! These mirror silx's reusable `QToolButton` subclasses so the same control can
//! be dropped into any toolbar, rather than being baked into one view panel:
//!
//! - [`ProfileToolButton`] — pick the profile dimension (1D vs 2D), silx
//!   `ProfileToolButton` (`PlotToolButtons.py:460-548`).
//! - [`ProfileOptionToolButton`] — pick the profile reduction (sum or mean),
//!   silx `ProfileOptionToolButton` (`PlotToolButtons.py:383-458`).
//! - [`SymbolToolButton`] — pick the marker symbol and its size, silx
//!   `SymbolToolButton` (`PlotToolButtons.py:550-634`).
//! - [`AspectToolButton`] — keep or release the data aspect ratio, silx
//!   `AspectToolButton` (`PlotToolButtons.py:57-125`).
//! - [`AxisOriginToolButton`] — invert an axis, silx `X/YAxisOriginToolButton`
//!   (`PlotToolButtons.py:127-225`).
//! - [`ScatterVisualizationToolButton`] — scatter mode, binned statistic, symbol
//!   and size, silx `ScatterVisualizationToolButton` (`PlotToolButtons.py:636-742`).
//! - [`AxisScaleToolButton`] — pick an axis' scale, silx
//!   `XAxisScaleToolButton`/`YAxisScaleToolButton` (`PlotToolButtons.py:227-381`).
//!
//! Each splits into a pure, headlessly-tested state core (the selected value,
//! its setters/clamps, and the silx label/catalog mappings) and an egui `ui`
//! method that renders the popup. The `ui` method is GPU/UI and so is reported
//! unverified; the state core is unit-tested.

use crate::core::items::{DEFAULT_PLOT_SYMBOL_SIZE, Symbol};
use crate::core::scatter_viz::BinnedStatisticFunction;
use crate::core::transform::Scale;
use crate::widget::fusion_slider::{FusionSlider, HINT_LENGTH};
use crate::widget::high_level::{ProfileMethod, ScatterVisualization};
use crate::widget::icons;

/// silx `ProfileToolButton`: a dropdown toolbar button switching the profile
/// dimension between **1D** (one profile on the visible image) and **2D** (one
/// 1D profile for each image in a stack). silx `PlotToolButtons.py:460-548`.
///
/// The dimension is `1` or `2` (silx `getDimension`/`setDimension`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProfileToolButton {
    dimension: u8,
}

impl Default for ProfileToolButton {
    fn default() -> Self {
        // silx default: `self._dimension = 1` then `computeProfileIn1D()`.
        Self { dimension: 1 }
    }
}

impl ProfileToolButton {
    /// silx `menu.setTitle("Select profile dimension")`; the popup does not
    /// draw it.
    pub const MENU_TITLE: &'static str = "Select profile dimension";

    /// A 1D-profile button (the silx default).
    pub fn new() -> Self {
        Self::default()
    }

    /// The selected profile dimension, `1` or `2` (silx `getDimension`).
    pub fn dimension(&self) -> u8 {
        self.dimension
    }

    /// Set the profile dimension (silx `setDimension`, which asserts `1` or `2`).
    /// Returns `true` if the value actually changed; out-of-range values and
    /// no-op repeats return `false` and leave the state untouched.
    pub fn set_dimension(&mut self, dimension: u8) -> bool {
        if matches!(dimension, 1 | 2) && dimension != self.dimension {
            self.dimension = dimension;
            true
        } else {
            false
        }
    }

    /// The menu-action label for a dimension (silx `STATE[(dim, "action")]`).
    pub fn action_label(dimension: u8) -> &'static str {
        match dimension {
            2 => "2D profile on image stack",
            _ => "1D profile on visible image",
        }
    }

    /// The tooltip/status text for a dimension (silx `STATE[(dim, "state")]`).
    pub fn state_tooltip(dimension: u8) -> &'static str {
        match dimension {
            2 => "2D profile is computed, one 1D profile for each image in the stack",
            _ => "1D profile is computed on visible image",
        }
    }

    /// Render the dropdown button (silx `ProfileToolButton` `InstantPopup` menu).
    /// Returns `Some(new_dimension)` if the user changed it this frame (silx
    /// `sigDimensionChanged`), else `None`. GPU/UI — not covered by the tests.
    pub fn ui(&mut self, ui: &mut egui::Ui) -> Option<u8> {
        let face = icons::popup_icon_button(
            ui,
            Self::icon_name(self.dimension),
            false,
            true,
            Self::state_tooltip(self.dimension),
        );
        let mut changed = None;
        egui::Popup::menu(&face).show(|ui| changed = self.menu_ui(ui));
        changed
    }

    /// silx `STATE[(dim, "icon")]`.
    pub fn icon_name(dimension: u8) -> &'static str {
        match dimension {
            2 => "profile2D",
            _ => "profile1D",
        }
    }

    /// silx's menu: a checkable action per dimension, each with its icon.
    fn menu_ui(&mut self, ui: &mut egui::Ui) -> Option<u8> {
        let mut changed = None;
        for dim in [1u8, 2u8] {
            let clicked = icon_action(
                ui,
                Self::icon_name(dim),
                Self::action_label(dim),
                Some(self.dimension == dim),
            )
            .clicked();
            if clicked {
                if self.set_dimension(dim) {
                    changed = Some(dim);
                }
                ui.close();
            }
        }
        changed
    }
}

/// A menu action with its icon (silx `setIconVisibleInMenu`), highlighted
/// when it is checkable and `checked`.
fn icon_action(
    ui: &mut egui::Ui,
    icon: &'static str,
    label: &str,
    checked: Option<bool>,
) -> egui::Response {
    ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(egui::vec2(16.0, 16.0), egui::Sense::hover());
        icons::paint_icon(ui, rect, icon, icons::IconMode::Normal);
        match checked {
            Some(checked) => ui.selectable_label(checked, label),
            None => ui.button(label),
        }
    })
    .inner
}

/// A submenu entry with its icon.
fn submenu(
    ui: &mut egui::Ui,
    icon: &'static str,
    title: &str,
    add_contents: impl FnOnce(&mut egui::Ui),
) {
    match icons::combo_icon(ui, icon) {
        Some(image) => ui.menu_image_text_button(image, title, add_contents),
        None => ui.menu_button(title, add_contents),
    };
}

/// silx `ProfileOptionToolButton` (`PlotToolButtons.py:383-458`): a dropdown
/// choosing how a profile band is reduced, sum or mean (default mean). The menu
/// lists sum first, as silx does.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ProfileOptionToolButton {
    method: ProfileMethod,
}

impl ProfileOptionToolButton {
    /// A button on the silx default, mean.
    pub fn new() -> Self {
        Self::default()
    }

    /// The reduction in use (silx `getMethod`).
    pub fn method(&self) -> ProfileMethod {
        self.method
    }

    /// silx `setSum`. Returns `true` if the method changed (`sigMethodChanged`).
    pub fn set_sum(&mut self) -> bool {
        self.set_method(ProfileMethod::Sum)
    }

    /// silx `setMean`. Returns `true` if the method changed (`sigMethodChanged`).
    pub fn set_mean(&mut self) -> bool {
        self.set_method(ProfileMethod::Mean)
    }

    /// silx `setMethod`. Returns `true` if the method changed.
    pub fn set_method(&mut self, method: ProfileMethod) -> bool {
        let changed = method != self.method;
        self.method = method;
        changed
    }

    /// silx `STATE[(method, "icon")]`.
    pub fn icon_name(method: ProfileMethod) -> &'static str {
        match method {
            ProfileMethod::Sum => "math-sigma",
            ProfileMethod::Mean => "math-mean",
        }
    }

    /// silx `STATE[(method, "action")]`.
    pub fn action_label(method: ProfileMethod) -> &'static str {
        match method {
            ProfileMethod::Sum => "Compute profile sum",
            ProfileMethod::Mean => "Compute profile mean",
        }
    }

    /// silx `STATE[(method, "state")]`.
    pub fn state_tooltip(method: ProfileMethod) -> &'static str {
        Self::action_label(method)
    }

    /// Render the `InstantPopup` button; returns `Some(new_method)` when the
    /// user picked a different one (silx `sigMethodChanged`). GPU/UI — only the
    /// painted icons are tested.
    pub fn ui(&mut self, ui: &mut egui::Ui) -> Option<ProfileMethod> {
        let face = icons::framed_popup_icon_button(
            ui,
            Self::icon_name(self.method),
            false,
            true,
            Self::state_tooltip(self.method),
        );
        let mut changed = None;
        egui::Popup::menu(&face).show(|ui| changed = self.menu_ui(ui));
        changed
    }

    fn menu_ui(&mut self, ui: &mut egui::Ui) -> Option<ProfileMethod> {
        let mut changed = None;
        for method in [ProfileMethod::Sum, ProfileMethod::Mean] {
            let clicked = icon_action(
                ui,
                Self::icon_name(method),
                Self::action_label(method),
                Some(self.method == method),
            )
            .clicked();
            if clicked {
                if self.set_method(method) {
                    changed = Some(method);
                }
                ui.close();
            }
        }
        changed
    }
}

/// A change emitted by [`SymbolToolButton::ui`] (silx applies the symbol and the
/// size through separate slots, `_markerChanged` vs `_sizeChanged`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SymbolToolChange {
    /// The user picked a new marker symbol (silx `_markerChanged`); `None` is
    /// silx's empty "None" symbol.
    Symbol(Option<Symbol>),
    /// The user changed the marker size (silx `_sizeChanged`).
    Size(f32),
}

/// silx `SymbolToolButton`: a dropdown toolbar button controlling the marker
/// **symbol** and its **size**. silx `PlotToolButtons.py:550-634`: a size slider
/// (range `1..=20`) above the list of supported symbols.
///
/// silx applies the choice to every `SymbolMixIn` item in the plot; this widget
/// only owns the selection and emits a [`SymbolToolChange`], leaving the caller
/// to apply it to its items.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SymbolToolButton {
    symbol: Option<Symbol>,
    size: f32,
}

impl Default for SymbolToolButton {
    fn default() -> Self {
        Self {
            symbol: Some(Symbol::Circle),
            size: Self::DEFAULT_SIZE,
        }
    }
}

impl SymbolToolButton {
    /// Smallest selectable symbol size (silx slider `setRange(1, 20)`).
    pub const MIN_SIZE: f32 = 1.0;
    /// Largest selectable symbol size (silx slider `setRange(1, 20)`).
    pub const MAX_SIZE: f32 = 20.0;
    /// Default symbol size, the slider's initial value (silx PlotToolButtons.py:567).
    pub const DEFAULT_SIZE: f32 = DEFAULT_PLOT_SYMBOL_SIZE;

    /// silx `setToolTip`.
    pub const TOOLTIP: &'static str = "Set symbol size and marker";

    /// A button defaulting to a circle at the silx default size.
    pub fn new() -> Self {
        Self::default()
    }

    /// The selected marker symbol.
    pub fn symbol(&self) -> Option<Symbol> {
        self.symbol
    }

    /// Set the selected marker symbol.
    pub fn set_symbol(&mut self, symbol: Option<Symbol>) {
        self.symbol = symbol;
    }

    /// The selected marker size (clamped to `[MIN_SIZE, MAX_SIZE]`).
    pub fn size(&self) -> f32 {
        self.size
    }

    /// Set the marker size, clamped to the silx slider range `[1, 20]`.
    pub fn set_size(&mut self, size: f32) {
        self.size = size.clamp(Self::MIN_SIZE, Self::MAX_SIZE);
    }

    /// Render the dropdown button (silx `SymbolToolButton` `InstantPopup` menu):
    /// a size slider over the list of supported symbols ([`Symbol::MENU`]).
    /// Returns the [`SymbolToolChange`] the user made this frame, else `None`.
    /// GPU/UI — not covered by the tests.
    pub fn ui(&mut self, ui: &mut egui::Ui) -> Option<SymbolToolChange> {
        let face = icons::popup_icon_button(ui, "plot-symbols", false, true, Self::TOOLTIP);
        let mut change = None;
        // A `QMenu` closes on a triggered action, not on a click in its
        // slider widget action.
        egui::Popup::menu(&face)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| change = self.menu_ui(ui));
        change
    }

    fn menu_ui(&mut self, ui: &mut egui::Ui) -> Option<SymbolToolChange> {
        let mut change = None;
        if size_slider(ui, &mut self.size) {
            change = Some(SymbolToolChange::Size(self.size));
        }
        ui.separator();
        // Symbol list (silx `_addSymbolsToMenu`).
        for symbol in Symbol::MENU {
            if ui.button(Symbol::menu_name(symbol)).clicked() {
                self.set_symbol(symbol);
                change = Some(SymbolToolChange::Symbol(symbol));
                ui.close();
            }
        }
        change
    }
}

/// A `QMenu` that saw the press closes, with the menus it was popped up from,
/// on a release over no action (qmenu.cpp:2927-2975, `!action`). The frame
/// around `ui`'s actions belongs to no action; call this last in a menu's body.
pub(crate) fn close_on_margin_release(ui: &mut egui::Ui) {
    let frame = ui.min_rect() + ui.style().spacing.menu_margin;
    let released_in_margin = ui.input(|i| {
        i.pointer.primary_released()
            && i.pointer
                .interact_pos()
                .is_some_and(|p| frame.contains(p) && !ui.min_rect().contains(p))
    });
    if released_in_margin {
        ui.close();
    }
}

/// silx `_addSizeSliderToMenu` (`PlotToolButtons.py:560-572`): the untracked
/// 1..=20 slider both symbol menus carry. Returns whether it changed `size`.
fn size_slider(ui: &mut egui::Ui, size: &mut f32) -> bool {
    let mut step = size.round() as i32;
    let range = SymbolToolButton::MIN_SIZE as i32..=SymbolToolButton::MAX_SIZE as i32;
    let slider = FusionSlider::new(&mut step, range)
        .tracking(false)
        .length(ui.available_width().max(HINT_LENGTH))
        .name("Symbol size");
    let changed = ui.add(slider).changed();
    if changed {
        *size = step as f32;
    }
    changed
}

/// silx `AspectToolButton` (`PlotToolButtons.py:57-125`): a dropdown choosing
/// whether the plot keeps the data aspect ratio. The face icon and tooltip
/// follow the state; the host applies a returned change to the plot
/// and feeds external changes back through [`Self::set_keep`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AspectToolButton {
    keep: bool,
}

impl AspectToolButton {
    /// A button in the "not kept" state (the plot default).
    pub fn new() -> Self {
        Self::default()
    }

    /// Whether the data aspect ratio is kept.
    pub fn keep(&self) -> bool {
        self.keep
    }

    /// Mirror the plot's `isKeepDataAspectRatio` (silx `_keepDataAspectRatioChanged`).
    /// Returns `true` if the shown state changed.
    pub fn set_keep(&mut self, keep: bool) -> bool {
        let changed = keep != self.keep;
        self.keep = keep;
        changed
    }

    /// silx `STATE[(keep, "icon")]`.
    pub fn icon_name(keep: bool) -> &'static str {
        if keep {
            "shape-circle-solid"
        } else {
            "shape-ellipse-solid"
        }
    }

    /// silx `STATE[(keep, "action")]` (the misspelt "Do no keep" is silx's text).
    pub fn action_label(keep: bool) -> &'static str {
        if keep {
            "Keep data aspect ratio"
        } else {
            "Do no keep data aspect ratio"
        }
    }

    /// silx `STATE[(keep, "state")]`.
    pub fn state_tooltip(keep: bool) -> &'static str {
        if keep {
            "Aspect ratio is kept"
        } else {
            "Aspect ratio is not kept"
        }
    }

    /// Render the `InstantPopup` button; returns `Some(new_keep)` when the user
    /// picked a different state (silx `triggered` → `setKeepDataAspectRatio`).
    /// GPU/UI — only the painted icons are tested.
    pub fn ui(&mut self, ui: &mut egui::Ui) -> Option<bool> {
        let face = icons::popup_icon_button(
            ui,
            Self::icon_name(self.keep),
            false,
            true,
            Self::state_tooltip(self.keep),
        );
        let mut changed = None;
        egui::Popup::menu(&face).show(|ui| changed = self.menu_ui(ui));
        changed
    }

    fn menu_ui(&mut self, ui: &mut egui::Ui) -> Option<bool> {
        let mut changed = None;
        for keep in [true, false] {
            let clicked =
                icon_action(ui, Self::icon_name(keep), Self::action_label(keep), None).clicked();
            if clicked {
                if self.set_keep(keep) {
                    changed = Some(keep);
                }
                ui.close();
            }
        }
        changed
    }
}

/// silx `XAxisOriginToolButton` / `YAxisOriginToolButton`
/// (`PlotToolButtons.py:127-225`, states from `_utils/axis_orientation_states.py`):
/// a dropdown choosing whether one axis is inverted. Menu order is silx's:
/// not inverted first, then inverted. The host applies a returned change to
/// the axis and feeds external changes back through [`Self::set_inverted`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AxisOriginToolButton {
    y_axis: bool,
    inverted: bool,
}

impl AxisOriginToolButton {
    /// X-axis origin button (silx `XAxisOriginToolButton`), not inverted.
    pub fn x_axis() -> Self {
        Self {
            y_axis: false,
            inverted: false,
        }
    }

    /// Y-axis origin button (silx `YAxisOriginToolButton`), not inverted.
    pub fn y_axis() -> Self {
        Self {
            y_axis: true,
            inverted: false,
        }
    }

    /// Whether the axis is shown inverted.
    pub fn inverted(&self) -> bool {
        self.inverted
    }

    /// Mirror the axis' `isInverted` (silx `_axisInvertedChanged`). Returns
    /// `true` if the shown state changed.
    pub fn set_inverted(&mut self, inverted: bool) -> bool {
        let changed = inverted != self.inverted;
        self.inverted = inverted;
        changed
    }

    /// silx `*_AXIS_STATE[inverted]["icon"]`.
    pub fn icon_name(&self, inverted: bool) -> &'static str {
        match (self.y_axis, inverted) {
            (false, true) => "plot-xleft",
            (false, false) => "plot-xright",
            (true, true) => "plot-ydown",
            (true, false) => "plot-yup",
        }
    }

    /// silx `*_AXIS_STATE[inverted]["action"]`.
    pub fn action_label(&self, inverted: bool) -> &'static str {
        match (self.y_axis, inverted) {
            (false, true) => "Set X-axis origin on the right",
            (false, false) => "Set X-axis origin on the left",
            (true, true) => "Set Y-axis origin at the top",
            (true, false) => "Set Y-axis origin at the bottom",
        }
    }

    /// silx `*_AXIS_STATE[inverted]["state"]`.
    pub fn state_tooltip(&self, inverted: bool) -> &'static str {
        match (self.y_axis, inverted) {
            (false, true) => "X-axis origin is on the right",
            (false, false) => "X-axis origin is on the left",
            (true, true) => "Y-axis origin is at the top",
            (true, false) => "Y-axis origin is at the bottom",
        }
    }

    /// Render the `InstantPopup` button; returns `Some(new_inverted)` when the
    /// user picked a different state. GPU/UI — only the painted icons are tested.
    pub fn ui(&mut self, ui: &mut egui::Ui) -> Option<bool> {
        let face = icons::popup_icon_button(
            ui,
            self.icon_name(self.inverted),
            false,
            true,
            self.state_tooltip(self.inverted),
        );
        let mut changed = None;
        egui::Popup::menu(&face).show(|ui| changed = self.menu_ui(ui));
        changed
    }

    fn menu_ui(&mut self, ui: &mut egui::Ui) -> Option<bool> {
        let mut changed = None;
        for inverted in [false, true] {
            let clicked = icon_action(
                ui,
                self.icon_name(inverted),
                self.action_label(inverted),
                None,
            )
            .clicked();
            if clicked {
                if self.set_inverted(inverted) {
                    changed = Some(inverted);
                }
                ui.close();
            }
        }
        changed
    }
}

/// A change emitted by [`ScatterVisualizationToolButton::ui`]. The host applies
/// it to every scatter item (silx `_visualizationChanged`, `_binningChanged`,
/// `_markerChanged`, `_sizeChanged`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ScatterToolChange {
    /// Set the visualization mode; for `BinnedStatistic` the reduction comes
    /// with it (silx sets `BINNED_STATISTIC_FUNCTION` first, then the mode).
    Visualization(ScatterVisualization, Option<BinnedStatisticFunction>),
    /// Binned-statistic grid is `n × n` and the mode becomes `BinnedStatistic`
    /// (silx `_binningChanged`).
    Bins(usize),
    /// New marker symbol; `None` is silx's empty "None" symbol.
    Symbol(Option<Symbol>),
    /// New marker size.
    Size(f32),
}

/// silx `ScatterVisualizationToolButton` (`PlotToolButtons.py:636-742`): one
/// dropdown for the scatter visualization mode, the binned-statistic reduction
/// and bin count, and the marker symbol and size.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScatterVisualizationToolButton {
    bins: usize,
    size: f32,
}

impl Default for ScatterVisualizationToolButton {
    fn default() -> Self {
        Self {
            bins: Self::DEFAULT_BINS,
            size: SymbolToolButton::DEFAULT_SIZE,
        }
    }
}

impl ScatterVisualizationToolButton {
    /// Range of the "N Bins" slider (silx `slider.setRange(10, 1000)`).
    pub const BINS_RANGE: std::ops::RangeInclusive<usize> = 10..=1000;
    /// Initial "N Bins" slider value (silx `slider.setValue(100)`).
    pub const DEFAULT_BINS: usize = 100;
    /// silx `setToolTip`.
    pub const TOOLTIP: &'static str = "Set scatter visualization mode, symbol marker and size";

    pub fn new() -> Self {
        Self::default()
    }

    /// Modes listed directly in the menu: every visualization except
    /// `BinnedStatistic`, which has its own submenu.
    pub fn menu_modes() -> impl Iterator<Item = ScatterVisualization> {
        ScatterVisualization::ALL
            .into_iter()
            .filter(|m| *m != ScatterVisualization::BinnedStatistic)
    }

    /// silx `mode.value.capitalize()` — the Python enum value with only its
    /// first letter upper-cased, so `regular_grid` reads `"Regular_grid"`.
    pub fn mode_label(mode: ScatterVisualization) -> &'static str {
        match mode {
            ScatterVisualization::Points => "Points",
            ScatterVisualization::Solid => "Solid",
            ScatterVisualization::RegularGrid => "Regular_grid",
            ScatterVisualization::IrregularGrid => "Irregular_grid",
            ScatterVisualization::BinnedStatistic => "Binned_statistic",
        }
    }

    /// The reductions of the "Binned Statistic" submenu with silx's labels
    /// (`("mean", "count", "sum")` capitalized).
    pub const REDUCTIONS: [(BinnedStatisticFunction, &'static str); 3] = [
        (BinnedStatisticFunction::Mean, "Mean"),
        (BinnedStatisticFunction::Count, "Count"),
        (BinnedStatisticFunction::Sum, "Sum"),
    ];

    /// Current "N Bins" slider value.
    pub fn bins(&self) -> usize {
        self.bins
    }

    /// Set the bin count, clamped to [`Self::BINS_RANGE`].
    pub fn set_bins(&mut self, bins: usize) {
        self.bins = bins.clamp(*Self::BINS_RANGE.start(), *Self::BINS_RANGE.end());
    }

    /// Render the `InstantPopup` button; returns the change made this frame.
    /// GPU/UI — only the painted icons are tested.
    pub fn ui(&mut self, ui: &mut egui::Ui) -> Option<ScatterToolChange> {
        let face = icons::popup_icon_button(ui, "eye", false, true, Self::TOOLTIP);
        let mut change = None;
        // A `QMenu` closes on a triggered action or a click outside, not on one
        // in a slider widget action or on a separator (qmenu.cpp:2927-2975).
        // The submenus inherit this; `menu_ui` closes for its actions.
        egui::Popup::menu(&face)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| change = self.menu_ui(ui));
        change
    }

    fn menu_ui(&mut self, ui: &mut egui::Ui) -> Option<ScatterToolChange> {
        let mut change = None;
        for mode in Self::menu_modes() {
            if ui.button(Self::mode_label(mode)).clicked() {
                change = Some(ScatterToolChange::Visualization(mode, None));
                ui.close();
            }
        }
        ui.menu_button("Binned Statistic", |ui| {
            for (func, label) in Self::REDUCTIONS {
                if ui.button(label).clicked() {
                    change = Some(ScatterToolChange::Visualization(
                        ScatterVisualization::BinnedStatistic,
                        Some(func),
                    ));
                    ui.close();
                }
            }
            ui.separator();
            ui.menu_button("N Bins", |ui| {
                // silx PlotToolButtons.py:687-692.
                let mut bins = self.bins;
                let slider = FusionSlider::new(&mut bins, Self::BINS_RANGE)
                    .tracking(false)
                    .length(ui.available_width().max(HINT_LENGTH))
                    .name("N Bins");
                if ui.add(slider).changed() {
                    self.set_bins(bins);
                    change = Some(ScatterToolChange::Bins(self.bins));
                }
                close_on_margin_release(ui);
            });
            close_on_margin_release(ui);
        });
        ui.separator();
        submenu(ui, "plot-symbols", "Symbol", |ui| {
            for symbol in Symbol::MENU {
                if ui.button(Symbol::menu_name(symbol)).clicked() {
                    change = Some(ScatterToolChange::Symbol(symbol));
                    ui.close();
                }
            }
            close_on_margin_release(ui);
        });
        submenu(ui, "plot-symbols", "Symbol Size", |ui| {
            if size_slider(ui, &mut self.size) {
                change = Some(ScatterToolChange::Size(self.size));
            }
            close_on_margin_release(ui);
        });
        change
    }
}

/// silx `XAxisScaleToolButton` / `YAxisScaleToolButton`
/// (`PlotToolButtons.py:227-381`): a dropdown toolbar button choosing one
/// axis' scale. The selected scale is mirrored onto the button (silx swaps
/// the icon and tooltip in `_yAxisScaleChanged`); the host applies a returned
/// change to the plot axis and feeds external scale changes back through
/// [`Self::set_scale`] (silx `sigScaleChanged → _connectPlot` tracking).
///
/// The menu offers silx's third state, `asinh`, with its own icon.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AxisScaleToolButton {
    /// `true` drives the Y axis (silx `YAxisScaleToolButton`), `false` the X.
    y_axis: bool,
    scale: Scale,
}

impl AxisScaleToolButton {
    /// An X-axis scale button (silx `XAxisScaleToolButton`), initially linear.
    pub fn x_axis() -> Self {
        Self {
            y_axis: false,
            scale: Scale::Linear,
        }
    }

    /// A Y-axis scale button (silx `YAxisScaleToolButton`), initially linear.
    pub fn y_axis() -> Self {
        Self {
            y_axis: true,
            scale: Scale::Linear,
        }
    }

    /// The scale currently shown on the button.
    pub fn scale(&self) -> Scale {
        self.scale
    }

    /// Mirror the axis' scale onto the button (silx `_xAxisScaleChanged` /
    /// `_yAxisScaleChanged`, driven by `sigScaleChanged`). Returns `true` if
    /// the shown state changed.
    pub fn set_scale(&mut self, scale: Scale) -> bool {
        if scale != self.scale {
            self.scale = scale;
            true
        } else {
            false
        }
    }

    /// The axis letter for label text: `"X"` or `"Y"`.
    fn axis_letter(&self) -> &'static str {
        if self.y_axis { "Y" } else { "X" }
    }

    /// The menu-action label for a scale (silx `STATE[(scale, "action")]`,
    /// e.g. `"Linear Y-axis"` / `"Logarithmic Y-axis"`).
    pub fn action_label(&self, scale: Scale) -> String {
        let name = match scale {
            Scale::Linear => "Linear",
            Scale::Log10 => "Logarithmic",
            Scale::Asinh => "Arcsinh",
        };
        format!("{name} {}-axis", self.axis_letter())
    }

    /// The silx icon of a scale (`STATE[(scale, "icon")]`, `xscale-*` / `yscale-*`).
    pub fn icon_name(&self, scale: Scale) -> &'static str {
        match (self.y_axis, scale) {
            (false, Scale::Linear) => "xscale-linear",
            (false, Scale::Log10) => "xscale-log",
            (false, Scale::Asinh) => "xscale-asinh",
            (true, Scale::Linear) => "yscale-linear",
            (true, Scale::Log10) => "yscale-log",
            (true, Scale::Asinh) => "yscale-asinh",
        }
    }

    /// The tooltip/status text for a scale (silx `STATE[(scale, "state")]`,
    /// e.g. `"Y-axis scale is linear"`).
    pub fn state_tooltip(&self, scale: Scale) -> String {
        let name = match scale {
            Scale::Linear => "linear",
            Scale::Log10 => "logarithmic",
            Scale::Asinh => "arcsinh",
        };
        format!("{}-axis scale is {name}", self.axis_letter())
    }

    /// Render the button as silx's `InstantPopup` tool button: the face shows
    /// the icon of the current scale ([`Self::icon_name`]) and a click opens
    /// the menu of scale actions. Returns `Some(new_scale)` if the user changed
    /// it this frame (the silx action `triggered` → `axis.setScale(...)` the
    /// host must apply), else `None`. GPU/UI — only the painted icons are tested.
    pub fn ui(&mut self, ui: &mut egui::Ui) -> Option<Scale> {
        let face = icons::popup_icon_button(
            ui,
            self.icon_name(self.scale),
            false,
            true,
            &self.state_tooltip(self.scale),
        );
        let mut changed = None;
        egui::Popup::menu(&face).show(|ui| changed = self.menu_ui(ui));
        changed
    }

    /// The menu of scale actions: each entry shows its icon and silx's label.
    fn menu_ui(&mut self, ui: &mut egui::Ui) -> Option<Scale> {
        let mut changed = None;
        for scale in [Scale::Linear, Scale::Log10, Scale::Asinh] {
            let clicked =
                icon_action(ui, self.icon_name(scale), &self.action_label(scale), None).clicked();
            if clicked {
                if self.set_scale(scale) {
                    changed = Some(scale);
                }
                ui.close();
            }
        }
        changed
    }
}

/// silx `RulerToolButton` (`tools/RulerToolButton.py:83-179`): a **checkable**
/// toolbar button that, while active, lets the user measure the distance between
/// two points by drawing a line ROI whose label shows the distance.
///
/// Following the same split as the other [`tool_buttons`](self) widgets, this
/// owns only the reusable pieces silx's `RulerToolButton` provides — the
/// checked/active state (silx `setCheckable(True)`/`isChecked`) and the
/// distance-label formatter (silx `buildDistanceText`) — and leaves the host to
/// drive the line ROI: when [`is_active`](Self::is_active) the caller enters a
/// line-ROI draw and names the drawn ROI with [`distance_text`](Self::distance_text).
/// silx's `_RulerROI` maps onto rsplot's existing line-ROI draw; rsplot has no
/// live-updating ROI format-function, so the host recomputes the label.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RulerToolButton {
    active: bool,
}

impl RulerToolButton {
    /// A ruler button, inactive by default (silx button starts unchecked).
    pub fn new() -> Self {
        Self::default()
    }

    /// Whether the ruler is active (silx `isChecked`). While active the host
    /// drives a line-ROI measurement.
    pub fn is_active(&self) -> bool {
        self.active
    }

    /// Set the active state (silx `setChecked`).
    pub fn set_active(&mut self, active: bool) {
        self.active = active;
    }

    /// Flip the active state and return the new value (silx checkable `toggle`).
    pub fn toggle(&mut self) -> bool {
        self.active = !self.active;
        self.active
    }

    /// The ruler label for a measured segment, mirroring silx
    /// `RulerToolButton.buildDistanceText`: the Euclidean distance between the
    /// two data-space endpoints, formatted `" {:.1}px"`. silx uses Python's
    /// `f"{distance: .1f}px"`; the space flag prints a leading space for a
    /// non-negative value, and the distance is a vector norm so it is always
    /// ≥ 0 — hence the always-present leading space. Pure and deterministic, so
    /// the formatting is unit-testable without a GPU backend.
    pub fn distance_text(start: [f64; 2], end: [f64; 2]) -> String {
        let dx = end[0] - start[0];
        let dy = end[1] - start[1];
        let distance = (dx * dx + dy * dy).sqrt();
        format!(" {distance:.1}px")
    }

    /// Render the checkable ruler button (silx `RulerToolButton`, a checkable
    /// `QToolButton`). Returns `Some(new_active)` when the user toggles it this
    /// frame (silx `toggled`), else `None`. GPU/UI — not covered by the tests.
    pub fn ui(&mut self, ui: &mut egui::Ui) -> Option<bool> {
        let name = icons::ButtonText {
            name: "Ruler",
            tooltip: None,
        };
        if icons::icon_button(ui, "ruler", self.active, true, name).clicked() {
            return Some(self.toggle());
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Menu-indicator arrows (6 x 4 pixel meshes) painted by `add` (silx
    /// `InstantPopup`).
    fn arrows(add: impl FnOnce(&mut egui::Ui)) -> usize {
        let ctx = egui::Context::default();
        let mut add = Some(add);
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            if let Some(add) = add.take() {
                add(ui);
            }
        });
        out.textures_delta.clear();
        out.shapes
            .iter()
            .filter(|c| match &c.shape {
                egui::Shape::Mesh(m) => {
                    m.texture_id == egui::TextureId::default()
                        && m.calc_bounds().size() == egui::vec2(6.0, 4.0)
                }
                _ => false,
            })
            .count()
    }

    /// silx puts `ProfileOptionToolButton` in a `QHBoxLayout`, where a
    /// `QToolButton` is its 16 px icon plus Fusion's padding (24x23), not the
    /// 24 px icon of a toolbar button.
    #[test]
    fn the_profile_option_button_is_a_layout_tool_button() {
        let ctx = egui::Context::default();
        let mut size = egui::Vec2::ZERO;
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            let _ = ProfileOptionToolButton::new().ui(ui);
            size = ui.min_rect().size();
        });
        out.textures_delta.clear();
        assert_eq!(size, icons::tool_button_size(icons::FRAMED_ICON_PX));
    }

    #[test]
    fn every_instant_popup_button_draws_the_dropdown_arrow() {
        assert_eq!(
            arrows(|ui| {
                let _ = AspectToolButton::new().ui(ui);
            }),
            1
        );
        assert_eq!(
            arrows(|ui| {
                let _ = AxisOriginToolButton::x_axis().ui(ui);
            }),
            1
        );
        assert_eq!(
            arrows(|ui| {
                let _ = AxisOriginToolButton::y_axis().ui(ui);
            }),
            1
        );
        assert_eq!(
            arrows(|ui| {
                let _ = ProfileOptionToolButton::new().ui(ui);
            }),
            1
        );
        assert_eq!(
            arrows(|ui| {
                let _ = SymbolToolButton::new().ui(ui);
            }),
            1
        );
        assert_eq!(
            arrows(|ui| {
                let _ = ScatterVisualizationToolButton::new().ui(ui);
            }),
            1
        );
        assert_eq!(
            arrows(|ui| {
                let _ = AxisScaleToolButton::x_axis().ui(ui);
            }),
            1
        );
        assert_eq!(
            arrows(|ui| {
                let _ = AxisScaleToolButton::y_axis().ui(ui);
            }),
            1
        );
    }

    /// silx slider `setTracking(False)`: the symbol size applies on release,
    /// not while the handle is dragged.
    #[test]
    fn symbol_size_slider_applies_on_release() {
        use egui_kittest::Harness;
        use egui_kittest::kittest::Queryable;
        let mut button = SymbolToolButton::new();
        // The handle starts under the press.
        button.set_size(SymbolToolButton::MIN_SIZE);
        let changes = std::cell::RefCell::new(Vec::<SymbolToolChange>::new());
        let mut harness = Harness::builder()
            .with_accessibility_check(false)
            .build_ui(|ui| {
                changes.borrow_mut().extend(button.menu_ui(ui));
            });
        harness.run();
        let rect = harness.get_by_role(egui::accesskit::Role::Slider).rect();
        let y = rect.center().y;
        let press = rect.left() + 2.0;
        harness.hover_at(egui::pos2(press, y));
        harness.event(egui::Event::PointerButton {
            pos: egui::pos2(press, y),
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: Default::default(),
        });
        harness.run();
        harness.hover_at(egui::pos2(press + 33.0, y));
        harness.run();
        assert!(changes.borrow().is_empty(), "still dragging");
        harness.event(egui::Event::PointerButton {
            pos: egui::pos2(press + 33.0, y),
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: Default::default(),
        });
        harness.run();
        let changes = changes.borrow();
        assert!(
            matches!(changes.as_slice(), [SymbolToolChange::Size(s)]
                if *s > SymbolToolButton::MIN_SIZE && s.fract() == 0.0),
            "one change on release: {changes:?}"
        );
    }

    /// silx adds a `QSlider` (PlotToolButtons.py:565-572): its groove pages
    /// ten steps at once rather than jumping to the pointer.
    #[test]
    fn the_symbol_size_slider_groove_pages() {
        use egui_kittest::Harness;
        use egui_kittest::kittest::Queryable;
        let mut button = SymbolToolButton::new();
        button.set_size(SymbolToolButton::MIN_SIZE);
        let changes = std::cell::RefCell::new(Vec::<SymbolToolChange>::new());
        let mut harness = Harness::builder()
            .with_accessibility_check(false)
            .build_ui(|ui| {
                changes.borrow_mut().extend(button.menu_ui(ui));
            });
        harness.run();
        let rect = harness.get_by_role(egui::accesskit::Role::Slider).rect();
        let pos = egui::pos2(rect.right() - 2.0, rect.center().y);
        harness.hover_at(pos);
        for pressed in [true, false] {
            harness.event(egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Default::default(),
            });
            // Held no longer than the 500 ms before the page repeats.
            harness.run_steps(1);
        }
        assert_eq!(changes.borrow().as_slice(), [SymbolToolChange::Size(11.0)]);
    }

    /// The button `ui` draws, with its menu open (`face` is the button's
    /// tooltip).
    fn open_menu<'a>(face: &str, ui: impl FnMut(&mut egui::Ui) + 'a) -> egui_kittest::Harness<'a> {
        use egui_kittest::kittest::Queryable;
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .with_size(egui::vec2(400.0, 500.0))
            .build_ui(ui);
        h.get_by_label(face).click();
        h.run();
        h
    }

    /// A `QMenu` popped up from its button draws its actions only; its title
    /// names it where it is a submenu (silx PlotToolButtons.py:507).
    #[test]
    fn the_profile_dimension_menu_shows_no_title() {
        use egui_kittest::kittest::Queryable;
        let mut b = ProfileToolButton::new();
        let h = open_menu(ProfileToolButton::state_tooltip(1), move |ui| {
            b.ui(ui);
        });
        assert!(
            h.query_by_label(ProfileToolButton::action_label(2))
                .is_some()
        );
        assert!(h.query_by_label(ProfileToolButton::MENU_TITLE).is_none());
    }

    /// silx leaves these menus' actions uncheckable (PlotToolButtons.py:91-98,
    /// :155-157, :270-273, :585): none shows the current state.
    #[test]
    fn uncheckable_menu_actions_show_no_selection() {
        use egui_kittest::kittest::{NodeT, Queryable};
        fn check(face: &str, labels: &[&str], ui: impl FnMut(&mut egui::Ui)) {
            let h = open_menu(face, ui);
            for label in labels {
                let node = h.get_by_label(label);
                assert_eq!(node.accesskit_node().toggled(), None, "{label}");
            }
        }
        let mut aspect = AspectToolButton::new();
        check(
            AspectToolButton::state_tooltip(false),
            &[
                AspectToolButton::action_label(true),
                AspectToolButton::action_label(false),
            ],
            move |ui| {
                aspect.ui(ui);
            },
        );
        let mut origin = AxisOriginToolButton::y_axis();
        check(
            origin.state_tooltip(false),
            &[origin.action_label(false), origin.action_label(true)],
            move |ui| {
                origin.ui(ui);
            },
        );
        let mut scale = AxisScaleToolButton::y_axis();
        let labels = [Scale::Linear, Scale::Log10, Scale::Asinh].map(|s| scale.action_label(s));
        check(
            &scale.state_tooltip(Scale::Linear),
            &labels.each_ref().map(String::as_str),
            move |ui| {
                scale.ui(ui);
            },
        );
        let mut symbol = SymbolToolButton::new();
        check(
            SymbolToolButton::TOOLTIP,
            &Symbol::MENU.map(Symbol::menu_name),
            move |ui| {
                symbol.ui(ui);
            },
        );
    }

    /// `QMenu` shows no action tooltips unless `toolTipsVisible` is set,
    /// which silx leaves off.
    #[test]
    fn menu_actions_show_no_tooltip() {
        use egui_kittest::kittest::Queryable;
        let mut aspect = AspectToolButton::new();
        let mut h = open_menu(AspectToolButton::state_tooltip(false), move |ui| {
            aspect.ui(ui);
        });
        h.get_by_label(AspectToolButton::action_label(true)).hover();
        // Past egui's tooltip delay.
        for _ in 0..8 {
            h.step();
        }
        assert!(
            h.query_by_label(AspectToolButton::state_tooltip(true))
                .is_none()
        );
    }

    /// A `QMenu` stays open for a click on its widget action.
    #[test]
    fn the_symbol_menu_stays_open_for_a_slider_click() {
        use egui_kittest::kittest::Queryable;
        let mut b = SymbolToolButton::new();
        let mut h = open_menu(SymbolToolButton::TOOLTIP, move |ui| {
            b.ui(ui);
        });
        h.get_by_role(egui::accesskit::Role::Slider).click();
        h.run();
        assert!(h.query_by_role(egui::accesskit::Role::Slider).is_some());
        h.get_by_label(Symbol::menu_name(Symbol::MENU[0])).click();
        h.run();
        assert!(h.query_by_role(egui::accesskit::Role::Slider).is_none());
    }

    /// A release over no action closes a `QMenu` that saw the press
    /// (qmenu.cpp:2927-2975, `!action`): the menu's margin closes it.
    #[test]
    fn a_release_in_the_menu_margin_closes_the_symbol_menu() {
        use egui_kittest::kittest::Queryable;
        let mut b = SymbolToolButton::new();
        let mut h = open_menu(SymbolToolButton::TOOLTIP, move |ui| {
            b.ui(ui);
        });
        let entry = h.get_by_label(Symbol::menu_name(Symbol::MENU[0])).rect();
        let margin = egui::pos2(entry.left() - 3.0, entry.center().y);
        assert!(h.query_by_role(egui::accesskit::Role::Slider).is_some());
        h.drag_at(margin);
        h.run();
        assert!(h.query_by_role(egui::accesskit::Role::Slider).is_some());
        h.drop_at(margin);
        h.run();
        assert!(h.query_by_role(egui::accesskit::Role::Slider).is_none());
    }

    #[test]
    fn a_release_in_a_scatter_menu_margin_closes_the_whole_menu() {
        use egui_kittest::kittest::Queryable;
        let mut b = ScatterVisualizationToolButton::new();
        let mut h = open_menu(ScatterVisualizationToolButton::TOOLTIP, move |ui| {
            b.ui(ui);
        });
        h.get_by_label("Symbol Size").click();
        h.run();
        h.run();
        let slider = h.get_by_role(egui::accesskit::Role::Slider).rect();
        let margin = egui::pos2(slider.left() - 3.0, slider.center().y);
        h.drag_at(margin);
        h.run();
        h.drop_at(margin);
        h.run();
        assert!(h.query_by_label("Symbol Size").is_none());
        assert!(h.query_by_role(egui::accesskit::Role::Slider).is_none());
    }

    /// silx adds a bare `QSlider` to the menu (PlotToolButtons.py:565-572).
    #[test]
    fn the_symbol_size_slider_has_no_caption() {
        use egui_kittest::kittest::Queryable;
        let mut b = SymbolToolButton::new();
        let h = open_menu(SymbolToolButton::TOOLTIP, move |ui| {
            b.ui(ui);
        });
        assert_eq!(h.query_all_by_label("Size").count(), 0);
        let boxes = h.query_all_by_role(egui::accesskit::Role::SpinButton);
        assert_eq!(boxes.count(), 0);
    }

    #[test]
    fn profile_option_button_follows_silx_states() {
        // silx `ProfileOptionToolButton`: starts on "mean"; only sum or mean.
        let mut b = ProfileOptionToolButton::new();
        assert_eq!(b.method(), ProfileMethod::Mean);
        assert_eq!(
            ProfileOptionToolButton::state_tooltip(ProfileMethod::Mean),
            "Compute profile mean"
        );
        assert_eq!(
            ProfileOptionToolButton::icon_name(ProfileMethod::Sum),
            "math-sigma"
        );
        assert_eq!(
            ProfileOptionToolButton::icon_name(ProfileMethod::Mean),
            "math-mean"
        );
        assert!(b.set_sum());
        assert_eq!(b.method(), ProfileMethod::Sum);
        assert!(!b.set_sum(), "no change, no sigMethodChanged");
        assert!(b.set_mean());
        assert_eq!(b.method(), ProfileMethod::Mean);
    }

    #[test]
    fn profile_option_button_face_and_menu_entries_paint_icons() {
        let mut b = ProfileOptionToolButton::new();
        assert_eq!(
            icons::textured_meshes(|ui| {
                b.ui(ui);
            }),
            1
        );
        assert_eq!(
            icons::textured_meshes(|ui| {
                b.menu_ui(ui);
            }),
            2
        );
    }

    #[test]
    fn scale_button_face_and_menu_entries_paint_icons() {
        let mut b = AxisScaleToolButton::y_axis();
        assert_eq!(
            icons::textured_meshes(|ui| {
                b.ui(ui);
            }),
            1
        );
        assert_eq!(
            icons::textured_meshes(|ui| {
                b.menu_ui(ui);
            }),
            3
        );
    }

    #[test]
    fn scale_icons_follow_silx_and_are_bundled() {
        for (b, axis) in [
            (AxisScaleToolButton::x_axis(), "x"),
            (AxisScaleToolButton::y_axis(), "y"),
        ] {
            for (scale, suffix) in [
                (Scale::Linear, "linear"),
                (Scale::Log10, "log"),
                (Scale::Asinh, "asinh"),
            ] {
                let name = b.icon_name(scale);
                assert_eq!(name, format!("{axis}scale-{suffix}"));
                assert!(crate::widget::icons::svg_source(name).is_some(), "{name}");
            }
        }
    }

    #[test]
    fn aspect_button_states_match_silx() {
        let mut b = AspectToolButton::new();
        assert!(!b.keep());
        assert!(!b.set_keep(false));
        assert!(b.set_keep(true));
        assert_eq!(AspectToolButton::icon_name(true), "shape-circle-solid");
        assert_eq!(AspectToolButton::icon_name(false), "shape-ellipse-solid");
        assert_eq!(
            AspectToolButton::action_label(true),
            "Keep data aspect ratio"
        );
        assert_eq!(
            AspectToolButton::action_label(false),
            "Do no keep data aspect ratio"
        );
        assert_eq!(
            AspectToolButton::state_tooltip(true),
            "Aspect ratio is kept"
        );
        assert_eq!(
            AspectToolButton::state_tooltip(false),
            "Aspect ratio is not kept"
        );
    }

    #[test]
    fn aspect_button_face_and_menu_paint_icons() {
        let mut b = AspectToolButton::new();
        assert_eq!(
            icons::textured_meshes(|ui| {
                b.ui(ui);
            }),
            1
        );
        assert_eq!(
            icons::textured_meshes(|ui| {
                b.menu_ui(ui);
            }),
            2
        );
    }

    #[test]
    fn axis_origin_states_match_silx() {
        let x = AxisOriginToolButton::x_axis();
        let y = AxisOriginToolButton::y_axis();
        assert!(!x.inverted() && !y.inverted());
        assert_eq!(x.icon_name(true), "plot-xleft");
        assert_eq!(x.icon_name(false), "plot-xright");
        assert_eq!(y.icon_name(true), "plot-ydown");
        assert_eq!(y.icon_name(false), "plot-yup");
        assert_eq!(x.action_label(true), "Set X-axis origin on the right");
        assert_eq!(x.action_label(false), "Set X-axis origin on the left");
        assert_eq!(y.action_label(true), "Set Y-axis origin at the top");
        assert_eq!(y.action_label(false), "Set Y-axis origin at the bottom");
        assert_eq!(x.state_tooltip(true), "X-axis origin is on the right");
        assert_eq!(y.state_tooltip(false), "Y-axis origin is at the bottom");
        let mut y = y;
        assert!(!y.set_inverted(false));
        assert!(y.set_inverted(true));
    }

    #[test]
    fn axis_origin_face_and_menu_paint_icons() {
        let mut b = AxisOriginToolButton::y_axis();
        assert_eq!(
            icons::textured_meshes(|ui| {
                b.ui(ui);
            }),
            1
        );
        assert_eq!(
            icons::textured_meshes(|ui| {
                b.menu_ui(ui);
            }),
            2
        );
    }

    #[test]
    fn scatter_visualization_menu_matches_silx() {
        use ScatterVisualization as V;
        let modes: Vec<_> = ScatterVisualizationToolButton::menu_modes().collect();
        assert_eq!(
            modes,
            [V::Points, V::Solid, V::RegularGrid, V::IrregularGrid],
            "every mode but BinnedStatistic"
        );
        let labels: Vec<_> = modes
            .iter()
            .map(|m| ScatterVisualizationToolButton::mode_label(*m))
            .collect();
        assert_eq!(
            labels,
            ["Points", "Solid", "Regular_grid", "Irregular_grid"],
            "silx str.capitalize() keeps the underscore"
        );
        let reductions: Vec<_> = ScatterVisualizationToolButton::REDUCTIONS
            .iter()
            .map(|(_, l)| *l)
            .collect();
        assert_eq!(reductions, ["Mean", "Count", "Sum"]);
    }

    #[test]
    fn scatter_visualization_bins_follow_silx_slider() {
        let mut b = ScatterVisualizationToolButton::new();
        assert_eq!(b.bins(), 100);
        b.set_bins(1);
        assert_eq!(b.bins(), 10);
        b.set_bins(5000);
        assert_eq!(b.bins(), 1000);
        b.set_bins(250);
        assert_eq!(b.bins(), 250);
    }

    #[test]
    fn scatter_visualization_button_face_paints_the_eye_icon() {
        assert!(icons::svg_source("eye").is_some());
        let mut b = ScatterVisualizationToolButton::new();
        assert_eq!(
            icons::textured_meshes(|ui| {
                b.ui(ui);
            }),
            1
        );
    }

    /// silx's "Symbol" and "Symbol Size" submenus carry the plot-symbols icon
    /// (PlotToolButtons.py:698-701).
    #[test]
    fn scatter_symbol_submenus_paint_the_plot_symbols_icon() {
        let mut b = ScatterVisualizationToolButton::new();
        assert_eq!(
            icons::textured_meshes(|ui| {
                b.menu_ui(ui);
            }),
            2
        );
    }

    #[test]
    fn profile_and_symbol_faces_paint_silx_icons() {
        assert_eq!(ProfileToolButton::icon_name(1), "profile1D");
        assert_eq!(ProfileToolButton::icon_name(2), "profile2D");
        assert_eq!(ProfileToolButton::MENU_TITLE, "Select profile dimension");
        assert_eq!(SymbolToolButton::TOOLTIP, "Set symbol size and marker");
        let mut p = ProfileToolButton::new();
        assert_eq!(
            icons::textured_meshes(|ui| {
                p.ui(ui);
            }),
            1
        );
        assert_eq!(
            icons::textured_meshes(|ui| {
                p.menu_ui(ui);
            }),
            2
        );
        let mut s = SymbolToolButton::new();
        assert_eq!(
            icons::textured_meshes(|ui| {
                s.ui(ui);
            }),
            1
        );
    }

    #[test]
    fn profile_button_defaults_to_1d() {
        assert_eq!(ProfileToolButton::new().dimension(), 1);
    }

    #[test]
    fn profile_set_dimension_accepts_only_1_and_2() {
        let mut b = ProfileToolButton::new();
        // No-op on the current value.
        assert!(!b.set_dimension(1));
        // Switch to 2D.
        assert!(b.set_dimension(2));
        assert_eq!(b.dimension(), 2);
        // Out-of-range is rejected and leaves the state at 2.
        assert!(!b.set_dimension(0));
        assert!(!b.set_dimension(3));
        assert_eq!(b.dimension(), 2);
        // Back to 1D.
        assert!(b.set_dimension(1));
        assert_eq!(b.dimension(), 1);
    }

    #[test]
    fn profile_labels_match_silx_state() {
        assert_eq!(
            ProfileToolButton::action_label(1),
            "1D profile on visible image"
        );
        assert_eq!(
            ProfileToolButton::action_label(2),
            "2D profile on image stack"
        );
        assert_eq!(
            ProfileToolButton::state_tooltip(1),
            "1D profile is computed on visible image"
        );
        assert_eq!(
            ProfileToolButton::state_tooltip(2),
            "2D profile is computed, one 1D profile for each image in the stack"
        );
    }

    #[test]
    fn axis_scale_buttons_default_to_linear_and_track_changes() {
        let mut x = AxisScaleToolButton::x_axis();
        assert_eq!(x.scale(), Scale::Linear);
        // No-op on the current value; a real change reports true.
        assert!(!x.set_scale(Scale::Linear));
        assert!(x.set_scale(Scale::Log10));
        assert_eq!(x.scale(), Scale::Log10);
    }

    #[test]
    fn axis_scale_labels_match_silx_state() {
        // silx STATE[(scale, "action")] / [(scale, "state")]
        // (PlotToolButtons.py:236-247, 315-326), per axis.
        let x = AxisScaleToolButton::x_axis();
        let y = AxisScaleToolButton::y_axis();
        assert_eq!(x.action_label(Scale::Linear), "Linear X-axis");
        assert_eq!(x.action_label(Scale::Log10), "Logarithmic X-axis");
        assert_eq!(y.action_label(Scale::Linear), "Linear Y-axis");
        assert_eq!(y.action_label(Scale::Log10), "Logarithmic Y-axis");
        assert_eq!(x.state_tooltip(Scale::Linear), "X-axis scale is linear");
        assert_eq!(y.state_tooltip(Scale::Log10), "Y-axis scale is logarithmic");
    }

    #[test]
    fn symbol_button_defaults_to_circle_at_silx_size() {
        let b = SymbolToolButton::new();
        assert_eq!(b.symbol(), Some(Symbol::Circle));
        assert_eq!(b.size(), 6.0);
    }

    #[test]
    fn symbol_set_size_clamps_to_silx_slider_range() {
        let mut b = SymbolToolButton::new();
        b.set_size(0.5);
        assert_eq!(b.size(), SymbolToolButton::MIN_SIZE); // 1.0
        b.set_size(99.0);
        assert_eq!(b.size(), SymbolToolButton::MAX_SIZE); // 20.0
        b.set_size(12.0);
        assert_eq!(b.size(), 12.0);
    }

    #[test]
    fn symbol_set_symbol_updates_selection() {
        let mut b = SymbolToolButton::new();
        b.set_symbol(Some(Symbol::Diamond));
        assert_eq!(b.symbol(), Some(Symbol::Diamond));
        // silx "None" entry: the empty symbol.
        b.set_symbol(None);
        assert_eq!(b.symbol(), None);
    }

    #[test]
    fn ruler_button_defaults_inactive_and_toggles() {
        let mut b = RulerToolButton::new();
        assert!(!b.is_active(), "silx ruler button starts unchecked");
        assert!(b.toggle(), "toggle activates");
        assert!(b.is_active());
        assert!(!b.toggle(), "toggle deactivates");
        assert!(!b.is_active());
        b.set_active(true);
        assert!(b.is_active());
    }

    /// silx `RulerToolButton`: a checkable toolbar button with the ruler
    /// icon and no tooltip (`RulerToolButton.py:104-109`).
    #[test]
    fn the_ruler_button_is_an_icon_without_tooltip() {
        use egui_kittest::kittest::Queryable;
        let mut button = RulerToolButton::new();
        let mut size = egui::Vec2::ZERO;
        let mut harness = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .with_step_dt(1.0)
            .build_ui(|ui| {
                let before = ui.cursor().min;
                let _ = button.ui(ui);
                size = ui.min_rect().max - before;
            });
        harness.get_by_label("Ruler").hover();
        harness.run_steps(4);
        let tooltip = harness.ctx.memory(|m| {
            m.areas()
                .visible_layer_ids()
                .iter()
                .any(|layer| layer.order == egui::Order::Tooltip)
        });
        assert!(!tooltip);
        harness.get_by_label("Ruler").click_accesskit();
        harness.run_steps(2);
        drop(harness);
        assert_eq!(size, icons::tool_button_size(icons::TOOLBAR_ICON_PX));
        assert!(button.is_active());
    }

    #[test]
    fn ruler_distance_text_matches_silx_format() {
        // 3-4-5 right triangle: norm == 5.0. silx `f"{5.0: .1f}px"` -> " 5.0px"
        // (space flag => leading space for the non-negative norm).
        assert_eq!(
            RulerToolButton::distance_text([0.0, 0.0], [3.0, 4.0]),
            " 5.0px"
        );
        // Zero-length segment.
        assert_eq!(
            RulerToolButton::distance_text([2.0, 7.0], [2.0, 7.0]),
            " 0.0px"
        );
        // Direction-independent (norm), and rounds to one decimal.
        assert_eq!(
            RulerToolButton::distance_text([4.0, 4.0], [0.0, 1.0]),
            " 5.0px"
        );
        assert_eq!(
            RulerToolButton::distance_text([0.0, 0.0], [1.0, 1.0]),
            " 1.4px"
        );
    }
}
