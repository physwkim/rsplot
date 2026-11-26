//! ROI manager: a detached window that edits the plot's regions of interest —
//! each ROI's color, name, current/highlighted state, line width/style, and
//! fill — directly on the plot's single ROI collection, mirroring silx
//! `RegionOfInterestManager` / `RegionOfInterestTableWidget` (`tools/roi.py`).
//!
//! The ROIs themselves (geometry + appearance, [`ManagedRoi`]) live on the
//! [`Plot`](crate::core::plot::Plot) as the single source of truth and are
//! rendered by the live plot, so edits here appear on the plot immediately.
//! This widget owns no ROI state — only its window's open/position — so there
//! is one ROI collection, not two.

use crate::core::roi::{Roi, RoiInteractionMode};
use crate::widget::icons;
// `ManagedRoi`/`RoiLineStyle` live in `core::roi` (the geometry's home) so
// `Plot::rois` can own them; re-exported here to keep the
// `widget::roi_manager::{ManagedRoi, RoiLineStyle}` import path valid.
pub use crate::core::roi::{ManagedRoi, RoiLineStyle};
use crate::widget::high_level::Plot2D;
use crate::widget::interaction::RoiDrawKind;
use crate::widget::plot_widget::PlotInteractionMode;

/// A detached window that edits the plot's ROIs (silx `RegionOfInterestManager`
/// table). Stateless beyond its window: every control mutates the plot's single
/// [`ManagedRoi`] collection, so changes render on the plot at once.
pub struct RoiManagerWidget {
    win: crate::widget::detached::DetachedWindow,
    /// Whether the detached manager window is shown.
    pub open: bool,
    /// silx `CreateRoiModeAction.setSingleShot` for every creation action.
    single_shot: bool,
    /// `PlotResponse::roi_created` of the last plot frame, consumed by the next
    /// [`Self::ui`] to stop a single-shot creation.
    roi_created: bool,
}

/// The ROI kinds the manager offers creation actions for, in silx
/// `RegionOfInterestManager.ROI_CLASSES` order.
pub const CREATE_ROI_KINDS: [RoiDrawKind; 12] = [
    RoiDrawKind::Point,
    RoiDrawKind::Cross,
    RoiDrawKind::Rect,
    RoiDrawKind::Circle,
    RoiDrawKind::Ellipse,
    RoiDrawKind::Polygon,
    RoiDrawKind::Line,
    RoiDrawKind::HLine,
    RoiDrawKind::VLine,
    RoiDrawKind::Arc,
    RoiDrawKind::HRange,
    RoiDrawKind::Band,
];

impl Default for RoiManagerWidget {
    fn default() -> Self {
        Self {
            win: crate::widget::detached::DetachedWindow::new(
                egui::Id::new("roi_manager_widget"),
                egui::vec2(320.0, 360.0),
            ),
            open: false,
            single_shot: false,
            roi_created: false,
        }
    }
}

impl RoiManagerWidget {
    /// Create a new ROI Manager Widget.
    pub fn new() -> Self {
        Self::default()
    }

    /// silx `setSingleShot` on every creation action: creation stops after the
    /// first ROI is finalized.
    #[must_use]
    pub fn with_single_shot(mut self, single_shot: bool) -> Self {
        self.single_shot = single_shot;
        self
    }

    /// Report the frame's `PlotResponse::roi_created` (call once per plot
    /// frame, before [`Self::ui`]); a single-shot action stops on it.
    pub fn set_roi_created(&mut self, created: Option<usize>) {
        self.roi_created |= created.is_some();
    }

    /// The creation actions in silx order, carrying this manager's single-shot.
    pub fn create_actions(&self) -> Vec<CreateRoiModeAction> {
        CREATE_ROI_KINDS
            .iter()
            .map(|&k| CreateRoiModeAction::new(k).with_single_shot(self.single_shot))
            .collect()
    }

    /// Show the ROI Manager floating window: a row per plot ROI (current-ROI
    /// radio, color swatch, name field, line width/style, fill toggle, remove
    /// button), buttons to add each ROI kind centered on the plot view, and a
    /// clear-all button (silx `RegionOfInterestTableWidget` /
    /// `RegionOfInterestManager`). Every control edits `plot`'s ROIs directly.
    pub fn show(&mut self, ctx: &egui::Context, plot: &mut Plot2D) {
        if !self.open {
            return;
        }
        let pos = self.win.position(ctx);
        let id = self.win.id();
        let size = self.win.size();
        let signals =
            crate::widget::detached::show_detached(ctx, id, "ROI Manager", size, pos, |ui| {
                self.ui(ui, plot);
            });
        self.win.apply_signals(&signals, &mut self.open);
    }

    /// Render the manager controls into `ui`, editing `plot`'s ROIs. Seeds new
    /// ROIs at the center of the plot's current view.
    pub fn ui(&mut self, ui: &mut egui::Ui, plot: &mut Plot2D) {
        let mut remove_idx: Option<usize> = None;
        let mut make_current: Option<usize> = None;
        // Per-row color fallback and the current selection, read before the
        // mutable row loop (the Plot owns both).
        let default_color = plot.plot().roi_color;
        let current = plot.current_roi();

        egui::ScrollArea::vertical()
            .max_height(220.0)
            .show(ui, |ui| {
                for (i, r) in plot.rois_mut().iter_mut().enumerate() {
                    ui.horizontal(|ui| {
                        // Current-ROI radio: selecting one deselects the rest.
                        if ui
                            .radio(r.selected, "")
                            .on_hover_text("Make current")
                            .clicked()
                        {
                            make_current = Some(i);
                        }
                        ui.checkbox(&mut r.visible, "")
                            .on_hover_text("Show this ROI");
                        ui.checkbox(&mut r.editable, "")
                            .on_hover_text("Allow editing this ROI");
                        ui.label(roi_kind(&r.roi))
                            .on_hover_text(roi_description(&r.roi));
                        // Per-ROI color (defaults to the plot's ROI color).
                        let mut color = r.color.unwrap_or(default_color);
                        if ui.color_edit_button_srgba(&mut color).changed() {
                            r.color = Some(color);
                        }
                        ui.add(
                            egui::TextEdit::singleline(&mut r.name)
                                .desired_width(70.0)
                                .hint_text("name"),
                        );
                        // Line width (silx setLineWidth).
                        ui.add(
                            egui::DragValue::new(&mut r.line_width)
                                .speed(0.1)
                                .range(0.1..=20.0)
                                .prefix("w "),
                        )
                        .on_hover_text("Line width");
                        // Line style (silx setLineStyle).
                        egui::ComboBox::from_id_salt(("roi_line_style", i))
                            .selected_text(r.line_style.label())
                            .width(36.0)
                            .show_ui(ui, |ui| {
                                for s in [
                                    RoiLineStyle::Solid,
                                    RoiLineStyle::Dashed,
                                    RoiLineStyle::Dotted,
                                ] {
                                    ui.selectable_value(&mut r.line_style, s, s.label());
                                }
                            });
                        // Gap color for dashed/dotted outlines (silx
                        // setLineGapColor): a checkbox enables it, then a swatch
                        // edits it. Only affects non-solid line styles.
                        let mut has_gap = r.gap_color.is_some();
                        if ui
                            .checkbox(&mut has_gap, "gap")
                            .on_hover_text("Fill dash/dot gaps with a color")
                            .changed()
                        {
                            r.gap_color = has_gap.then_some(default_color);
                        }
                        if let Some(mut gap) = r.gap_color
                            && ui.color_edit_button_srgba(&mut gap).changed()
                        {
                            r.gap_color = Some(gap);
                        }
                        // Fill toggle (silx setFill).
                        ui.checkbox(&mut r.fill, "fill")
                            .on_hover_text("Fill interior");
                        if icons::icon_button(ui, "remove", false, true, "Remove this ROI")
                            .clicked()
                        {
                            remove_idx = Some(i);
                        }
                    });
                }
            });

        if let Some(i) = make_current {
            // Toggle: clicking the current ROI's radio clears the selection.
            let next = if current == Some(i) { None } else { Some(i) };
            plot.set_current_roi(next);
        }
        if let Some(idx) = remove_idx {
            plot.remove_roi(idx);
        }

        // silx toolbar: one checkable "Add <ROI>" action per kind, then the
        // interaction-mode selector of the current ROI.
        let roi_created = std::mem::take(&mut self.roi_created);
        ui.separator();
        ui.horizontal_wrapped(|ui| {
            for action in self.create_actions() {
                action.ui(ui, plot, roi_created);
            }
        });
        RoiModeSelectorAction::ui(ui, plot);

        // Seed new ROIs at the center of the current view.
        let (x0, x1) = plot.x_limits();
        let (y0, y1) = plot
            .y_limits(crate::core::transform::YAxis::Left)
            .unwrap_or((0.0, 1.0));
        let cx = (x0 + x1) * 0.5;
        let cy = (y0 + y1) * 0.5;
        let dx = (x1 - x0) * 0.2;
        let dy = (y1 - y0) * 0.2;

        ui.separator();
        ui.horizontal_wrapped(|ui| {
            if icons::icon_or_text_button(
                ui,
                Some("add-shape-rectangle"),
                "+ Rect",
                false,
                "Add rectangle ROI",
            )
            .clicked()
            {
                plot.add_roi(Roi::Rect {
                    x: (cx - dx, cx + dx),
                    y: (cy - dy, cy + dy),
                });
            }
            if icons::icon_or_text_button(
                ui,
                Some("add-range-horizontal"),
                "+ HRange",
                false,
                "Add horizontal range ROI",
            )
            .clicked()
            {
                plot.add_roi(Roi::HRange {
                    y: (cy - dy, cy + dy),
                });
            }
            if icons::icon_or_text_button(ui, None, "+ HLine", false, "Add horizontal line ROI")
                .clicked()
            {
                plot.add_roi(Roi::HLine { y: cy });
            }
            if icons::icon_or_text_button(ui, None, "+ VLine", false, "Add vertical line ROI")
                .clicked()
            {
                plot.add_roi(Roi::VLine { x: cx });
            }
            if icons::icon_or_text_button(ui, None, "+ VRange", false, "Add vertical range ROI")
                .clicked()
            {
                plot.add_roi(Roi::VRange {
                    x: (cx - dx, cx + dx),
                });
            }
            if icons::icon_or_text_button(
                ui,
                Some("add-shape-point"),
                "+ Point",
                false,
                "Add point ROI",
            )
            .clicked()
            {
                plot.add_roi(Roi::Point { x: cx, y: cy });
            }
            if icons::icon_or_text_button(
                ui,
                Some("add-shape-cross"),
                "+ Cross",
                false,
                "Add cross ROI",
            )
            .clicked()
            {
                plot.add_roi(Roi::Cross { center: (cx, cy) });
            }
            if icons::icon_or_text_button(
                ui,
                Some("add-shape-diagonal"),
                "+ Line",
                false,
                "Add line ROI",
            )
            .clicked()
            {
                plot.add_roi(Roi::Line {
                    start: (cx - dx, cy),
                    end: (cx + dx, cy),
                });
            }
            if icons::icon_or_text_button(
                ui,
                Some("add-shape-circle"),
                "+ Circle",
                false,
                "Add circle ROI",
            )
            .clicked()
            {
                plot.add_roi(Roi::Circle {
                    center: (cx, cy),
                    radius: dx.abs().max(dy.abs()),
                });
            }
            if icons::icon_or_text_button(
                ui,
                Some("add-shape-ellipse"),
                "+ Ellipse",
                false,
                "Add ellipse ROI",
            )
            .clicked()
            {
                plot.add_roi(Roi::Ellipse {
                    center: (cx, cy),
                    radii: (dx.abs(), dy.abs()),
                    orientation: 0.0,
                });
            }
            if icons::icon_or_text_button(ui, Some("add-shape-arc"), "+ Arc", false, "Add arc ROI")
                .clicked()
            {
                // A quarter-ring centered on the view (silx ArcROI).
                let r = dx.abs().max(dy.abs()).max(f64::EPSILON);
                plot.add_roi(Roi::Arc {
                    center: (cx, cy),
                    // ring from 0.5r to r: radius (mean) 0.75r, weight (thickness) 0.5r.
                    radius: r * 0.75,
                    weight: r * 0.5,
                    start_angle: 0.0,
                    end_angle: std::f64::consts::FRAC_PI_2,
                });
            }
            if icons::icon_or_text_button(
                ui,
                Some("add-shape-rotated-rectangle"),
                "+ Band",
                false,
                "Add band ROI",
            )
            .clicked()
            {
                plot.add_roi(Roi::Band {
                    begin: (cx - dx, cy),
                    end: (cx + dx, cy),
                    width: dy.abs(),
                });
            }
        });

        if !plot.rois().is_empty() && ui.button("Clear all").clicked() {
            plot.clear_rois();
        }
    }
}

/// silx `RoiModeSelector` (`tools/roi.py`): a "Mode:" label and a combo of the
/// ROI's available interaction modes, each with its description as tooltip.
/// Like silx it is not shown at all when the ROI offers one mode or none.
pub struct RoiModeSelector;

impl RoiModeSelector {
    /// silx `setRoi`: visible only for a ROI with more than one mode.
    pub fn is_visible(roi: &ManagedRoi) -> bool {
        roi.available_interaction_modes().len() > 1
    }

    /// Draw the selector for `roi`; returns the mode the user picked this frame
    /// (silx `__modeSelected` → `roi.setInteractionMode`). It does not apply it:
    /// the caller sets it on the plot so the change event fires.
    pub fn ui(
        ui: &mut egui::Ui,
        id_salt: impl std::hash::Hash + std::fmt::Debug,
        roi: &ManagedRoi,
    ) -> Option<RoiInteractionMode> {
        if !Self::is_visible(roi) {
            return None;
        }
        let current = roi.interaction_mode();
        let mut picked = None;
        ui.horizontal(|ui| {
            ui.label("Mode:");
            egui::ComboBox::from_id_salt(id_salt)
                .selected_text(current.map_or("", RoiInteractionMode::label))
                .show_ui(ui, |ui| {
                    for &mode in roi.available_interaction_modes() {
                        if ui
                            .selectable_label(current == Some(mode), mode.label())
                            .on_hover_text(mode.description())
                            .clicked()
                            && current != Some(mode)
                        {
                            picked = Some(mode);
                        }
                    }
                });
        });
        picked
    }
}

/// silx `RoiModeSelectorAction`: a [`RoiModeSelector`] bound to the plot's
/// current ROI (silx follows `roiManager.sigCurrentRoiChanged`; here the plot's
/// current ROI is read each frame, so nothing can go stale).
pub struct RoiModeSelectorAction;

impl RoiModeSelectorAction {
    /// Show the selector for `plot`'s current ROI and apply a pick through
    /// [`Plot2D::set_roi_interaction_mode`]. Shows nothing without a current
    /// ROI.
    pub fn ui(ui: &mut egui::Ui, plot: &mut Plot2D) {
        let Some(index) = plot.current_roi() else {
            return;
        };
        let Some(roi) = plot.rois().get(index) else {
            return;
        };
        if let Some(mode) = RoiModeSelector::ui(ui, ("roi_mode_selector", index), roi) {
            plot.set_roi_interaction_mode(index, mode);
        }
    }
}

/// silx `CreateRoiModeAction` (`tools/roi.py`): the checkable "Add <NAME>" action
/// that arms creation of one ROI kind on the plot. It keeps no checked flag of
/// its own — it is checked exactly while the plot is in
/// [`PlotInteractionMode::RoiCreate`] for its kind, so it cannot drift from the
/// plot. The transitions are pure functions of the plot's mode; [`Self::ui`]
/// applies them to a [`Plot2D`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CreateRoiModeAction {
    kind: RoiDrawKind,
    single_shot: bool,
}

impl CreateRoiModeAction {
    pub fn new(kind: RoiDrawKind) -> Self {
        Self {
            kind,
            single_shot: false,
        }
    }

    /// silx `setSingleShot`: stop creating after the first ROI is finalized.
    #[must_use]
    pub fn with_single_shot(mut self, single_shot: bool) -> Self {
        self.single_shot = single_shot;
        self
    }

    /// silx `getSingleShot`.
    pub fn single_shot(&self) -> bool {
        self.single_shot
    }

    pub fn kind(&self) -> RoiDrawKind {
        self.kind
    }

    /// The silx ROI class `NAME` of the kind (`items/roi.py`); the kinds silx has
    /// no class for (`HRange`, the Y band; silx's `HorizontalRangeROI` spans X and
    /// is our `VRange`) get an equivalent name.
    pub fn roi_name(&self) -> &'static str {
        match self.kind {
            RoiDrawKind::Point => "point markers",
            RoiDrawKind::Cross => "cross marker",
            RoiDrawKind::Line => "line ROI",
            RoiDrawKind::HLine => "horizontal line ROI",
            RoiDrawKind::VLine => "vertical line ROI",
            RoiDrawKind::Rect => "rectangle ROI",
            RoiDrawKind::Circle => "circle ROI",
            RoiDrawKind::Ellipse => "ellipse ROI",
            RoiDrawKind::Polygon => "polygon ROI",
            RoiDrawKind::HRange => "vertical range ROI",
            RoiDrawKind::VRange => "horizontal range ROI",
            RoiDrawKind::Arc => "arc ROI",
            RoiDrawKind::Band => "band ROI",
        }
    }

    /// silx `CreateRoiModeAction.__init__`: `"Add " + roiClass.NAME`.
    pub fn text(&self) -> String {
        format!("Add {}", self.roi_name())
    }

    /// silx tooltip: `"Enables the creation of " + NAME` hint.
    pub fn tooltip(&self) -> String {
        format!("Add a new {}", self.roi_name())
    }

    /// The silx ROI class `ICON`, or `add-shape-unknown` (silx's fallback) for
    /// a kind silx has no class for.
    pub fn icon_name(&self) -> &'static str {
        match self.kind {
            RoiDrawKind::Point => "add-shape-point",
            RoiDrawKind::Cross => "add-shape-cross",
            RoiDrawKind::Line => "add-shape-diagonal",
            RoiDrawKind::HLine => "add-shape-horizontal",
            RoiDrawKind::VLine => "add-shape-vertical",
            RoiDrawKind::Rect => "add-shape-rectangle",
            RoiDrawKind::Circle => "add-shape-circle",
            RoiDrawKind::Ellipse => "add-shape-ellipse",
            RoiDrawKind::Polygon => "add-shape-polygon",
            RoiDrawKind::VRange => "add-range-horizontal",
            RoiDrawKind::Arc => "add-shape-arc",
            RoiDrawKind::Band => "add-shape-rotated-rectangle",
            RoiDrawKind::HRange => "add-shape-unknown",
        }
    }

    /// Checked while the plot is creating this kind.
    pub fn is_checked(&self, mode: PlotInteractionMode) -> bool {
        mode == PlotInteractionMode::RoiCreate(self.kind)
    }

    /// The mode after the user sets the action to `checked` (silx
    /// `_modeChanged`: check → `roiManager.start`, uncheck → `stop` only when
    /// this action is the source). Unchecking leaves any other mode alone and
    /// returns to [`PlotInteractionMode::Zoom`] otherwise.
    pub fn mode_after_toggle(
        &self,
        mode: PlotInteractionMode,
        checked: bool,
    ) -> PlotInteractionMode {
        if checked {
            PlotInteractionMode::RoiCreate(self.kind)
        } else if self.is_checked(mode) {
            PlotInteractionMode::Zoom
        } else {
            mode
        }
    }

    /// The mode after a ROI was finalized (silx `finalizeRoi`): a single-shot
    /// action stops creating, anything else keeps going.
    pub fn mode_after_roi_created(&self, mode: PlotInteractionMode) -> PlotInteractionMode {
        if self.single_shot && self.is_checked(mode) {
            PlotInteractionMode::Zoom
        } else {
            mode
        }
    }

    /// Draw the toggle button and apply a click to `plot`. `roi_created` is
    /// [`PlotResponse::roi_created`](crate::PlotResponse) of the frame, which
    /// drives the single-shot stop. Falls back to the text button when the icon
    /// is not bundled.
    pub fn ui(&self, ui: &mut egui::Ui, plot: &mut Plot2D, roi_created: bool) -> egui::Response {
        let mut mode = plot.interaction_mode();
        if roi_created {
            mode = self.mode_after_roi_created(mode);
        }
        let checked = self.is_checked(mode);
        let icon = icons::svg_source(self.icon_name())
            .is_some()
            .then(|| self.icon_name());
        let response = icons::icon_or_text_button(ui, icon, &self.text(), checked, &self.tooltip());
        if response.clicked() {
            mode = self.mode_after_toggle(mode, !checked);
        }
        if mode != plot.interaction_mode() {
            plot.set_interaction_mode(mode);
        }
        response
    }
}

/// The ROI's parameters as silx's table "Coordinates" column shows them
/// (`RegionOfInterestTableWidget._getReadableRoiDescription`: the text between
/// the parentheses of `str(roi)`, title-cased).
pub fn roi_description(roi: &Roi) -> String {
    let f = |v: f64| format!("{v:.6}");
    let s = match roi {
        Roi::Point { x, y } => format!("{} {}", f(*x), f(*y)),
        Roi::Cross { center } => format!("{} {}", f(center.0), f(center.1)),
        Roi::Line { start, end } => format!(
            "start: {} {}; end: {} {}",
            f(start.0),
            f(start.1),
            f(end.0),
            f(end.1)
        ),
        Roi::HLine { y } => format!("y: {}", f(*y)),
        Roi::VLine { x } => format!("x: {}", f(*x)),
        Roi::Rect { x, y } => format!(
            "origin: {} {}; width: {}; height: {}",
            f(x.0.min(x.1)),
            f(y.0.min(y.1)),
            f((x.1 - x.0).abs()),
            f((y.1 - y.0).abs())
        ),
        Roi::Circle { center, radius } => format!(
            "center: {} {}; radius: {};",
            f(center.0),
            f(center.1),
            f(*radius)
        ),
        Roi::Ellipse {
            center,
            radii,
            orientation,
        } => format!(
            "center: {} {}; major radius: {}: minor radius: {}; orientation: {}",
            f(center.0),
            f(center.1),
            f(radii.0),
            f(radii.1),
            f(*orientation)
        ),
        Roi::Polygon { vertices } => vertices
            .iter()
            .map(|v| format!("{} {}", f(v.0), f(v.1)))
            .collect::<Vec<_>>()
            .join("; "),
        Roi::HRange { y } => format!("min: {}; max: {}", f(y.0), f(y.1)),
        Roi::VRange { x } => format!("min: {}; max: {}", f(x.0), f(x.1)),
        Roi::Arc {
            center,
            radius,
            weight,
            start_angle,
            end_angle,
        } => format!(
            "center: {} {}; radius: {} {}; angles: {} {}",
            f(center.0),
            f(center.1),
            f((radius - weight / 2.0).max(0.0)),
            f(radius + weight / 2.0),
            f(*start_angle),
            f(*end_angle)
        ),
        Roi::Band { begin, end, width } => format!(
            "begin: {} {}; end: {} {}; width: {}",
            f(begin.0),
            f(begin.1),
            f(end.0),
            f(end.1),
            f(*width)
        ),
    };
    title_case(&s)
}

/// Python `str.title()`: the first letter of each alphabetic run upper-cased,
/// the rest lower-cased.
fn title_case(s: &str) -> String {
    let mut prev_alpha = false;
    s.chars()
        .map(|c| {
            let out = if c.is_alphabetic() {
                if prev_alpha {
                    c.to_lowercase().next().unwrap_or(c)
                } else {
                    c.to_uppercase().next().unwrap_or(c)
                }
            } else {
                c
            };
            prev_alpha = c.is_alphabetic();
            out
        })
        .collect()
}

/// A short human-readable kind label for a ROI, for the list UI (silx
/// `RegionOfInterest.SHORT_NAME`).
fn roi_kind(roi: &Roi) -> &'static str {
    match roi {
        Roi::Rect { .. } => "rectangle",
        Roi::HRange { .. } => "hrange",
        Roi::VRange { .. } => "vrange",
        Roi::HLine { .. } => "hline",
        Roi::VLine { .. } => "vline",
        Roi::Point { .. } => "point",
        Roi::Cross { .. } => "cross",
        Roi::Line { .. } => "line",
        Roi::Polygon { .. } => "polygon",
        Roi::Circle { .. } => "circle",
        Roi::Ellipse { .. } => "ellipse",
        Roi::Arc { .. } => "arc",
        Roi::Band { .. } => "band",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn x_range_kind_carries_the_silx_horizontal_range_class_icon_and_name() {
        // silx HorizontalRangeROI spans an X range with two vertical markers:
        // our VRange. The Y-range kind has no silx class.
        let x_range = CreateRoiModeAction::new(RoiDrawKind::VRange);
        assert_eq!(x_range.icon_name(), "add-range-horizontal");
        assert_eq!(x_range.roi_name(), "horizontal range ROI");
        let y_range = CreateRoiModeAction::new(RoiDrawKind::HRange);
        assert_eq!(y_range.icon_name(), "add-shape-unknown");
        assert_ne!(y_range.roi_name(), x_range.roi_name());
    }

    #[test]
    fn every_creation_action_has_a_bundled_icon() {
        for kind in CREATE_ROI_KINDS {
            let a = CreateRoiModeAction::new(kind);
            assert!(
                icons::svg_source(a.icon_name()).is_some(),
                "{kind:?}: {}",
                a.icon_name()
            );
        }
    }

    #[test]
    fn manager_offers_one_creation_action_per_silx_roi_class_with_single_shot() {
        let m = RoiManagerWidget::new().with_single_shot(true);
        let actions = m.create_actions();
        assert_eq!(actions.len(), 12);
        assert_eq!(actions[0].kind(), RoiDrawKind::Point);
        assert_eq!(actions[11].kind(), RoiDrawKind::Band);
        assert!(actions.iter().all(CreateRoiModeAction::single_shot));
        assert!(
            RoiManagerWidget::new()
                .create_actions()
                .iter()
                .all(|a| !a.single_shot())
        );
    }

    #[test]
    fn roi_created_is_latched_until_the_next_ui() {
        let mut m = RoiManagerWidget::new();
        m.set_roi_created(None);
        assert!(!m.roi_created);
        m.set_roi_created(Some(0));
        m.set_roi_created(None);
        assert!(m.roi_created);
    }

    #[test]
    fn create_roi_mode_action_text_and_icon_follow_the_silx_class() {
        let a = CreateRoiModeAction::new(RoiDrawKind::Rect);
        assert_eq!(a.text(), "Add rectangle ROI");
        assert_eq!(a.icon_name(), "add-shape-rectangle");
        let a = CreateRoiModeAction::new(RoiDrawKind::Band);
        assert_eq!(a.text(), "Add band ROI");
        assert_eq!(a.icon_name(), "add-shape-rotated-rectangle");
        assert_eq!(
            CreateRoiModeAction::new(RoiDrawKind::Point).text(),
            "Add point markers"
        );
        assert_eq!(
            CreateRoiModeAction::new(RoiDrawKind::HRange).icon_name(),
            "add-shape-unknown"
        );
    }

    #[test]
    fn create_roi_mode_action_checked_state_is_the_plot_mode() {
        let a = CreateRoiModeAction::new(RoiDrawKind::Circle);
        let armed = PlotInteractionMode::RoiCreate(RoiDrawKind::Circle);
        assert!(a.is_checked(armed));
        assert!(!a.is_checked(PlotInteractionMode::RoiCreate(RoiDrawKind::Rect)));
        assert!(!a.is_checked(PlotInteractionMode::Zoom));
        assert_eq!(a.mode_after_toggle(PlotInteractionMode::Zoom, true), armed);
        assert_eq!(a.mode_after_toggle(armed, false), PlotInteractionMode::Zoom);
        // Unchecking while another action's creation runs does not stop it.
        let other = PlotInteractionMode::RoiCreate(RoiDrawKind::Rect);
        assert_eq!(a.mode_after_toggle(other, false), other);
    }

    #[test]
    fn create_roi_mode_action_single_shot_stops_after_the_first_roi() {
        let armed = PlotInteractionMode::RoiCreate(RoiDrawKind::Line);
        let a = CreateRoiModeAction::new(RoiDrawKind::Line);
        assert!(!a.single_shot());
        assert_eq!(a.mode_after_roi_created(armed), armed);
        let a = a.with_single_shot(true);
        assert_eq!(a.mode_after_roi_created(armed), PlotInteractionMode::Zoom);
        // A ROI created under another action's session is not ours to stop.
        let other = PlotInteractionMode::RoiCreate(RoiDrawKind::Rect);
        assert_eq!(a.mode_after_roi_created(other), other);
    }

    #[test]
    fn mode_selector_is_visible_only_with_several_modes() {
        let arc = ManagedRoi::new(Roi::Arc {
            center: (0.0, 0.0),
            radius: 1.0,
            weight: 0.5,
            start_angle: 0.0,
            end_angle: 1.0,
        });
        assert!(RoiModeSelector::is_visible(&arc));
        let rect = ManagedRoi::new(Roi::Rect {
            x: (0.0, 1.0),
            y: (0.0, 1.0),
        });
        assert!(!RoiModeSelector::is_visible(&rect));
        let mut band = ManagedRoi::new(Roi::Band {
            begin: (0.0, 0.0),
            end: (1.0, 0.0),
            width: 1.0,
        });
        assert!(RoiModeSelector::is_visible(&band));
        // Restricted to one mode the selector hides, as silx's does.
        band.set_available_interaction_modes(&[RoiInteractionMode::BandUnbounded]);
        assert!(!RoiModeSelector::is_visible(&band));
    }

    #[test]
    fn description_is_the_title_cased_str_params() {
        // silx `_getReadableRoiDescription`: params of `str(roi)`, `.title()`.
        assert_eq!(
            roi_description(&Roi::Rect {
                x: (1.0, 4.0),
                y: (2.0, 3.0)
            }),
            "Origin: 1.000000 2.000000; Width: 3.000000; Height: 1.000000"
        );
        assert_eq!(roi_description(&Roi::HLine { y: 2.5 }), "Y: 2.500000");
        assert_eq!(roi_description(&Roi::VLine { x: -1.0 }), "X: -1.000000");
        assert_eq!(
            roi_description(&Roi::Point { x: 1.0, y: 2.0 }),
            "1.000000 2.000000"
        );
        assert_eq!(
            roi_description(&Roi::Line {
                start: (0.0, 1.0),
                end: (2.0, 3.0)
            }),
            "Start: 0.000000 1.000000; End: 2.000000 3.000000"
        );
        assert_eq!(
            roi_description(&Roi::Circle {
                center: (1.0, 2.0),
                radius: 3.0
            }),
            "Center: 1.000000 2.000000; Radius: 3.000000;"
        );
        assert_eq!(
            roi_description(&Roi::VRange { x: (1.0, 2.0) }),
            "Min: 1.000000; Max: 2.000000"
        );
        assert_eq!(
            roi_description(&Roi::Polygon {
                vertices: vec![(0.0, 1.0), (2.0, 3.0)]
            }),
            "0.000000 1.000000; 2.000000 3.000000"
        );
    }
}
