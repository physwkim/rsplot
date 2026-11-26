//! silx `Plot1D`/`Plot2D` start with no grid, no kept aspect ratio and an
//! upward Y axis (`PlotWindow.py` only sets the toolbar buttons' visibility;
//! `silx.config.DEFAULT_PLOT_IMAGE_Y_AXIS_ORIENTATION` is "upward").

use egui_kittest::wgpu::{create_render_state, default_wgpu_setup};
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{Plot1D, Plot2D};

fn rs() -> rsplot::egui_wgpu::RenderState {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    rs
}

#[test]
fn plot1d_starts_without_grid() {
    let p = Plot1D::new(&rs(), 0);
    assert!(!p.graph_grid());
    assert!(!p.is_keep_data_aspect_ratio());
    assert!(!p.is_y_inverted());
}

#[test]
fn plot2d_starts_without_aspect_lock_or_y_inversion() {
    let p = Plot2D::new(&rs(), 0);
    assert!(!p.graph_grid());
    assert!(!p.is_keep_data_aspect_ratio());
    assert!(!p.is_y_inverted());
}
