//! The position bar is silx `PositionInfo`: labels with zero margins, one
//! 17 px row (w5/plot2d_image.silx.png rows 503..520, text from x=0).

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use egui_kittest::wgpu::{WgpuTestRenderer, create_render_state, default_wgpu_setup};
use rsplot::Plot2D;
use rsplot::egui;
use rsplot::egui_wgpu::RendererOptions;

#[test]
fn the_bar_has_no_margin_around_its_labels() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut plot = Plot2D::new(&rs, 0);
    plot.try_add_default_image(8, 6, &[0.5; 48]).unwrap();
    let mut h = Harness::builder()
        .with_size(egui::vec2(700.0, 520.0))
        .with_pixels_per_point(1.0)
        .renderer(WgpuTestRenderer::from_render_state(rs))
        .build_ui(move |ui| {
            plot.show_with_toolbar(ui);
        });
    h.ctx.set_visuals(rsplot::widget::palette::fusion_visuals());
    h.run();
    let x = h.get_by_label("X:").rect();
    // The harness root ui has an 8 px margin on every side.
    assert_eq!(x.min.x, 8.0);
    // The 15 px label is centred in the 17 px row that ends at the margin.
    assert_eq!(x.min.y, 520.0 - 8.0 - 17.0 + 1.0, "{x:?}");
}
