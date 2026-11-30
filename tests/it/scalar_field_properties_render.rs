//! Behaviour checks for `ScalarFieldProperties` (plot3d P3.2): the egui
//! properties panel (a port of silx `GroupPropertiesWidget`) drives a
//! `ScalarFieldView` — toggling the cut-plane visibility, autoscaling the
//! colormap over the volume, and adding an iso-surface — through real
//! egui/AccessKit interactions, and rebuilds the view without error.

use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use egui_kittest::wgpu::{WgpuTestRenderer, create_render_state, default_wgpu_setup};
use rsplot::egui;
use rsplot::egui_wgpu::RenderState;
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{ScalarFieldProperties, ScalarFieldView};
use std::cell::RefCell;
use std::rc::Rc;

const WIN: f32 = 760.0;

/// A `5×5×5` field whose interior `3³` block is `1.0` and the rest `0.0`.
fn blob() -> Vec<f32> {
    let mut data = vec![0.0f32; 125];
    for z in 1..4 {
        for y in 1..4 {
            for x in 1..4 {
                data[(z * 5 + y) * 5 + x] = 1.0;
            }
        }
    }
    data
}

struct PanelApp {
    view: ScalarFieldView,
    panel: ScalarFieldProperties,
}

impl PanelApp {
    fn new(rs: &RenderState) -> Self {
        let mut view = ScalarFieldView::new(rs, 3);
        assert!(view.set_data(rs, &blob(), 5, 5, 5), "5³ blob is valid data");
        // Start the colormap at a non-default range so "Autoscale" visibly
        // changes it (the field data spans [0, 1]).
        let mut cm = view.cut_plane().colormap().clone();
        cm.set_vrange(5.0, 10.0);
        view.set_cut_plane_colormap(cm);
        Self {
            view,
            panel: ScalarFieldProperties::new(),
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui) {
        self.panel.ui(ui, &mut self.view);
    }
}

#[test]
fn scalar_field_properties_panel_drives_the_view() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    let app = Rc::new(RefCell::new(PanelApp::new(&rs)));
    let renderer = WgpuTestRenderer::from_render_state(rs.clone());

    let app_ui = app.clone();
    let mut harness = Harness::builder()
        .with_size(egui::vec2(WIN, WIN))
        .with_pixels_per_point(1.0)
        .renderer(renderer)
        .build_ui(move |ui| app_ui.borrow_mut().ui(ui));

    harness.step();

    // The cut plane is hidden by default.
    assert!(
        !app.borrow().view.cut_plane_visible(),
        "cut plane starts hidden"
    );

    // Toggle the "Visible" checkbox.
    harness.get_by_label("Visible").click();
    harness.run();
    assert!(
        app.borrow().view.cut_plane_visible(),
        "the Visible checkbox must show the cut plane"
    );

    // Autoscale the colormap over the volume: [5, 10] -> the data range [0, 1].
    harness.get_by_label("Rescale").click();
    harness.run();
    {
        let borrow = app.borrow();
        let cm = borrow.view.cut_plane().colormap();
        assert!(
            (cm.vmin - 0.0).abs() < 1e-6 && (cm.vmax - 1.0).abs() < 1e-6,
            "Autoscale must fit the colormap to the data range [0, 1]; got [{}, {}]",
            cm.vmin,
            cm.vmax
        );
    }

    // Add an iso-surface.
    assert_eq!(
        app.borrow().view.isosurfaces().len(),
        0,
        "no iso-surfaces initially"
    );
    harness
        .get_by_role_and_label(egui::accesskit::Role::Button, "+")
        .click();
    harness.run();
    assert_eq!(
        app.borrow().view.isosurfaces().len(),
        1,
        "the Add button must append an iso-surface"
    );
    // Its level defaults to the middle of the data range [0, 1].
    let level = app.borrow().view.isosurfaces()[0].level();
    assert!(
        (level - 0.5).abs() < 1e-6,
        "the new iso-surface level should default to the data-range midpoint; got {level}"
    );
}

#[test]
fn panel_edits_cut_plane_interpolation_below_min_and_orientation() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    let app = Rc::new(RefCell::new(PanelApp::new(&rs)));
    let renderer = WgpuTestRenderer::from_render_state(rs.clone());
    let app_ui = app.clone();
    let mut harness = Harness::builder()
        .with_size(egui::vec2(WIN, WIN))
        .with_pixels_per_point(1.0)
        .renderer(renderer)
        .build_ui(move |ui| app_ui.borrow_mut().ui(ui));
    harness.step();

    // silx PlaneInterpolationItem: checkable, linear by default.
    assert_eq!(
        app.borrow().view.cut_plane().interpolation(),
        rsplot::ImageInterpolation::Linear
    );
    harness.get_by_label("Linear").click();
    harness.run();
    assert_eq!(
        app.borrow().view.cut_plane().interpolation(),
        rsplot::ImageInterpolation::Nearest
    );

    // silx PlaneDisplayBelowMinItem: checkable, displayed by default.
    assert!(app.borrow().view.cut_plane().display_values_below_min());
    harness.get_by_label("Displayed").click();
    harness.run();
    assert!(!app.borrow().view.cut_plane().display_values_below_min());

    // silx PlaneOrientationItem: "Plane 0/1/2" set the normal and recentre.
    harness.get_by_label("Plane 2").click();
    harness.run();
    harness.get_by_label("Plane 0").click();
    harness.run();
    let b = app.borrow();
    let plane = b.view.cut_plane().plane();
    assert_eq!(plane.normal(), rsplot::Vec3::new(1.0, 0.0, 0.0));
    assert_eq!(plane.point(), rsplot::Vec3::new(2.5, 2.5, 2.5));
}

#[test]
fn panel_toggles_bounding_box_and_axes_indicator() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    let app = Rc::new(RefCell::new(PanelApp::new(&rs)));
    let renderer = WgpuTestRenderer::from_render_state(rs.clone());
    let app_ui = app.clone();
    let mut harness = Harness::builder()
        .with_size(egui::vec2(WIN, 1200.0))
        .with_pixels_per_point(1.0)
        .renderer(renderer)
        .build_ui(move |ui| app_ui.borrow_mut().ui(ui));
    harness.step();
    assert!(app.borrow().view.is_bounding_box_visible());
    harness.get_by_label("Bounding Box").click();
    harness.run();
    assert!(!app.borrow().view.is_bounding_box_visible());
    assert!(app.borrow().view.scene().is_orientation_indicator_visible());
    harness.get_by_label("Axes indicator").click();
    harness.run();
    assert!(!app.borrow().view.scene().is_orientation_indicator_visible());
}

/// silx `PlaneVisibleItem.leftClicked`: showing the cut plane also moves it to
/// the centre of the data (`moveToCenter`); hiding it leaves it where it is.
#[test]
fn showing_the_cut_plane_from_the_panel_moves_it_to_the_data_centre() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    let app = Rc::new(RefCell::new(PanelApp::new(&rs)));
    let renderer = WgpuTestRenderer::from_render_state(rs.clone());
    let app_ui = app.clone();
    let mut harness = Harness::builder()
        .with_size(egui::vec2(WIN, WIN))
        .with_pixels_per_point(1.0)
        .renderer(renderer)
        .build_ui(move |ui| app_ui.borrow_mut().ui(ui));
    harness.step();
    let corner = rsplot::Vec3::new(0.5, 1.0, 1.5);
    app.borrow_mut().view.cut_plane_mut().set_point(corner);

    harness.get_by_label("Visible").click();
    harness.run();
    assert_eq!(
        app.borrow().view.cut_plane().plane().point(),
        rsplot::Vec3::new(2.5, 2.5, 2.5)
    );

    app.borrow_mut().view.cut_plane_mut().set_point(corner);
    harness.get_by_label("Visible").click();
    harness.run();
    assert!(!app.borrow().view.cut_plane_visible());
    assert_eq!(app.borrow().view.cut_plane().plane().point(), corner);
}

/// silx `ProxyRow(name="Azimuth", editorHint=(-90, 90))`: the azimuth editor
/// stops at ±90 like the altitude one.
#[test]
fn light_azimuth_editor_is_limited_to_plus_minus_90() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    let app = Rc::new(RefCell::new(PanelApp::new(&rs)));
    app.borrow_mut()
        .view
        .scene_mut()
        .set_light_angles(90.0, 0.0);
    let renderer = WgpuTestRenderer::from_render_state(rs.clone());
    let app_ui = app.clone();
    let mut harness = Harness::builder()
        .with_size(egui::vec2(WIN, WIN))
        .with_pixels_per_point(1.0)
        .renderer(renderer)
        .build_ui(move |ui| app_ui.borrow_mut().ui(ui));
    harness.step();
    harness.step();

    let rect = harness
        .get_all_by_role(egui::accesskit::Role::Slider)
        .find(|n| n.accesskit_node().numeric_value() == Some(90.0))
        .expect("the azimuth slider shows 90")
        .rect();
    let start = rect.center();
    let end = egui::pos2(start.x + 80.0, start.y);
    harness.drag_at(start);
    harness.step();
    for t in [0.0f32, 0.25, 0.5, 0.75, 1.0] {
        harness.hover_at(start + (end - start) * t);
        harness.step();
    }
    harness.drop_at(end);
    harness.step();
    harness.step();
    assert_eq!(app.borrow().view.scene().light_angles().0, 90.0);
}

/// The colormap picker shows the cut plane's colormap, also after it was
/// changed from outside the panel (silx reads `Colormap.getName`).
#[test]
fn colormap_picker_follows_the_cut_plane_colormap() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    let app = Rc::new(RefCell::new(PanelApp::new(&rs)));
    let renderer = WgpuTestRenderer::from_render_state(rs.clone());
    let app_ui = app.clone();
    let mut harness = Harness::builder()
        .with_size(egui::vec2(WIN, WIN))
        .with_pixels_per_point(1.0)
        .renderer(renderer)
        .build_ui(move |ui| app_ui.borrow_mut().ui(ui));
    harness.step();
    {
        let view = &mut app.borrow_mut().view;
        let mut cm = view.cut_plane().colormap().clone();
        cm.set_name(rsplot::ColormapName::Viridis);
        view.set_cut_plane_colormap(cm);
    }
    harness.step();
    harness.step();
    let shown: Vec<String> = harness
        .get_all_by_role(egui::accesskit::Role::ComboBox)
        .filter_map(|n| n.accesskit_node().value())
        .collect();
    assert!(shown.iter().any(|s| s == "viridis"), "{shown:?}");
}

/// silx `PlaneColormapItem.listValues`: the combo offers those twelve names
/// only, including "reversed gray".
#[test]
fn colormap_combo_offers_only_silx_cut_plane_names() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    let app = Rc::new(RefCell::new(PanelApp::new(&rs)));
    let renderer = WgpuTestRenderer::from_render_state(rs.clone());
    let app_ui = app.clone();
    let mut harness = Harness::builder()
        .with_size(egui::vec2(WIN, WIN))
        .with_pixels_per_point(1.0)
        .renderer(renderer)
        .build_ui(move |ui| app_ui.borrow_mut().ui(ui));
    harness.step();
    harness
        .get_all_by_role(egui::accesskit::Role::ComboBox)
        .next()
        .unwrap()
        .click();
    harness.run();
    assert!(harness.query_by_label("jet").is_none());
    assert!(harness.query_by_label("Jet").is_none());
    for name in [
        "gray",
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
    ] {
        harness.get_by_label(name);
    }
    harness.get_by_label("reversed gray").click();
    harness.run();
    let b = app.borrow();
    let cm = b.view.cut_plane().colormap();
    assert_eq!(cm.name().as_deref(), Some("reversed gray"));
    assert_eq!((cm.vmin, cm.vmax), (5.0, 10.0), "the range is kept");
}

/// silx `NormalizationNode.__editorChanged` calls `setColormap(..., vmin=getVMin(),
/// vmax=getVMax())`: an autoscaled colormap re-resolves its range under the
/// new normalization (log ignores the zeros of the blob).
#[test]
fn normalization_change_recomputes_an_autoscaled_range() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    let app = Rc::new(RefCell::new(PanelApp::new(&rs)));
    {
        let mut a = app.borrow_mut();
        let mut cm = a.view.cut_plane().colormap().clone();
        cm.try_set_vrange(None, None).unwrap();
        a.view.set_cut_plane_colormap(cm);
        assert_eq!(a.view.cut_plane().colormap().vmin, 0.0);
    }
    let renderer = WgpuTestRenderer::from_render_state(rs.clone());
    let app_ui = app.clone();
    let mut harness = Harness::builder()
        .with_size(egui::vec2(WIN, WIN))
        .with_pixels_per_point(1.0)
        .renderer(renderer)
        .build_ui(move |ui| app_ui.borrow_mut().ui(ui));
    harness.step();
    harness
        .get_all_by_role(egui::accesskit::Role::ComboBox)
        .find(|n| n.accesskit_node().value().as_deref() == Some("linear"))
        .expect("normalization combo")
        .click();
    harness.run();
    harness.get_by_label("log").click();
    harness.run();
    let cm = app.borrow().view.cut_plane().colormap().clone();
    assert_eq!(cm.normalization, rsplot::Normalization::Log);
    assert!(
        cm.vmin > 0.0,
        "log range must skip the zeros, vmin = {}",
        cm.vmin
    );
}

/// silx `IsoSurfaceRootItem.queryRemove`: "Remove the selected iso-surface?"
/// with OK / Cancel; only OK removes.
#[test]
fn removing_an_isosurface_asks_first_and_only_ok_removes_it() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    let app = Rc::new(RefCell::new(PanelApp::new(&rs)));
    app.borrow_mut()
        .view
        .add_isosurface(0.5, egui::Color32::BLUE);
    let renderer = WgpuTestRenderer::from_render_state(rs.clone());
    let app_ui = app.clone();
    let mut harness = Harness::builder()
        .with_size(egui::vec2(WIN, WIN))
        .with_pixels_per_point(1.0)
        .renderer(renderer)
        .build_ui(move |ui| app_ui.borrow_mut().ui(ui));
    harness.step();
    let count = || app.borrow().view.isosurfaces().len();
    assert_eq!(count(), 1);

    harness.get_by_label("Remove").click();
    harness.run();
    harness.get_by_label("Remove the selected iso-surface?");
    assert_eq!(count(), 1, "asking removes nothing");

    harness.get_by_label("Cancel").click();
    harness.run();
    assert_eq!(count(), 1, "Cancel keeps the iso-surface");
    assert!(
        harness
            .query_by_label("Remove the selected iso-surface?")
            .is_none()
    );

    harness.get_by_label("Remove").click();
    harness.run();
    harness.get_by_label("OK").click();
    harness.run();
    assert_eq!(count(), 0, "OK removes it");
}

/// silx `SFViewParamTree` row names and value texts.
#[test]
fn panel_uses_the_silx_row_names_and_value_texts() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    let app = Rc::new(RefCell::new(PanelApp::new(&rs)));
    let renderer = WgpuTestRenderer::from_render_state(rs.clone());
    let app_ui = app.clone();
    let mut harness = Harness::builder()
        .with_size(egui::vec2(WIN, WIN))
        .with_pixels_per_point(1.0)
        .renderer(renderer)
        .build_ui(move |ui| app_ui.borrow_mut().ui(ui));
    harness.step();
    for name in [
        "Values<=Min",
        "Autoscale",
        "Min",
        "Max",
        "Interpolation",
        "Light Direction",
        "Azimuth",
        "Altitude",
        "Isosurfaces",
        "Cutting Plane",
    ] {
        harness.get_by_label(name);
    }
    harness.get_by_label("Displayed");
    harness.get_by_label("User");
    // The Isosurfaces row shows the count.
    harness.get_by_label("0");
    harness
        .get_by_role_and_label(egui::accesskit::Role::Button, "+")
        .click();
    harness.run();
    // The count and the Opacity legend's right end.
    assert_eq!(harness.get_all_by_label("1").count(), 2);
    harness.get_by_label("0");
    harness.get_by_label("Displayed").click();
    harness.run();
    harness.get_by_label("Hidden");
}

/// silx `ParamTreeView.keyReleaseEvent`: Delete asks to remove the selected
/// iso-surface, or says to select one.
#[test]
fn delete_key_removes_the_selected_isosurface_or_asks_to_select_one() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    let app = Rc::new(RefCell::new(PanelApp::new(&rs)));
    app.borrow_mut()
        .view
        .add_isosurface(0.5, egui::Color32::BLUE);
    let renderer = WgpuTestRenderer::from_render_state(rs.clone());
    let app_ui = app.clone();
    let mut harness = Harness::builder()
        .with_size(egui::vec2(WIN, WIN))
        .with_pixels_per_point(1.0)
        .renderer(renderer)
        .build_ui(move |ui| app_ui.borrow_mut().ui(ui));
    harness.step();
    let count = || app.borrow().view.isosurfaces().len();

    harness.key_press(egui::Key::Delete);
    harness.run();
    harness.get_by_label("Select an iso-surface to remove it");
    assert_eq!(count(), 1, "nothing selected, nothing removed");
    harness.get_by_label("OK").click();
    harness.run();
    assert!(
        harness
            .query_by_label("Select an iso-surface to remove it")
            .is_none()
    );

    harness.get_by_label("#0").click();
    harness.run();
    harness.key_press(egui::Key::Delete);
    harness.run();
    harness.get_by_label("Remove the selected iso-surface?");
    assert_eq!(count(), 1, "asking removes nothing");
    harness.get_by_label("OK").click();
    harness.run();
    assert_eq!(count(), 0, "OK removes the selected iso-surface");
}

/// silx `IsoSurfaceAddRemoveWidget`: the "-" button asks to remove the selected
/// iso-surface, like the Delete key.
#[test]
fn minus_button_asks_to_remove_the_selected_isosurface() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    let app = Rc::new(RefCell::new(PanelApp::new(&rs)));
    app.borrow_mut()
        .view
        .add_isosurface(0.5, egui::Color32::BLUE);
    let renderer = WgpuTestRenderer::from_render_state(rs.clone());
    let app_ui = app.clone();
    let mut harness = Harness::builder()
        .with_size(egui::vec2(WIN, WIN))
        .with_pixels_per_point(1.0)
        .renderer(renderer)
        .build_ui(move |ui| app_ui.borrow_mut().ui(ui));
    harness.step();
    let minus = |h: &Harness<'_>| {
        h.get_by_role_and_label(egui::accesskit::Role::Button, "-")
            .click()
    };
    minus(&harness);
    harness.run();
    harness.get_by_label("Select an iso-surface to remove it");
    harness.get_by_label("OK").click();
    harness.run();
    harness.get_by_label("#0").click();
    harness.run();
    minus(&harness);
    harness.run();
    harness.get_by_label("Remove the selected iso-surface?");
    harness.get_by_label("OK").click();
    harness.run();
    assert_eq!(app.borrow().view.isosurfaces().len(), 0);
}

/// silx `DataSetItem`: dtype, size (width first), offset, matrix and scale of
/// the data, printed as numpy prints them.
#[test]
fn panel_lists_the_data_dtype_size_offset_matrix_and_scale() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    let app = Rc::new(RefCell::new(PanelApp::new(&rs)));
    {
        let mut a = app.borrow_mut();
        a.view.set_scale(&rs, 1.0, 2.5, 3.0);
        a.view.set_translation(&rs, 0.0, 1.0, -2.0);
    }
    let renderer = WgpuTestRenderer::from_render_state(rs.clone());
    let app_ui = app.clone();
    let mut harness = Harness::builder()
        .with_size(egui::vec2(WIN, 1200.0))
        .with_pixels_per_point(1.0)
        .renderer(renderer)
        .build_ui(move |ui| app_ui.borrow_mut().ui(ui));
    harness.step();
    for text in [
        "dtype",
        "float32",
        "size",
        "[5, 5, 5]",
        "offset",
        "[ 0.  1. -2.]",
        "scale",
        "[1.  2.5 3. ]",
        "matrix",
        "[1. 0. 0.]",
        "[0. 1. 0.]",
        "[0. 0. 1.]",
    ] {
        harness.get_by_label(text);
    }
}

/// silx `PlaneOrientationItem._PLANE_ACTIONS` tooltips.
#[test]
fn plane_buttons_name_the_axis_they_are_perpendicular_to() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    let app = Rc::new(RefCell::new(PanelApp::new(&rs)));
    let renderer = WgpuTestRenderer::from_render_state(rs.clone());
    let app_ui = app.clone();
    let mut harness = Harness::builder()
        .with_size(egui::vec2(WIN, 1200.0))
        .with_pixels_per_point(1.0)
        .renderer(renderer)
        .build_ui(move |ui| app_ui.borrow_mut().ui(ui));
    harness.step();
    for (button, tip) in [
        ("Plane 0", "Set plane perpendicular to red axis"),
        ("Plane 1", "Set plane perpendicular to green axis"),
        ("Plane 2", "Set plane perpendicular to blue axis"),
    ] {
        harness.get_by_label(button).hover();
        harness.run();
        harness.get_by_label(tip);
    }
}

/// silx `IsoSurfaceLevelSlider`: 1000 ticks across the data range, applied
/// when the slider is released.
#[test]
fn the_isosurface_level_slider_spans_the_data_range() {
    use egui::accesskit::Role;
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    let app = Rc::new(RefCell::new(PanelApp::new(&rs)));
    app.borrow_mut()
        .view
        .add_isosurface(0.1, egui::Color32::BLUE);
    let renderer = WgpuTestRenderer::from_render_state(rs.clone());
    let app_ui = app.clone();
    let mut harness = Harness::builder()
        .with_size(egui::vec2(WIN, 1200.0))
        .with_pixels_per_point(1.0)
        .renderer(renderer)
        .build_ui(move |ui| app_ui.borrow_mut().ui(ui));
    harness.step();
    // The blob's data range is [0, 1]; the opacity slider comes first, the
    // level slider on its own row after it, then the light's two.
    let sliders = harness.get_all_by_role(Role::Slider).count();
    assert_eq!(sliders, 4, "opacity, level, azimuth, altitude");
    harness
        .get_all_by_role(Role::Slider)
        .nth(1)
        .unwrap()
        .click();
    harness.run();
    let level = app.borrow().view.isosurfaces()[0].level();
    assert!(
        (level - 0.5).abs() < 0.05,
        "slider centre is mid-range, got {level}"
    );
}

/// silx `ColorEditor`: the Style colours open a modal dialog that applies
/// live and restores the original colour on Cancel.
#[test]
fn style_background_dialog_restores_on_cancel() {
    use egui::accesskit::Role;
    use egui_kittest::kittest::By;
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    let app = Rc::new(RefCell::new(PanelApp::new(&rs)));
    let renderer = WgpuTestRenderer::from_render_state(rs.clone());
    let app_ui = app.clone();
    let mut harness = Harness::builder()
        .with_size(egui::vec2(WIN, WIN))
        .with_pixels_per_point(1.0)
        .renderer(renderer)
        .build_ui(move |ui| app_ui.borrow_mut().ui(ui));
    harness.step();
    let before = app.borrow().view.scene().background();
    harness
        .get_by_role_and_label(Role::ColorWell, "Select Background")
        .click();
    harness.run();
    let spins: Vec<_> = harness
        .query_all(By::new().role(Role::SpinButton))
        .collect();
    let r = &spins[spins.len() - 4];
    r.focus();
    harness.run();
    let spins: Vec<_> = harness
        .query_all(By::new().role(Role::SpinButton))
        .collect();
    spins[spins.len() - 4].type_text("77");
    harness.key_press(egui::Key::Enter);
    harness.run();
    assert_ne!(app.borrow().view.scene().background(), before);
    harness
        .get_by_role_and_label(Role::Button, "Cancel")
        .click();
    harness.run();
    assert_eq!(app.borrow().view.scene().background(), before);
}

#[test]
fn cutting_plane_rows_follow_silx_order() {
    // silx SFViewParamTree PlaneGroup: Visible, Colormap, Normalization,
    // Orientation, Interpolation, Autoscale, Min, Max, Values<=Min.
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    let app = Rc::new(RefCell::new(PanelApp::new(&rs)));
    let renderer = WgpuTestRenderer::from_render_state(rs.clone());
    let app_ui = app.clone();
    let mut harness = Harness::builder()
        .with_size(egui::vec2(WIN, WIN))
        .with_pixels_per_point(1.0)
        .renderer(renderer)
        .build_ui(move |ui| app_ui.borrow_mut().ui(ui));
    harness.step();
    harness.run();
    let y = |label: &str| harness.get_by_label(label).rect().min.y;
    let rows = [
        y("Visible"),
        harness.get_by_value("gray").rect().min.y,
        harness.get_by_value("linear").rect().min.y,
        y("Plane 0"),
        y("Interpolation"),
        y("Autoscale"),
        y("Min"),
        y("Max"),
        y("Values<=Min"),
    ];
    assert!(
        rows.windows(2).all(|w| w[0] < w[1]),
        "rows must descend in silx order; y = {rows:?}"
    );
}
