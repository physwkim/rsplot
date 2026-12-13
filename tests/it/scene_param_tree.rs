//! The property panel over the item tree (silx `ParamTreeView` on the
//! `SceneModel`): one row per node with its visibility and selection, and the
//! node's bounding-box, transform and clip-plane parameters beneath it.

use std::cell::RefCell;
use std::rc::Rc;

use egui_kittest::Harness;
use egui_kittest::kittest::{By, NodeT, Queryable};
use rsplot::egui::accesskit::Role;
use rsplot::{
    ClipPlane, CutPlane, Isosurface, ItemId, ScalarField3D, Scatter3D, SceneTree, Vec3,
    scene_param_tree,
};

fn scatter() -> Scatter3D {
    Scatter3D::new().with_data(&[0.0, 1.0], &[0.0, 1.0], &[0.0, 1.0], &[0.0, 1.0])
}

fn harness(tree: SceneTree) -> (Rc<RefCell<SceneTree>>, Harness<'static>) {
    let tree = Rc::new(RefCell::new(tree));
    let t = tree.clone();
    let h = Harness::builder()
        .with_accessibility_check(false)
        .with_size(rsplot::egui::vec2(400.0, 600.0))
        .build_ui(move |ui| {
            scene_param_tree(ui, &mut t.borrow_mut());
        });
    (tree, h)
}

fn two_items() -> (SceneTree, ItemId, ItemId) {
    let mut t = SceneTree::new();
    let a = t.add_to_root(scatter());
    let b = t.add_to_root(scatter());
    (t, a, b)
}

#[test]
fn an_untouched_panel_leaves_the_tree_alone() {
    let (t, _, _) = two_items();
    let (tree, mut h) = harness(t);
    let before = tree.borrow().revision();
    h.run();
    h.run();
    assert_eq!(tree.borrow().revision(), before);
}

#[test]
fn row_checkbox_toggles_visibility() {
    let (t, a, b) = two_items();
    let (tree, mut h) = harness(t);
    h.run();
    // Per node: visibility, then its bounding-box toggle; nodes root, a, b.
    let boxes: Vec<_> = h.query_all(By::new().role(Role::CheckBox)).collect();
    boxes[2].click();
    h.run();
    assert!(!tree.borrow().is_visible(a));
    assert!(tree.borrow().is_visible(b));
}

#[test]
fn clicking_a_label_selects_the_item() {
    let (t, a, b) = two_items();
    let (tree, mut h) = harness(t);
    h.run();
    let label = tree.borrow().label(b).unwrap().to_owned();
    h.get_by_label(&label).click();
    h.run();
    assert_eq!(tree.borrow().selection().current(), Some(b));
    assert_ne!(tree.borrow().selection().current(), Some(a));
}

#[test]
fn bounding_box_row_toggles_the_box() {
    let mut t = SceneTree::new();
    let a = t.add_to_root(scatter());
    let (tree, mut h) = harness(t);
    h.run();
    h.get_all_by_label("Bounding box").nth(1).unwrap().click();
    h.run();
    assert!(tree.borrow().is_bbox_visible(a));
}

#[test]
fn clip_plane_rows_edit_the_plane() {
    let mut t = SceneTree::new();
    let c = t.add_to_root(ClipPlane::new(
        Vec3::new(0.0, 0.0, 0.5),
        Vec3::new(0.0, 0.0, 1.0),
    ));
    let (tree, mut h) = harness(t);
    h.run();
    h.get_by_label("Outline").click();
    h.run();
    assert!(!tree.borrow().item::<ClipPlane>(c).unwrap().stroke_visible());
}

#[test]
fn clip_plane_shows_silx_plane_and_equation_rows() {
    let mut t = SceneTree::new();
    t.add_to_root(ClipPlane::new(
        Vec3::new(0.0, 0.0, 0.5),
        Vec3::new(0.0, 0.0, 1.0),
    ));
    let (_tree, mut h) = harness(t);
    h.run();
    h.get_by_label("Equation");
    let combo = h.get_by_role_and_label(Role::ComboBox, "Plane");
    assert_eq!(combo.accesskit_node().value().as_deref(), Some("Plane 2"));
    h.get_by_label("0x +0y +1z -0.5 = 0");
}

#[test]
fn choosing_a_named_plane_sets_the_normal() {
    let mut t = SceneTree::new();
    let c = t.add_to_root(ClipPlane::new(
        Vec3::new(0.0, 0.0, 0.5),
        Vec3::new(0.0, 0.0, 1.0),
    ));
    let (tree, mut h) = harness(t);
    h.run();
    h.get_by_role_and_label(Role::ComboBox, "Plane").click();
    h.run();
    h.get_by_label("Plane 0").click();
    h.run();
    let n = tree.borrow().item::<ClipPlane>(c).unwrap().plane().normal();
    assert_eq!(n, Vec3::new(1.0, 0.0, 0.0));
}

#[test]
fn a_scalar_field_shows_its_cut_plane_and_isosurfaces_as_child_nodes() {
    let mut t = SceneTree::new();
    let field = ScalarField3D::new().with_data(&[0.0, 1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0], 2, 2, 2);
    let id = t.add_to_root(field);
    let iso = t
        .add(id, Isosurface::new(3.0, rsplot::egui::Color32::RED))
        .unwrap();
    let cut = t.children(id)[0];
    assert!(t.item::<CutPlane>(cut).is_some());
    assert!(!t.is_visible(cut));
    let (tree, mut h) = harness(t);
    h.run();
    h.get_by_role_and_label(Role::ComboBox, "Plane");
    h.get_by_label("Equation");
    h.get_by_label("Show <=Min");
    h.get_by_label("Isosurface");
    let tree = tree.borrow();
    assert_eq!(tree.parent(iso), Some(id));
    assert!(tree.is_visible(iso), "an iso-surface is shown by default");
}

/// silx `IsosurfaceRow` writes only the edited property: `setColor` leaves the
/// level (and an auto-level function) alone.
#[test]
fn editing_an_isosurface_colour_keeps_its_auto_level() {
    use rsplot::egui::Key;
    let mut t = SceneTree::new();
    let field = ScalarField3D::new().with_data(&[0.0, 1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0], 2, 2, 2);
    let id = t.add_to_root(field);
    let iso = Isosurface::new_auto(|d| d[0], rsplot::egui::Color32::RED);
    let iso = t.add(id, iso).unwrap();
    let (tree, mut h) = harness(t);
    h.run();
    h.get_by_role(Role::ColorWell).click();
    h.run();
    let spins: Vec<_> = h.query_all(By::new().role(Role::SpinButton)).collect();
    let red = &spins[spins.len() - 3];
    red.focus();
    h.run();
    h.key_press(Key::ArrowDown);
    h.run();
    let tree = tree.borrow();
    let iso = tree.item::<Isosurface>(iso).unwrap();
    assert_eq!(iso.color().r(), 254, "the colour edit did not land");
    assert!(iso.is_auto_level(), "a colour edit dropped the auto-level");
}

/// silx writes each clip-plane row on its own: editing Outline must leave the
/// point and normal exactly as they were (no renormalising rewrite).
#[test]
fn clip_plane_outline_edit_leaves_point_and_normal_bit_exact() {
    for normal in [
        Vec3::new(1.0, 2.0, 2.0),
        Vec3::new(1.0, 1.0, 1.0),
        Vec3::new(0.3, -0.7, 0.9),
        Vec3::new(5.0, 3.0, 1.0),
        Vec3::new(2.0, 7.0, -4.0),
    ] {
        let mut t = SceneTree::new();
        let c = t.add_to_root(ClipPlane::new(Vec3::new(0.1, 0.2, 0.3), normal));
        let (tree, mut h) = harness(t);
        h.run();
        let before = tree.borrow().item::<ClipPlane>(c).unwrap().plane().normal();
        h.get_by_label("Outline").click();
        h.run();
        let after = tree.borrow().item::<ClipPlane>(c).unwrap().plane().normal();
        assert_eq!(
            before.to_array().map(f32::to_bits),
            after.to_array().map(f32::to_bits)
        );
    }
}

/// silx `nodeFromItem` adds the bounding-box and transform rows only for a
/// `DataItem3D`; a clip plane is a plain `Item3D` and gets neither.
#[test]
fn bbox_and_transform_rows_only_on_data_items() {
    let mut t = SceneTree::new();
    t.add_to_root(ClipPlane::new(
        Vec3::new(0.0, 0.0, 0.5),
        Vec3::new(0.0, 0.0, 1.0),
    ));
    let (_tree, mut h) = harness(t);
    h.run();
    // Only the scene root's own rows remain.
    assert_eq!(h.query_all_by_label("Bounding box").count(), 1);
    assert_eq!(h.query_all_by_label("Transform").count(), 1);

    let (t, _, _) = two_items();
    let (_tree, mut h) = harness(t);
    h.run();
    assert_eq!(h.query_all_by_label("Bounding box").count(), 3);
    assert_eq!(h.query_all_by_label("Transform").count(), 3);
}

fn field_with_isosurface() -> (SceneTree, ItemId, ItemId) {
    let mut t = SceneTree::new();
    let field = ScalarField3D::new().with_data(&[0.0, 1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0], 2, 2, 2);
    let id = t.add_to_root(field);
    let iso = t
        .add(
            id,
            Isosurface::new(3.0, rsplot::egui::Color32::from_rgb(10, 20, 30)),
        )
        .unwrap();
    (t, id, iso)
}

/// silx `RemoveIsosurfaceRow`: a "Delete" button removes the iso-surface.
#[test]
fn isosurface_delete_button_removes_the_item() {
    let (t, _, iso) = field_with_isosurface();
    let (tree, mut h) = harness(t);
    h.run();
    h.get_by_label("Delete").click();
    h.run();
    assert!(tree.borrow().item::<Isosurface>(iso).is_none());
}

/// silx `IsosurfaceRow` "Opacity" row (0-255) writes the colour's alpha only.
#[test]
fn isosurface_opacity_row_sets_the_alpha_and_keeps_the_rgb() {
    use rsplot::egui::Key;
    let (t, _, iso) = field_with_isosurface();
    let (tree, mut h) = harness(t);
    h.run();
    let slider = h.get_by_role_and_label(Role::Slider, "Opacity");
    slider.focus();
    h.run();
    h.key_press(Key::ArrowLeft);
    h.run();
    let tree = tree.borrow();
    let c = tree.item::<Isosurface>(iso).unwrap().color();
    assert_eq!(c.to_srgba_unmultiplied(), [10, 20, 30, 254]);
}

/// silx `IsoSurfaceAddRemoveWidget.__addClicked`: "+" adds an iso-surface at
/// the mean of the data range, coloured `#0000FF`.
#[test]
fn scalar_field_add_isosurface_button_adds_one_at_the_data_mean() {
    let mut t = SceneTree::new();
    let field = ScalarField3D::new().with_data(&[0.0, 1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0], 2, 2, 2);
    let id = t.add_to_root(field);
    let (tree, mut h) = harness(t);
    h.run();
    h.get_by_role_and_label(Role::Button, "+").click();
    h.run();
    h.run();
    let tree = tree.borrow();
    let isos: Vec<_> = tree
        .children(id)
        .into_iter()
        .filter_map(|c| tree.item::<Isosurface>(c))
        .collect();
    assert_eq!(isos.len(), 1);
    assert_eq!(isos[0].level(), 3.5);
    assert_eq!(isos[0].color(), rsplot::egui::Color32::from_rgb(0, 0, 255));
}

fn scatter2d() -> rsplot::Scatter2D {
    rsplot::Scatter2D::new().with_data(&[0.0, 1.0, 0.0], &[0.0, 0.0, 1.0], &[0.0, 1.0, 2.0])
}

/// silx `initScatter2DNode`: a "Mode" combo picks the visualization.
#[test]
fn scatter2d_mode_combo_sets_the_visualization() {
    let mut t = SceneTree::new();
    let id = t.add_to_root(scatter2d());
    let (tree, mut h) = harness(t);
    h.run();
    h.get_by_role_and_label(Role::ComboBox, "Mode").click();
    h.run();
    h.get_by_label("Lines").click();
    h.run();
    assert_eq!(
        tree.borrow()
            .item::<rsplot::Scatter2D>(id)
            .unwrap()
            .visualization(),
        rsplot::Scatter2DVisualization::Lines
    );
}

/// silx `HeightMapRow`: a "Height map" checkbox.
#[test]
fn scatter2d_height_map_checkbox_toggles_the_height_map() {
    let mut t = SceneTree::new();
    let id = t.add_to_root(scatter2d());
    let (tree, mut h) = harness(t);
    h.run();
    h.get_by_label("Height map").click();
    h.run();
    assert!(
        tree.borrow()
            .item::<rsplot::Scatter2D>(id)
            .unwrap()
            .is_height_map()
    );
}

/// silx `isPropertyEnabled`: the Line width row is live only in lines mode, the
/// Symbol size row only in points mode.
#[test]
fn scatter2d_rows_are_enabled_by_the_visualization_mode() {
    use rsplot::egui::Key;
    let mut t = SceneTree::new();
    let id = t.add_to_root(scatter2d());
    let (tree, mut h) = harness(t);
    h.run();
    // Points mode: Line width disabled, so a key press leaves it unchanged.
    let w0 = tree
        .borrow()
        .item::<rsplot::Scatter2D>(id)
        .unwrap()
        .line_width();
    let slider = h.get_by_role_and_label(Role::Slider, "Line width");
    slider.focus();
    h.run();
    h.key_press(Key::ArrowRight);
    h.run();
    assert_eq!(
        tree.borrow()
            .item::<rsplot::Scatter2D>(id)
            .unwrap()
            .line_width(),
        w0
    );
    tree.borrow_mut()
        .item_mut::<rsplot::Scatter2D>(id)
        .unwrap()
        .set_visualization(rsplot::Scatter2DVisualization::Lines);
    h.run();
    let slider = h.get_by_role_and_label(Role::Slider, "Line width");
    slider.focus();
    h.run();
    h.key_press(Key::ArrowRight);
    h.run();
    assert_eq!(
        tree.borrow()
            .item::<rsplot::Scatter2D>(id)
            .unwrap()
            .line_width(),
        w0 + 1.0
    );
}

/// silx `InterpolationRow`: image and cut-plane nodes get an "Interpolation"
/// combo.
#[test]
fn image_node_interpolation_combo_sets_the_mode() {
    use rsplot::ImageInterpolation;
    let mut t = SceneTree::new();
    let id = t.add_to_root(rsplot::ImageData3D::new());
    let cut = t.add_to_root(CutPlane::new());
    let (tree, mut h) = harness(t);
    h.run();
    let combos = h.get_all_by_role_and_label(Role::ComboBox, "Interpolation");
    assert_eq!(combos.count(), 2);
    h.get_all_by_role_and_label(Role::ComboBox, "Interpolation")
        .next()
        .unwrap()
        .click();
    h.run();
    h.get_by_label("Linear").click();
    h.run();
    assert_eq!(
        tree.borrow()
            .item::<rsplot::ImageData3D>(id)
            .unwrap()
            .interpolation(),
        ImageInterpolation::Linear
    );
    assert_eq!(
        tree.borrow().item::<CutPlane>(cut).unwrap().interpolation(),
        ImageInterpolation::Nearest
    );
}

/// silx `DataItem3DTransformRow`: Translation, Rotation { Angle, Axis,
/// Center { X axis, Y axis, Z axis } }, Scale and Matrix.
#[test]
fn transform_rows_nest_angle_axis_and_center_under_rotation() {
    let mut t = SceneTree::new();
    t.add_to_root(scatter());
    let (_tree, mut h) = harness(t);
    h.run();
    h.get_all_by_label("Transform").nth(1).unwrap().click();
    h.run();
    h.get_by_label("Translation");
    h.get_by_label("Rotation");
    for hidden in ["Angle", "Axis", "Center", "X axis"] {
        assert!(
            h.query_by_label(hidden).is_none(),
            "{hidden} is inside the closed Rotation group"
        );
    }
    h.get_by_label("Rotation").click();
    h.run();
    h.get_by_label("Angle");
    h.get_by_label("Axis");
    h.get_by_label("Center");
    h.get_by_label("Scale");
}

/// silx `ColormapRow`: Name, Normalization, Gamma, Autoscale Mode and the
/// Min./Max. bounds (checked = set by hand) under a colormapped item.
#[test]
fn a_colormapped_item_shows_silx_colormap_rows() {
    use rsplot::{AutoscaleMode, Normalization};
    let mut t = SceneTree::new();
    let id = t.add_to_root(scatter());
    let (tree, mut h) = harness(t);
    h.run();
    h.get_by_label("Colormap").click();
    h.run();
    for row in [
        "Name",
        "Normalization",
        "Gamma",
        "Autoscale Mode",
        "Min.",
        "Max.",
    ] {
        h.get_by_label(row);
    }
    let norm = |tree: &Rc<RefCell<SceneTree>>| {
        tree.borrow()
            .item::<Scatter3D>(id)
            .unwrap()
            .colormap()
            .normalization
    };
    assert_eq!(norm(&tree), Normalization::Linear);
    h.get_by_role_and_label(Role::ComboBox, "Normalization")
        .click();
    h.run();
    h.get_by_label("Sqrt").click();
    h.run();
    assert_eq!(norm(&tree), Normalization::Sqrt);

    h.get_by_role_and_label(Role::ComboBox, "Autoscale Mode")
        .click();
    h.run();
    h.get_by_label("Percentile").click();
    h.run();
    assert_eq!(
        tree.borrow()
            .item::<Scatter3D>(id)
            .unwrap()
            .colormap()
            .autoscale_mode(),
        AutoscaleMode::Percentile
    );

    h.get_by_role_and_label(Role::ComboBox, "Name").click();
    h.run();
    h.get_by_label("Reversed Gray").click();
    h.run();
    assert_eq!(
        tree.borrow()
            .item::<Scatter3D>(id)
            .unwrap()
            .colormap()
            .name()
            .as_deref(),
        Some("reversed gray")
    );

    // Unchecking "Min." returns that bound to autoscale.
    let pinned = |tree: &Rc<RefCell<SceneTree>>| {
        !tree
            .borrow()
            .item::<Scatter3D>(id)
            .unwrap()
            .colormap()
            .vmin_auto
    };
    let before = pinned(&tree);
    h.get_by_role_and_label(Role::CheckBox, "Min.").click();
    h.run();
    assert_ne!(pinned(&tree), before);
}

/// silx `initScatter2DNode`: the marker rows are named "Marker" and "Marker size".
#[test]
fn scatter2d_marker_rows_use_silx_names() {
    let mut t = SceneTree::new();
    t.add_to_root(scatter2d());
    let (_tree, mut h) = harness(t);
    h.run();
    assert!(
        h.query_by_role_and_label(Role::ComboBox, "Marker")
            .is_some()
    );
    assert!(
        h.query_by_role_and_label(Role::Slider, "Marker size")
            .is_some()
    );
    assert!(h.query_by_label("Symbol size").is_none());
}

/// silx `initVolumeCutPlaneNode`: a "Plane" combo picks the axis-aligned plane,
/// "Show <=Min" toggles the values at or below the colormap minimum, and a
/// complex field's plane has its own "Mode" combo.
#[test]
fn cut_plane_rows_are_plane_show_min_and_mode() {
    let mut t = SceneTree::new();
    let re = [0.0f32, 1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0];
    let field = t.add_to_root(rsplot::ComplexField3D::new().with_data(&re, &re, 2, 2, 2));
    let cut = t.children(field)[0];
    let (tree, mut h) = harness(t);
    h.run();
    h.get_by_role_and_label(Role::ComboBox, "Plane").click();
    h.run();
    h.get_by_label("Plane 1").click();
    h.run();
    assert_eq!(
        tree.borrow()
            .item::<rsplot::ComplexCutPlane>(cut)
            .unwrap()
            .cut_plane()
            .plane()
            .normal(),
        Vec3::new(0.0, 1.0, 0.0)
    );
    h.get_by_label("Show <=Min").click();
    h.run();
    assert!(
        !tree
            .borrow()
            .item::<rsplot::ComplexCutPlane>(cut)
            .unwrap()
            .cut_plane()
            .display_values_below_min()
    );
    h.get_all_by_role_and_label(Role::ComboBox, "Mode")
        .next()
        .unwrap();
}

/// silx `VolumeIsoSurfacesRow`: a complex field has a "Complex Mode" row whose
/// change drops the iso-surfaces, and a "+" button adding an iso-surface.
#[test]
fn a_complex_field_has_a_complex_mode_row_and_an_add_button() {
    let mut t = SceneTree::new();
    let re = [0.0f32, 1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0];
    let field = t.add_to_root(rsplot::ComplexField3D::new().with_data(&re, &re, 2, 2, 2));
    let (tree, mut h) = harness(t);
    h.run();
    h.get_by_role_and_label(Role::Button, "+").click();
    h.run();
    let isos = |t: &SceneTree| {
        t.children(field)
            .into_iter()
            .filter(|c| t.item::<Isosurface>(*c).is_some())
            .count()
    };
    assert_eq!(isos(&tree.borrow()), 1);
    h.get_by_role_and_label(Role::ComboBox, "Complex Mode")
        .click();
    h.run();
    h.get_by_label("Phase").click();
    h.run();
    let tree = tree.borrow();
    assert_eq!(
        tree.item::<rsplot::ComplexField3D>(field)
            .unwrap()
            .complex_mode(),
        rsplot::ComplexMode::Phase
    );
    assert_eq!(isos(&tree), 0, "a mode change drops the iso-surfaces");
}

/// silx `IsosurfaceRow`: the rows are labelled "Level", "Color" and "Opacity".
#[test]
fn an_isosurface_labels_its_level_and_color_rows() {
    let mut t = SceneTree::new();
    let field = t.add_to_root(ScalarField3D::new().with_data(
        &[0.0, 1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0],
        2,
        2,
        2,
    ));
    t.add(field, Isosurface::new(3.0, rsplot::egui::Color32::RED))
        .unwrap();
    let (_tree, mut h) = harness(t);
    h.run();
    h.get_by_role_and_label(Role::Slider, "Level");
    h.get_by_label("Color");
    h.get_by_role_and_label(Role::Slider, "Opacity");
}

/// silx `IsosurfaceRow` "Level": a 0..1000 slider over the volume's data
/// range, the level written when the value is committed.
#[test]
fn isosurface_level_is_a_slider_over_the_data_range() {
    use rsplot::egui::Key;
    let (t, _field, iso) = field_with_isosurface();
    let (tree, mut h) = harness(t);
    h.run();
    h.get_by_role_and_label(Role::Slider, "Level").focus();
    h.run();
    h.key_press(Key::ArrowRight);
    h.run();
    // 3.0 of [0, 7] is slider value 428 (int truncation), +1 -> 429.
    let level = tree.borrow().item::<Isosurface>(iso).unwrap().level();
    assert!((level - 7.0 * 429.0 / 1000.0).abs() < 1e-5, "{level}");
}

/// silx `ComplexIsosurfaceRow`: Level, "Color Complex Mode", the colormap rows
/// in place of Color, Opacity and Delete.
#[test]
fn a_complex_isosurface_has_color_mode_and_colormap_rows() {
    use rsplot::{Colormap, ComplexIsosurface, ComplexMode};
    let mut t = SceneTree::new();
    let re = [0.0f32, 1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0];
    let field = t.add_to_root(rsplot::ComplexField3D::new().with_data(&re, &re, 2, 2, 2));
    let cm = Colormap::from_name("viridis", 0.0, 1.0).unwrap();
    let iso = t
        .add(
            field,
            ComplexIsosurface::new(3.0, ComplexMode::Absolute, cm, rsplot::egui::Color32::BLUE),
        )
        .unwrap();
    let (tree, mut h) = harness(t);
    h.run();
    h.get_by_role_and_label(Role::Slider, "Level");
    assert!(h.query_by_label("Color").is_none());
    // The field's own cut plane and the iso-surface each have colormap rows.
    assert_eq!(h.get_all_by_label("Colormap").count(), 2);
    h.get_by_role_and_label(Role::Slider, "Opacity");
    h.get_by_role_and_label(Role::ComboBox, "Color Complex Mode")
        .click();
    h.run();
    h.get_by_label("Phase").click();
    h.run();
    assert_eq!(
        tree.borrow()
            .item::<ComplexIsosurface>(iso)
            .unwrap()
            .color_mode(),
        ComplexMode::Phase
    );
    h.get_by_label("Delete").click();
    h.run();
    assert!(tree.borrow().item::<ComplexIsosurface>(iso).is_none());
}

/// silx `InterpolationRow` offers "Nearest" and "Linear" (Title-case).
#[test]
fn interpolation_combo_offers_title_case_nearest() {
    use rsplot::ImageInterpolation;
    let mut t = SceneTree::new();
    let id = t.add_to_root(rsplot::ImageData3D::new());
    t.item_mut::<rsplot::ImageData3D>(id)
        .unwrap()
        .set_interpolation(ImageInterpolation::Linear);
    let (tree, mut h) = harness(t);
    h.run();
    h.get_by_role_and_label(Role::ComboBox, "Interpolation")
        .click();
    h.run();
    h.get_by_label("Nearest").click();
    h.run();
    assert_eq!(
        tree.borrow()
            .item::<rsplot::ImageData3D>(id)
            .unwrap()
            .interpolation(),
        ImageInterpolation::Nearest
    );
}

/// silx `SymbolMixIn` rows on a Scatter3D: "Marker" and "Marker size".
#[test]
fn scatter3d_has_marker_and_marker_size_rows() {
    use rsplot::egui::Key;
    let mut t = SceneTree::new();
    let id = t.add_to_root(scatter());
    let (tree, mut h) = harness(t);
    h.run();
    h.get_by_role_and_label(Role::ComboBox, "Marker").click();
    h.run();
    h.get_by_label("Square").click();
    h.run();
    assert_eq!(
        tree.borrow().item::<Scatter3D>(id).unwrap().marker(),
        rsplot::PointMarker::Square
    );
    let before = tree.borrow().item::<Scatter3D>(id).unwrap().size();
    h.get_by_role_and_label(Role::Slider, "Marker size").focus();
    h.run();
    h.key_press(Key::ArrowRight);
    h.run();
    assert_eq!(
        tree.borrow().item::<Scatter3D>(id).unwrap().size(),
        before + 1.0
    );
}

/// silx `MatrixProxyRow.data`: a matrix row reads `x; y; z` in `%g`, and a
/// click opens the `x:`/`y:`/`z:` editor.
#[test]
fn matrix_rows_read_as_semicolon_separated_g_text() {
    let mut t = SceneTree::new();
    let id = t.add_to_root(scatter());
    t.item_mut::<Scatter3D>(id)
        .unwrap()
        .transform_mut()
        .set_matrix(Some([[1.0, 0.5, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1e-5]]));
    let (_tree, mut h) = harness(t);
    h.run();
    h.get_all_by_label("Transform").nth(1).unwrap().click();
    h.run();
    h.get_by_label("Matrix").click();
    h.run();
    h.get_by_label("1; 0.5; 0");
    h.get_by_label("0; 0; 1e-05");
    // Editors open on demand: none until the row's cell is pressed.
    assert_eq!(h.query_all_by_label("x:").count(), 0);
    h.get_by_label("0; 1; 0").click();
    h.run();
    assert_eq!(h.get_all_by_label("x:").count(), 1);
}

/// silx `ParamTreeView` `IntSliderEditor`: tracking is off, so the Opacity
/// value is applied when the slider is released, not while it is dragged.
#[test]
fn opacity_slider_applies_on_release_not_while_dragging() {
    use rsplot::egui::{Event, Modifiers, PointerButton};
    let (t, _field, iso) = field_with_isosurface();
    let (tree, mut h) = harness(t);
    h.run();
    let alpha =
        |tree: &Rc<RefCell<SceneTree>>| tree.borrow().item::<Isosurface>(iso).unwrap().color().a();
    assert_eq!(alpha(&tree), 255);
    let rect = h.get_by_role_and_label(Role::Slider, "Opacity").rect();
    let y = rect.center().y;
    let start = rsplot::egui::pos2(rect.left() + rect.width() * 0.9, y);
    let end = rsplot::egui::pos2(rect.left() + rect.width() * 0.2, y);
    h.event(Event::PointerMoved(start));
    h.run();
    h.event(Event::PointerButton {
        pos: start,
        button: PointerButton::Primary,
        pressed: true,
        modifiers: Modifiers::NONE,
    });
    h.run();
    h.event(Event::PointerMoved(end));
    h.run();
    assert_eq!(alpha(&tree), 255, "a drag in progress writes nothing");
    h.event(Event::PointerButton {
        pos: end,
        button: PointerButton::Primary,
        pressed: false,
        modifiers: Modifiers::NONE,
    });
    h.run();
    assert!(alpha(&tree) < 255, "release commits the dragged value");
}

/// silx `ColorEditor` is a modal `QColorDialog`: the colour applies while the
/// dialog is open, OK keeps it and Cancel restores the colour it opened with.
#[test]
fn colour_dialog_applies_live_ok_keeps_cancel_restores() {
    use rsplot::egui::Key;
    for ok in [true, false] {
        let (t, _field, iso) = field_with_isosurface();
        let (tree, mut h) = harness(t);
        h.run();
        let red = |tree: &Rc<RefCell<SceneTree>>| {
            tree.borrow().item::<Isosurface>(iso).unwrap().color().r()
        };
        let before = red(&tree);
        h.get_by_role(Role::ColorWell).click();
        h.run();
        let spins: Vec<_> = h.query_all(By::new().role(Role::SpinButton)).collect();
        spins[spins.len() - 3].focus();
        h.run();
        let spins: Vec<_> = h.query_all(By::new().role(Role::SpinButton)).collect();
        spins[spins.len() - 3].type_text("9");
        h.run();
        h.key_press(Key::Enter);
        h.run();
        assert_eq!(red(&tree), before - 1, "the dialog did not apply live");
        h.get_by_role_and_label(Role::Button, if ok { "OK" } else { "Cancel" })
            .click();
        h.run();
        assert_eq!(red(&tree), if ok { before - 1 } else { before });
        assert!(h.query_by_role_and_label(Role::Button, "OK").is_none());
    }
}

/// silx `initVolumeNode`: the cut plane first, then a static "Isosurfaces" row
/// that holds the iso-surfaces followed by the "+" button.
#[test]
fn a_volume_lists_its_cut_plane_then_an_isosurfaces_group_ending_in_plus() {
    let mut t = SceneTree::new();
    let field = ScalarField3D::new().with_data(&[0.0, 1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0], 2, 2, 2);
    let id = t.add_to_root(field);
    let cut = t.children(id)[0];
    let iso = t.add(id, Isosurface::new(3.0, rsplot::egui::Color32::BLUE));
    assert!(iso.is_some());
    t.sync_children();
    let cut_label = t.label(cut).unwrap().to_owned();
    let iso_label = t.label(t.children(id)[1]).unwrap().to_owned();
    let (_tree, mut h) = harness(t);
    h.run();
    let y = |n: egui_kittest::Node<'_>| n.rect().min.y;
    let cut_y = y(h.get_by_label(&cut_label));
    let group_y = y(h.get_by_label("Isosurfaces"));
    let iso_y = y(h.get_by_label(&iso_label));
    let plus_y = y(h.get_by_role_and_label(Role::Button, "+"));
    assert!(cut_y < group_y, "cut plane before the Isosurfaces row");
    assert!(group_y < iso_y, "iso-surface inside the Isosurfaces row");
    assert!(iso_y < plus_y, "+ after the iso-surfaces");
}

/// silx `initScatter2DNode`: Mode, Height map, Colormap, then the symbol rows.
#[test]
fn a_scatter2d_lists_its_colormap_between_height_map_and_marker() {
    let mut t = SceneTree::new();
    t.add_to_root(scatter2d());
    let (_tree, mut h) = harness(t);
    h.run();
    let y = |n: egui_kittest::Node<'_>| n.rect().min.y;
    let height = y(h.get_by_label("Height map"));
    let cmap = y(h.get_by_label("Colormap"));
    let marker = y(h.get_by_label("Marker"));
    assert!(height < cmap, "Colormap after Height map");
    assert!(cmap < marker, "Colormap before Marker");
}
