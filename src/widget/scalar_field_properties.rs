//! [`ScalarFieldProperties`] — an egui properties panel for a [`ScalarFieldView`].
//!
//! Port of silx `plot3d.tools.GroupPropertiesWidget` adapted to the
//! `ScalarField3D` item set: a form that sets the presentation properties of the
//! field's colormapped item (the cut plane) and its iso-surfaces. silx's `GroupPropertiesWidget` applies one property (colormap /
//! marker / marker size / line width) to *all* `ColormapMixIn` / `SymbolMixIn`
//! items in a group; a `ScalarFieldView` owns one colormapped item (the cut
//! plane) plus solid-colour iso-surfaces, so the panel exposes exactly those:
//!
//! - **Cut plane** — visibility, colormap name (silx `Colormap.setName`), value
//!   range, an autoscale-over-the-volume button (silx autoscales the cut-plane
//!   colormap), and a [`ColorBarWidget`] showing the colormap (the 3D colorbar:
//!   silx's `plot3d` package ships no colorbar of its own, so this reuses the 2D
//!   one — a rsplot convenience, not silx parity).
//! - **Iso-surfaces** — per-surface level + colour, a remove button, and an add
//!   button (silx `addIsosurface` / `removeIsosurface`).
//!
//! The properties tree of silx's generic `plot3d._model` (a `QAbstractItemModel`
//! editor of the whole scene graph) is **not** ported: it is a generic
//! scene-graph editor whose faithful port would be speculative for the current
//! item set. This concrete per-field form covers the editable properties of a
//! `ScalarFieldView`.

use crate::core::scene3d::mat4::Vec3;
use crate::render::gpu_scene3d::ImageInterpolation;
use crate::widget::detached::{Modal, blocked_by_modal, exec_message_box};
use crate::widget::form::{Field, LineEditSpec, float_edit, float_edit_text};
use crate::widget::palette::FusionEnabled;
use crate::widget::scene_param_tree::colour_dialog_button;
use crate::widget::stats_widget::python_repr_float;
use egui::Color32;

use crate::core::colormap::{AutoscaleMode, Colormap, Normalization};
use crate::widget::colorbar::ColorBarWidget;
use crate::widget::scalar_field_view::ScalarFieldView;

/// Colour of a newly-added iso-surface: silx `SFViewParamTree` `__addClicked`
/// adds it as `"#0000FF"`.
const DEFAULT_NEW_ISO_COLOR: Color32 = Color32::from_rgb(0, 0, 255);

/// silx `IsoSurfaceLevelSlider.nTicks`.
/// silx `PlaneColormapItem.listValues`.
const CUT_PLANE_COLORMAPS: [&str; 12] = [
    "gray",
    "reversed gray",
    "temperature",
    "red",
    "green",
    "blue",
    "viridis",
    "magma",
    "inferno",
    "plasma",
    "twilight",
    "twilight_shifted",
];

const LEVEL_TICKS: i32 = 1000;

/// silx `NORMALIZATIONS` order, as listed by the Normalization combo.
const NORMALIZATIONS: [(Normalization, &str); 5] = [
    (Normalization::Linear, "linear"),
    (Normalization::Log, "log"),
    (Normalization::Sqrt, "sqrt"),
    (Normalization::Gamma, "gamma"),
    (Normalization::Arcsinh, "arcsinh"),
];

/// silx `PlaneAutoScaleItem._setAutoScale`: "Auto" releases both bounds; "User"
/// pins them to the current data range (or releases them without data).
fn set_range_auto(cm: &mut Colormap, auto: bool, data_range: Option<(f32, f32, f32)>) {
    if auto == cm.is_autoscale() {
        return;
    }
    let bounds = match (auto, data_range) {
        (false, Some((min, _, max))) => (Some(f64::from(min)), Some(f64::from(max))),
        _ => (None, None),
    };
    let _ = cm.try_set_vrange(bounds.0, bounds.1);
}

/// silx `PlaneMinRangeItem._setVMin` / `PlaneMaxRangeItem._setVMax`: a bound
/// that crosses the other one swaps the two.
fn set_range_bound(cm: &mut Colormap, value: f64, lower: bool) {
    let (lo, hi) = if lower {
        (value, cm.vmax)
    } else {
        (cm.vmin, value)
    };
    let (lo, hi) = if lo > hi { (hi, lo) } else { (lo, hi) };
    cm.set_vrange(lo, hi);
}

/// `color` at full opacity (silx `IsoSurfaceColorItem.getEditor`: `setAlpha(255)`).
fn opaque(color: Color32) -> Color32 {
    let [r, g, b, _] = color.to_srgba_unmultiplied();
    Color32::from_rgb(r, g, b)
}

/// `picked`'s hue with `old`'s alpha (silx `__editorChanged`).
fn with_alpha_of(picked: Color32, old: Color32) -> Color32 {
    let [r, g, b, _] = picked.to_srgba_unmultiplied();
    Color32::from_rgba_unmultiplied(r, g, b, old.to_srgba_unmultiplied()[3])
}

/// `str(numpy.array(values))` for a float vector: shortest decimals, the point
/// kept on whole numbers, the points aligned by padding.
fn numpy_str(values: &[f32]) -> String {
    let parts: Vec<(String, String)> = values
        .iter()
        .map(|v| {
            let text = v.to_string();
            match text.split_once('.') {
                Some((int, frac)) => (int.to_owned(), frac.to_owned()),
                None => (text, String::new()),
            }
        })
        .collect();
    let int_w = parts.iter().map(|(i, _)| i.len()).max().unwrap_or(0);
    let frac_w = parts.iter().map(|(_, f)| f.len()).max().unwrap_or(0);
    let items: Vec<String> = parts
        .iter()
        .map(|(i, f)| format!("{i:>int_w$}.{f:<frac_w$}"))
        .collect();
    format!("[{}]", items.join(" "))
}

/// silx `DataSetItem`: dtype, size (width first), offset, matrix and scale.
fn data_rows(ui: &mut egui::Ui, view: &ScalarFieldView) {
    let field = view.field();
    let (depth, height, width) = field.dimensions();
    let has_data = !field.is_empty();
    let na = || "N/A".to_owned();
    egui::Grid::new("scalar_field_data").show(ui, |ui| {
        ui.label("dtype");
        ui.label(if has_data { "float32".to_owned() } else { na() });
        ui.end_row();
        ui.label("size");
        ui.label(if has_data {
            format!("[{width}, {height}, {depth}]")
        } else {
            na()
        });
        ui.end_row();
        ui.label("offset");
        ui.label(numpy_str(&view.translation().to_array()));
        ui.end_row();
        ui.label("matrix");
        ui.end_row();
        for row in view.transform_matrix() {
            ui.label("");
            ui.label(numpy_str(&row));
            ui.end_row();
        }
        ui.label("scale");
        ui.label(numpy_str(&view.scale().to_array()));
        ui.end_row();
    });
}

/// Stateful properties panel for a [`ScalarFieldView`]. Construct with
/// [`ScalarFieldProperties::new`], then call [`ui`](ScalarFieldProperties::ui)
/// each frame with the view to control.
pub struct ScalarFieldProperties {
    /// The iso-surface a "Remove" click asked about, until OK or Cancel.
    confirm_remove: Option<(usize, Modal)>,
    /// The row last clicked, the target of the Delete key.
    selected: Option<usize>,
    /// Show silx's "Select an iso-surface to remove it" notice.
    select_notice: Option<Modal>,
}

impl Default for ScalarFieldProperties {
    fn default() -> Self {
        Self::new()
    }
}

impl ScalarFieldProperties {
    /// A properties panel; every control reads the view, the panel only keeps
    /// the pending remove confirmation.
    pub fn new() -> Self {
        Self {
            confirm_remove: None,
            selected: None,
            select_notice: None,
        }
    }

    /// Draw the panel, mutating `view` when any property changes. Returns `true` if a change was applied this frame.
    pub fn ui(&mut self, ui: &mut egui::Ui, view: &mut ScalarFieldView) -> bool {
        ui.scope(|ui| {
            crate::widget::palette::qwidget_defaults(ui);
            self.panel(ui, view)
        })
        .inner
    }

    fn panel(&mut self, ui: &mut egui::Ui, view: &mut ScalarFieldView) -> bool {
        let mut changed = false;

        ui.label("Data");
        data_rows(ui, view);
        ui.separator();

        ui.label("Cutting Plane");

        // Visibility.
        let mut visible = view.cut_plane_visible();
        if ui.checkbox(&mut visible, "Visible").changed() {
            view.set_cut_plane_visible(visible);
            if visible {
                // silx `PlaneVisibleItem.leftClicked`: `moveToCenter()`.
                let normal = view.cut_plane().plane().normal();
                view.set_cut_plane_orientation(normal);
            }
            changed = true;
        }

        // silx `PlaneColormapItem`: the combo lists `CUT_PLANE_COLORMAPS` and
        // `Colormap.setName` rebuilds the LUT, keeping the range. The picker
        // reads the colormap itself (`Colormap.getName`), so it follows
        // changes made outside the panel.
        let current = view.cut_plane().colormap().name();
        let mut picked: Option<&str> = None;
        egui::ComboBox::from_id_salt("scalar_field_cmap")
            .selected_text(current.clone().unwrap_or_default())
            .show_ui(ui, |ui| {
                for n in CUT_PLANE_COLORMAPS {
                    if ui
                        .selectable_label(current.as_deref() == Some(n), n)
                        .clicked()
                    {
                        picked = Some(n);
                    }
                }
            });
        if let Some(named) = picked
            .filter(|n| current.as_deref() != Some(*n))
            .and_then(|n| Colormap::from_name(n, 0.0, 1.0))
        {
            let mut cm = view.cut_plane().colormap().clone();
            cm.lut = named.lut;
            cm.cursor_color = named.cursor_color;
            view.set_cut_plane_colormap(cm);
            changed = true;
        }

        // Normalization (silx NormalizationNode: keeps the name and the range).
        let norm = view.cut_plane().colormap().normalization;
        let mut chosen = norm;
        egui::ComboBox::from_id_salt("scalar_field_norm")
            .selected_text(
                NORMALIZATIONS
                    .iter()
                    .find(|(n, _)| *n == norm)
                    .map_or("", |(_, l)| *l),
            )
            .show_ui(ui, |ui| {
                for (n, label) in NORMALIZATIONS {
                    ui.selectable_value(&mut chosen, n, label);
                }
            });
        if chosen != norm {
            // silx re-applies the colormap with its bounds, so an autoscaled
            // range is resolved again under the new normalization.
            let mut cm = view.cut_plane().colormap().clone();
            if cm.set_normalization(chosen).is_ok() {
                view.set_cut_plane_colormap(cm);
                changed = true;
            }
        }

        // Orientation (silx PlaneOrientationItem: "Plane 0/1/2" along the data axes).
        ui.horizontal(|ui| {
            let normal = view.cut_plane().plane().normal();
            for (i, (axis, tip)) in [
                (
                    Vec3::new(1.0, 0.0, 0.0),
                    "Set plane perpendicular to red axis",
                ),
                (
                    Vec3::new(0.0, 1.0, 0.0),
                    "Set plane perpendicular to green axis",
                ),
                (
                    Vec3::new(0.0, 0.0, 1.0),
                    "Set plane perpendicular to blue axis",
                ),
            ]
            .into_iter()
            .enumerate()
            {
                let current = (normal - axis).length() < 1e-6;
                let button = ui
                    .selectable_label(current, format!("Plane {i}"))
                    .on_hover_text(tip);
                if button.clicked() && !current {
                    view.set_cut_plane_orientation(axis);
                    changed = true;
                }
            }
        });

        // Interpolation: linear when checked, nearest otherwise (silx PlaneInterpolationItem).
        let mut linear = view.cut_plane().interpolation() == ImageInterpolation::Linear;
        let linear_changed = ui
            .horizontal(|ui| {
                ui.label("Interpolation");
                // silx shows the mode's name as the checkbox text.
                {
                    let text = if linear { "Linear" } else { "Nearest" };
                    ui.checkbox(&mut linear, text)
                }
                .changed()
            })
            .inner;
        if linear_changed {
            let mode = if linear {
                ImageInterpolation::Linear
            } else {
                ImageInterpolation::Nearest
            };
            view.cut_plane_mut().set_interpolation(mode);
            changed = true;
        }

        // Auto / User range (silx PlaneAutoScaleItem).
        let mut auto = view.cut_plane().colormap().is_autoscale();
        let auto_changed = ui
            .horizontal(|ui| {
                ui.label("Autoscale");
                {
                    let text = if auto { "Auto" } else { "User" };
                    ui.checkbox(&mut auto, text)
                }
                .changed()
            })
            .inner;
        if auto_changed {
            let range = view.field().data_range();
            let mut cm = view.cut_plane().colormap().clone();
            set_range_auto(&mut cm, auto, range);
            view.set_cut_plane_colormap(cm);
            changed = true;
        }

        // Value range, editable only in User mode (silx disables the rows in
        // Auto); silx `PlaneMinRangeItem` / `PlaneMaxRangeItem` edit each bound
        // in the tree delegate's `FloatEdit` (SFViewParamTree.py:1156-1231).
        ui.fusion_enabled_ui(!auto, |ui| {
            for (label, salt, lower) in [("Min", "vmin", true), ("Max", "vmax", false)] {
                let cm = view.cut_plane().colormap();
                let bound = if lower { cm.vmin } else { cm.vmax };
                // `PlaneMinRangeItem.setEditorData` calls `setValue`,
                // `PlaneMaxRangeItem`'s `setText(str(vmax))` (:1187, :1224).
                let editor_data = if lower {
                    float_edit_text(bound)
                } else {
                    python_repr_float(bound)
                };
                let committed = ui
                    .horizontal(|ui| {
                        ui.label(label);
                        let id = ui.make_persistent_id(salt);
                        let spec = LineEditSpec::FLOAT_EDIT.at_size_hint(ui);
                        let field = Field::ItemEditor {
                            editor_data: &editor_data,
                        };
                        float_edit(ui, id, bound, spec, field).1
                    })
                    .inner;
                if let Some(value) = committed {
                    let mut cm = view.cut_plane().colormap().clone();
                    set_range_bound(&mut cm, value, lower);
                    view.set_cut_plane_colormap(cm);
                    changed = true;
                }
            }
        });

        // silx PlaneDisplayBelowMinItem.
        let mut below = view.cut_plane().display_values_below_min();
        let below_changed = ui
            .horizontal(|ui| {
                ui.label("Values<=Min");
                {
                    let text = if below { "Displayed" } else { "Hidden" };
                    ui.checkbox(&mut below, text)
                }
                .changed()
            })
            .inner;
        if below_changed {
            view.cut_plane_mut().set_display_values_below_min(below);
            changed = true;
        }

        // Autoscale the colormap over the volume data.
        ui.horizontal(|ui| {
            let mut mode = view.cut_plane().colormap().autoscale_mode();
            egui::ComboBox::from_id_salt("scalar_field_autoscale")
                .selected_text(mode.label())
                .show_ui(ui, |ui| {
                    for m in AutoscaleMode::ALL {
                        ui.selectable_value(&mut mode, m, m.label());
                    }
                });
            if mode != view.cut_plane().colormap().autoscale_mode() {
                let mut cm = view.cut_plane().colormap().clone();
                cm.set_autoscale_mode(mode);
                view.set_cut_plane_colormap(cm);
            }
            if ui.button("Rescale").clicked() {
                view.autoscale_cut_plane_colormap();
                changed = true;
            }
        });

        // The 3D colorbar: the cut-plane colormap as drawn.
        let colorbar =
            ColorBarWidget::new(view.cut_plane().drawn_colormap().clone()).with_legend("Data");
        colorbar.ui(ui, egui::vec2(colorbar.contents_width(), 160.0));

        ui.separator();
        ui.horizontal(|ui| {
            ui.label("Isosurfaces");
            ui.label(view.isosurfaces().len().to_string());
        });

        // Snapshot the iso-surfaces, render editable rows, then apply the edits
        // (the rows borrow the field immutably; the edits need it mutably).
        let isos: Vec<(f32, Color32, bool, bool)> = view
            .isosurfaces()
            .iter()
            .enumerate()
            .map(|(i, iso)| {
                (
                    iso.level(),
                    iso.color(),
                    view.isosurface_visible(i),
                    iso.is_auto_level(),
                )
            })
            .collect();

        let data_range = view.field().data_range();
        let mut level_edits: Vec<(usize, f32)> = Vec::new();
        let mut color_edits: Vec<(usize, Color32)> = Vec::new();
        let mut visible_edits: Vec<(usize, bool)> = Vec::new();
        let mut clicked_row: Option<usize> = None;
        for (i, (level, color, visible, auto_level)) in isos.iter().enumerate() {
            ui.horizontal(|ui| {
                if ui
                    .selectable_label(self.selected == Some(i), format!("#{i}"))
                    .clicked()
                {
                    clicked_row = Some(i);
                }
                let mut vis = *visible;
                if ui.checkbox(&mut vis, "").on_hover_text("Visible").changed() {
                    visible_edits.push((i, vis));
                }
                // silx `IsoSurfaceLevelItem`: a `FloatEdit` its `setEditorData`
                // fills by `setValue` (SFViewParamTree.py:762-784).
                let spec = LineEditSpec::FLOAT_EDIT.at_size_hint(ui);
                let salt = format!("iso_level{i}");
                let id = ui.make_persistent_id(salt);
                let level = f64::from(*level);
                let editor_data = float_edit_text(level);
                let field = Field::ItemEditor {
                    editor_data: &editor_data,
                };
                let (field, lvl) = float_edit(ui, id, level, spec, field);
                field.on_hover_text("Iso-level");
                if let Some(lvl) = lvl {
                    level_edits.push((i, lvl as f32));
                }
                if *auto_level {
                    ui.label("auto");
                }
                // silx `IsoSurfaceColorItem`: the editor is opaque, the alpha
                // belongs to the Opacity slider.
                let mut col = opaque(*color);
                if colour_dialog_button(
                    ui,
                    ui.id().with(("iso_colour", i)),
                    "Color",
                    &mut col,
                    egui::color_picker::Alpha::Opaque,
                ) {
                    color_edits.push((i, with_alpha_of(col, *color)));
                }
                // silx IsoSurfaceAlphaItem: a 0-255 slider on the colour's alpha.
                let [r, g, b, a] = color.to_srgba_unmultiplied();
                let mut alpha = a;
                if ui
                    .add(egui::Slider::new(&mut alpha, 0..=255).show_value(false))
                    .on_hover_text("Opacity")
                    .changed()
                {
                    color_edits.push((i, Color32::from_rgba_unmultiplied(r, g, b, alpha)));
                }
                // silx `IsoSurfaceAlphaLegendItem`: "0" … "1" under the slider.
                ui.label("0");
                ui.label("1");
                if ui.button("Remove").clicked() {
                    self.confirm_remove = Some((i, Modal::open()));
                }
            });
            ui.horizontal(|ui| {
                ui.label("Level");
                // silx `IsoSurfaceLevelSlider`: `LEVEL_TICKS` steps across the
                // data range, the level set when the slider is released.
                if let Some((min, _, max)) = data_range.filter(|(min, _, max)| max > min) {
                    let mut tick = (LEVEL_TICKS as f32 * (*level - min) / (max - min)) as i32;
                    let slider =
                        ui.add(egui::Slider::new(&mut tick, 0..=LEVEL_TICKS).show_value(false));
                    if (slider.changed() && !slider.dragged()) || slider.drag_stopped() {
                        level_edits.push((i, min + (max - min) * tick as f32 / LEVEL_TICKS as f32));
                    }
                }
            });
        }

        if clicked_row.is_some() {
            self.selected = clicked_row;
        }
        // silx `ParamTreeView.keyReleaseEvent`: Delete without modifiers asks
        // to remove the selected iso-surface, or says to select one.
        let delete = !ui.ctx().egui_wants_keyboard_input()
            && !blocked_by_modal(ui)
            && self.confirm_remove.is_none()
            && self.select_notice.is_none()
            && ui.input(|i| i.key_pressed(egui::Key::Delete) && i.modifiers.is_none());
        if delete {
            match self.selected.filter(|&i| i < isos.len()) {
                Some(i) => self.confirm_remove = Some((i, Modal::open())),
                None => self.select_notice = Some(Modal::open()),
            }
        }
        if let Some(modal) = self.select_notice.as_ref().map(Modal::id) {
            // `QMessageBox.information` (SFViewParamTree.py:1822-1825).
            let window = egui::Window::new("Remove isosurface")
                .id(egui::Id::new("select_isosurface_notice"))
                .collapsible(false)
                .resizable(false)
                .show(ui.ctx(), |ui| {
                    crate::widget::palette::qwidget_defaults(ui);
                    // Its one button takes Escape (qmessagebox.cpp detectEscapeButton).
                    let escape = crate::widget::print_dialog::escape_rejects(ui);
                    ui.label("Select an iso-surface to remove it");
                    if ui.button("OK").clicked() || escape {
                        self.select_notice = None;
                    }
                });
            if let Some(window) = window {
                exec_message_box(ui.ctx(), modal, &window.response);
            }
        }

        for (i, lvl) in level_edits {
            if let Some(iso) = view.isosurface_mut(i) {
                iso.set_level(lvl);
                changed = true;
            }
        }
        for (i, vis) in visible_edits {
            view.set_isosurface_visible(i, vis);
            changed = true;
        }
        for (i, col) in color_edits {
            if let Some(iso) = view.isosurface_mut(i) {
                iso.set_color(col);
                changed = true;
            }
        }
        if let Some((i, modal)) = self.confirm_remove.as_ref().map(|(i, m)| (*i, m.id())) {
            // silx `IsoSurfaceRootItem.queryRemove`: a modal Ok/Cancel question.
            let mut answer = None;
            let window = egui::Window::new("Remove isosurface")
                .collapsible(false)
                .resizable(false)
                .show(ui.ctx(), |ui| {
                    crate::widget::palette::qwidget_defaults(ui);
                    // Escape presses Cancel, the RejectRole button.
                    if crate::widget::print_dialog::escape_rejects(ui) {
                        answer = Some(false);
                    }
                    ui.label("Remove the selected iso-surface?");
                    ui.horizontal(|ui| {
                        if ui.button("OK").clicked() {
                            answer = Some(true);
                        }
                        if ui.button("Cancel").clicked() {
                            answer = Some(false);
                        }
                    });
                });
            if let Some(window) = window {
                exec_message_box(ui.ctx(), modal, &window.response);
            }
            if let Some(ok) = answer {
                self.confirm_remove = None;
                if ok {
                    self.selected = None;
                    view.remove_isosurface(i);
                    changed = true;
                }
            }
        }

        // silx `IsoSurfaceAddRemoveWidget`: "+" adds, "-" is the Delete key.
        let (add, remove) = ui
            .horizontal(|ui| (ui.button("+").clicked(), ui.button("-").clicked()))
            .inner;
        if remove {
            match self.selected.filter(|&i| i < isos.len()) {
                Some(i) => self.confirm_remove = Some((i, Modal::open())),
                None => self.select_notice = Some(Modal::open()),
            }
        }
        if add {
            // Default the level to the middle of the data range (silx's auto
            // levels centre on the data; a fixed midpoint is the simplest stable
            // default), falling back to 0.5 for an empty field.
            let level = view
                .field()
                .data_range()
                .map(|(min, _, max)| 0.5 * (min + max))
                .unwrap_or(0.5);
            view.add_isosurface(level, DEFAULT_NEW_ISO_COLOR);
            changed = true;
        }

        ui.separator();
        changed |= Self::style_rows(ui, view);

        changed
    }

    /// silx `ViewSettingsItem` ("Style"): background, foreground and highlight
    /// colours, bounding box and axes-indicator visibility.
    fn style_rows(ui: &mut egui::Ui, view: &mut ScalarFieldView) -> bool {
        let mut changed = false;
        ui.label("Style");
        let mut background = view.scene().background();
        ui.horizontal(|ui| {
            ui.label("Background");
            let id = ui.id().with("background");
            if colour_dialog_button(
                ui,
                id,
                "Background",
                &mut background,
                egui::color_picker::Alpha::BlendOrAdditive,
            ) {
                view.scene_mut().set_background(background);
                changed = true;
            }
        });
        let mut foreground = view.foreground_color();
        ui.horizontal(|ui| {
            ui.label("Foreground");
            let id = ui.id().with("foreground");
            if colour_dialog_button(
                ui,
                id,
                "Foreground",
                &mut foreground,
                egui::color_picker::Alpha::BlendOrAdditive,
            ) {
                view.set_foreground_color(foreground);
                changed = true;
            }
        });
        let mut highlight = view.highlight_color();
        ui.horizontal(|ui| {
            ui.label("Highlight");
            let id = ui.id().with("highlight");
            if colour_dialog_button(
                ui,
                id,
                "Highlight",
                &mut highlight,
                egui::color_picker::Alpha::BlendOrAdditive,
            ) {
                view.set_highlight_color(highlight);
                changed = true;
            }
        });
        let mut bbox = view.is_bounding_box_visible();
        if ui.checkbox(&mut bbox, "Bounding Box").changed() {
            let rs = view.render_state();
            view.set_bounding_box_visible(&rs, bbox);
            changed = true;
        }
        let mut indicator = view.scene().is_orientation_indicator_visible();
        if ui.checkbox(&mut indicator, "Axes indicator").changed() {
            view.scene_mut()
                .set_orientation_indicator_visible(indicator);
            changed = true;
        }
        // silx `DirectionalLightGroup`: Azimuth / Altitude integer sliders.
        ui.label("Light Direction");
        let (azimuth, altitude) = view.scene().light_angles();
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
            view.scene_mut().set_light_angles(az as f32, alt as f32);
            changed = true;
        }
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::colormap::ColormapName;

    #[test]
    fn cut_plane_defaults_to_the_gray_colormap() {
        // silx ScalarFieldView builds its cut-plane colormap as "gray".
        let view_default = crate::render::scene3d_items::CutPlane::new()
            .colormap()
            .lut
            .clone();
        let gray = crate::core::colormap::Colormap::new(ColormapName::Gray, 0.0, 1.0).lut;
        assert_eq!(view_default, gray);
    }

    #[test]
    fn a_colour_pick_keeps_the_isosurface_alpha() {
        let old = Color32::from_rgba_unmultiplied(0, 0, 255, 100);
        let picked = with_alpha_of(opaque(old), old);
        assert_eq!(picked, old);
        let green = Color32::from_rgb(0, 255, 0);
        assert_eq!(
            with_alpha_of(green, old).to_srgba_unmultiplied(),
            [0, 255, 0, 100]
        );
    }

    #[test]
    fn numpy_str_aligns_the_points_like_numpy() {
        assert_eq!(numpy_str(&[0.0, 1.0, -2.0]), "[ 0.  1. -2.]");
        assert_eq!(numpy_str(&[1.0, 2.5, 3.0]), "[1.  2.5 3. ]");
        assert_eq!(numpy_str(&[1.0, 0.0, 0.0]), "[1. 0. 0.]");
    }

    #[test]
    fn new_iso_surface_colour_is_silx_blue() {
        // silx SFViewParamTree `__addClicked`: addIsosurface(mean, "#0000FF").
        assert_eq!(DEFAULT_NEW_ISO_COLOR, Color32::from_rgb(0, 0, 255));
    }

    #[test]
    fn auto_pins_to_the_data_range_in_user_mode_and_releases_in_auto() {
        let mut cm = Colormap::new(ColormapName::Gray, 0.0, 1.0);
        cm.try_set_vrange(None, None).unwrap();
        assert!(cm.is_autoscale());
        set_range_auto(&mut cm, false, Some((2.0, 3.0, 9.0)));
        assert!(!cm.is_autoscale());
        assert_eq!((cm.vmin, cm.vmax), (2.0, 9.0));
        set_range_auto(&mut cm, true, Some((2.0, 3.0, 9.0)));
        assert!(cm.vmin_auto && cm.vmax_auto);
        set_range_auto(&mut cm, false, None);
        assert!(cm.is_autoscale(), "no data: stays auto, as silx");
    }

    /// The panel and a 5×5×5 ramp whose cut plane maps 1..5 in User mode, with
    /// one iso-surface at 10.
    type PanelRun = (
        ScalarFieldProperties,
        ScalarFieldView,
        egui_wgpu::RenderState,
    );

    fn pin_vrange(view: &mut ScalarFieldView, vmin: f64, vmax: f64) {
        let mut cm = view.cut_plane().colormap().clone();
        cm.set_vrange(vmin, vmax);
        view.set_cut_plane_colormap(cm);
    }

    fn panel_harness() -> egui_kittest::Harness<'static, PanelRun> {
        let rs = egui_kittest::wgpu::create_render_state(
            egui_kittest::wgpu::default_wgpu_setup(),
            egui_wgpu::RendererOptions::default(),
        );
        let mut view = ScalarFieldView::new(&rs, 90);
        let data: Vec<f32> = (0..5 * 5 * 5).map(|i| i as f32).collect();
        assert!(view.set_data(&rs, &data, 5, 5, 5));
        pin_vrange(&mut view, 1.0, 5.0);
        view.add_isosurface(10.0, DEFAULT_NEW_ISO_COLOR);
        let mut h = egui_kittest::Harness::builder()
            .with_size(egui::vec2(1000.0, 1400.0))
            .build_ui_state(
                |ui, (panel, view, _): &mut PanelRun| {
                    panel.ui(ui, view);
                },
                (ScalarFieldProperties::new(), view, rs),
            );
        h.run();
        h
    }

    fn vrange(h: &egui_kittest::Harness<'_, PanelRun>) -> (f64, f64) {
        let cm = h.state().1.cut_plane().colormap();
        (cm.vmin, cm.vmax)
    }

    /// silx `PlaneMinRangeItem`, `PlaneMaxRangeItem` and `IsoSurfaceLevelItem`
    /// set what their `FloatEdit` reads once its edit is finished.
    #[test]
    fn range_and_level_fields_commit_typed_values() {
        use crate::widget::form::line_edit_keys::{shown, type_into};
        let mut h = panel_harness();
        type_into(&mut h, 0, "2");
        assert_eq!(vrange(&h), (1.0, 5.0));
        h.key_press(egui::Key::Enter);
        h.run();
        assert_eq!(vrange(&h), (2.0, 5.0));
        type_into(&mut h, 1, "1e3");
        h.key_press(egui::Key::Tab);
        h.run();
        h.run();
        assert_eq!(vrange(&h), (2.0, 1000.0));
        assert_eq!(shown(&h, 1), "1,000");
        type_into(&mut h, 2, "60.5");
        h.key_press(egui::Key::Enter);
        h.run();
        assert_eq!(h.state().1.isosurfaces()[0].level(), 60.5);
    }

    /// `QDoubleValidator` undoes a letter, and holds `-` as Intermediate:
    /// Enter sets nothing and focus leaving shows the bound again.
    #[test]
    fn range_field_rejects_an_invalid_entry() {
        use crate::widget::form::line_edit_keys::{shown, type_into};
        let mut h = panel_harness();
        type_into(&mut h, 0, "x");
        assert_eq!(shown(&h, 0), "1");
        type_into(&mut h, 0, "-");
        h.key_press(egui::Key::Enter);
        h.run();
        assert_eq!(shown(&h, 0), "-");
        h.key_press(egui::Key::Tab);
        h.run();
        h.run();
        assert_eq!(shown(&h, 0), "1");
        assert_eq!(vrange(&h), (1.0, 5.0));
    }

    /// The delegate commits on focus-out and on Enter whatever was typed
    /// (qabstractitemdelegate.cpp:488-529): `PlaneMinRangeItem.setEditorData`
    /// fills the editor with `setValue`'s six digits, so an untouched vmin
    /// is set rounded. Escape closes the editor without a commit.
    #[test]
    fn an_unedited_range_field_commits_what_its_editor_shows() {
        use crate::widget::form::line_edit_keys::{focus, shown, type_into};
        let mut h = panel_harness();
        pin_vrange(&mut h.state_mut().1, 1.234567, 5.0);
        h.run();
        focus(&mut h, 0);
        h.key_press(egui::Key::Tab);
        h.run();
        h.run();
        assert_eq!(vrange(&h), (1.23457, 5.0));
        type_into(&mut h, 0, "3");
        h.key_press(egui::Key::Escape);
        h.run();
        h.run();
        assert_eq!(
            (vrange(&h), shown(&h, 0)),
            ((1.23457, 5.0), "1.23457".into())
        );
        focus(&mut h, 2);
        h.key_press(egui::Key::Enter);
        h.run();
        h.run();
        assert_eq!(h.state().1.isosurfaces()[0].level(), 10.0);
        assert!(
            !h.ctx.memory(|m| m.focused().is_some()),
            "Enter closed the editor"
        );
    }

    /// `PlaneMaxRangeItem.setEditorData` opens the editor on `str(vmax)`
    /// (SFViewParamTree.py:1224-1226) over the cell's six digits, so an
    /// untouched vmax commits exactly.
    #[test]
    fn the_vmax_editor_opens_on_str_of_vmax() {
        use crate::widget::form::line_edit_keys::{focus, shown};
        let mut h = panel_harness();
        pin_vrange(&mut h.state_mut().1, 1.0, 1234567.0);
        h.run();
        assert_eq!(shown(&h, 1), "1.23457e+06");
        focus(&mut h, 1);
        h.run();
        assert_eq!(shown(&h, 1), "1234567.0");
        h.key_press(egui::Key::Tab);
        h.run();
        h.run();
        assert_eq!(
            (vrange(&h), shown(&h, 1)),
            ((1.0, 1234567.0), "1.23457e+06".into())
        );
    }

    /// silx `ParamTreeView.keyReleaseEvent`'s Delete reaches no view while
    /// the modal `QColorDialog.exec()` (ParamTreeView.py:304-313) is up.
    #[test]
    fn the_colour_dialog_stops_the_delete_key() {
        use egui_kittest::kittest::Queryable;
        let mut h = panel_harness();
        let asked = |h: &egui_kittest::Harness<'_, PanelRun>| {
            h.state().0.select_notice.is_some() || h.state().0.confirm_remove.is_some()
        };
        h.get_all_by_role(egui::accesskit::Role::ColorWell)
            .next()
            .expect("the iso-surface colour")
            .click();
        h.run();
        h.get_by_label("Cancel");
        h.key_press(egui::Key::Delete);
        h.run();
        assert!(!asked(&h), "Delete went past the colour dialog");
        h.get_by_label("Cancel").click();
        h.run();
        h.run();
        h.key_press(egui::Key::Delete);
        h.run();
        assert!(asked(&h));
    }

    /// Escape presses the `QMessageBox`'s escape button (qmessagebox.cpp
    /// detectEscapeButton): OK, the one button of the select notice
    /// (SFViewParamTree.py:1822-1825), and Cancel in `queryRemove`'s Ok/Cancel
    /// question (740-747), which keeps the iso-surface.
    #[test]
    fn escape_answers_the_remove_boxes() {
        let mut h = panel_harness();
        h.key_press(egui::Key::Delete);
        h.run();
        assert!(h.state().0.select_notice.is_some());
        h.key_press(egui::Key::Escape);
        h.run();
        assert!(h.state().0.select_notice.is_none());
        h.state_mut().0.selected = Some(0);
        h.key_press(egui::Key::Delete);
        h.run();
        assert!(h.state().0.confirm_remove.is_some());
        h.key_press(egui::Key::Escape);
        h.run();
        assert!(h.state().0.confirm_remove.is_none());
        assert_eq!(h.state().1.isosurfaces().len(), 1);
    }

    #[test]
    fn a_crossing_range_bound_swaps_the_pair() {
        let mut cm = Colormap::new(ColormapName::Gray, 1.0, 5.0);
        set_range_bound(&mut cm, 8.0, true);
        assert_eq!((cm.vmin, cm.vmax), (5.0, 8.0));
        set_range_bound(&mut cm, 2.0, false);
        assert_eq!((cm.vmin, cm.vmax), (2.0, 5.0));
    }
}
