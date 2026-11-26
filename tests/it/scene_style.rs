//! Default style constants + per-widget colour APIs of `SceneWidget` (R1-24):
//! silx clears its 3D views to grey 51 (`Plot3DWidget.py:161`
//! `setBackgroundColor((0.2, 0.2, 0.2, 1.0))`) and draws the bounding box and
//! text in white (`SceneWidget.py:373-375`). These tests build a widget on a
//! headless wgpu `RenderState` and check the defaults and the
//! foreground/text-colour setters.

use egui_kittest::wgpu::{create_render_state, default_wgpu_setup};
use rsplot::SceneWidget;
use rsplot::egui::Color32;
use rsplot::egui_wgpu::RendererOptions;

#[test]
fn default_style_matches_silx() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    let w = SceneWidget::new(&rs, 41);
    // silx background (0.2, 0.2, 0.2, 1.0) → grey 51, not the previous grey 30.
    assert_eq!(w.background(), Color32::from_gray(51));
    // Bounding box and text default to white.
    assert_eq!(w.foreground_color(), Color32::WHITE);
    assert_eq!(w.text_color(), Color32::WHITE);
}

#[test]
fn foreground_and_text_color_setters_round_trip() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    let mut w = SceneWidget::new(&rs, 42);
    w.set_foreground_color(&rs, Color32::from_rgb(10, 20, 30));
    assert_eq!(w.foreground_color(), Color32::from_rgb(10, 20, 30));
    w.set_text_color(&rs, Color32::from_rgb(200, 100, 0));
    assert_eq!(w.text_color(), Color32::from_rgb(200, 100, 0));
    // Background setter/getter pair (silx get/setBackgroundColor).
    w.set_background(Color32::BLACK);
    assert_eq!(w.background(), Color32::BLACK);
}

#[test]
fn axes_labels_default_empty_and_update_selectively() {
    // silx `setAxesLabels(xlabel=None, ...)` leaves unset axes unchanged
    // (items/core.py:702-717); Text2D labels default to empty strings.
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    let mut w = SceneWidget::new(&rs, 43);
    assert_eq!(w.axes_labels(), ("", "", ""));
    w.set_axes_labels(Some("X (mm)"), None, Some("Z"));
    assert_eq!(w.axes_labels(), ("X (mm)", "", "Z"));
    w.set_axes_labels(None, Some("Y"), None);
    assert_eq!(w.axes_labels(), ("X (mm)", "Y", "Z"));
}

fn snapshot_with_x_name(name: &str, wall: bool) -> Vec<u8> {
    use rsplot::{CameraFace, GeometryItem, Scene3dGeometry};
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    let mut w = SceneWidget::new(&rs, 44);
    if wall {
        // An opaque sheet through the box centre: the X name sits on the far edge.
        let mut g = Scene3dGeometry::new();
        let c = Color32::from_rgb(40, 90, 200);
        g.add_triangle(
            [-900.0, -900.0, 0.0],
            [900.0, -900.0, 0.0],
            [0.0, 900.0, 0.0],
            c,
        );
        w.add_item(GeometryItem::new(g));
    }
    w.set_bounds(
        &rs,
        (
            rsplot::Vec3::new(-1.0, -1.0, -1.0),
            rsplot::Vec3::new(1.0, 1.0, 1.0),
        ),
    );
    w.set_viewpoint(CameraFace::Front);
    w.camera_mut().set_size((200.0, 200.0));
    w.set_axes_labels(Some(name), None, None);
    w.snapshot(&rs, (200, 200)).expect("snapshot")
}

fn differing_pixels(a: &[u8], b: &[u8]) -> usize {
    a.chunks(4).zip(b.chunks(4)).filter(|(p, q)| p != q).count()
}

#[test]
fn axis_names_are_drawn_into_snapshots() {
    // silx draws the LabelledAxes names as GL `Text2D` billboards, so they are
    // part of the rendered frame, not an overlay.
    let named = snapshot_with_x_name("WWWWWWWW", false);
    let plain = snapshot_with_x_name("", false);
    assert!(differing_pixels(&named, &plain) >= 30);
}

#[test]
fn axis_names_are_hidden_behind_nearer_geometry() {
    let named = snapshot_with_x_name("WWWWWWWW", true);
    let plain = snapshot_with_x_name("", true);
    assert_eq!(differing_pixels(&named, &plain), 0);
}

#[test]
fn scene_projection_is_exported_from_the_crate_root() {
    use egui_kittest::wgpu::{create_render_state, default_wgpu_setup};
    use rsplot::egui_wgpu::RendererOptions;
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    let mut w = SceneWidget::new(&rs, 901);
    w.set_projection(rsplot::SceneProjection::Orthographic);
    assert_eq!(w.projection(), rsplot::SceneProjection::Orthographic);
}

#[test]
fn light_angles_round_to_whole_degrees_like_silx() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    let mut w = SceneWidget::new(&rs, 45);
    w.set_light_angles(10.6, -20.4);
    assert_eq!(w.light_angles(), (11.0, -20.0));
    // Python `round` ties to even.
    w.set_light_angles(2.5, 3.5);
    assert_eq!(w.light_angles(), (2.0, 4.0));
}
