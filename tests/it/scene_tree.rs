//! The item tree (silx `items/core.py` model): order, visibility, group
//! transforms, labels, removal.

use rsplot::SceneTree;
use rsplot::render::gpu_scene3d::Scene3dGeometry;
use rsplot::render::scene3d_items::Scatter3D;

fn scatter(dx: f32) -> Scatter3D {
    let x = [0.0 + dx, 1.0 + dx];
    let y = [0.0, 1.0];
    let z = [0.0, 1.0];
    Scatter3D::new().with_data(&x, &y, &z, &[0.0, 1.0])
}

fn digest(g: &Scene3dGeometry) -> String {
    format!("{g:?}")
}

#[test]
fn geometry_is_ordered_concatenation_of_item_append() {
    let mut t = SceneTree::new();
    t.add_to_root(scatter(0.0));
    t.add_to_root(scatter(5.0));
    let mut expect = Scene3dGeometry::new();
    scatter(0.0).append_to(&mut expect);
    scatter(5.0).append_to(&mut expect);
    assert_eq!(digest(&t.geometry()), digest(&expect));
}

#[test]
fn hidden_node_and_hidden_group_are_skipped() {
    let mut t = SceneTree::new();
    let a = t.add_to_root(scatter(0.0));
    let g = t.add_group(t.root()).unwrap();
    t.add(g, scatter(5.0)).unwrap();
    let one = |dx: f32| {
        let mut g = Scene3dGeometry::new();
        scatter(dx).append_to(&mut g);
        digest(&g)
    };
    let both = {
        let mut g = Scene3dGeometry::new();
        scatter(0.0).append_to(&mut g);
        scatter(5.0).append_to(&mut g);
        digest(&g)
    };
    assert_eq!(digest(&t.geometry()), both);
    t.set_visible(a, false);
    assert_eq!(digest(&t.geometry()), one(5.0));
    t.set_visible(g, false);
    assert!(t.geometry().is_empty());
}

#[test]
fn group_transform_equals_item_transform() {
    let mut t = SceneTree::new();
    let g = t.add_group(t.root()).unwrap();
    t.add(g, scatter(0.0)).unwrap();
    t.transform_mut(g).unwrap().set_translation(1.0, 2.0, 3.0);
    let mut moved = scatter(0.0);
    moved.transform_mut().set_translation(1.0, 2.0, 3.0);
    let mut expect = Scene3dGeometry::new();
    moved.append_to(&mut expect);
    assert_eq!(digest(&t.geometry()), digest(&expect));
    assert_eq!(
        t.bounds(g),
        moved.bounds(),
        "group bounds follow the group transform"
    );
}

#[test]
fn labels_follow_silx_default_and_removal_drops_subtree() {
    let mut t = SceneTree::new();
    let a = t.add_to_root(scatter(0.0));
    let b = t.add_to_root(scatter(1.0));
    assert_eq!(t.label(a), Some("Scatter3D"));
    assert_eq!(t.label(b), Some("Scatter3D 1"));
    let g = t.add_group(t.root()).unwrap();
    let c = t.add(g, scatter(2.0)).unwrap();
    assert_eq!(t.visit(t.root(), false), vec![a, b, g, c]);
    let r0 = t.revision();
    assert!(t.remove(g));
    assert!(t.revision() > r0);
    assert!(!t.contains(c));
    assert!(!t.remove(t.root()));
    assert_eq!(t.visit(t.root(), false), vec![a, b]);
}

#[test]
fn widget_content_follows_tree() {
    use egui_kittest::wgpu::{create_render_state, default_wgpu_setup};
    use rsplot::SceneWidget;
    use rsplot::egui_wgpu::RendererOptions;
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    let mut w = SceneWidget::new(&rs, 900);
    let a = w.add_item(scatter(0.0));
    assert!(!w.content().is_empty(), "content syncs itself");
    let mut expect = Scene3dGeometry::new();
    scatter(0.0).append_to(&mut expect);
    assert_eq!(digest(w.content()), digest(&expect));
    w.tree_mut().set_visible(a, false);
    assert!(w.content().is_empty());
}

fn lines_of(g: &Scene3dGeometry) -> String {
    digest(g)
}

#[test]
fn bbox_toggle_draws_the_item_box_in_its_frame() {
    use rsplot::egui::Color32;
    let mut t = SceneTree::new();
    let a = t.add_to_root(scatter(0.0));
    let plain = lines_of(&t.geometry());
    t.set_bbox_visible(a, true);
    let mut moved = scatter(0.0);
    moved.transform_mut().set_translation(1.0, 0.0, 0.0);
    t.transform_mut(a).unwrap().set_translation(1.0, 0.0, 0.0);
    let mut expect = Scene3dGeometry::new();
    moved.append_to(&mut expect);
    expect.add_wire_box(
        (
            rsplot::Vec3::new(1.0, 0.0, 0.0),
            rsplot::Vec3::new(2.0, 1.0, 1.0),
        ),
        Color32::WHITE,
    );
    assert_ne!(plain, lines_of(&t.geometry()));
    assert_eq!(lines_of(&t.geometry()), lines_of(&expect));
}

#[test]
fn selection_highlights_box_and_reverts_when_cleared() {
    use rsplot::egui::Color32;
    let mut t = SceneTree::new();
    let a = t.add_to_root(scatter(0.0));
    let before = lines_of(&t.geometry());
    assert!(t.set_current_item(Some(a)));
    assert_eq!(t.selection().current(), Some(a));
    assert_eq!(t.highlight_color(), Color32::from_rgb(179, 179, 0));
    let mut expect = Scene3dGeometry::new();
    scatter(0.0).append_to(&mut expect);
    expect.add_wire_box(
        (
            rsplot::Vec3::new(0.0, 0.0, 0.0),
            rsplot::Vec3::new(1.0, 1.0, 1.0),
        ),
        t.highlight_color(),
    );
    assert_eq!(lines_of(&t.geometry()), lines_of(&expect));
    // A box the user turned on stays after the selection moves away.
    t.set_bbox_visible(a, true);
    t.set_current_item(None);
    assert_ne!(lines_of(&t.geometry()), before);
    t.set_bbox_visible(a, false);
    assert_eq!(lines_of(&t.geometry()), before);
    // Removing the current item clears the selection; foreign ids are refused.
    t.set_current_item(Some(a));
    t.remove(a);
    assert_eq!(t.selection().current(), None);
    assert!(!t.set_current_item(Some(a)));
}

fn close(a: rsplot::Vec3, b: [f32; 3]) -> bool {
    (a.x - b[0]).abs() < 1e-5 && (a.y - b[1]).abs() < 1e-5 && (a.z - b[2]).abs() < 1e-5
}

#[test]
fn a_quarter_turn_maps_the_bounding_box_onto_the_rotated_axes() {
    let mut t = SceneTree::new();
    let a = t.add_to_root(scatter(0.0)); // box (0,0,0)-(1,1,1)
    t.transform_mut(a)
        .unwrap()
        .set_rotation(90.0, rsplot::Vec3::new(0.0, 0.0, 1.0));
    let (lo, hi) = t.bounds(a).unwrap();
    // (x, y) -> (-y, x)
    assert!(close(lo, [-1.0, 0.0, 0.0]), "{lo:?}");
    assert!(close(hi, [0.0, 1.0, 1.0]), "{hi:?}");
}

#[test]
fn an_eighth_turn_grows_the_bounding_box_to_enclose_the_rotated_one() {
    let mut t = SceneTree::new();
    let a = t.add_to_root(scatter(0.0));
    t.transform_mut(a)
        .unwrap()
        .set_rotation(45.0, rsplot::Vec3::new(0.0, 0.0, 1.0));
    let (lo, hi) = t.bounds(a).unwrap();
    let h = std::f32::consts::FRAC_1_SQRT_2;
    assert!(close(lo, [-h, 0.0, 0.0]), "{lo:?}");
    assert!(close(hi, [h, 2.0 * h, 1.0]), "{hi:?}");
}

#[test]
fn a_rotated_group_bounds_its_translated_child_through_both_transforms() {
    let mut t = SceneTree::new();
    let g = t.add_group(t.root()).unwrap();
    let c = t.add(g, scatter(0.0)).unwrap();
    t.transform_mut(c).unwrap().set_translation(2.0, 0.0, 0.0);
    t.transform_mut(g)
        .unwrap()
        .set_rotation(90.0, rsplot::Vec3::new(0.0, 0.0, 1.0));
    // child box (2,0,0)-(3,1,1) turned a quarter about z: (-1,2,0)-(0,3,1)
    let (lo, hi) = t.bounds(g).unwrap();
    assert!(close(lo, [-1.0, 2.0, 0.0]), "{lo:?}");
    assert!(close(hi, [0.0, 3.0, 1.0]), "{hi:?}");
}

#[test]
fn the_drawn_item_box_of_a_rotated_item_is_the_rotated_box() {
    let mut t = SceneTree::new();
    let a = t.add_to_root(scatter(0.0));
    t.set_bbox_visible(a, true);
    t.transform_mut(a)
        .unwrap()
        .set_rotation(45.0, rsplot::Vec3::new(0.0, 0.0, 1.0));
    // The box edges are rotated with the item: the far corner (1,1) lands on
    // the y axis at sqrt(2), beyond what an axis-aligned box of the original
    // size reaches.
    let h = t.geometry().bounds().unwrap().1;
    assert!(
        (h.y - 2.0 * std::f32::consts::FRAC_1_SQRT_2).abs() < 1e-5,
        "{h:?}"
    );
}

fn max_of(data: &[f32]) -> f32 {
    data.iter().copied().fold(f32::MIN, f32::max)
}

#[test]
fn an_isosurface_follows_an_auto_level_function_set_after_it_joined() {
    use rsplot::egui::Color32;
    use rsplot::{Isosurface, ScalarField3D};
    let mut t = SceneTree::new();
    let data: Vec<f32> = (0..27).map(|i| i as f32).collect();
    let field = t.add_to_root(ScalarField3D::new().with_data(&data, 3, 3, 3));
    let iso = t.add(field, Isosurface::new(5.0, Color32::RED)).unwrap();
    assert!(!t.item::<Isosurface>(iso).unwrap().is_auto_level());

    // silx `setAutoLevelFunction` recomputes the level from the volume at once.
    assert!(t.set_isosurface_auto_level(iso, max_of));
    let item = t.item::<Isosurface>(iso).unwrap();
    assert!(item.is_auto_level());
    assert_eq!(item.level(), 26.0);

    // A node that is not an iso-surface is refused.
    assert!(!t.set_isosurface_auto_level(field, max_of));
}

#[test]
fn a_complex_isosurface_follows_an_auto_level_function_set_after_it_joined() {
    use rsplot::egui::Color32;
    use rsplot::{Colormap, ColormapName, ComplexField3D, ComplexIsosurface, ComplexMode};
    let mut t = SceneTree::new();
    let re: Vec<f32> = (0..27).map(|i| i as f32).collect();
    let im = vec![0.0; 27];
    let field = t.add_to_root(ComplexField3D::new().with_data(&re, &im, 3, 3, 3));
    let cm = Colormap::new(ColormapName::Gray, 0.0, 1.0);
    let iso = t
        .add(
            field,
            ComplexIsosurface::new(5.0, ComplexMode::Absolute, cm, Color32::BLUE),
        )
        .unwrap();
    assert!(t.set_isosurface_auto_level(iso, max_of));
    let item = t.item::<ComplexIsosurface>(iso).unwrap();
    assert!(item.is_auto_level());
    assert_eq!(item.level(), 26.0);
}

#[test]
fn a_scatter2d_property_is_enabled_only_in_the_modes_that_use_it() {
    use rsplot::{Scatter2D, Scatter2DProperty as P, Scatter2DVisualization as V};
    // silx `Scatter2D._VISUALIZATION_PROPERTIES`.
    let table = [
        (V::Points, [true, true, false]),
        (V::Lines, [false, false, true]),
        (V::Solid, [false, false, false]),
    ];
    let props = [P::Symbol, P::SymbolSize, P::LineWidth];
    for (mode, expected) in table {
        for (p, want) in props.into_iter().zip(expected) {
            let s = Scatter2D::new().with_visualization(V::Solid);
            assert_eq!(s.is_property_enabled(p, Some(mode)), want, "{mode:?} {p:?}");
        }
    }
    // Default: the item's current mode.
    let lines = Scatter2D::new().with_visualization(V::Lines);
    assert!(lines.is_property_enabled(P::LineWidth, None));
    assert!(!lines.is_property_enabled(P::Symbol, None));
}
