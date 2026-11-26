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
fn widget_content_follows_tree_after_sync() {
    use egui_kittest::wgpu::{create_render_state, default_wgpu_setup};
    use rsplot::SceneWidget;
    use rsplot::egui_wgpu::RendererOptions;
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    let mut w = SceneWidget::new(&rs, 900);
    let a = w.add_item(scatter(0.0));
    assert!(w.content().is_empty(), "lazy until synced");
    w.sync_tree();
    let mut expect = Scene3dGeometry::new();
    scatter(0.0).append_to(&mut expect);
    assert_eq!(digest(w.content()), digest(&expect));
    w.tree_mut().set_visible(a, false);
    w.sync_tree();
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
