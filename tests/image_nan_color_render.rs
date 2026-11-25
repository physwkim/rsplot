//! Headless readback: a NaN sample takes the colormap's `nan_color` (silx
//! default: transparent white), never the LUT's low color. Needs a GPU (real
//! or software).

use std::cell::RefCell;
use std::rc::Rc;

use egui_kittest::Harness;
use egui_kittest::wgpu::{WgpuTestRenderer, create_render_state, default_wgpu_setup};
use rsplot::egui;
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{Colormap, ColormapName, PlotWidget, YAxis};

const W: usize = 400;
const H: usize = 300;

/// Render `cmap` (or nothing) over `[10, NaN, 20]` (view `[0, 2] x [0, 1]`) and return the
/// RGB at the centre of the NaN pixel.
fn nan_pixel(cmap: Option<Colormap>) -> [u8; 3] {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut plot = PlotWidget::new(&rs, 0);
    plot.set_show_colorbar(false);
    plot.set_auto_reset_zoom(false);
    if let Some(cmap) = cmap {
        plot.add_image(3, 1, &[10.0, f32::NAN, 20.0], cmap);
    }
    plot.set_graph_x_limits(0.0, 2.0);
    plot.set_graph_y_limits(0.0, 1.0, YAxis::Left);
    let app = Rc::new(RefCell::new(plot));
    let app_ui = app.clone();
    let mut harness = Harness::builder()
        .with_size(egui::vec2(W as f32, H as f32))
        .with_pixels_per_point(1.0)
        .renderer(WgpuTestRenderer::from_render_state(rs))
        .build_ui(move |ui| {
            app_ui.borrow_mut().show(ui);
        });
    harness.step();
    harness.step();
    let image = harness.render().expect("headless wgpu render");
    let p = app
        .borrow()
        .data_to_pixel(1.5, 0.5, YAxis::Left)
        .expect("display transform cached after render");
    let (px, py) = (p.x.round() as usize, p.y.round() as usize);
    let raw = image.as_raw();
    let i = (py * W + px) * 4;
    [raw[i], raw[i + 1], raw[i + 2]]
}

#[test]
fn default_nan_color_leaves_the_pixel_transparent() {
    // The gray LUT's low color is black; a transparent nan_color shows the
    // plot background, as if no image were there.
    let bare = nan_pixel(None);
    let rgb = nan_pixel(Some(Colormap::autoscale(ColormapName::Gray)));
    assert_eq!(rgb, bare, "NaN pixel must show the background");
}

#[test]
fn explicit_nan_color_fills_the_pixel() {
    let cmap = Colormap::autoscale(ColormapName::Gray).with_nan_color([255, 0, 0, 255]);
    let rgb = nan_pixel(Some(cmap));
    assert!(
        rgb[0] > 240 && rgb[1] < 15 && rgb[2] < 15,
        "NaN pixel must be nan_color red: {rgb:?}"
    );
}
