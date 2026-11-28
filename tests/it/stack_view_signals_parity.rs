//! silx `StackView.setColormap` / `setPerspective` / `setStack(perspective=)`.

use egui::Color32;
use egui_kittest::wgpu::{create_render_state, default_wgpu_setup};
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{Colormap, ColormapName, PlotInteractionMode, StackView};

fn view() -> StackView {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    StackView::new(&rs, 0)
}

#[test]
fn set_colormap_returns_to_zoom_mode_with_the_colormap_cursor_colour() {
    let mut v = view();
    v.set_interaction_mode(PlotInteractionMode::Pan);
    let cm = Colormap::autoscale(ColormapName::Gray);
    let [r, g, b, a] = cm.cursor_color;
    v.set_colormap(cm);
    assert_eq!(v.interaction_mode(), PlotInteractionMode::Zoom);
    assert_eq!(
        v.zoom_color(),
        Some(Color32::from_rgba_unmultiplied(r, g, b, a))
    );
}
