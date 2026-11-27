//! GL aliased wide lines (`glLineWidth(w)`) are `w` pixels along the minor axis,
//! so a 45° line crosses every pixel column with `w` lit pixels; a quad `w`
//! pixels perpendicular to the line would give 4 or 5 for `w = 3`.

use egui_kittest::wgpu::{create_render_state, default_wgpu_setup};
use rsplot::egui::Color32;
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{
    Camera, CameraExtrinsic, Orthographic, Projection, Scene3dGeometry, Vec3, install_scene3d,
    set_scene3d, snapshot_scene3d,
};

#[test]
fn a_wide_diagonal_line_is_width_pixels_along_the_minor_axis() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    install_scene3d(&rs);
    let mut g = Scene3dGeometry::default();
    g.add_wide_line([1., 1., 0.], [9., 9., 0.], Color32::WHITE, 3.0);
    set_scene3d(&rs, 0, &g);
    let o = Orthographic::new([0., 10., 0., 10.], -5., 5., (200., 200.), true);
    let cam = Camera {
        intrinsic: Projection::Orthographic(o),
        extrinsic: CameraExtrinsic::new(Vec3::ZERO, Vec3::new(0., 0., -1.), Vec3::new(0., 1., 0.)),
    };
    let img = snapshot_scene3d(&rs, 0, &cam, Color32::BLACK, (200, 200)).unwrap();
    // x = 2..8 maps to columns 40..160; sample away from the line ends.
    for col in 60..140 {
        let lit = (0..200)
            .filter(|&row| img[(row * 200 + col) * 4] > 128)
            .count();
        assert_eq!(lit, 3, "column {col}");
    }
}
