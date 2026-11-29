//! A print or preview snapshot is taken at the plot's size on screen (silx
//! `saveGraph` renders at the current widget size). Needs a GPU.

use std::cell::RefCell;
use std::rc::Rc;

use egui_kittest::Harness;
use egui_kittest::wgpu::{WgpuTestRenderer, create_render_state, default_wgpu_setup};
use rsplot::Plot1D;
use rsplot::egui;
use rsplot::egui_wgpu::RendererOptions;

#[test]
fn the_snapshot_size_follows_the_shown_data_area() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let plot = Rc::new(RefCell::new(Plot1D::new(&rs, 0)));
    assert_eq!(plot.borrow().snapshot_size(), (1024, 768));
    let app = plot.clone();
    let mut h = Harness::builder()
        .with_size(egui::vec2(500.0, 400.0))
        .with_pixels_per_point(1.0)
        .renderer(WgpuTestRenderer::from_render_state(rs))
        .build_ui(move |ui| {
            app.borrow_mut().show(ui);
        });
    for size in [egui::vec2(500.0, 400.0), egui::vec2(800.0, 300.0)] {
        h.set_size(size);
        h.step();
        h.step();
        let area = plot.borrow().plot_bounds_in_pixels().expect("data area");
        let expected = (area.width().round() as u32, area.height().round() as u32);
        assert_eq!(plot.borrow().snapshot_size(), expected);
    }
}
