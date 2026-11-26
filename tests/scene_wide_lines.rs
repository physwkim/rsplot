//! 3D wide lines: GL line widths above one pixel are drawn as screen-space
//! quads (wgpu lines are always 1 px), so a width-`w` segment covers `w`
//! pixels across.

use egui_kittest::wgpu::{create_render_state, default_wgpu_setup};
use rsplot::egui::Color32;
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{CameraFace, GeometryItem, Scene3dGeometry, SceneWidget};

const SIZE: u32 = 200;
const MAGENTA: Color32 = Color32::from_rgb(255, 0, 255);

fn is_magenta(p: &[u8]) -> bool {
    p[0] > 150 && p[2] > 150 && p[1] < 60
}

/// Magenta pixels in the vertical run through the image's middle column.
fn thickness_at_middle(rgba: &[u8]) -> usize {
    let x = SIZE as usize / 2;
    (0..SIZE as usize)
        .filter(|&y| is_magenta(&rgba[(y * SIZE as usize + x) * 4..][..4]))
        .count()
}

fn render(build: impl FnOnce(&mut Scene3dGeometry)) -> Vec<u8> {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    let mut w = SceneWidget::new(&rs, 70);
    let mut g = Scene3dGeometry::new();
    build(&mut g);
    w.add_item(GeometryItem::new(g));
    w.set_viewpoint(CameraFace::Front);
    w.camera_mut().set_size((SIZE as f32, SIZE as f32));
    w.snapshot(&rs, (SIZE, SIZE)).expect("snapshot")
}

#[test]
fn wide_line_covers_its_width_in_pixels() {
    for width in [2.0f32, 5.0, 8.0] {
        let rgba = render(|g| g.add_wide_line([0.0, 0.5, 0.5], [1.0, 0.5, 0.5], MAGENTA, width));
        let n = thickness_at_middle(&rgba);
        assert!(
            (n as f32 - width).abs() <= 1.0,
            "width {width}: {n} px across"
        );
    }
}

#[test]
fn a_wide_line_is_not_thinner_than_a_plain_one() {
    let thin = thickness_at_middle(&render(|g| {
        g.add_line([0.0, 0.5, 0.5], [1.0, 0.5, 0.5], MAGENTA);
    }));
    let wide = thickness_at_middle(&render(|g| {
        g.add_wide_line([0.0, 0.5, 0.5], [1.0, 0.5, 0.5], MAGENTA, 4.0);
    }));
    assert!(thin <= 2, "plain line is {thin} px");
    assert!(wide >= thin + 2, "wide {wide} vs plain {thin}");
}

#[test]
fn a_diagonal_wide_line_keeps_its_perpendicular_width() {
    let rgba = render(|g| g.add_wide_line([0.0, 0.0, 0.5], [1.0, 1.0, 0.5], MAGENTA, 6.0));
    // Across a 45 degree line the vertical run is width * sqrt(2).
    let n = thickness_at_middle(&rgba) as f32;
    assert!((n - 6.0 * 2f32.sqrt()).abs() <= 1.5, "{n} px");
}

/// Pixels differing between two snapshots, counted down the middle column.
fn changed_in_middle_column(a: &[u8], b: &[u8]) -> usize {
    let x = SIZE as usize / 2;
    (0..SIZE as usize)
        .filter(|&y| {
            let i = (y * SIZE as usize + x) * 4;
            a[i..i + 3] != b[i..i + 3]
        })
        .count()
}

#[test]
fn the_clip_plane_outline_is_two_pixels_wide() {
    use rsplot::{ClipPlane, Scatter3D, Vec3};
    let snap = |stroke: bool| {
        let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
        let mut w = SceneWidget::new(&rs, 70);
        w.add_item(Scatter3D::new().with_data(&[0.0, 1.0], &[0.0, 1.0], &[0.2, 0.8], &[0.0, 1.0]));
        let mut p = ClipPlane::new(Vec3::new(0.0, 0.0, 0.5), Vec3::new(0.0, 0.0, 1.0));
        p.set_stroke_visible(stroke);
        w.add_item(p);
        w.set_viewpoint(CameraFace::Top);
        w.camera_mut().set_size((SIZE as f32, SIZE as f32));
        w.snapshot(&rs, (SIZE, SIZE)).expect("snapshot")
    };
    let n = changed_in_middle_column(&snap(true), &snap(false));
    // Seen edge-on from the side the outline is a horizontal run; its
    // thickness across is 2 px, not the 1 px of a hardware line.
    assert!((2..=4).contains(&n), "{n} px changed");
}
