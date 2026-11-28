//! A fresh StackView labels its axes "Dimension 2" / "Dimension 1" (silx `__updatePlotLabels`).

use egui_kittest::wgpu::{create_render_state, default_wgpu_setup};
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{Colormap, StackView, YAxis};

#[test]
fn a_new_stack_view_labels_its_axes_by_dimension() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut v = StackView::new(&rs, 0);
    assert_eq!(v.graph_x_label(), Some("Dimension 2"));
    assert_eq!(v.graph_y_label(YAxis::Left), Some("Dimension 1"));
    v.set_volume(vec![0.0; 40], [10, 2, 2], Colormap::viridis(0.0, 1.0))
        .unwrap();
    assert_eq!(v.graph_x_label(), Some("Dimension 2"));
    assert_eq!(v.graph_y_label(YAxis::Left), Some("Dimension 1"));
}
