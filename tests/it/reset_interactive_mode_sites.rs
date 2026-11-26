//! Tools that end by silx `resetInteractiveMode()` return to the last zoom or
//! pan mode, not to what was active when they started.

use egui_kittest::wgpu::{create_render_state, default_wgpu_setup};
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{PlotInteractionMode, PlotWidget};

#[test]
fn disarming_the_ruler_returns_to_the_last_zoom_or_pan_mode() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    let mut plot = PlotWidget::new(&rs, 0);
    plot.set_interaction_mode(PlotInteractionMode::Pan);
    plot.set_interaction_mode(PlotInteractionMode::Select);
    plot.set_ruler_active(true);
    plot.set_ruler_active(false);
    assert_eq!(plot.interaction_mode(), PlotInteractionMode::Pan);
}
