//! `ClipPlane` (silx `items/clipplane.py`): it clips the items that follow it
//! in its group — at draw time and, through the pick context, when picking.

use egui_kittest::wgpu::{create_render_state, default_wgpu_setup};
use rsplot::egui::Color32;
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{
    CameraFace, ClipPlane, GeometryItem, Scatter3D, Scene3dGeometry, ScenePickKind, SceneTree,
    SceneWidget, Vec3,
};

/// Two points, at z = 0.2 and z = 0.8.
fn two_points() -> Scatter3D {
    Scatter3D::new().with_data(&[0.0, 1.0], &[0.0, 1.0], &[0.2, 0.8], &[0.0, 1.0])
}

fn plane_z(z: f32, nz: f32) -> ClipPlane {
    ClipPlane::new(Vec3::new(0.0, 0.0, z), Vec3::new(0.0, 0.0, nz))
}

fn drawn_points(t: &SceneTree) -> Vec<f32> {
    t.geometry()
        .pick_points()
        .iter()
        .map(|(p, _)| p.z)
        .collect()
}

#[test]
fn only_following_siblings_are_clipped_on_the_normal_side() {
    let mut t = SceneTree::new();
    t.add_to_root(two_points()); // before the plane: untouched
    t.add_to_root(plane_z(0.5, 1.0));
    t.add_to_root(two_points()); // after: only z >= 0.5 stays
    assert_eq!(drawn_points(&t), vec![0.2, 0.8, 0.8]);
}

#[test]
fn clip_reaches_later_groups_and_a_flipped_normal_keeps_the_other_side() {
    let mut t = SceneTree::new();
    t.add_to_root(plane_z(0.5, -1.0));
    let g = t.add_group(t.root()).unwrap();
    t.add(g, two_points()).unwrap();
    assert_eq!(drawn_points(&t), vec![0.2]);
}

#[test]
fn an_inner_clip_plane_replaces_the_outer_one() {
    // silx allows one clip plane at once: inside the group only z >= 0.1 holds.
    let mut t = SceneTree::new();
    t.add_to_root(plane_z(0.5, 1.0));
    let g = t.add_group(t.root()).unwrap();
    t.add(g, plane_z(0.1, 1.0)).unwrap();
    t.add(g, two_points()).unwrap();
    assert_eq!(drawn_points(&t), vec![0.2, 0.8]);
}

#[test]
fn a_group_holding_a_clip_plane_resets_clipping_when_it_ends() {
    // silx `ClipPlane.postRender` disables the plane, outer one included.
    let mut t = SceneTree::new();
    t.add_to_root(plane_z(0.5, 1.0));
    let g = t.add_group(t.root()).unwrap();
    t.add(g, plane_z(0.1, 1.0)).unwrap();
    t.add_to_root(two_points());
    assert_eq!(drawn_points(&t), vec![0.2, 0.8]);
}

#[test]
fn clip_plane_follows_group_transforms() {
    // The plane lives in its group's frame: translating the group by +1 in z
    // moves the plane (and the clipped points) with it.
    let mut t = SceneTree::new();
    let g = t.add_group(t.root()).unwrap();
    t.transform_mut(g).unwrap().set_translation(0.0, 0.0, 1.0);
    t.add(g, plane_z(0.5, 1.0)).unwrap();
    t.add(g, two_points()).unwrap();
    assert_eq!(drawn_points(&t), vec![1.8]);
}

#[test]
fn clip_plane_applies_its_own_transform() {
    let mut t = SceneTree::new();
    let c = t.add_to_root(plane_z(0.0, 1.0));
    t.transform_mut(c).unwrap().set_translation(0.0, 0.0, 0.5);
    t.add_to_root(two_points());
    assert_eq!(drawn_points(&t), vec![0.8]);
    // Rotating 180 degrees about x flips the normal: the low side stays.
    t.transform_mut(c)
        .unwrap()
        .set_rotation(180.0, Vec3::new(1.0, 0.0, 0.0));
    assert_eq!(drawn_points(&t), vec![0.2]);
}

#[test]
fn clip_plane_pick_uses_its_own_transform() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    let mut w = SceneWidget::new(&rs, 61);
    let c = w.add_item(plane_z(0.0, 1.0));
    w.tree_mut()
        .transform_mut(c)
        .unwrap()
        .set_translation(0.0, 0.0, 0.5);
    w.add_item(two_points());
    w.set_viewpoint(CameraFace::Front);
    w.camera_mut().set_size((200.0, 200.0));
    let hits = w.pick_items((0.0, 0.0));
    let plane = hits.iter().find(|h| h.item == c).expect("plane is hit");
    assert!(
        (plane.pick.position.z - 0.5).abs() < 1e-3,
        "{:?}",
        plane.pick.position
    );
}

#[test]
fn hidden_or_undefined_plane_clips_nothing() {
    let mut t = SceneTree::new();
    let hidden = t.add_to_root(plane_z(0.5, 1.0));
    t.set_visible(hidden, false);
    t.add_to_root(plane_z(0.5, 0.0)); // zero normal: no plane
    t.add_to_root(two_points());
    assert_eq!(drawn_points(&t), vec![0.2, 0.8]);
}

#[test]
fn a_triangle_is_cut_not_dropped() {
    let area = |t: &SceneTree| -> f32 {
        t.geometry()
            .pick_triangles()
            .iter()
            .map(|[a, b, c]| (*b - *a).cross(*c - *a).length() / 2.0)
            .sum()
    };
    let tri = || {
        let mut g = Scene3dGeometry::new();
        g.add_triangle(
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0],
            Color32::WHITE,
        );
        GeometryItem::new(g)
    };
    let mut t = SceneTree::new();
    t.add_to_root(tri());
    assert!((area(&t) - 0.5).abs() < 1e-5);
    let mut t = SceneTree::new();
    t.add_to_root(plane_z(0.5, 1.0));
    t.add_to_root(tri());
    assert!((area(&t) - 0.125).abs() < 1e-3, "area {}", area(&t));
}

#[test]
fn the_plane_outline_is_drawn_unless_stroke_is_hidden() {
    let build = |stroke: bool| {
        let mut t = SceneTree::new();
        t.add_to_root(two_points());
        let mut p = plane_z(0.5, 1.0);
        p.set_stroke_visible(stroke);
        t.add_to_root(p);
        format!("{:?}", t.geometry())
    };
    assert_ne!(build(true), build(false));
}

fn picked_widget(
    items: impl FnOnce(&mut SceneWidget) -> Vec<rsplot::ItemId>,
) -> (SceneWidget, Vec<rsplot::ItemId>) {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    let mut w = SceneWidget::new(&rs, 50);
    let ids = items(&mut w);
    w.set_viewpoint(CameraFace::Front); // camera on +z looking down
    w.camera_mut().set_size((200.0, 200.0));
    (w, ids)
}

fn tri_at(z: f32) -> GeometryItem {
    let mut g = Scene3dGeometry::new();
    g.add_triangle([0.0, 0.0, z], [1.0, 0.0, z], [0.5, 1.0, z], Color32::WHITE);
    GeometryItem::new(g)
}

#[test]
fn pick_skips_items_behind_the_plane_and_reports_the_plane() {
    let (w, ids) = picked_widget(|w| {
        vec![
            w.add_item(tri_at(0.1)), // before the plane: still picked
            w.add_item(plane_z(0.5, 1.0)),
            w.add_item(tri_at(0.2)), // behind the plane: skipped
            w.add_item(tri_at(0.8)), // in front: picked
        ]
    });
    let hits = w.pick_items((0.0, 0.0));
    let got: Vec<_> = hits.iter().map(|h| h.item).collect();
    assert_eq!(got, vec![ids[0], ids[1], ids[3]]);
    assert_eq!(hits[1].pick.kind, ScenePickKind::ClipPlane);
    assert!((hits[1].pick.position.z - 0.5).abs() < 1e-3);
}

#[test]
fn pick_with_flipped_normal_keeps_the_far_side() {
    let (w, ids) = picked_widget(|w| {
        vec![
            w.add_item(plane_z(0.5, -1.0)),
            w.add_item(tri_at(0.2)),
            w.add_item(tri_at(0.8)),
        ]
    });
    let got: Vec<_> = w.pick_items((0.0, 0.0)).iter().map(|h| h.item).collect();
    assert_eq!(got, vec![ids[0], ids[1]]);
}

#[test]
fn pick_disables_later_items_when_the_plane_misses_and_the_ray_starts_clipped() {
    let (w, ids) = picked_widget(|w| {
        vec![
            w.add_item(tri_at(0.2)),
            w.add_item(plane_z(5.0, 1.0)),
            w.add_item(tri_at(0.8)),
        ]
    });
    let got: Vec<_> = w.pick_items((0.0, 0.0)).iter().map(|h| h.item).collect();
    assert_eq!(got, vec![ids[0]]);
}

#[test]
fn pick_keeps_later_items_when_the_ray_starts_on_the_kept_side() {
    let (w, ids) = picked_widget(|w| {
        vec![
            w.add_item(tri_at(0.2)),
            w.add_item(plane_z(5.0, -1.0)),
            w.add_item(tri_at(0.8)),
        ]
    });
    let got: Vec<_> = w.pick_items((0.0, 0.0)).iter().map(|h| h.item).collect();
    assert_eq!(got, vec![ids[0], ids[2]]);
}

#[test]
fn pick_tests_the_unclipped_ray_start_when_the_plane_crosses_outside_the_bounds() {
    // silx `ClipPlane._pick` signs the plane at `rayObject[0]`, the start of
    // the full picking segment, not at the point where it enters the bounds.
    // The plane z = 1.0 lies above the data (z <= 0.8) and below the segment
    // start (z = 1.14), so the ray crosses it outside the bounds and starts on
    // the kept side.
    let (w, ids) = picked_widget(|w| {
        vec![
            w.add_item(tri_at(0.2)),
            w.add_item(plane_z(1.0, 1.0)),
            w.add_item(tri_at(0.8)),
        ]
    });
    let got: Vec<_> = w.pick_items((0.0, 0.0)).iter().map(|h| h.item).collect();
    assert_eq!(got, vec![ids[0], ids[2]]);
}
