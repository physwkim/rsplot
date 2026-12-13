//! [`ScenePositionInfo`] — a cursor position/value readout for a 3D scalar field.
//!
//! Port of silx `silx.gui.plot3d.tools.PositionInfoWidget.PositionInfoWidget`:
//! a small panel showing the **X / Y / Z** scene coordinates, the **Data** value,
//! and the **Item** of the thing picked under the cursor (silx fields
//! `_xLabel`/`_yLabel`/`_zLabel`/`_dataLabel`/`_itemLabel`, in that layout order,
//! `PositionInfoWidget.py:56-60`), each `-`/empty when nothing is picked. silx
//! drives it from the cursor position (`updateInfo` → `pick(x, y)`); here the
//! owner ([`crate::SceneWindow`]) feeds it the pick result of
//! [`crate::ScalarFieldView::pick`] each frame.
//!
//! The Item field shows the picked item's `getLabel()`
//! (`PositionInfoWidget.py:201`) — silx `Item3D`'s default label is its class
//! name (`items/core.py:99`), so an iso-surface hit reads "Isosurface" and a
//! cut-plane hit "CutPlane" ([`crate::FieldPickItem::label`]).
//!
//! Like silx, the readout only updates on a left click while its "Selection"
//! toggle (silx `PickingModeAction`, unchecked by default) is on.

use crate::widget::palette::FusionEnabled;
use egui::Ui;

use crate::widget::stats_widget::format_g_python;

/// What silx `PositionInfoWidget.pick` shows for the closest picked item: the
/// scene position, the item's label and its data at the hit (none for meshes
/// and boxes; one value for scalar data; several for an RGB(A) pixel).
#[derive(Clone, Debug, PartialEq)]
pub struct PositionReading {
    /// Scene position of the hit.
    pub position: crate::core::scene3d::mat4::Vec3,
    /// The picked item's label (silx `getLabel`).
    pub item: String,
    /// The data at the hit.
    pub data: Vec<f64>,
    /// NDC depth of the hit (the key choosing the closest item).
    pub ndc_depth: f32,
}

impl PositionReading {
    /// The Data field text: `"%g"` for one value, `"%.3g"` joined by spaces
    /// for several (`PositionInfoWidget.py:205-215`); `-` without data.
    pub fn data_text(&self) -> String {
        match self.data.as_slice() {
            [] => dash(),
            [v] => format_g_python(*v, 6),
            many => many
                .iter()
                .map(|v| format_g_python(*v, 3))
                .collect::<Vec<_>>()
                .join(" "),
        }
    }
}

/// A position/value readout fed by [`crate::ScalarFieldView::pick`]. Hold one,
/// call [`set`](ScenePositionInfo::set) with the current pick each frame, and
/// [`ui`](ScenePositionInfo::ui) to draw the X/Y/Z/Data fields.
#[derive(Clone, Debug, Default)]
pub struct ScenePositionInfo {
    last: Option<PositionReading>,
    picking: bool,
}

impl ScenePositionInfo {
    /// An empty readout (all fields `-`).
    pub fn new() -> Self {
        Self::default()
    }

    /// Set the current pick (or `None` to clear), as silx `pick` stores the
    /// closest `PickingResult`.
    pub fn set(&mut self, pick: Option<PositionReading>) {
        self.last = pick;
    }

    /// Whether a scene click updates the readout (silx `toggleAction`
    /// checked; off by default).
    pub fn is_picking(&self) -> bool {
        self.picking
    }

    /// Switch the click-driven update on or off.
    pub fn set_picking(&mut self, picking: bool) {
        self.picking = picking;
    }

    /// Handle this frame's scene click (silx `PickingModeAction.sigSceneClicked`
    /// → `pick`): while picking is on, `pick` is run at the click position and
    /// its result becomes the readout; otherwise the click is ignored.
    pub fn on_scene_click(
        &mut self,
        click: Option<(f32, f32)>,
        pick: impl FnOnce((f32, f32)) -> Option<PositionReading>,
    ) {
        if self.picking
            && let Some(pos) = click
        {
            self.last = pick(pos);
        }
    }

    /// Clear the readout (silx `clear`: every field back to `-`).
    pub fn clear(&mut self) {
        self.last = None;
    }

    /// The last pick set on this readout, if any.
    pub fn last(&self) -> Option<&PositionReading> {
        self.last.as_ref()
    }

    /// The "Selection" toggle (silx `toggleAction`, which `SceneWindow` places
    /// in the interactive-mode toolbar, not in the readout).
    pub fn toggle_ui(&mut self, ui: &mut Ui) -> egui::Response {
        ui.checkbox(&mut self.picking, "Selection")
            .on_hover_text("Toggle selection information update with left button click")
    }

    /// Draw the X / Y / Z / Data / Item fields in one row (silx layout order,
    /// `PositionInfoWidget.py:56-60`), showing `-` for any field without a value
    /// (silx lays them out as `label: value` pairs).
    pub fn ui(&mut self, ui: &mut Ui) {
        let (x, y, z) = match &self.last {
            Some(p) => (g(p.position.x), g(p.position.y), g(p.position.z)),
            None => (dash(), dash(), dash()),
        };
        let data = self
            .last
            .as_ref()
            .map_or_else(dash, PositionReading::data_text);
        // The Item field: the picked item's label, or `-` when nothing is picked.
        let item = self.last.as_ref().map_or_else(dash, |p| p.item.clone());
        ui.horizontal(|ui| {
            crate::widget::palette::qwidget_defaults(ui);
            let fields = ui.fusion_enabled_ui(self.picking, |ui| {
                // The values are `TextSelectableByMouse` (PositionInfoWidget.py:100).
                let field = |ui: &mut Ui, name: &str, value: String| {
                    ui.label(format!("{name}:"));
                    ui.add(egui::Label::new(value).selectable(true));
                };
                field(ui, "X", x);
                ui.separator();
                field(ui, "Y", y);
                ui.separator();
                field(ui, "Z", z);
                ui.separator();
                field(ui, "Data", data);
                ui.separator();
                field(ui, "Item", item);
            });
            // silx sets this tooltip on the whole widget, enabled or not.
            ui.interact(
                fields.response.rect,
                ui.scope_id().with("fields_tooltip"),
                egui::Sense::hover(),
            )
            .on_hover_text("Double-click on a data point to show its value");
        });
    }
}

/// The empty-field placeholder (silx sets each label to `"-"`).
fn dash() -> String {
    "-".to_string()
}

/// Format a value as silx's readout does — CPython `"%g"` with its default 6
/// significant digits (`PositionInfoWidget.py:205-215`, `"%g" % x`), **not**
/// Rust's default float `Display`. `Display` prints the shortest round-trippable
/// form (`0.123456789` in full), whereas silx `%g` rounds to 6 sig digits
/// (`0.123457`). silx uses `"%.3g"` for array-valued data, but rsplot's
/// [`FieldPick::value`] is a single scalar, so only the scalar `%g` path applies.
fn g(v: f32) -> String {
    format_g_python(f64::from(v), 6)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::scene3d::mat4::Vec3;

    fn a_pick() -> PositionReading {
        PositionReading {
            position: Vec3::new(1.0, 2.0, 3.0),
            data: vec![4.0],
            item: "CutPlane".into(),
            ndc_depth: 0.0,
        }
    }

    #[test]
    fn data_text_is_g_for_one_value_and_3g_for_a_pixel() {
        let mut r = a_pick();
        assert_eq!(r.data_text(), "4");
        r.data = vec![1.0, 2.5, 0.123456, 255.0];
        assert_eq!(r.data_text(), "1 2.5 0.123 255");
        r.data.clear();
        assert_eq!(r.data_text(), "-");
    }

    #[test]
    fn a_click_updates_the_readout_only_while_selection_is_on() {
        let mut info = ScenePositionInfo::new();
        assert!(!info.is_picking(), "silx starts with the toggle unchecked");
        info.on_scene_click(Some((5.0, 6.0)), |_| panic!("picked while off"));
        assert!(info.last().is_none());

        info.set_picking(true);
        info.on_scene_click(None, |_| panic!("picked without a click"));
        info.on_scene_click(Some((5.0, 6.0)), |pos| {
            assert_eq!(pos, (5.0, 6.0));
            Some(a_pick())
        });
        assert!(info.last().is_some());
        // A click on empty space clears it, as silx `pick` does.
        info.on_scene_click(Some((0.0, 0.0)), |_| None);
        assert!(info.last().is_none());
    }

    /// silx's captions are plain `QLabel`s and its values
    /// `TextSelectableByMouse` (PositionInfoWidget.py:96-100): only a value
    /// selects.
    #[test]
    fn only_the_values_are_selectable() {
        use egui_kittest::kittest::Queryable;
        let mut info = ScenePositionInfo::new();
        info.set_picking(true);
        info.set(Some(a_pick()));
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .build_ui(move |ui| info.ui(ui));
        h.run();
        let mut cursor_over = |label: &str| {
            let at = h.get_by_label(label).rect().center();
            h.hover_at(at);
            h.run();
            h.output().platform_output.cursor_icon
        };
        assert_eq!(cursor_over("Item:"), egui::CursorIcon::Default);
        assert_eq!(cursor_over("CutPlane"), egui::CursorIcon::Text);
    }

    #[test]
    fn g_rounds_to_six_significant_digits_like_python_g() {
        // silx `"%g" % 0.12345679` → "0.123457" (6 sig digits); Rust `Display`
        // would print the full round-trippable "0.12345679". This is the exact
        // divergence the old `fn g` doc wrongly claimed was equivalent.
        let v = 0.123_456_79_f32;
        assert_eq!(g(v), "0.123457");
        assert_ne!(g(v), format!("{v}"));
    }

    #[test]
    fn g_drops_trailing_zeros_like_python_g() {
        // `%g` strips a trailing `.0` and trailing fraction zeros.
        assert_eq!(g(5.0), "5");
        assert_eq!(g(1.5), "1.5");
        assert_eq!(g(-0.25), "-0.25");
    }

    #[test]
    fn readout_text_matches_python_percent_g_on_edge_values() {
        // Captured from CPython `"%g"` / `"%.3g"`.
        for (v, g6, g3) in [
            (f64::NAN, "nan", "nan"),
            (f64::NEG_INFINITY, "-inf", "-inf"),
            (1e-5, "1e-05", "1e-05"),
            (123456789.0, "1.23457e+08", "1.23e+08"),
            (0.0001234, "0.0001234", "0.000123"),
        ] {
            let mut r = a_pick();
            r.data = vec![v];
            assert_eq!(r.data_text(), g6, "%g of {v}");
            r.data = vec![v, v];
            assert_eq!(r.data_text(), format!("{g3} {g3}"), "%.3g of {v}");
        }
    }
}
