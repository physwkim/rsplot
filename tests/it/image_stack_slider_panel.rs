//! silx `ImageStack` docks the slider/browser at the bottom as a plain
//! `QWidget` row: window grey, no rule above it.

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use egui_kittest::wgpu::{WgpuTestRenderer, create_render_state, default_wgpu_setup};
use rsplot::ImageStack;
use rsplot::egui;
use rsplot::egui_wgpu::RendererOptions;

#[test]
fn the_slider_row_has_no_rule_above_it() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut stack = ImageStack::new(&rs, 0);
    stack.set_sources((0..4).map(|_| "2x2".to_string()).collect());
    let mut h = Harness::builder()
        .with_size(egui::vec2(500.0, 400.0))
        .with_pixels_per_point(1.0)
        .renderer(WgpuTestRenderer::from_render_state(rs))
        .build_ui(move |ui| {
            stack.ui(ui);
        });
    h.ctx.set_visuals(rsplot::widget::palette::fusion_visuals());
    h.step();
    h.step();
    let img = h.render().expect("headless wgpu render");
    let first = h.get_by_label("first").rect();
    let rule = egui::Color32::from_gray(171);
    for dy in 1..=12 {
        let p = img.get_pixel(12, (first.min.y - dy as f32) as u32);
        assert_ne!(
            [p[0], p[1], p[2]],
            [rule.r(), rule.g(), rule.b()],
            "rule {dy} px above the buttons"
        );
    }
}
