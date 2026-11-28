//! silx `ImageView` defaults (ImageView.py, PlotWindow.py): a `PlotWindow`, not
//! a `Plot2D` — hidden colorbar, "X"/"Y" axis labels, keep-aspect off.

use egui_kittest::wgpu::{create_render_state, default_wgpu_setup};
use rsplot::ImageView;
use rsplot::egui_wgpu::RendererOptions;

fn view() -> ImageView {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    ImageView::new(&rs, 0)
}

#[test]
fn the_colorbar_is_hidden_by_default() {
    assert!(!view().show_colorbar());
}
