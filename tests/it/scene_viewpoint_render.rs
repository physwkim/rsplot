//! Viewpoint-preset checks for `SceneWidget` (plot3d P3.1): the seven named
//! viewpoints (silx `actions/viewpoint.py`) orient the camera along the
//! expected axis, the auto-rotate primitive (silx `RotateViewpoint`) orbits the
//! scene, and the `viewpoint_menu` drop-down (silx `ViewpointToolButton`) wires
//! a menu click through to `set_viewpoint`.
//!
//! The preset/rotate properties are asserted directly on the camera (no pixels
//! needed); the menu is exercised end-to-end through the egui/AccessKit harness:
//! clicking "View" → "Top" must reorient the camera, proving the full
//! button → menu item → `set_viewpoint` chain.

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use egui_kittest::wgpu::{WgpuTestRenderer, create_render_state, default_wgpu_setup};
use rsplot::egui;
use rsplot::egui_wgpu::RenderState;
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{
    CameraFace, ClipPlane, ScalarFieldView, SceneWidget, Vec3, interactive_mode_buttons,
    viewpoint_menu,
};
use std::cell::RefCell;
use std::rc::Rc;

const WIN: f32 = 320.0;
const UNIT: (Vec3, Vec3) = (Vec3::ZERO, Vec3::new(1.0, 1.0, 1.0));

/// The expected eye-offset direction (eye − centre, normalized) for each preset.
/// silx looks *along* `-direction`, so the eye sits on the `+axis` side:
/// Front looks -Z (eye +Z), Top looks -Y (eye +Y), etc.; Side is the
/// `(1,1,1)` three-quarter view.
fn expected_offset(face: CameraFace) -> Vec3 {
    match face {
        CameraFace::Front => Vec3::new(0.0, 0.0, 1.0),
        CameraFace::Back => Vec3::new(0.0, 0.0, -1.0),
        CameraFace::Top => Vec3::new(0.0, 1.0, 0.0),
        CameraFace::Bottom => Vec3::new(0.0, -1.0, 0.0),
        CameraFace::Right => Vec3::new(1.0, 0.0, 0.0),
        CameraFace::Left => Vec3::new(-1.0, 0.0, 0.0),
        CameraFace::Side => Vec3::new(1.0, 1.0, 1.0).normalized(),
    }
}

#[test]
fn viewpoint_presets_orient_camera_along_expected_axis() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    let mut scene = SceneWidget::new(&rs, 0);
    scene.set_bounds(&rs, UNIT);
    let center = scene.center();

    for face in [
        CameraFace::Front,
        CameraFace::Back,
        CameraFace::Top,
        CameraFace::Bottom,
        CameraFace::Right,
        CameraFace::Left,
        CameraFace::Side,
    ] {
        scene.set_viewpoint(face);
        let offset = (scene.camera().extrinsic.position() - center).normalized();
        let want = expected_offset(face);
        let alignment = offset.dot(want);
        assert!(
            alignment > 0.999,
            "viewpoint {face:?}: eye offset {offset:?} should align with {want:?} (dot={alignment})"
        );
    }
}

#[test]
fn fresh_scene_opens_on_the_front_view_like_silx() {
    // silx's viewport camera opens face-on down -Z (viewport.py:221-223,
    // camera.py:50): eye on the +Z side, not the (1,1,1) 'side' three-quarter.
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    let mut scene = SceneWidget::new(&rs, 7);
    scene.set_bounds(&rs, UNIT);
    let center = scene.center();

    let offset = (scene.camera().extrinsic.position() - center).normalized();
    let alignment = offset.dot(expected_offset(CameraFace::Front));
    assert!(
        alignment > 0.999,
        "default view should be Front (eye +Z), got offset {offset:?} (dot={alignment})"
    );
}

#[test]
fn rotate_scene_orbits_around_the_center_preserving_radius() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    let mut scene = SceneWidget::new(&rs, 1);
    scene.set_bounds(&rs, UNIT);
    let center = scene.center();

    scene.set_viewpoint(CameraFace::Side);
    let before = scene.camera().extrinsic.position();
    let r_before = (before - center).length();

    scene.rotate_scene(45.0);
    let after = scene.camera().extrinsic.position();
    let r_after = (after - center).length();

    assert_ne!(before, after, "rotate_scene must move the camera");
    assert!(
        (r_before - r_after).abs() < 1e-3,
        "an orbit preserves the distance to the centre: {r_before} vs {r_after}"
    );
}

/// A `SceneWidget` under a `viewpoint_menu` drop-down — the menu's click wiring
/// is exercised through the harness.
struct MenuApp {
    scene: SceneWidget,
}

impl MenuApp {
    fn new(rs: &RenderState) -> Self {
        let mut scene = SceneWidget::new(rs, 2);
        scene.set_bounds(rs, UNIT);
        Self { scene }
    }

    fn ui(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            let _ = viewpoint_menu(ui, &mut self.scene);
        });
        self.scene.show(ui);
    }
}

#[test]
fn viewpoint_menu_click_reorients_the_camera() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    let app = Rc::new(RefCell::new(MenuApp::new(&rs)));
    let renderer = WgpuTestRenderer::from_render_state(rs.clone());

    let app_ui = app.clone();
    let mut harness = Harness::builder()
        .with_size(egui::vec2(WIN, WIN))
        .with_pixels_per_point(1.0)
        .renderer(renderer)
        .build_ui(move |ui| app_ui.borrow_mut().ui(ui));

    // Frame 1: the default side view.
    harness.step();
    let center = app.borrow().scene.center();
    let before = app.borrow().scene.camera().extrinsic.position();

    // Open the "View" menu, then pick "Top".
    harness.get_by_label("View").click();
    harness.run();
    harness.get_by_label("Top").click();
    harness.run();

    let after = app.borrow().scene.camera().extrinsic.position();
    let offset = (after - center).normalized();
    assert_ne!(
        before, after,
        "selecting a viewpoint from the menu must move the camera"
    );
    assert!(
        offset.dot(Vec3::new(0.0, 1.0, 0.0)) > 0.999,
        "menu 'Top' must orient the camera along +Y; got offset {offset:?}"
    );
}

/// silx `RotateArcballAction` / `PanAction` / the ScalarFieldView pan-plane
/// action: the tooltip texts the toolbar shows.
#[test]
fn interactive_mode_buttons_carry_the_silx_tooltips() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    let scene = Rc::new(RefCell::new(SceneWidget::new(&rs, 3)));
    let s = scene.clone();
    let mut harness = Harness::builder()
        .with_size(egui::vec2(WIN, 60.0))
        .build_ui(move |ui| {
            ui.horizontal(|ui| {
                interactive_mode_buttons(ui, &mut s.borrow_mut());
            });
        });
    harness.run();
    for (button, tip) in [
        ("Rotate", "Rotate the view. Press Ctrl to pan."),
        ("Pan", "Pan the view. Press Ctrl to rotate."),
        (
            "Pan plane",
            "Pan selected plane. Press Ctrl to rotate the scene.",
        ),
    ] {
        harness.get_by_label(button).hover();
        harness.run();
        harness.get_by_label(tip);
        harness.get_by_label("Rotate").hover();
        harness.run();
    }
}

fn pan_plane_node_disabled(h: &Harness<'_>) -> bool {
    use egui_kittest::kittest::NodeT;
    h.get_by_label("Pan plane").accesskit_node().is_disabled()
}

/// silx lists the pan-plane action at all times and disables it while there is
/// no plane to move; selecting a plane enables it.
#[test]
fn pan_plane_action_is_listed_disabled_until_a_plane_is_selected() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    let scene = Rc::new(RefCell::new(SceneWidget::new(&rs, 4)));
    let s = scene.clone();
    let mut harness = Harness::builder()
        .with_size(egui::vec2(WIN, 60.0))
        .build_ui(move |ui| {
            ui.horizontal(|ui| {
                interactive_mode_buttons(ui, &mut s.borrow_mut());
            });
        });
    harness.run();
    assert!(pan_plane_node_disabled(&harness));

    let plane = scene
        .borrow_mut()
        .tree_mut()
        .add_to_root(ClipPlane::new(Vec3::ZERO, Vec3::new(0.0, 0.0, 1.0)));
    scene.borrow_mut().tree_mut().set_current_item(Some(plane));
    harness.run();
    assert!(!pan_plane_node_disabled(&harness));
}

/// ScalarFieldView words the action for its cutting plane.
#[test]
fn field_view_pan_plane_tooltip_names_the_cutting_plane() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    let view = Rc::new(RefCell::new(ScalarFieldView::new(&rs, 8)));
    let v = view.clone();
    let mut harness = Harness::builder()
        .with_size(egui::vec2(WIN, 60.0))
        .build_ui(move |ui| {
            ui.horizontal(|ui| {
                interactive_mode_buttons(ui, v.borrow_mut().scene_mut());
            });
        });
    harness.run();
    harness.get_by_label("Pan plane").hover();
    harness.run();
    harness.get_by_label("Pan the cutting plane. Press Ctrl to rotate the scene.");
}

/// silx `Settings`: "Azimuth" and "Altitude" are children of the "Light" row.
#[test]
fn light_angles_are_indented_under_the_light_row() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    let scene = Rc::new(RefCell::new(SceneWidget::new(&rs, 3)));
    let s = scene.clone();
    let mut harness = Harness::builder()
        .with_size(egui::vec2(WIN, 400.0))
        .build_ui(move |ui| rsplot::scene_settings(ui, &mut s.borrow_mut()));
    harness.run();
    let x = |label: &str| harness.get_by_label(label).rect().min.x;
    assert!(x("Azimuth") > x("Light"), "Azimuth under Light");
    assert!(x("Altitude") > x("Light"), "Altitude under Light");
    assert_eq!(x("Fog"), x("Light"), "Fog is a sibling of Light");
}
