//! `ScatterView::show` draws the position-info bar itself, below the plot and
//! its colorbar (silx ScatterView.py:109: the bar spans both grid columns).

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use egui_kittest::wgpu::{WgpuTestRenderer, create_render_state, default_wgpu_setup};
use rsplot::egui;
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{Colormap, ScatterView};

#[test]
fn show_draws_the_position_info_bar_inside_the_frame() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut v = ScatterView::new(&rs, 0);
    v.set_data(
        &[0.0, 5.0, 10.0],
        &[0.0, 5.0, 10.0],
        &[0.0, 0.5, 1.0],
        Colormap::viridis(0.0, 1.0),
    )
    .unwrap();
    let renderer = WgpuTestRenderer::from_render_state(rs.clone());
    let size = egui::vec2(700.0, 500.0);
    let mut h = Harness::builder()
        .with_size(size)
        .renderer(renderer)
        .build_ui(move |ui| {
            v.show(ui);
        });
    h.run();
    for label in ["X:", "Y:", "Data:", "Index:"] {
        let rect = h.get_by_label(label).rect();
        assert!(
            rect.bottom() <= size.y,
            "{label} bar is cut off at {}",
            rect.bottom()
        );
    }
}
