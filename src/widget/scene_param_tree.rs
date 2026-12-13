//! Property panel over a [`SceneTree`] — port of silx `plot3d.ParamTreeView`
//! on the `SceneModel` (`_model/items.py`: `Item3DRow`, `GroupItemRow`,
//! `DataItem3DBoundingBoxRow`, `DataItem3DTransformRow`, `PlaneRow`).
//!
//! Each node is a collapsible row with a visibility checkbox and a selectable
//! label; beneath it sit the bounding-box toggle and the transform. A
//! [`ClipPlane`] adds its point, normal and outline rows. The tree is only
//! written when a widget reports a change, so an idle panel leaves
//! [`SceneTree::revision`] alone.

use crate::widget::palette::FusionEnabled;
use egui::collapsing_header::CollapsingState;
use egui::{Color32, ComboBox, Ui};

use crate::core::colormap::{
    AutoscaleMode, Colormap, ColormapName, Normalization, preferred_colormaps,
};
use crate::core::complex::ComplexMode;
use crate::core::scene3d::mat4::Vec3;
use crate::core::scene3d::transform::{Item3DTransform, RotationCenter};
use crate::render::gpu_scene3d::{ImageInterpolation, PointMarker};
use crate::render::scene3d_items::{
    ClipPlane, ColormapMesh3D, ComplexCutPlane, ComplexField3D, ComplexIsosurface, CutPlane,
    HeightMapData, ImageData3D, ImageRgba3D, Isosurface, ScalarField3D, Scatter2D,
    Scatter2DProperty, Scatter2DVisualization, Scatter3D,
};
use crate::render::scene3d_tree::{ItemId, SceneTree};
use crate::widget::colormap_dialog::{ColormapDialog, ColormapSource};
use crate::widget::form::{
    Field, LineEditSpec, float_edit, float_edit_text, float_field_value, reset_field,
};
use crate::widget::scene_widget::{FogMode, LightMode, SceneWidget};

/// An open [`colour_dialog_button`] dialog, kept in the context's data.
#[derive(Clone)]
struct ColourDialog {
    /// The colour it opened with, which Cancel restores.
    original: Color32,
    modal: std::sync::Arc<crate::widget::detached::Modal>,
}

/// silx `ColorEditor`: a swatch that opens a modal `QColorDialog`. The colour
/// applies while the dialog is open (the caller sees `true` on each change),
/// OK keeps it and Cancel or Escape restores the colour it opened with.
pub(crate) fn colour_dialog_button(
    ui: &mut Ui,
    id: egui::Id,
    name: &str,
    color: &mut Color32,
    alpha: egui::color_picker::Alpha,
) -> bool {
    let open_id = id.with("colour_dialog");
    let opened = ui.data(|d| d.get_temp::<ColourDialog>(open_id)).is_some();
    let swatch = ui.add(
        egui::Button::new("")
            .fill(*color)
            .min_size(egui::vec2(32.0, ui.spacing().interact_size.y)),
    );
    swatch.widget_info(|| {
        egui::WidgetInfo::labeled(egui::Role::ColorWell, true, format!("Select {name}"))
    });
    if swatch.clicked() && !opened {
        let dialog = ColourDialog {
            original: *color,
            modal: std::sync::Arc::new(crate::widget::detached::Modal::open()),
        };
        ui.data_mut(|d| d.insert_temp(open_id, dialog));
    }
    let Some(ColourDialog { original, modal }) = ui.data(|d| d.get_temp(open_id)) else {
        return false;
    };
    let mut changed = false;
    let mut outcome = None;
    // silx `ColorEditor`'s `QColorDialog.exec()` (ParamTreeView.py:304-313).
    let window = egui::Window::new(name)
        .id(open_id)
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
        .show(ui.ctx(), |ui| {
            crate::widget::palette::qwidget_defaults(ui);
            let escape = crate::widget::print_dialog::escape_rejects(ui);
            changed = egui::color_picker::color_picker_color32(ui, color, alpha);
            ui.horizontal(|ui| {
                if ui.button("OK").clicked() {
                    outcome = Some(true);
                }
                if ui.button("Cancel").clicked() || escape {
                    outcome = Some(false);
                }
            });
        });
    if let Some(window) = window {
        crate::widget::detached::exec_message_box(ui.ctx(), modal.id(), &window.response);
    }
    if outcome == Some(false) {
        changed |= *color != original;
        *color = original;
    }
    if outcome.is_some() {
        ui.data_mut(|d| d.remove::<ColourDialog>(open_id));
    }
    changed
}

/// Show every node of `tree` from its root (silx `ParamTreeView` over
/// `SceneModel`'s scene group). Clicking a label makes the node current.
pub fn scene_param_tree(ui: &mut Ui, tree: &mut SceneTree) {
    ui.scope(|ui| {
        crate::widget::palette::qwidget_defaults(ui);
        let root = tree.root();
        node_ui(ui, tree, root);
    });
}

/// silx `SceneModel` `Settings`: the scene widget's style rows.
pub fn scene_settings(ui: &mut Ui, widget: &mut SceneWidget) {
    ui.scope(|ui| {
        crate::widget::palette::qwidget_defaults(ui);
        settings_rows(ui, widget);
    });
}

fn settings_rows(ui: &mut Ui, widget: &mut SceneWidget) {
    let rs = widget.render_state().clone();
    let colour_row = |ui: &mut Ui, name: &str, mut c: Color32| -> Option<Color32> {
        ui.horizontal(|ui| {
            ui.label(name);
            let id = ui.scope_id().with(name);
            colour_dialog_button(
                ui,
                id,
                name,
                &mut c,
                egui::color_picker::Alpha::BlendOrAdditive,
            )
        })
        .inner
        .then_some(c)
    };
    if let Some(c) = colour_row(ui, "Background", widget.background()) {
        widget.set_background(c);
    }
    if let Some(c) = colour_row(ui, "Foreground", widget.foreground_color()) {
        widget.set_foreground_color(&rs, c);
    }
    if let Some(c) = colour_row(ui, "Text", widget.text_color()) {
        widget.set_text_color(&rs, c);
    }
    if let Some(c) = colour_row(ui, "Highlight", widget.tree().highlight_color()) {
        widget.tree_mut().set_highlight_color(c);
    }
    let mut indicator = widget.is_orientation_indicator_visible();
    if ui.checkbox(&mut indicator, "Axes Indicator").changed() {
        widget.set_orientation_indicator_visible(indicator);
    }
    let mut light = widget.light_mode() == LightMode::Directional;
    if ui.checkbox(&mut light, "Light").changed() {
        widget.set_light_mode(if light {
            LightMode::Directional
        } else {
            LightMode::None
        });
    }
    // silx `ProxyRow(editorHint=(-90, 90))`: integer sliders, children of the Light row.
    ui.indent("light_angles", |ui| {
        let (azimuth, altitude) = widget.light_angles();
        let (mut az, mut alt) = (azimuth.round() as i32, altitude.round() as i32);
        let az_changed = ui
            .horizontal(|ui| {
                ui.label("Azimuth");
                ui.add(egui::Slider::new(&mut az, -90..=90)).changed()
            })
            .inner;
        let alt_changed = ui
            .horizontal(|ui| {
                ui.label("Altitude");
                ui.add(egui::Slider::new(&mut alt, -90..=90)).changed()
            })
            .inner;
        if az_changed || alt_changed {
            widget.set_light_angles(az as f32, alt as f32);
        }
    });
    let mut fog = widget.fog_mode() == FogMode::Linear;
    if ui.checkbox(&mut fog, "Fog").changed() {
        widget.set_fog_mode(if fog { FogMode::Linear } else { FogMode::None });
    }
}

/// What the group properties panel will apply on its next "Set" click.
pub struct GroupPropertiesState {
    /// Colormap the shared dialog edits and every item of the group receives.
    pub colormap: Colormap,
    /// The shared colormap dialog (silx `GroupPropertiesWidget._colormapDialog`).
    dialog: ColormapDialog,
    /// The group `dialog` was last loaded for.
    dialog_group: Option<ItemId>,
    /// Marker to give every scatter.
    pub marker: PointMarker,
    /// Marker size in pixels, `1..=MAX_MARKER_SIZE`.
    pub marker_size: u32,
    /// Line width in pixels, `1..=MAX_LINE_WIDTH`.
    pub line_width: u32,
}

/// silx `GroupPropertiesWidget.MAX_MARKER_SIZE`.
pub const MAX_MARKER_SIZE: u32 = 20;
/// silx `GroupPropertiesWidget.MAX_LINE_WIDTH`.
pub const MAX_LINE_WIDTH: u32 = 10;

impl Default for GroupPropertiesState {
    fn default() -> Self {
        Self {
            colormap: Colormap::autoscale(ColormapName::Gray),
            dialog: {
                let mut dialog = ColormapDialog::new();
                dialog.modal = true;
                dialog
            },
            dialog_group: None,
            marker: PointMarker::Circle,
            marker_size: 1,
            line_width: 1,
        }
    }
}

/// The silx `SymbolMixIn` symbols, in its order, with their menu names.
const MARKER_NAMES: [(PointMarker, &str); 10] = [
    (PointMarker::Circle, "Circle"),
    (PointMarker::Diamond, "Diamond"),
    (PointMarker::Square, "Square"),
    (PointMarker::Plus, "Plus"),
    (PointMarker::Cross, "Cross"),
    (PointMarker::Asterisk, "Star"),
    (PointMarker::VLine, "Vertical Line"),
    (PointMarker::HLine, "Horizontal Line"),
    (PointMarker::Point, "Point"),
    (PointMarker::Pixel, "Pixel"),
];

/// Set colormap, marker, marker size and line width for all items of `group`
/// (silx `GroupPropertiesWidget`); each "Set" button applies one property.
pub fn scene_group_properties(
    ui: &mut Ui,
    tree: &mut SceneTree,
    group: ItemId,
    state: &mut GroupPropertiesState,
) {
    ui.scope(|ui| {
        crate::widget::palette::qwidget_defaults(ui);
        group_property_rows(ui, tree, group, state);
    });
}

fn group_property_rows(
    ui: &mut Ui,
    tree: &mut SceneTree,
    group: ItemId,
    state: &mut GroupPropertiesState,
) {
    if state.dialog_group != Some(group) {
        state.dialog.set_colormap(&state.colormap);
        state.dialog_group = Some(group);
    }
    if ui.button("Set colormap").clicked() {
        state.dialog.open = true;
    }
    let source = ColormapSource {
        pixels: None,
        image_width: 0,
        points: None,
        stats_range: None,
        visible_bounds: None,
        revision: 0,
    };
    // silx `exec()`: the group changes only when the dialog is accepted. Edits
    // stay in the dialog; Cancel or closing the window reverts it.
    let was_open = state.dialog.open;
    let mut scratch = state.colormap.clone();
    state.dialog.show_colormap(ui.ctx(), &mut scratch, &source);
    if was_open && !state.dialog.open {
        // Closing the window is a reject; OK has already stored the edit.
        state.dialog.reset();
        let accepted = state.dialog.colormap();
        if accepted != state.colormap {
            tree.set_group_colormap(group, &accepted);
            state.colormap = accepted;
        }
    }
    ui.horizontal(|ui| {
        ui.label("Marker");
        let shown = MARKER_NAMES
            .iter()
            .find(|(m, _)| *m == state.marker)
            .map_or("", |(_, n)| n);
        ComboBox::from_id_salt("group_marker")
            .selected_text(shown)
            .show_ui(ui, |ui| {
                for (m, n) in MARKER_NAMES {
                    ui.selectable_value(&mut state.marker, m, n);
                }
            });
        if ui.button("Set marker").clicked() {
            tree.set_group_marker(group, state.marker);
        }
    });
    ui.horizontal(|ui| {
        ui.label("Marker Size");
        ui.add(egui::Slider::new(
            &mut state.marker_size,
            1..=MAX_MARKER_SIZE,
        ));
        if ui.button("Set marker size").clicked() {
            tree.set_group_marker_size(group, state.marker_size as f32);
        }
    });
    ui.horizontal(|ui| {
        ui.label("Line Width");
        ui.add(egui::Slider::new(&mut state.line_width, 1..=MAX_LINE_WIDTH));
        if ui.button("Set line width").clicked() {
            tree.set_group_line_width(group, state.line_width as f32);
        }
    });
}

fn node_ui(ui: &mut Ui, tree: &mut SceneTree, id: ItemId) {
    let state = CollapsingState::load_with_default_open(ui.ctx(), ui.scope_id().with(id), true);
    let mut visible = tree.is_visible(id);
    let mut clicked = false;
    let mut removed = false;
    let label = tree.label(id).unwrap_or_default().to_owned();
    let selected = tree.selection().current() == Some(id);
    state
        .show_header(ui, |ui| {
            ui.checkbox(&mut visible, "");
            let response = ui.selectable_label(selected, label);
            press_makes_current(ui, &response, ui.scope_id().with(("node", id)));
            clicked = response.clicked();
        })
        .body(|ui| {
            if tree.is_data_item(id) {
                bbox_row(ui, tree, id);
                transform_rows(ui, tree, id);
            }
            clip_plane_rows(ui, tree, id);
            // A Scatter2D draws its colormap between Height map and Marker.
            if tree.item::<ComplexIsosurface>(id).is_none() && tree.item::<Scatter2D>(id).is_none()
            {
                colormap_rows(ui, tree, id);
            }
            if let IsosurfaceEdit::Delete = isosurface_rows(ui, tree, id) {
                removed = true;
                return;
            }
            if let IsosurfaceEdit::Delete = complex_isosurface_rows(ui, tree, id) {
                removed = true;
                return;
            }
            cut_plane_rows(ui, tree, id);
            interpolation_row(ui, tree, id);
            symbol_rows(ui, tree, id);
            scatter2d_rows(ui, tree, id);
            let is_volume = tree.item::<ScalarField3D>(id).is_some()
                || tree.item::<ComplexField3D>(id).is_some();
            let is_iso = |tree: &SceneTree, c: ItemId| {
                tree.item::<Isosurface>(c).is_some() || tree.item::<ComplexIsosurface>(c).is_some()
            };
            // silx `initVolumeNode`: the cut plane, then the "Isosurfaces" row.
            for child in tree.children(id) {
                if !(is_volume && is_iso(tree, child)) {
                    node_ui(ui, tree, child);
                }
            }
            if is_volume {
                egui::CollapsingHeader::new("Isosurfaces")
                    .id_salt(("isosurfaces", id))
                    .default_open(true)
                    .show(ui, |ui| isosurfaces_group(ui, tree, id, is_iso));
            }
        });
    if removed {
        tree.remove(id);
        return;
    }
    if visible != tree.is_visible(id) {
        tree.set_visible(id, visible);
    }
    if clicked {
        tree.set_current_item(Some(id));
    }
}

fn bbox_row(ui: &mut Ui, tree: &mut SceneTree, id: ItemId) {
    let mut on = tree.is_bbox_visible(id);
    if ui.checkbox(&mut on, "Bounding box").changed() {
        tree.set_bbox_visible(id, on);
    }
}

fn transform_rows(ui: &mut Ui, tree: &mut SceneTree, id: ItemId) {
    let Some(current) = tree.transform(id) else {
        return;
    };
    let mut t = *current;
    ui.collapsing("Transform", |ui| transform_ui(ui, &mut t));
    if &t != tree.transform(id).expect("node exists") {
        *tree.transform_mut(id).expect("node exists") = t;
    }
}

fn transform_ui(ui: &mut Ui, t: &mut Item3DTransform) {
    let tr = t.translation();
    let mut v = [tr.x, tr.y, tr.z];
    if vec3_row(ui, "Translation", &mut v) {
        t.set_translation(v[0], v[1], v[2]);
    }

    let centre = t.rotation_center();
    let mut next = centre;
    let (angle, axis) = t.rotation();
    let mut a = angle;
    let mut ax = [axis.x, axis.y, axis.z];
    let mut axis_changed = false;
    ui.collapsing("Rotation", |ui| {
        if let Some(v) = float_row(ui, "Angle", f64::from(a)) {
            a = v as f32;
        }
        axis_changed = vec3_row(ui, "Axis", &mut ax);
        ui.collapsing("Center", |ui| {
            for (axis, c) in ["X axis", "Y axis", "Z axis"].iter().zip(next.iter_mut()) {
                center_row(ui, axis, c);
            }
        });
    });
    if next != centre {
        t.set_rotation_center(next[0], next[1], next[2]);
    }
    if a != angle || axis_changed {
        t.set_rotation(a, Vec3::new(ax[0], ax[1], ax[2]));
    }

    let s = t.scale();
    let mut sv = [s.x, s.y, s.z];
    if vec3_row(ui, "Scale", &mut sv) {
        apply_scale(t, sv);
    }

    let m = t.matrix();
    let mut mm = m;
    ui.collapsing("Matrix", |ui| {
        for (i, row) in mm.iter_mut().enumerate() {
            matrix_row(ui, i, row);
        }
    });
    if mm != m {
        t.set_matrix(Some(mm));
    }
}

/// silx `MatrixProxyRow`: a nameless row reading `x; y; z` (`%g`) whose
/// cell opens a `Vector3DEditor`.
fn matrix_row(ui: &mut Ui, index: usize, row: &mut [f32; 3]) {
    let id = ui.scope_id().with(("matrix_row", index));
    let text = format!(
        "{}; {}; {}",
        fmt_g(row[0], false),
        fmt_g(row[1], false),
        fmt_g(row[2], false)
    );
    ui.horizontal(|ui| vector_cell(ui, id, &text, row));
}

/// The key of the tree's current cell, `QAbstractItemView::currentIndex`.
/// There is one per context, which two panels in one context share.
fn current_cell_key() -> egui::Id {
    egui::Id::unique("scene_param_tree::current_cell")
}

fn is_current(ctx: &egui::Context, id: egui::Id) -> bool {
    ctx.data(|d| d.get_temp::<egui::Id>(current_cell_key())) == Some(id)
}

/// A press on `response` makes the cell `id` current, as
/// `QAbstractItemView::mousePressEvent` does an enabled index
/// (qabstractitemview.cpp:1871-1877). Returns whether it became current.
fn press_makes_current(ui: &Ui, response: &egui::Response, id: egui::Id) -> bool {
    let pressed = response.hovered() && ui.input(|i| i.pointer.primary_pressed());
    if pressed && !is_current(ui.ctx(), id) {
        ui.data_mut(|d| d.insert_temp(current_cell_key(), id));
        return true;
    }
    false
}

/// The cell `id` showing `text`. Returns whether silx's edit triggers,
/// `CurrentChanged | DoubleClicked` (ParamTreeView.py:425-427), open its
/// editor: a press made it current, or it was double-clicked while current.
fn cell(ui: &mut Ui, id: egui::Id, text: &str) -> bool {
    let response = ui.add(egui::Label::new(text).sense(egui::Sense::click()));
    press_makes_current(ui, &response, id) || response.double_clicked()
}

/// silx `FloatEditor` (ParamTreeView.py:48-63): `FloatEdit`, left-aligned.
fn editor_spec(ui: &Ui) -> LineEditSpec {
    LineEditSpec {
        align: egui::Align::LEFT,
        ..LineEditSpec::FLOAT_EDIT
    }
    .at_size_hint(ui)
}

/// An open [`float_cell`] editor.
#[derive(Clone, Copy)]
struct OpenFloat;

/// The cell `id` over `value`: it reads as `FloatEdit.setValue` writes
/// `value` until [`cell`] opens a `FloatEditor` on it, which takes focus
/// (`openEditor`) and closes as it loses it, committing on Enter or on
/// losing focus and not on Escape (see [`Field::ItemEditor`]). Returns the
/// value it committed.
fn float_cell(ui: &mut Ui, id: egui::Id, value: f64) -> Option<f64> {
    let editor = id.with("editor");
    let editor_data = float_edit_text(value);
    if ui.data(|d| d.get_temp::<OpenFloat>(id)).is_none() {
        if cell(ui, id, &editor_data) {
            ui.data_mut(|d| d.insert_temp(id, OpenFloat));
            ui.memory_mut(|m| m.request_focus(editor));
            ui.ctx().request_discard("the cell opens its editor");
        }
        return None;
    }
    let field = Field::ItemEditor {
        editor_data: &editor_data,
    };
    let (response, committed) = float_edit(ui, editor, value, editor_spec(ui), field);
    if committed.is_some() || !response.has_focus() {
        ui.data_mut(|d| d.remove::<OpenFloat>(id));
    }
    committed
}

/// A row `name` whose value is a [`float_cell`].
fn float_row(ui: &mut Ui, name: &str, value: f64) -> Option<f64> {
    let id = ui.scope_id().with(name);
    ui.horizontal(|ui| {
        cell(ui, id.with("name"), name);
        float_cell(ui, id, value)
    })
    .inner
}

/// An open [`vector_cell`] editor: whether it holds focus itself, as
/// `openEditor`'s `setFocus` leaves it, rather than one of its fields.
#[derive(Clone, Copy)]
struct OpenVector {
    holds_focus: bool,
}

/// The cell `id` over `v`, reading `text` until [`cell`] opens a silx
/// `Vector3DEditor` / `Vector4DEditor` (ParamTreeView.py:69-180) on it: a
/// `FloatEdit` after each `x:`, `y:`, `z:` (and `w:`) label. The delegate
/// filters the editor's own events only (qabstractitemdelegate.cpp:455-
/// 530): Enter or Escape reaching it from a field closes it with or without
/// a commit, and focus leaving a field leaves it open; focus leaving the
/// editor itself, or the current cell moving
/// (`QAbstractItemView::currentChanged`), commits and closes it. A commit
/// reads every field's text (`getValue`) into `v` whole. Returns whether it
/// changed `v`.
fn vector_cell<const N: usize>(ui: &mut Ui, id: egui::Id, text: &str, v: &mut [f32; N]) -> bool {
    let fields: [egui::Id; N] = std::array::from_fn(|i| id.with(i));
    let Some(OpenVector { mut holds_focus }) = ui.data(|d| d.get_temp(id)) else {
        if cell(ui, id, text) {
            if let Some(focused) = ui.memory(|m| m.focused()) {
                ui.memory_mut(|m| m.surrender_focus(focused));
            }
            ui.data_mut(|d| d.insert_temp(id, OpenVector { holds_focus: true }));
            ui.ctx().request_discard("the cell opens its editor");
        }
        return false;
    };
    let field_had_focus = ui.memory(|m| fields.iter().any(|f| m.had_focus_last_frame(*f)));
    let keys_reach = holds_focus || field_had_focus;
    let spec = editor_spec(ui);
    let editor = ui.scope(|ui| {
        let names = ["x:", "y:", "z:", "w:"];
        for ((name, field), c) in names.into_iter().zip(fields).zip(v.iter()) {
            ui.label(name);
            float_edit(ui, field, f64::from(*c), spec, Field::LineEdit);
        }
    });
    let focused = ui.memory(|m| m.focused());
    let in_field = focused.is_some_and(|f| fields.contains(&f));
    let pressed_outside = ui.input(|i| {
        i.pointer.primary_pressed()
            && i.pointer
                .interact_pos()
                .is_some_and(|p| !editor.response.rect.contains(p))
    });
    let enter = keys_reach && ui.input(|i| i.key_pressed(egui::Key::Enter));
    let escape = keys_reach && ui.input(|i| i.key_pressed(egui::Key::Escape));
    let focus_left = holds_focus && !in_field && (focused.is_some() || pressed_outside);
    if !(enter || escape || focus_left || !is_current(ui.ctx(), id)) {
        holds_focus &= !in_field;
        ui.data_mut(|d| d.insert_temp(id, OpenVector { holds_focus }));
        return false;
    }
    let ctx = ui.ctx().clone();
    let read: [f32; N] =
        std::array::from_fn(|i| float_field_value(&ctx, fields[i], f64::from(v[i])) as f32);
    ui.data_mut(|d| d.remove::<OpenVector>(id));
    for field in fields {
        reset_field(&ctx, field);
        ui.memory_mut(|m| m.surrender_focus(field));
    }
    let changed = !escape && read != *v;
    if changed {
        *v = read;
    }
    changed
}

/// silx `DataItem3DTransformRow._setScale`: a scale with a zero component is
/// ignored (the panel snaps back to the item's scale on the next frame).
fn apply_scale(t: &mut Item3DTransform, s: [f32; 3]) -> bool {
    if s.contains(&0.0) {
        return false;
    }
    t.set_scale(s[0], s[1], s[2]);
    true
}

/// A row `name` whose value is a [`vector_cell`] reading as the delegate
/// paints a `QVector3D` (ParamTreeView.py:265-271).
fn vec3_row(ui: &mut Ui, name: &str, v: &mut [f32; 3]) -> bool {
    let id = ui.scope_id().with(name);
    let text = format!(
        "(x: {}; y: {}; z: {})",
        fmt_g(v[0], false),
        fmt_g(v[1], false),
        fmt_g(v[2], false)
    );
    ui.horizontal(|ui| {
        cell(ui, id.with("name"), name);
        vector_cell(ui, id, &text, v)
    })
    .inner
}

/// silx offers Origin / Lower / Center / Upper per axis; "Origin" is the
/// absolute position `0`, any other absolute value is shown as itself, which
/// the delegate's combo lists ahead of the four (ParamTreeView.py:341-349).
fn center_row(ui: &mut Ui, name: &str, c: &mut RotationCenter) {
    let text = match c {
        RotationCenter::Absolute(v) if *v == 0.0 => "Origin".to_owned(),
        RotationCenter::Absolute(v) => v.to_string(),
        RotationCenter::Lower => "Lower".to_owned(),
        RotationCenter::Center => "Center".to_owned(),
        RotationCenter::Upper => "Upper".to_owned(),
    };
    let current = *c;
    ui.horizontal(|ui| {
        ui.label(name);
        ComboBox::from_id_salt(name)
            .selected_text(&text)
            .show_ui(ui, |ui| {
                if let RotationCenter::Absolute(v) = current
                    && v != 0.0
                {
                    ui.selectable_value(c, current, &text);
                }
                ui.selectable_value(c, RotationCenter::Absolute(0.0), "Origin");
                ui.selectable_value(c, RotationCenter::Lower, "Lower");
                ui.selectable_value(c, RotationCenter::Center, "Center");
                ui.selectable_value(c, RotationCenter::Upper, "Upper");
            });
    });
}

fn clip_plane_rows(ui: &mut Ui, tree: &mut SceneTree, id: ItemId) {
    let Some(cp) = tree.item::<ClipPlane>(id) else {
        return;
    };
    let (p, n) = (cp.plane().point(), cp.plane().normal());
    let stroke = cp.stroke_visible();
    let (chosen, named, equation, equation_before) =
        plane_rows(ui, &cp.plane().normal(), cp.plane().parameters());
    let (mut point, mut normal, mut outline) = ([p.x, p.y, p.z], [n.x, n.y, n.z], stroke);
    let point_changed = vec3_row(ui, "Point", &mut point);
    let normal_changed = vec3_row(ui, "Normal", &mut normal);
    ui.checkbox(&mut outline, "Outline");
    let equation_changed = equation != equation_before;
    if chosen != named
        && let Some(n) = PLANE_NORMALS.iter().find(|(name, _)| *name == chosen)
    {
        let cp = tree.item_mut::<ClipPlane>(id).expect("clip plane");
        cp.set_normal(Vec3::new(n.1[0], n.1[1], n.1[2]));
    }
    if equation_changed {
        let cp = tree.item_mut::<ClipPlane>(id).expect("clip plane");
        cp.set_parameters(equation);
    }
    // Each row writes only its own property, as silx's rows do.
    if point_changed || normal_changed || outline != stroke {
        let cp = tree.item_mut::<ClipPlane>(id).expect("clip plane");
        if point_changed {
            cp.set_point(Vec3::new(point[0], point[1], point[2]));
        }
        if normal_changed {
            cp.set_normal(Vec3::new(normal[0], normal[1], normal[2]));
        }
        if outline != stroke {
            cp.set_stroke_visible(outline);
        }
    }
}

/// An iso-surface node's level and colour (its visibility is the node's own
/// checkbox).
fn isosurface_rows(ui: &mut Ui, tree: &mut SceneTree, id: ItemId) -> IsosurfaceEdit {
    let Some(iso) = tree.item::<Isosurface>(id) else {
        return IsosurfaceEdit::None;
    };
    let (mut level, mut color) = (iso.level(), iso.color());
    let before = (level, color);
    level = level_slider(ui, tree, id, level);
    ui.horizontal(|ui| {
        ui.label("Color");
        // silx `_rgbColor`: the colour at alpha 255 (items.py:1388-1399).
        // `Color32::r()` is premultiplied, darker by the alpha.
        let a = color.a();
        let mut picked = crate::core::color::with_alpha(color, 255);
        let dialog_id = ui.scope_id().with(("iso_colour", id));
        if colour_dialog_button(
            ui,
            dialog_id,
            "Color",
            &mut picked,
            egui::color_picker::Alpha::Opaque,
        ) {
            color = crate::core::color::with_alpha(picked, a);
        }
    });
    // silx `IsosurfaceRow` "Opacity": a 0-255 row on the colour's alpha.
    let [r, g, b, a] = color.to_srgba_unmultiplied();
    let alpha = commit_slider(ui, id, "Opacity", i32::from(a), 0..=255).map_or(a, |v| v as u8);
    if alpha != a {
        color = Color32::from_rgba_unmultiplied(r, g, b, alpha);
    }
    // Each property is written on its own, as silx's rows do: `set_level`
    // drops an auto-level function, which a colour edit must not.
    // Bitwise: an unresolved auto level is NaN, and NaN != NaN would read as
    // an edit.
    let level_edited = level.to_bits() != before.0.to_bits();
    if level_edited || color != before.1 {
        let iso = tree.item_mut::<Isosurface>(id).expect("iso-surface");
        if level_edited {
            iso.set_level(level);
        }
        if color != before.1 {
            iso.set_color(color);
        }
    }
    // silx `RemoveIsosurfaceRow`.
    if ui.button("Delete").clicked() {
        IsosurfaceEdit::Delete
    } else {
        IsosurfaceEdit::None
    }
}

/// silx `IsosurfaceRow._LEVEL_SLIDER_RANGE` upper bound.
const LEVEL_SLIDER_MAX: i32 = 1000;

/// silx `IsosurfaceRow` "Level": `_getValueForLevelSlider` /
/// `_setLevelFromSliderValue`. Returns the (possibly committed) level.
fn level_slider(ui: &mut Ui, tree: &SceneTree, id: ItemId, level: f32) -> f32 {
    let Some((lo, hi)) = tree.parent(id).and_then(|p| volume_range(tree, p)) else {
        return level;
    };
    let offset = if hi != lo {
        (level - lo) / (hi - lo)
    } else {
        0.0
    };
    let current = (LEVEL_SLIDER_MAX as f32 * offset) as i32;
    match commit_slider(ui, id, "Level", current, 0..=LEVEL_SLIDER_MAX) {
        Some(v) => lo + (hi - lo) * (v as f32 / LEVEL_SLIDER_MAX as f32),
        None => level,
    }
}

/// `(min, max)` of the data range of a volume node (silx `getDataRange`).
fn volume_range(tree: &SceneTree, field: ItemId) -> Option<(f32, f32)> {
    let r = if let Some(f) = tree.item::<ScalarField3D>(field) {
        f.data_range()
    } else {
        let f = tree.item::<ComplexField3D>(field)?;
        f.data_range_for(f.complex_mode())
    };
    r.map(|(lo, _, hi)| (lo, hi))
}

/// silx `ParamTreeView` `IntSliderEditor`: the value is committed when the
/// slider is released (`sliderReleased`), or at once for a key/click edit.
/// While dragging the value is held in egui memory, not written back.
fn commit_slider(
    ui: &mut Ui,
    id: ItemId,
    label: &str,
    current: i32,
    range: std::ops::RangeInclusive<i32>,
) -> Option<i32> {
    let key = ui.scope_id().with((id, label));
    let mut v = ui.data(|d| d.get_temp::<i32>(key)).unwrap_or(current);
    let r = ui.add(egui::Slider::new(&mut v, range).text(label));
    if r.dragged() {
        ui.data_mut(|d| d.insert_temp(key, v));
        return None;
    }
    ui.data_mut(|d| d.remove_temp::<i32>(key));
    (r.changed() || r.drag_stopped()).then_some(v)
}

/// silx `VolumeIsoSurfacesRow`: the "Complex Mode" row of a complex field,
/// the iso-surface nodes, then the "+" button.
fn isosurfaces_group(
    ui: &mut Ui,
    tree: &mut SceneTree,
    id: ItemId,
    is_iso: impl Fn(&SceneTree, ItemId) -> bool,
) {
    if !add_isosurface_row(ui, tree, id, true) {
        return;
    }
    for child in tree.children(id) {
        if is_iso(tree, child) {
            node_ui(ui, tree, child);
        }
    }
    add_isosurface_row(ui, tree, id, false);
}

/// One half of `VolumeIsoSurfacesRow`: with `mode_row` a complex field's
/// "Complex Mode" combo, else the "+" button (silx `IsoSurfaceAddRemoveWidget`):
/// a new iso-surface at the mean of the data range (`[0, 1]` without data),
/// blue. Returns false when a mode change replaced the iso-surfaces.
fn add_isosurface_row(ui: &mut Ui, tree: &mut SceneTree, id: ItemId, mode_row: bool) -> bool {
    if mode_row {
        let Some(field) = tree.item::<ComplexField3D>(id) else {
            return true;
        };
        let mode = field.complex_mode();
        let mut picked = mode;
        ComboBox::from_label("Complex Mode")
            .selected_text(complex_mode_text(mode))
            .show_ui(ui, |ui| {
                for m in ComplexField3D::SUPPORTED_MODES {
                    ui.selectable_value(&mut picked, m, complex_mode_text(m));
                }
            });
        if picked != mode {
            tree.set_complex_mode(id, picked);
            return false;
        }
        return true;
    }
    let range = if let Some(field) = tree.item::<ScalarField3D>(id) {
        field.data_range()
    } else if let Some(field) = tree.item::<ComplexField3D>(id) {
        field.data_range_for(field.complex_mode())
    } else {
        return true;
    };
    if ui.button("+").clicked() {
        let (min, max) = range.map_or((0.0, 1.0), |(lo, _, hi)| (lo, hi));
        let iso = Isosurface::new(0.5 * (min + max), Color32::from_rgb(0, 0, 255));
        if tree.add(id, iso).is_some() {
            tree.sync_children();
        }
    }
    true
}

/// What the iso-surface rows ask the node to do after they are drawn.
enum IsosurfaceEdit {
    None,
    Delete,
}

/// silx `PlaneRow`: the "Plane" combo of axis-aligned planes and the
/// "Equation" parameters. Returns (chosen name, current name, edited
/// equation, equation before the edit).
fn plane_rows(
    ui: &mut Ui,
    normal: &Vec3,
    parameters: [f32; 4],
) -> (&'static str, &'static str, [f32; 4], [f32; 4]) {
    let mut equation = parameters;
    let named = plane_name(normal);
    let mut chosen = named;
    ComboBox::from_label("Plane")
        .selected_text(named)
        .show_ui(ui, |ui| {
            for name in PLANE_NAMES {
                ui.selectable_value(&mut chosen, name, name);
            }
        });
    let id = ui.scope_id().with("Equation");
    ui.horizontal(|ui| {
        cell(ui, id.with("name"), "Equation");
        vector_cell(ui, id, &equation_text(&parameters), &mut equation);
    });
    (chosen, named, equation, parameters)
}

/// silx `initVolumeCutPlaneNode`: the complex "Mode" of a complex field's
/// plane, the "Plane" rows, and "Show <=Min" (the node's visibility is its own
/// checkbox; the colormap and interpolation rows follow).
fn cut_plane_rows(ui: &mut Ui, tree: &mut SceneTree, id: ItemId) {
    fn plane_of(tree: &mut SceneTree, id: ItemId) -> Option<&mut CutPlane> {
        if tree.item::<CutPlane>(id).is_some() {
            tree.item_mut::<CutPlane>(id)
        } else {
            tree.item_mut::<ComplexCutPlane>(id)
                .map(ComplexCutPlane::cut_plane_mut)
        }
    }
    let complex = tree.item::<ComplexCutPlane>(id).map(|c| c.complex_mode());
    let Some(cut) = tree.item::<CutPlane>(id).or_else(|| {
        tree.item::<ComplexCutPlane>(id)
            .map(ComplexCutPlane::cut_plane)
    }) else {
        return;
    };
    let mut show_min = cut.display_values_below_min();
    let show_before = show_min;
    let mut mode = complex.flatten();
    let mode_before = mode;
    if complex.is_some() {
        ComboBox::from_label("Mode")
            .selected_text(mode.map_or_else(String::new, complex_mode_text))
            .show_ui(ui, |ui| {
                for m in ComplexField3D::SUPPORTED_MODES {
                    ui.selectable_value(&mut mode, Some(m), complex_mode_text(m));
                }
            });
    }
    let (chosen, named, equation, before) =
        plane_rows(ui, &cut.plane().normal(), cut.plane().parameters());
    ui.checkbox(&mut show_min, "Show <=Min");
    if mode != mode_before
        && let Some(c) = tree.item_mut::<ComplexCutPlane>(id)
    {
        c.set_complex_mode(mode);
    }
    let cut = plane_of(tree, id).expect("cut plane");
    if chosen != named
        && let Some(n) = PLANE_NORMALS.iter().find(|(name, _)| *name == chosen)
    {
        cut.set_normal(Vec3::new(n.1[0], n.1[1], n.1[2]));
    }
    if equation != before {
        cut.plane_mut().set_parameters(equation);
    }
    if show_min != show_before {
        cut.set_display_values_below_min(show_min);
    }
}

/// silx `ComplexModeRow`: `mode.value.replace("_", " ").title()`.
fn complex_mode_text(m: ComplexMode) -> String {
    py_title(&m.name().replace('_', " "))
}

/// silx `InterpolationRow`: the sampling mode of the `InterpolationMixIn`
/// items (images and cut planes).
fn interpolation_row(ui: &mut Ui, tree: &mut SceneTree, id: ItemId) {
    let current = if let Some(i) = tree.item::<ImageData3D>(id) {
        i.interpolation()
    } else if let Some(i) = tree.item::<ImageRgba3D>(id) {
        i.interpolation()
    } else if let Some(i) = tree.item::<CutPlane>(id) {
        i.interpolation()
    } else if let Some(i) = tree.item::<ComplexCutPlane>(id) {
        i.cut_plane().interpolation()
    } else {
        return;
    };
    let mut picked = current;
    ComboBox::from_label("Interpolation")
        .selected_text(match current {
            ImageInterpolation::Nearest => "Nearest",
            ImageInterpolation::Linear => "Linear",
        })
        .show_ui(ui, |ui| {
            ui.selectable_value(&mut picked, ImageInterpolation::Nearest, "Nearest");
            ui.selectable_value(&mut picked, ImageInterpolation::Linear, "Linear");
        });
    if picked == current {
        return;
    }
    if let Some(i) = tree.item_mut::<ImageData3D>(id) {
        i.set_interpolation(picked);
    } else if let Some(i) = tree.item_mut::<ImageRgba3D>(id) {
        i.set_interpolation(picked);
    } else if let Some(i) = tree.item_mut::<CutPlane>(id) {
        i.set_interpolation(picked);
    } else if let Some(i) = tree.item_mut::<ComplexCutPlane>(id) {
        i.cut_plane_mut().set_interpolation(picked);
    }
}

/// silx `SymbolRow` ("Marker") and `SymbolSizeRow` ("Marker size", 1..20);
/// the size row is disabled when the item has one size per point.
fn marker_widgets(
    ui: &mut Ui,
    id: ItemId,
    marker: &mut PointMarker,
    size: &mut f32,
    size_enabled: bool,
) {
    let shown = MARKER_NAMES
        .iter()
        .find(|(m, _)| m == marker)
        .map_or("", |(_, n)| n);
    ComboBox::from_label("Marker")
        .selected_text(shown)
        .show_ui(ui, |ui| {
            for (m, n) in MARKER_NAMES {
                ui.selectable_value(marker, m, n);
            }
        });
    ui.fusion_enabled_ui(size_enabled, |ui| {
        let range = 1..=MAX_MARKER_SIZE as i32;
        if let Some(v) = commit_slider(ui, id, "Marker size", *size as i32, range) {
            *size = v as f32;
        }
    });
    if !size_enabled {
        ui.label("From data");
    }
}

/// silx `nodeFromItem` `SymbolMixIn`: the Marker rows of a Scatter3D.
fn symbol_rows(ui: &mut Ui, tree: &mut SceneTree, id: ItemId) {
    let Some(sc) = tree.item::<Scatter3D>(id) else {
        return;
    };
    let (mut marker, mut size) = (sc.marker(), sc.size());
    let before = (marker, size);
    marker_widgets(ui, id, &mut marker, &mut size, sc.sizes().is_none());
    if (marker, size) != before {
        let sc = tree.item_mut::<Scatter3D>(id).expect("scatter3d");
        if marker != before.0 {
            sc.set_marker(marker);
        }
        if size != before.1 {
            sc.set_size(size);
        }
    }
}

/// silx `initScatter2DNode`: Mode, Height map, Colormap, Marker, Marker size and Line
/// width; the last three follow `isPropertyEnabled` for the current mode.
fn scatter2d_rows(ui: &mut Ui, tree: &mut SceneTree, id: ItemId) {
    let Some(sc) = tree.item::<Scatter2D>(id) else {
        return;
    };
    let mode = sc.visualization();
    // The marker and its size are used by the same modes.
    let symbol_on = sc.is_property_enabled(Scatter2DProperty::Symbol, None);
    let width_on = sc.is_property_enabled(Scatter2DProperty::LineWidth, None);
    let (mut new_mode, mut height) = (mode, sc.is_height_map());
    let (mut marker, mut size, mut width) = (sc.marker(), sc.size(), sc.line_width());
    let before = (new_mode, height, marker, size, width);
    ComboBox::from_label("Mode")
        .selected_text(match mode {
            Scatter2DVisualization::Points => "Points",
            Scatter2DVisualization::Lines => "Lines",
            Scatter2DVisualization::Solid => "Solid",
        })
        .show_ui(ui, |ui| {
            ui.selectable_value(&mut new_mode, Scatter2DVisualization::Points, "Points");
            ui.selectable_value(&mut new_mode, Scatter2DVisualization::Lines, "Lines");
            ui.selectable_value(&mut new_mode, Scatter2DVisualization::Solid, "Solid");
        });
    ui.checkbox(&mut height, "Height map");
    colormap_rows(ui, tree, id);
    ui.fusion_enabled_ui(symbol_on, |ui| {
        marker_widgets(ui, id, &mut marker, &mut size, true)
    });
    ui.fusion_enabled_ui(width_on, |ui| {
        let range = 1..=MAX_LINE_WIDTH as i32;
        if let Some(v) = commit_slider(ui, id, "Line width", width as i32, range) {
            width = v as f32;
        }
    });
    if (new_mode, height, marker, size, width) == before {
        return;
    }
    let sc = tree.item_mut::<Scatter2D>(id).expect("scatter2d");
    if new_mode != before.0 {
        sc.set_visualization(new_mode);
    }
    if height != before.1 {
        sc.set_height_map(height);
    }
    if marker != before.2 {
        sc.set_marker(marker);
    }
    if size != before.3 {
        sc.set_size(size);
    }
    if width != before.4 {
        sc.set_line_width(width);
    }
}

/// silx `ComplexIsosurfaceRow`: Level, "Color Complex Mode", the colormap rows
/// (which replace Color; the colour mode is never NONE here), Opacity, Delete.
fn complex_isosurface_rows(ui: &mut Ui, tree: &mut SceneTree, id: ItemId) -> IsosurfaceEdit {
    let Some(iso) = tree.item::<ComplexIsosurface>(id) else {
        return IsosurfaceEdit::None;
    };
    let (level, mode, alpha) = (iso.level(), iso.color_mode(), iso.alpha());
    let new_level = level_slider(ui, tree, id, level);
    let mut picked = mode;
    ComboBox::from_label("Color Complex Mode")
        .selected_text(complex_mode_text(mode))
        .show_ui(ui, |ui| {
            for m in ComplexField3D::SUPPORTED_MODES {
                ui.selectable_value(&mut picked, m, complex_mode_text(m));
            }
        });
    colormap_rows(ui, tree, id);
    let new_alpha =
        commit_slider(ui, id, "Opacity", i32::from(alpha), 0..=255).map_or(alpha, |v| v as u8);
    let iso = tree.item_mut::<ComplexIsosurface>(id).expect("iso-surface");
    if new_level != level {
        iso.set_level(new_level);
    }
    if picked != mode {
        iso.set_color_mode(picked);
    }
    if new_alpha != alpha {
        iso.set_alpha(new_alpha);
    }
    if ui.button("Delete").clicked() {
        IsosurfaceEdit::Delete
    } else {
        IsosurfaceEdit::None
    }
}

/// A copy of the colormap of a `ColormapMixIn` item (silx `item.getColormap()`).
fn colormap_of(tree: &SceneTree, id: ItemId) -> Option<Colormap> {
    macro_rules! each {
        ($($t:ty),*) => {
            $(if let Some(i) = tree.item::<$t>(id) { return Some(i.colormap().clone()); })*
        };
    }
    each!(
        Scatter3D,
        Scatter2D,
        ColormapMesh3D,
        ImageData3D,
        HeightMapData,
        CutPlane
    );
    if let Some(i) = tree.item::<ComplexIsosurface>(id) {
        return Some(i.colormap().clone());
    }
    tree.item::<ComplexCutPlane>(id)
        .map(|c| c.cut_plane().colormap().clone())
}

/// Replace the colormap of a `ColormapMixIn` item (silx `item.setColormap`).
fn set_colormap_of(tree: &mut SceneTree, id: ItemId, cm: Colormap) {
    macro_rules! each {
        ($($t:ty),*) => {
            $(if let Some(i) = tree.item_mut::<$t>(id) { i.set_colormap(cm); return; })*
        };
    }
    each!(
        Scatter3D,
        Scatter2D,
        ColormapMesh3D,
        ImageData3D,
        HeightMapData,
        CutPlane
    );
    if let Some(i) = tree.item_mut::<ComplexIsosurface>(id) {
        i.set_colormap(cm);
    } else if let Some(c) = tree.item_mut::<ComplexCutPlane>(id) {
        c.cut_plane_mut().set_colormap(cm);
    }
}

/// Python `str.title()`.
pub(crate) fn py_title(s: &str) -> String {
    let mut out = String::new();
    let mut start = true;
    for c in s.chars() {
        if c.is_alphabetic() {
            out.extend(if start {
                c.to_uppercase().collect::<Vec<_>>()
            } else {
                c.to_lowercase().collect()
            });
            start = false;
        } else {
            out.push(c);
            start = true;
        }
    }
    out
}

const NORMALIZATIONS: [(Normalization, &str); 5] = [
    (Normalization::Linear, "linear"),
    (Normalization::Log, "log"),
    (Normalization::Sqrt, "sqrt"),
    (Normalization::Gamma, "gamma"),
    (Normalization::Arcsinh, "arcsinh"),
];

/// silx `ColormapRow`: Name, Normalization, Gamma, Autoscale Mode and the
/// Min./Max. bounds (checked: set by hand, unchecked: autoscale).
fn colormap_rows(ui: &mut Ui, tree: &mut SceneTree, id: ItemId) {
    let Some(before) = colormap_of(tree, id) else {
        return;
    };
    let mut cm = before.clone();
    ui.collapsing("Colormap", |ui| {
        let current = cm.name();
        let preferred = preferred_colormaps();
        let mut picked: Option<String> = None;
        ComboBox::from_label("Name")
            .selected_text(current.as_deref().map(py_title).unwrap_or_default())
            .show_ui(ui, |ui| {
                for n in &preferred {
                    if ui
                        .selectable_label(current.as_deref() == Some(n), py_title(n))
                        .clicked()
                    {
                        picked = Some(n.clone());
                    }
                }
            });
        if let Some(named) = picked
            .filter(|n| current.as_deref() != Some(n))
            .and_then(|n| Colormap::from_name(&n, cm.vmin, cm.vmax))
        {
            cm.lut = named.lut;
            cm.cursor_color = named.cursor_color;
        }

        let norm = cm.normalization;
        let mut chosen = norm;
        ComboBox::from_label("Normalization")
            .selected_text(
                NORMALIZATIONS
                    .iter()
                    .find(|(n, _)| *n == norm)
                    .map_or(String::new(), |(_, l)| py_title(l)),
            )
            .show_ui(ui, |ui| {
                for (n, l) in NORMALIZATIONS {
                    ui.selectable_value(&mut chosen, n, py_title(l));
                }
            });
        if chosen != norm {
            let _ = cm.set_normalization(chosen);
        }

        ui.fusion_enabled_ui(cm.normalization == Normalization::Gamma, |ui| {
            let mut gamma = cm.gamma;
            if let Some(v) = float_row(ui, "Gamma", f64::from(gamma)) {
                gamma = v as f32;
            }
            if gamma != cm.gamma {
                let _ = cm.set_gamma(gamma);
            }
        });

        let mode = cm.autoscale_mode();
        let mut chosen = mode;
        ComboBox::from_label("Autoscale Mode")
            .selected_text(py_title(mode.name()))
            .show_ui(ui, |ui| {
                for m in AutoscaleMode::ALL {
                    ui.selectable_value(&mut chosen, m, py_title(m.name()));
                }
            });
        if chosen != mode {
            cm.set_autoscale_mode(chosen);
        }

        let (mut lo, mut hi) = (cm.vmin, cm.vmax);
        let (mut lo_set, mut hi_set) = (!cm.vmin_auto, !cm.vmax_auto);
        for (name, value, set) in [
            ("Min.", &mut lo, &mut lo_set),
            ("Max.", &mut hi, &mut hi_set),
        ] {
            let id = ui.scope_id().with(name);
            ui.horizontal(|ui| {
                ui.checkbox(set, name).on_hover_text(format!(
                    "Colormap {} bound:\nCheck to set bound manually, uncheck for autoscale",
                    name.to_lowercase()
                ));
                let bound = ui.fusion_enabled_ui(*set, |ui| float_cell(ui, id, *value));
                if let Some(v) = bound.inner {
                    *value = v;
                }
            });
        }
        let bounds = (lo_set.then_some(lo), hi_set.then_some(hi));
        let swapped = match bounds {
            (Some(a), Some(b)) if a > b => (Some(b), Some(a)),
            other => other,
        };
        if (lo, hi, lo_set, hi_set) != (cm.vmin, cm.vmax, !cm.vmin_auto, !cm.vmax_auto) {
            let _ = cm.try_set_vrange(swapped.0, swapped.1);
        }
    });
    if cm != before {
        set_colormap_of(tree, id, cm);
    }
}

/// silx `PlaneRow._PLANES`: the named axis-aligned planes ("-" is any other).
const PLANE_NAMES: [&str; 4] = ["Plane 0", "Plane 1", "Plane 2", "-"];
const PLANE_NORMALS: [(&str, [f32; 3]); 3] = [
    ("Plane 0", [1.0, 0.0, 0.0]),
    ("Plane 1", [0.0, 1.0, 0.0]),
    ("Plane 2", [0.0, 0.0, 1.0]),
];

fn plane_name(normal: &Vec3) -> &'static str {
    let n = [normal.x, normal.y, normal.z];
    PLANE_NORMALS
        .iter()
        .find(|(_, axis)| *axis == n)
        .map_or("-", |(name, _)| name)
}

/// Python's `format(v, "g")` / `format(v, "+g")`: six significant digits,
/// trailing zeros dropped, exponent form below 1e-4 or from 1e6 on.
fn fmt_g(v: f32, plus: bool) -> String {
    let v = f64::from(v);
    let sign = if plus && !v.is_sign_negative() {
        "+"
    } else {
        ""
    };
    if v == 0.0 {
        return format!("{sign}{}", if v.is_sign_negative() { "-0" } else { "0" });
    }
    let exp = format!("{:.5e}", v.abs());
    let (mantissa, e) = exp.split_once('e').expect("exponent form");
    let e: i32 = e.parse().expect("exponent");
    let body = if (-4..6).contains(&e) {
        let digits = (5 - e).max(0) as usize;
        let fixed = format!("{:.digits$}", v.abs());
        if fixed.contains('.') {
            fixed.trim_end_matches('0').trim_end_matches('.').to_owned()
        } else {
            fixed
        }
    } else {
        let m = if mantissa.contains('.') {
            mantissa.trim_end_matches('0').trim_end_matches('.')
        } else {
            mantissa
        };
        format!("{m}e{}{:02}", if e < 0 { '-' } else { '+' }, e.abs())
    };
    let neg = if v < 0.0 { "-" } else { "" };
    format!("{sign}{neg}{body}")
}

/// silx `PlaneEquationRow.data`: `{a:g}x {b:+g}y {c:+g}z {d:+g} = 0`.
fn equation_text(p: &[f32; 4]) -> String {
    format!(
        "{}x {}y {}z {} = 0",
        fmt_g(p[0], false),
        fmt_g(p[1], true),
        fmt_g(p[2], true),
        fmt_g(p[3], true)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::widget::scene_widget::{FogMode, LightMode, SceneWidget};
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable;

    /// silx `SceneModel` `Settings`: Axes Indicator, Light and Fog are
    /// checkable rows on the scene widget.
    #[test]
    fn settings_rows_toggle_the_scene_widget_styles() {
        let rs = crate::test_util::render_state();
        let mut widget = SceneWidget::new(&rs, 98);
        let mut harness = Harness::builder()
            .with_accessibility_check(false)
            .build_ui(|ui| scene_settings(ui, &mut widget));
        harness.step();
        harness.get_by_label("Fog").click();
        harness.run();
        harness.get_by_label("Light").click();
        harness.run();
        harness.get_by_label("Axes Indicator").click();
        harness.run();
        drop(harness);
        assert_eq!(widget.fog_mode(), FogMode::Linear);
        assert_eq!(widget.light_mode(), LightMode::None);
        assert!(!widget.is_orientation_indicator_visible());
    }

    /// Reference strings are Python's `f"{v:g}"` / `f"{v:+g}"` of float32 values.
    #[test]
    fn plane_equation_uses_python_g_formatting() {
        assert_eq!(equation_text(&[0.0, 0.0, 1.0, -0.5]), "0x +0y +1z -0.5 = 0");
        assert_eq!(
            equation_text(&[1.0 / 3.0, -2.0 / 3.0, 1e-7, 123456.0]),
            "0.333333x -0.666667y +1e-07z +123456 = 0"
        );
        assert_eq!(
            equation_text(&[1234567.0, 0.0001, 0.00001, -1e10]),
            "1.23457e+06x +0.0001y +1e-05z -1e+10 = 0"
        );
    }

    /// silx `IsosurfaceRow._rgbColor` shows the colour without its
    /// transparency (items.py:1388-1399), not darkened by it.
    #[test]
    fn the_isosurface_colour_swatch_shows_its_rgb_at_full_alpha() {
        let mut t = SceneTree::new();
        let mut field = ScalarField3D::new();
        field.set_data(&[0.0, 1.0, 0.0, 1.0, 0.0, 1.0, 0.0, 1.0], 2, 2, 2);
        let field = t.add_to_root(field);
        let blue = Color32::from_rgba_unmultiplied(0, 0, 255, 128);
        t.add(field, Isosurface::new(0.5, blue));
        let mut h = Harness::builder()
            .with_accessibility_check(false)
            .with_size(egui::vec2(400.0, 900.0))
            .build_ui(move |ui| scene_param_tree(ui, &mut t));
        h.run();
        let at = h.get_by_label("Select Color").rect().center() * h.ctx.pixels_per_point();
        let image = h.render().expect("headless wgpu render");
        assert_eq!(
            image.get_pixel(at.x as u32, at.y as u32).0,
            [0, 0, 255, 255]
        );
    }

    #[test]
    fn group_properties_buttons_apply_the_chosen_values_to_the_group() {
        use crate::render::scene3d_items::Scatter3D;
        use egui_kittest::Harness;
        use egui_kittest::kittest::Queryable;
        use std::{cell::RefCell, rc::Rc};

        let mut t = SceneTree::new();
        let a = t.add_to_root(Scatter3D::new().with_data(&[0.0], &[0.0], &[0.0], &[0.0]));
        let tree = Rc::new(RefCell::new(t));
        let state = Rc::new(RefCell::new(GroupPropertiesState {
            marker: PointMarker::Diamond,
            marker_size: 9,
            ..Default::default()
        }));
        let (t2, s2) = (tree.clone(), state.clone());
        let mut h = Harness::builder()
            .with_accessibility_check(false)
            .build_ui(move |ui| {
                let root = t2.borrow().root();
                scene_group_properties(ui, &mut t2.borrow_mut(), root, &mut s2.borrow_mut());
            });
        h.run();
        h.get_by_label("Set marker").click();
        h.get_by_label("Set marker size").click();
        h.run();
        let tree = tree.borrow();
        let s = tree.item::<Scatter3D>(a).unwrap();
        assert_eq!((s.marker(), s.size()), (PointMarker::Diamond, 9.0));
    }

    /// Open the group dialog over two scatters and pick Viridis in it; returns
    /// the harness, the tree and the two scatter ids.
    fn group_dialog_with_viridis_picked() -> (
        egui_kittest::Harness<'static>,
        std::rc::Rc<std::cell::RefCell<SceneTree>>,
        [ItemId; 2],
    ) {
        use crate::render::scene3d_items::Scatter3D;
        use egui_kittest::Harness;
        use egui_kittest::kittest::Queryable;
        use std::{cell::RefCell, rc::Rc};

        let mut t = SceneTree::new();
        let a = t.add_to_root(Scatter3D::new().with_data(&[0.0], &[0.0], &[0.0], &[0.0]));
        let b = t.add_to_root(Scatter3D::new().with_data(&[1.0], &[1.0], &[1.0], &[1.0]));
        let tree = Rc::new(RefCell::new(t));
        let state = Rc::new(RefCell::new(GroupPropertiesState::default()));
        let t2 = tree.clone();
        let mut h = Harness::builder()
            .with_accessibility_check(false)
            .with_size(egui::vec2(600.0, 800.0))
            .build_ui(move |ui| {
                let root = t2.borrow().root();
                scene_group_properties(ui, &mut t2.borrow_mut(), root, &mut state.borrow_mut());
            });
        h.run();
        h.get_by_label("Set colormap").click();
        h.run();
        h.get_by_label("Gray").click();
        h.run();
        h.get_by_label(ColormapName::Viridis.label()).click();
        h.run();
        (h, tree, [a, b])
    }

    #[test]
    fn the_dialog_edit_reaches_every_item_only_on_ok() {
        use crate::render::scene3d_items::Scatter3D;
        use egui_kittest::kittest::Queryable;
        let (mut h, tree, ids) = group_dialog_with_viridis_picked();
        let gray = Colormap::autoscale(ColormapName::Gray).lut;
        for id in ids {
            assert_eq!(
                tree.borrow().item::<Scatter3D>(id).unwrap().colormap().lut,
                gray,
                "an edit must wait for OK"
            );
        }
        h.get_by_label("OK").click();
        h.run();
        let want = Colormap::new(ColormapName::Viridis, 0.0, 1.0).lut;
        for id in ids {
            assert_eq!(
                tree.borrow().item::<Scatter3D>(id).unwrap().colormap().lut,
                want
            );
        }
    }

    #[test]
    fn cancel_leaves_the_items_and_the_dialog_as_they_were() {
        use crate::render::scene3d_items::Scatter3D;
        use egui_kittest::kittest::Queryable;
        let (mut h, tree, ids) = group_dialog_with_viridis_picked();
        h.get_by_label("Cancel").click();
        h.run();
        let gray = Colormap::autoscale(ColormapName::Gray).lut;
        for id in ids {
            assert_eq!(
                tree.borrow().item::<Scatter3D>(id).unwrap().colormap().lut,
                gray
            );
        }
        // Reopened, the dialog shows the colormap it was cancelled back to.
        h.get_by_label("Set colormap").click();
        h.run();
        h.get_by_label("Gray");
    }

    #[test]
    fn a_zero_scale_component_is_rejected() {
        let mut t = Item3DTransform::default();
        assert!(!apply_scale(&mut t, [2.0, 0.0, 3.0]));
        assert_eq!(t.scale(), Vec3::new(1.0, 1.0, 1.0));
        assert!(apply_scale(&mut t, [2.0, 4.0, 3.0]));
        assert_eq!(t.scale(), Vec3::new(2.0, 4.0, 3.0));
    }

    fn enter<S>(h: &mut Harness<'_, S>) {
        h.key_press(egui::Key::Enter);
        h.run();
    }

    /// A harness of 50 ms steps: kittest gives each queued pointer event a
    /// step of its own, and two clicks fall within egui's 0.3 s double-click
    /// delay only at this pace.
    fn quick<'a, S>(app: impl FnMut(&mut Ui, &mut S) + 'a, state: S) -> Harness<'a, S> {
        Harness::builder()
            .with_accessibility_check(false)
            .with_step_dt(0.05)
            .build_ui_state(app, state)
    }

    /// Waits a second, so the next click is not counted with the last one,
    /// then double-clicks the node labelled `label`.
    fn double_click<S>(h: &mut Harness<'_, S>, label: &str) {
        h.run_steps(20);
        let node = h.get_by_label(label);
        node.click();
        node.click();
        h.run();
    }

    fn inputs<S>(h: &Harness<'_, S>) -> usize {
        use egui::accesskit::Role;
        h.query_all_by_role(Role::TextInput).count()
    }

    /// silx `ParamTreeView` opens no `Vector3DEditor` until a press makes
    /// its cell current (`CurrentChanged`, ParamTreeView.py:425-427). The
    /// fields commit nothing on their own: Enter reaching the editor writes
    /// the vector whole and closes it, Escape closes it without a commit,
    /// and the zero scale `_setScale` ignores leaves the model as it was.
    #[test]
    fn a_vector_cell_opens_on_a_press_and_commits_whole_on_enter() {
        use crate::widget::form::line_edit_keys::{shown, type_into};
        let mut h = quick(transform_ui, Item3DTransform::default());
        h.run();
        assert_eq!(inputs(&h), 0, "editors open on demand");
        h.get_by_label("(x: 0; y: 0; z: 0)").click();
        h.run();
        assert_eq!(h.get_all_by_label("x:").count(), 1);
        let texts: Vec<_> = (0..3).map(|i| shown(&h, i)).collect();
        assert_eq!(texts, ["0", "0", "0"]);
        type_into(&mut h, 0, "2");
        type_into(&mut h, 1, "3");
        assert_eq!(h.state().translation(), Vec3::new(0.0, 0.0, 0.0));
        enter(&mut h);
        assert_eq!(h.state().translation(), Vec3::new(2.0, 3.0, 0.0));
        assert_eq!(inputs(&h), 0, "Enter closes the editor");
        h.get_by_label("(x: 2; y: 3; z: 0)");

        h.get_by_label("(x: 1; y: 1; z: 1)").click();
        h.run();
        type_into(&mut h, 0, "4");
        h.key_press(egui::Key::Escape);
        h.run();
        assert_eq!(inputs(&h), 0, "Escape closes the editor");
        assert_eq!(h.state().scale(), Vec3::new(1.0, 1.0, 1.0));
        // Scale is still current: a double-click reopens it.
        double_click(&mut h, "(x: 1; y: 1; z: 1)");
        type_into(&mut h, 1, "0");
        enter(&mut h);
        assert_eq!(h.state().scale(), Vec3::new(1.0, 1.0, 1.0));
    }

    /// `QAbstractItemView::currentChanged` commits and closes the open
    /// editor, reading every field: a press on another cell writes the text
    /// typed in a field that saw no Enter.
    #[test]
    fn a_press_on_another_cell_commits_the_open_vector() {
        use crate::widget::form::line_edit_keys::type_into;
        let mut h = Harness::builder()
            .with_accessibility_check(false)
            .build_ui_state(transform_ui, Item3DTransform::default());
        h.run();
        h.get_by_label("(x: 0; y: 0; z: 0)").click();
        h.run();
        type_into(&mut h, 2, "5");
        h.get_by_label("Scale").click();
        h.run();
        assert_eq!(h.state().translation(), Vec3::new(0.0, 0.0, 5.0));
        assert_eq!(inputs(&h), 0);
    }

    /// `CurrentChanged | DoubleClicked`: once Enter closed the current
    /// cell's editor, a click leaves it closed and a double-click reopens it.
    #[test]
    fn a_current_cell_reopens_on_a_double_click_only() {
        let mut h = quick(transform_ui, Item3DTransform::default());
        h.run();
        let cell = "(x: 0; y: 0; z: 0)";
        h.get_by_label(cell).click();
        h.run();
        assert_eq!(inputs(&h), 3);
        enter(&mut h);
        assert_eq!(inputs(&h), 0);
        h.run_steps(20);
        h.get_by_label(cell).click();
        h.run();
        assert_eq!(inputs(&h), 0, "a click on the current cell opens nothing");
        double_click(&mut h, cell);
        assert_eq!(inputs(&h), 3);
    }

    /// silx `FloatEditor` opens focused on the Angle cell and commits on
    /// Enter; the Axis and an opened matrix row commit through
    /// `Vector3DEditor`.
    #[test]
    fn rotation_and_matrix_edit_in_float_edits() {
        use crate::widget::form::line_edit_keys::{shown, type_into};
        let mut h = Harness::builder()
            .with_accessibility_check(false)
            .build_ui_state(transform_ui, Item3DTransform::default());
        h.run();
        h.get_by_label("Rotation").click();
        h.run();
        h.get_by_label("0").click();
        h.run();
        assert_eq!(inputs(&h), 1);
        h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
        h.run();
        h.get_by_role(egui::accesskit::Role::TextInput)
            .type_text("30");
        h.run();
        enter(&mut h);
        assert_eq!(h.state().rotation().0, 30.0);
        assert_eq!(inputs(&h), 0);
        h.get_by_label("30");
        h.get_by_label("(x: 0; y: 0; z: 1)").click();
        h.run();
        type_into(&mut h, 1, "1");
        enter(&mut h);
        let (angle, axis) = h.state().rotation();
        assert_eq!(angle, 30.0);
        assert!(
            axis.x == 0.0 && axis.y > 0.0 && axis.y == axis.z,
            "{axis:?}"
        );

        let mut h = Harness::builder()
            .with_accessibility_check(false)
            .build_ui_state(transform_ui, Item3DTransform::default());
        h.run();
        h.get_by_label("Matrix").click();
        h.run();
        h.get_by_label("0; 1; 0").click();
        h.run();
        assert_eq!(shown(&h, 1), "1");
        type_into(&mut h, 2, "0.5");
        enter(&mut h);
        assert_eq!(h.state().matrix()[1], [0.0, 1.0, 0.5]);
    }

    /// silx's rotation centre editor is a non-editable `QComboBox`: an
    /// absolute centre is one more item, not a number field.
    #[test]
    fn an_absolute_rotation_centre_is_a_combo_item() {
        use egui::accesskit::Role;
        use egui_kittest::kittest::By;
        let mut h = Harness::builder()
            .with_accessibility_check(false)
            .build_ui_state(
                |ui, c: &mut RotationCenter| center_row(ui, "X axis", c),
                RotationCenter::Absolute(0.5),
            );
        h.run();
        let fields = |h: &Harness<'_, RotationCenter>| {
            let spins = h.query_all(By::new().role(Role::SpinButton)).count();
            spins + h.query_all(By::new().role(Role::TextInput)).count()
        };
        assert_eq!(fields(&h), 0);
        let items = |h: &Harness<'_, RotationCenter>| h.query_all(By::new().label("0.5")).count();
        let shown = items(&h);
        h.get_by_role(Role::ComboBox).click();
        h.run();
        assert_eq!(items(&h), shown + 1);
        h.get_by_label("Upper").click();
        h.run();
        assert_eq!(*h.state(), RotationCenter::Upper);
    }

    /// silx `PlaneEquationRow`: the cell reads the equation and opens a
    /// `Vector4DEditor`, which has a `w:`.
    #[test]
    fn the_plane_equation_edits_in_float_edits() {
        use crate::widget::form::line_edit_keys::{shown, type_into};
        let mut h = Harness::builder()
            .with_accessibility_check(false)
            .build_ui_state(
                |ui, eq: &mut [f32; 4]| {
                    let normal = Vec3::new(eq[0], eq[1], eq[2]);
                    *eq = plane_rows(ui, &normal, *eq).2;
                },
                [0.0, 0.0, 1.0, 0.0],
            );
        h.run();
        assert_eq!(inputs(&h), 0);
        h.get_by_label("0x +0y +1z +0 = 0").click();
        h.run();
        h.get_by_label("w:");
        assert_eq!(shown(&h, 2), "1");
        type_into(&mut h, 3, "-0.5");
        enter(&mut h);
        assert_eq!(*h.state(), [0.0, 0.0, 1.0, -0.5]);
        h.get_by_label("0x +0y +1z -0.5 = 0");
    }

    /// silx `_ColormapGammaRow` and `_ColormapBoundRow` open `FloatEditor`s;
    /// an autoscaled bound's cell is disabled (`NoItemFlags`) and opens none.
    #[test]
    fn colormap_gamma_and_bounds_edit_in_float_edits() {
        use crate::widget::form::line_edit_keys::type_into;
        let mut t = SceneTree::new();
        let id = t.add_to_root(Scatter3D::new().with_data(
            &[0.0, 1.0],
            &[0.0, 1.0],
            &[0.0, 1.0],
            &[0.0, 1.0],
        ));
        let mut cm = colormap_of(&t, id).unwrap();
        cm.set_normalization(Normalization::Gamma).unwrap();
        cm.try_set_vrange(None, None).unwrap();
        set_colormap_of(&mut t, id, cm);
        let mut h = Harness::builder()
            .with_accessibility_check(false)
            .build_ui_state(move |ui, t: &mut SceneTree| colormap_rows(ui, t, id), t);
        h.run();
        h.get_by_label("Colormap").click();
        h.run();
        let cm = |h: &Harness<'_, SceneTree>| colormap_of(h.state(), id).unwrap();
        assert_eq!(inputs(&h), 0);
        h.get_by_label("2").click();
        h.run();
        type_into(&mut h, 0, "3");
        enter(&mut h);
        assert_eq!(cm(&h).gamma, 3.0);
        let min = float_edit_text(cm(&h).vmin);
        h.get_all_by_label(&min).next().unwrap().click();
        h.run();
        assert_eq!(inputs(&h), 0, "an autoscaled bound opens no editor");
        h.get_by_label("Min.").click();
        h.run();
        h.get_all_by_label(&min).next().unwrap().click();
        h.run();
        type_into(&mut h, 0, "-3");
        enter(&mut h);
        assert!(!cm(&h).vmin_auto);
        assert_eq!(cm(&h).vmin, -3.0);
    }
}
