//! The plot's built-in default image colormap is gray with linear
//! normalization — silx `PlotWidget.setDefaultColormap(None)` builds
//! `Colormap(name=silx.config.DEFAULT_COLORMAP_NAME, normalization="linear")`
//! with `DEFAULT_COLORMAP_NAME = "gray"` (PlotWidget.py:3056-3062,
//! _config.py:58). Constructing a `PlotWidget` needs a wgpu render state
//! (real or software).

use egui_kittest::wgpu::{create_render_state, default_wgpu_setup};
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{Colormap, ColormapName, Normalization, Plot2D, PlotWidget};

#[test]
fn plot_default_image_colormap_is_gray_linear() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);

    let plot = PlotWidget::new(&rs, 0);
    let cm = plot.default_colormap();
    assert_eq!(cm.normalization, Normalization::Linear);
    // The LUT is the gray black-to-white ramp (silx `_create_colormap_lut`
    // for "gray": [i, i, i, 255]) — not viridis.
    assert_eq!(cm.lut, Colormap::new(ColormapName::Gray, 0.0, 1.0).lut);
    assert_eq!(cm.lut[0], [0u8, 0, 0, 255]);
    assert_eq!(cm.lut[255], [255u8, 255, 255, 255]);
    assert_ne!(cm.lut, Colormap::viridis(0.0, 1.0).lut);

    // Plot2D inherits the same default (silx Plot2D also uses
    // DEFAULT_COLORMAP_NAME).
    let plot2d = Plot2D::new(&rs, 1);
    assert_eq!(
        plot2d.default_colormap().lut,
        Colormap::new(ColormapName::Gray, 0.0, 1.0).lut
    );
}

/// An image added with no colormap spans black to white over its own data
/// range (values outside 0..1), as silx's autoscale default does. Needs a GPU.
#[test]
fn image_without_a_colormap_spans_black_to_white_over_its_data() {
    use egui_kittest::Harness;
    use egui_kittest::wgpu::WgpuTestRenderer;
    use rsplot::{YAxis, egui};
    use std::cell::RefCell;
    use std::rc::Rc;

    const W: usize = 400;
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut plot = PlotWidget::new(&rs, 0);
    plot.add_image_default(3, 1, &[10.0, 20.0, 30.0]);
    plot.set_show_colorbar(false);
    plot.set_auto_reset_zoom(false);
    plot.set_graph_x_limits(0.0, 3.0);
    plot.set_graph_y_limits(0.0, 1.0, YAxis::Left);
    let app = Rc::new(RefCell::new(plot));
    let app_ui = app.clone();
    let mut harness = Harness::builder()
        .with_size(egui::vec2(W as f32, 300.0))
        .with_pixels_per_point(1.0)
        .renderer(WgpuTestRenderer::from_render_state(rs))
        .build_ui(move |ui| {
            app_ui.borrow_mut().show(ui);
        });
    harness.step();
    harness.step();
    let image = harness.render().expect("headless wgpu render");
    let raw = image.as_raw();
    let grey = |x: f64| {
        let p = app.borrow().data_to_pixel(x, 0.5, YAxis::Left).unwrap();
        raw[(p.y.round() as usize * W + p.x.round() as usize) * 4]
    };
    let (low, mid, high) = (grey(0.5), grey(1.5), grey(2.5));
    assert!(low <= 5, "the minimum is black, got {low}");
    assert!(high >= 250, "the maximum is white, got {high}");
    assert!(
        (120..=135).contains(&mid),
        "the midpoint is mid grey, got {mid}"
    );
}
