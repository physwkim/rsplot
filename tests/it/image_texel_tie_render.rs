//! Headless readback: an image samples the texel at the pixel centre silx
//! samples, not one moved by the GL tie shift. Needs a GPU (real or software).

use std::cell::RefCell;
use std::rc::Rc;

use egui_kittest::Harness;
use egui_kittest::wgpu::{WgpuTestRenderer, create_render_state, default_wgpu_setup};
use rsplot::egui;
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{Colormap, ColormapName, ImageSpec, PlotWidget, YAxis};

const W: usize = 400;
const H: usize = 300;

#[test]
fn a_texel_edge_just_above_a_pixel_centre_leaves_it_the_lower_texel() {
    let data = [0.0f32, 1.0];
    let cmap = Colormap::new(ColormapName::Gray, 0.0, 1.0);
    assert_lower_texel(ImageSpec::scalar(1, 2, &data, cmap));
}

#[test]
fn an_rgba_image_takes_the_same_texel() {
    let data = [[0, 0, 0, 255], [255, 255, 255, 255]];
    assert_lower_texel(ImageSpec::rgba(1, 2, &data));
}

/// Render `spec`'s two rows, black below data y = 0 and white above it.
fn assert_lower_texel(mut spec: ImageSpec<'_>) {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut plot = PlotWidget::new(&rs, 0);
    plot.set_show_colorbar(false);
    plot.set_graph_grid(false);
    plot.set_auto_reset_zoom(false);
    spec.origin = (0.0, -1000.0);
    spec.scale = (1.0, 1000.0);
    plot.add_image_spec(spec);
    plot.set_graph_x_limits(0.0, 1.0);
    plot.set_graph_y_limits(-100.0, 100.0, YAxis::Left);
    let app = Rc::new(RefCell::new(plot));
    let app_ui = app.clone();
    let mut harness = Harness::builder()
        .with_size(egui::vec2(W as f32 / 2.0, H as f32 / 2.0))
        .with_pixels_per_point(2.0)
        .renderer(WgpuTestRenderer::from_render_state(rs))
        .build_ui(move |ui| {
            app_ui.borrow_mut().show(ui);
        });
    harness.step();
    harness.step();
    // In points.
    let area = app.borrow().plot_bounds_in_pixels().unwrap();
    let height = f64::from(area.height() * 2.0);
    // One data unit per device pixel, with the edge 0.005 px above the centre
    // of the middle row.
    let row = (height / 2.0).floor();
    app.borrow_mut()
        .set_graph_y_limits(-(row + 0.505), height - (row + 0.505), YAxis::Left);
    harness.step();
    harness.step();
    let image = harness.render().expect("headless wgpu render");
    let col = (area.center().x * 2.0) as usize;
    let y = (f64::from(area.max.y * 2.0) - 1.0 - row) as usize;
    let raw = image.as_raw();
    let at = |y: usize| raw[(y * W + col) * 4];
    assert_eq!((at(y), at(y - 1)), (0, 255));
}
