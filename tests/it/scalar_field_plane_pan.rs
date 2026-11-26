//! ScalarFieldView "pan plane" mode (silx `InteractiveModeToolBar` 'plane':
//! `PanPlaneZoomOnWheelControl` → `PlanePan`). Expected points measured with
//! silx on a (4, 5, 6) volume, plane normal z through (3, 2.5, 2), 200×200
//! viewport, front view, depth extent adjusted as the widget does each frame, pan
//! depth NDC z = 0.25; silx clips the moved point to
//! the data bounds.

use egui_kittest::wgpu::{create_render_state, default_wgpu_setup};
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{CameraFace, ScalarFieldView, Vec3};

type Case = ((f32, f32), (f32, f32), [f32; 3]);
const SILX_PAN: &[Case] = &[
    ((100.0, 100.0), (130.0, 100.0), [4.3905, 2.5, 2.0]),
    ((100.0, 100.0), (100.0, 60.0), [3.0, 4.3541, 2.0]),
    ((60.0, 140.0), (140.0, 70.0), [6.0, 5.0, 2.0]),
    ((100.0, 100.0), (190.0, 100.0), [6.0, 2.5, 2.0]),
];

#[test]
fn plane_pan_moves_the_point_like_silx_plane_pan() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    let mut view = ScalarFieldView::new(&rs, 62);
    assert!(view.set_data(&rs, &vec![1.0; 4 * 5 * 6], 4, 5, 6));
    view.scene_mut().camera_mut().set_size((200.0, 200.0));
    view.scene_mut().set_viewpoint(CameraFace::Front);
    let begin_point = Vec3::new(3.0, 2.5, 2.0);
    for &(begin, cur, want) in SILX_PAN {
        // silx integer window coordinates are pixel centres.
        let c = |p: (f32, f32)| (p.0 + 0.5, p.1 + 0.5);
        let got = view
            .plane_pan_point(begin_point, c(begin), c(cur), 0.25)
            .unwrap();
        for k in 0..3 {
            assert!(
                (got.to_array()[k] - want[k]).abs() < 2e-3,
                "{begin:?}->{cur:?}: {got:?} vs {want:?}"
            );
        }
    }
}

/// silx `ScalarFieldView._updateColors`: plane mode strokes the plane with the
/// highlight colour and the box with the foreground colour; other modes swap.
#[test]
fn pan_plane_mode_swaps_stroke_and_box_colours_like_silx() {
    use rsplot::SceneInteractiveMode;
    use rsplot::egui::Color32;
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    let mut view = ScalarFieldView::new(&rs, 63);
    let fg = Color32::WHITE;
    let hl = Color32::from_rgb(179, 179, 0);
    view.set_interactive_mode(SceneInteractiveMode::Rotate);
    assert_eq!(view.cut_plane().stroke_color(), fg);
    assert_eq!(view.scene().foreground_color(), hl);
    view.set_interactive_mode(SceneInteractiveMode::PanPlane);
    assert_eq!(view.cut_plane().stroke_color(), hl);
    assert_eq!(view.scene().foreground_color(), fg);
}

/// A standalone cut plane starts nearest (silx `InterpolationMixIn`); the
/// ScalarFieldView's own plane starts linear (scene `CutPlane` primitive).
#[test]
fn view_cut_plane_starts_linear_while_the_bare_item_starts_nearest() {
    use rsplot::{CutPlane, ImageInterpolation};
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    let view = ScalarFieldView::new(&rs, 64);
    assert_eq!(view.cut_plane().interpolation(), ImageInterpolation::Linear);
    assert_eq!(CutPlane::new().interpolation(), ImageInterpolation::Nearest);
}

/// silx `CutPlane.setPoint(constraint=True)` clips the point into the data
/// bounding box; `constraint=False` leaves it where it was put.
#[test]
fn set_cut_plane_point_clips_into_the_data_bounds_like_silx() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    let mut view = ScalarFieldView::new(&rs, 64);
    assert!(view.set_data(&rs, &vec![1.0; 4 * 5 * 6], 4, 5, 6));
    view.set_cut_plane_point(Vec3::new(100.0, -3.0, 2.0), true);
    assert_eq!(view.cut_plane().plane().point(), Vec3::new(6.0, 0.0, 2.0));
    view.set_cut_plane_point(Vec3::new(100.0, -3.0, 2.0), false);
    assert_eq!(
        view.cut_plane().plane().point(),
        Vec3::new(100.0, -3.0, 2.0)
    );
}

/// silx `Isosurface.setAutoLevelFunction` rebuilds the surface at once: the
/// level reads back as the function's value on the field right after the call.
#[test]
fn setting_an_auto_level_recomputes_the_level_at_once() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    let mut view = ScalarFieldView::new(&rs, 63);
    let data: Vec<f32> = (0..8).map(|v| v as f32).collect();
    assert!(view.set_data(&rs, &data, 2, 2, 2));
    let i = view.add_isosurface(100.0, rsplot::egui::Color32::RED);
    assert!(view.set_isosurface_auto_level(i, rsplot::mean_plus_std));
    let level = view.isosurfaces()[i].level();
    assert!(level.is_finite());
    assert_eq!(level, rsplot::mean_plus_std(&data));
    assert!(view.isosurfaces()[i].is_auto_level());
    assert!(!view.set_isosurface_auto_level(i + 1, rsplot::mean_plus_std));
}
