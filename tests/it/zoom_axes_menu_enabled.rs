//! silx `ZoomModeAction.isAxesMenuEnabled` / `setAxesMenuEnabled`
//! (mode.py:70-76): off by default, `Plot1D` switches it on.

use egui_kittest::wgpu::{create_render_state, default_wgpu_setup};
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{Plot1D, PlotWidget};

#[test]
fn axes_menu_is_off_by_default_and_on_for_plot1d() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut plot = PlotWidget::new(&rs, 0);
    assert!(!plot.is_axes_menu_enabled());
    plot.set_axes_menu_enabled(true);
    assert!(plot.is_axes_menu_enabled());
    plot.set_axes_menu_enabled(false);
    assert!(!plot.is_axes_menu_enabled());

    let mut plot1d = Plot1D::new(&rs, 1);
    assert!(plot1d.is_axes_menu_enabled());
    plot1d.set_axes_menu_enabled(false);
    assert!(!plot1d.is_axes_menu_enabled());
}
