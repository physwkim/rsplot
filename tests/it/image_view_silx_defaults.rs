//! silx `ImageView` defaults (ImageView.py, PlotWindow.py): a `PlotWindow`, not
//! a `Plot2D` — hidden colorbar, "X"/"Y" axis labels, keep-aspect off.

use egui_kittest::wgpu::{create_render_state, default_wgpu_setup};
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{ImageView, YAxis};

fn view() -> ImageView {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    ImageView::new(&rs, 0)
}

#[test]
fn the_axis_labels_default_to_x_and_y() {
    let v = view();
    assert_eq!(v.image_plot().graph_x_label(), Some("X"));
    assert_eq!(v.image_plot().graph_y_label(YAxis::Left), Some("Y"));
}
