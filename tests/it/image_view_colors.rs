//! silx `ImageView.setBackgroundColor`, `setDataBackgroundColor`,
//! `setForegroundColor` and `setGridColor` also colour the two side
//! histogram plots.

use egui_kittest::wgpu::{create_render_state, default_wgpu_setup};
use rsplot::egui::Color32;
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{ImageHistogramAxis, ImageView};

#[test]
fn the_colors_reach_the_side_histograms() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    let mut view = ImageView::new(&rs, 0);
    let (fg, grid) = (Color32::RED, Color32::GREEN);
    let (bg, data_bg) = (Color32::BLUE, Color32::YELLOW);
    view.set_foreground_colors(fg, grid);
    view.set_background_colors(bg, data_bg);
    for plot in [
        &**view.image_plot(),
        view.histogram_plot(ImageHistogramAxis::X),
        view.histogram_plot(ImageHistogramAxis::Y),
    ] {
        assert_eq!(plot.foreground_color(), Some(fg));
        assert_eq!(plot.grid_color(), Some(grid));
        assert_eq!(plot.data_background_color(), data_bg);
    }
}

#[test]
fn set_colormap_replaces_the_colormap_and_returns_to_zoom() {
    use rsplot::{Colormap, PlotInteractionMode};
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    let mut view = ImageView::new(&rs, 0);
    view.set_image(2, 2, &[0.0, 1.0, 2.0, 3.0], Colormap::viridis(0.0, 3.0))
        .unwrap();
    view.image_plot_mut()
        .set_interaction_mode(PlotInteractionMode::Pan);
    let cmap = Colormap::viridis(1.0, 2.0);
    view.set_colormap(cmap.clone());
    assert_eq!(*view.colormap(), cmap);
    assert_eq!(
        view.image_plot().interaction_mode(),
        PlotInteractionMode::Zoom
    );
}
