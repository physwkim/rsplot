//! A clip plane cuts a point sprite per fragment (silx `_Points` fragment
//! shader unprojects `gl_FragCoord` and clips it), not by its centre.

use egui_kittest::wgpu::{create_render_state, default_wgpu_setup};
use rsplot::egui::Color32;
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{
    Camera, PointMarker, Scene3dGeometry, Vec3, install_scene3d, set_scene3d, snapshot_scene3d,
};

const SIZE: (u32, u32) = (100, 100);

fn lit(rgba: &[u8], col: usize, row: usize) -> bool {
    rgba[(row * SIZE.0 as usize + col) * 4] > 128
}

#[test]
fn a_clip_plane_through_a_square_sprite_keeps_only_the_far_half() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    install_scene3d(&rs);
    let camera = Camera::new(
        30.0,
        0.1,
        100.0,
        (SIZE.0 as f32, SIZE.1 as f32),
        Vec3::new(0.0, 0.0, 5.0),
        Vec3::new(0.0, 0.0, -1.0),
        Vec3::new(0.0, 1.0, 0.0),
    );
    let render = |clip: bool| {
        let mut g = Scene3dGeometry::new();
        g.add_point([0.0; 3], Color32::RED, 40.0, PointMarker::Square);
        if clip {
            g.clip_to_half_space(Vec3::ZERO, Vec3::new(1.0, 0.0, 0.0));
        }
        set_scene3d(&rs, 0, &g);
        snapshot_scene3d(&rs, 0, &camera, Color32::BLACK, SIZE).expect("snapshot")
    };
    let whole = render(false);
    assert!(
        lit(&whole, 40, 50) && lit(&whole, 60, 50),
        "sprite 40 px wide"
    );
    let cut = render(true);
    assert!(!lit(&cut, 40, 50), "x < 0 half is cut");
    assert!(lit(&cut, 60, 50), "x > 0 half stays");
}
