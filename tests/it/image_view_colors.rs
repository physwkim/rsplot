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
