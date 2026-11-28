//! silx `ImageView` defaults (ImageView.py, PlotWindow.py): a `PlotWindow`, not
//! a `Plot2D` — hidden colorbar, "X"/"Y" axis labels, keep-aspect off.

use egui_kittest::wgpu::{create_render_state, default_wgpu_setup};
use rsplot::egui_wgpu::RendererOptions;
use rsplot::ImageView;

fn view() -> ImageView {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    ImageView::new(&rs, 0)
}

#[test]
fn the_image_does_not_keep_its_aspect_ratio_by_default() {
    assert!(!view().image_plot().is_keep_data_aspect_ratio());
}

