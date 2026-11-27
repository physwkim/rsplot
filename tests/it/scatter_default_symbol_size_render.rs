//! silx config.DEFAULT_PLOT_SYMBOL_SIZE is 6 pt (items/core.py:778), which
//! `add_scatter` must use: a 6 pt circle is 8 logical px across.
//! Needs a GPU (real or software).

use std::cell::RefCell;
use std::rc::Rc;

use egui_kittest::Harness;
use egui_kittest::wgpu::{WgpuTestRenderer, create_render_state, default_wgpu_setup};
use rsplot::egui;
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{Colormap, ColormapName, PlotWidget, YAxis};

const W: usize = 400;
const H: usize = 300;

#[test]
fn add_scatter_default_symbol_size_is_silx_6_pt() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut plot = PlotWidget::new(&rs, 0);
    plot.add_scatter(
        &[0.5],
        &[0.5],
        &[1.0],
        Some(&Colormap::new(ColormapName::Red, 0.0, 1.0)),
    );
    plot.set_show_colorbar(false);
    plot.set_auto_reset_zoom(false);
    plot.set_graph_x_limits(0.0, 1.0);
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
    let raw = image.as_raw();
    let c = app.borrow().data_to_pixel(0.5, 0.5, YAxis::Left).unwrap();
    let row = c.y.round() as usize;
    // silx anti-aliases the rim over 1 px (alpha = size * (0.5 - r)), so the
    // chord of an 8 px circle sums to 7 px of coverage; a 6 px one would give 5.
    let width: f32 = (0..W)
        .map(|x| {
            let i = (row * W + x) * 4;
            (f32::from(raw[i]) - f32::from(raw[i + 1])) / 255.0
        })
        .sum();
    assert!(
        (6.5..=7.5).contains(&width),
        "6 pt circle chord covers {width} px, want 7 (8 px circle)"
    );
}
