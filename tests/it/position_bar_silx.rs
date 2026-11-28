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

/// Qt's rule (PositionInfo.py:36, :128): a field is the bold label's width,
/// a 6 px gap, the value box and a 6 px gap; the box is the wider of the text
/// and the ink width of 14 `#`.
#[test]
fn a_field_is_label_gap_value_box_gap() {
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
    let y = h.get_by_label("Y:").rect();
    let font = egui::TextStyle::Body.resolve(&h.ctx.global_style());
    let (ink, text) = h.ctx.fonts_mut(|f| {
        let hashes = f.layout_no_wrap("#".repeat(14), font.clone(), egui::Color32::BLACK);
        let g = &hashes.rows[0].glyphs;
        let (a, b) = (g.first().unwrap(), g.last().unwrap());
        let ink = b.pos.x + b.uv_rect.offset.x + b.uv_rect.size.x - (a.pos.x + a.uv_rect.offset.x);
        let text = f
            .layout_no_wrap("------".into(), font, egui::Color32::BLACK)
            .size()
            .x;
        (ink, text)
    });
    let box_width = ink.max(text);
    assert!(
        ((y.min.x - x.min.x) - (x.width() + 6.0 + box_width + 6.0)).abs() < 0.01,
        "{x:?} {y:?} box {box_width}"
    );
}
