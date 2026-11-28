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

#[test]
fn disarming_the_scatter_profile_returns_to_the_last_zoom_or_pan_mode() {
    use rsplot::ScatterView;
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    let mut view = ScatterView::new(&rs, 0);
    view.set_interaction_mode(PlotInteractionMode::Pan);
    view.set_profile_mode(true);
    view.set_profile_mode(false);
    assert_eq!(view.interaction_mode(), PlotInteractionMode::Pan);
}

#[test]
fn deselecting_the_mask_tool_returns_to_the_last_zoom_or_pan_mode() {
    use egui_kittest::Harness;
    use egui_kittest::wgpu::WgpuTestRenderer;
    use rsplot::egui;
    use rsplot::{MaskTool, Plot2D};
    use std::cell::RefCell;
    use std::rc::Rc;
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let plot = Rc::new(RefCell::new(Plot2D::new(&rs, 0)));
    let app = plot.clone();
    let mut h = Harness::builder()
        .with_size(egui::vec2(400.0, 300.0))
        .renderer(WgpuTestRenderer::from_render_state(rs))
        .build_ui(move |ui| {
            app.borrow_mut().show(ui);
        });
    plot.borrow_mut()
        .try_add_default_image(2, 2, &[0.0; 4])
        .unwrap();
    plot.borrow_mut()
        .set_interaction_mode(PlotInteractionMode::Pan);
    plot.borrow_mut().set_mask_tools_open(true);
    plot.borrow_mut().mask_mut().active_tool = MaskTool::Pencil;
    h.step();
    assert_eq!(
        plot.borrow().interaction_mode(),
        PlotInteractionMode::MaskDraw
    );
    plot.borrow_mut().mask_mut().active_tool = MaskTool::None;
    h.step();
    assert_eq!(plot.borrow().interaction_mode(), PlotInteractionMode::Pan);
}
