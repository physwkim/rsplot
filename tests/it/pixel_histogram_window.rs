//! The pixel-intensity histogram window is a real `Plot1D` with axes and a
//! histogram item (silx `PixelIntensitiesHistoAction` / `HistogramWidget`).

use egui_kittest::Harness;
use egui_kittest::wgpu::{WgpuTestRenderer, create_render_state, default_wgpu_setup};
use rsplot::egui;
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{Plot2D, PlotItemKind};
use std::cell::RefCell;
use std::rc::Rc;

#[test]
fn the_window_plots_the_histogram_in_a_plot1d_with_axis_labels() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut plot = Plot2D::new(&rs, 0);
    let data: Vec<f32> = (0..64).map(|i| i as f32).collect();
    plot.add_default_image(8, 8, &data);
    assert!(plot.pixel_histogram_plot().is_none());
    plot.set_pixel_histogram_open(true);
    let app = Rc::new(RefCell::new(plot));
    let ui_app = app.clone();
    let mut h = Harness::builder()
        .with_size(egui::vec2(700.0, 600.0))
        .with_pixels_per_point(1.0)
        .renderer(WgpuTestRenderer::from_render_state(rs))
        .build_ui(move |ui| {
            ui_app.borrow_mut().show_pixel_histogram_toolbar(ui);
        });
    h.step();
    h.step();
    let app = app.borrow();
    let histo = app.pixel_histogram_plot().expect("the window plot");
    assert_eq!(histo.graph_x_label(), Some("Value"));
    assert_eq!(histo.graph_y_label(rsplot::YAxis::Left), Some("Count"));
    let handles = histo.items_back_to_front();
    assert_eq!(handles.len(), 1);
    assert_eq!(histo.item_kind(handles[0]), Some(PlotItemKind::Histogram));
}
