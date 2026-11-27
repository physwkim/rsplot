//! A complex item of a plot and a `ComplexImageView` derive the displayed
//! image from the same code: for every mode they show the same pixels.

use egui_kittest::wgpu::{create_render_state, default_wgpu_setup};
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{ComplexImageView, PlotWidget};

#[test]
fn a_plot_item_and_a_view_display_the_same_image_in_every_mode() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let data: Vec<(f32, f32)> = (0..12)
        .map(|i| (i as f32 - 5.0, (i * i) as f32 % 7.0 - 3.0))
        .collect();
    let mut plot = PlotWidget::new(&rs, 0);
    let handle = plot.add_complex_image(4, 3, &data).expect("valid size");
    let mut view = ComplexImageView::new(&rs, 1);
    view.set_data(4, 3, &data).expect("valid size");
    for &mode in ComplexImageView::supported_complex_modes() {
        assert!(plot.set_complex_mode(handle, mode));
        view.set_mode(mode);
        assert_eq!(
            plot.complex_displayed_data(handle),
            Some(view.displayed_data()),
            "{mode:?}"
        );
    }
}
