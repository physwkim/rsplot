//! silx `StackView` centres "Axes selection:" and "Image index (Dim0):" on the same
//! row, so their glyphs share a baseline (capture: both end on y=511).

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use egui_kittest::wgpu::WgpuTestRenderer;
use rsplot::egui;
use rsplot::{Colormap, StackView};

#[test]
fn the_axes_selection_label_sits_on_the_browser_label_baseline() {
    let rs = crate::gpu::render_state();
    rsplot::install(&rs);
    let mut v = StackView::new(&rs, 0);
    v.set_volume(vec![0.0; 40], [10, 2, 2], Colormap::viridis(0.0, 1.0))
        .unwrap();
    let mut h = Harness::builder()
        .with_accessibility_check(false)
        .with_size(egui::vec2(700.0, 80.0))
        .with_pixels_per_point(1.0)
        .renderer(WgpuTestRenderer::from_render_state(rs))
        .build_ui(move |ui| v.show_frame_controls(ui));
    h.run();
    let axes = h.get_by_label("Axes selection:").rect();
    let browser = h.get_by_label("Image index (Dim0):").rect();
    assert_eq!(axes.center().y, browser.center().y, "{axes:?} {browser:?}");
}
