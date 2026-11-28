//! A new ScatterView carries the axis labels "X" and "Y" (silx
//! PlotWidget.__init__ calls setGraphXLabel()/setGraphYLabel() with defaults).

use egui_kittest::wgpu::{create_render_state, default_wgpu_setup};
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{ScatterView, YAxis};

#[test]
fn new_scatter_view_has_default_axis_labels() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let v = ScatterView::new(&rs, 0);
    assert_eq!(v.graph_x_label(), Some("X"));
    assert_eq!(v.graph_y_label(YAxis::Left), Some("Y"));
}
