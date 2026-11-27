//! `Plot1D` carries silx's `PositionInfo` bar below the plot
//! (PlotWindow.py:280-293) with X/Y columns. Needs a GPU.

use std::cell::RefCell;
use std::rc::Rc;

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use egui_kittest::wgpu::{WgpuTestRenderer, create_render_state, default_wgpu_setup};
use rsplot::Plot1D;
use rsplot::egui;
use rsplot::egui_wgpu::RendererOptions;

#[test]
fn plot1d_shows_the_xy_position_bar() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut plot = Plot1D::new(&rs, 0);
    plot.add_curve(&[0.0, 1.0, 2.0], &[0.0, 1.0, 4.0], egui::Color32::RED);
    let app = Rc::new(RefCell::new(plot));
    let app_ui = app.clone();
    let mut h = Harness::builder()
        .with_size(egui::vec2(500.0, 400.0))
        .renderer(WgpuTestRenderer::from_render_state(rs))
        .build_ui(move |ui| {
            app_ui.borrow_mut().show(ui);
        });
    h.step();
    h.step();
    assert!(h.query_by_label("X:").is_some(), "X column");
    assert!(h.query_by_label("Y:").is_some(), "Y column");
    assert!(h.query_by_label("Data:").is_none(), "no image columns");
}
