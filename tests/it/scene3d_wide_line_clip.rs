//! A clip plane cuts a wide line per fragment (silx discards fragments of the
//! line's whole rectangle), not by clipping its centre line.

use egui_kittest::wgpu::{create_render_state, default_wgpu_setup};
use rsplot::egui::Color32;
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{Camera, Scene3dGeometry, Vec3, install_scene3d, set_scene3d, snapshot_scene3d};

const SIZE: (u32, u32) = (100, 100);

fn lit(rgba: &[u8], col: usize, row: usize) -> bool {
    rgba[(row * SIZE.0 as usize + col) * 4] > 128
}

#[test]
fn an_oblique_plane_cuts_a_wide_line_diagonally_across_its_width() {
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
    let mut g = Scene3dGeometry::new();
    // 20 px thick horizontal line through the origin, about 1.34 world units
    // across the 100 px view at distance 5.
    g.add_wide_line([-1.0, 0.0, 0.0], [1.0, 0.0, 0.0], Color32::RED, 20.0, false);
    // Keep x + y >= 0: on the line's top edge (y > 0) the cut sits left of x = 0.
    g.clip_to_half_space(Vec3::ZERO, Vec3::new(1.0, 1.0, 0.0).normalized());
    set_scene3d(&rs, 0, &g);
    let img = snapshot_scene3d(&rs, 0, &camera, Color32::BLACK, SIZE).expect("snapshot");
    // Rows 42 and 58 are 8 px above and below the centre line; column 45 is 5 px
    // left of x = 0, column 65 is 15 px right of it.
    assert!(
        lit(&img, 45, 42),
        "top edge, left of x=0, is kept by x+y>=0"
    );
    assert!(!lit(&img, 45, 58), "bottom edge, left of x=0, is cut");
    assert!(
        lit(&img, 65, 58),
        "bottom edge, 15 px right of x=0, is kept"
    );
}
