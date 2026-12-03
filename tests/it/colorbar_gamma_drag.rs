//! A colorbar Gamma-marker drag is applied to the active image's colormap gamma
//! (silx `ColormapDialog._histogramRangeMoving` -> `setGamma`).

use rsplot::{Colormap, ImageSpec, Normalization, PlotWidget};

#[test]
fn set_active_image_gamma_updates_the_colormap_and_keeps_the_levels() {
    let rs = crate::gpu::render_state();
    rsplot::install(&rs);
    let mut plot = PlotWidget::new(&rs, 0);
    let pixels = [1.0f32, 2.0, 3.0, 4.0, 5.0, 6.0];
    let mut cm = Colormap::viridis(1.0, 6.0);
    cm.normalization = Normalization::Gamma;
    let handle = plot.add_image_spec(ImageSpec::scalar(3, 2, &pixels, cm));
    plot.set_active_image(Some(handle));

    assert!(plot.set_active_image_gamma(2.5));
    let cm = plot.colorbar_colormap().expect("colorbar colormap");
    assert_eq!(cm.gamma, 2.5);
    assert_eq!((cm.vmin, cm.vmax), (1.0, 6.0));
}
