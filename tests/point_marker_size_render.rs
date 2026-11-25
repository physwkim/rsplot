//! silx sizes are in points: a 12 pt circle marker is drawn 12/72*96 = 16
//! logical px across (GLPlotCurve.py:897). Needs a GPU (real or software).

use std::cell::RefCell;
use std::rc::Rc;

use egui_kittest::Harness;
use egui_kittest::wgpu::{WgpuTestRenderer, create_render_state, default_wgpu_setup};
use rsplot::egui::{self, Color32};
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{Marker, PlotWidget, Symbol, YAxis};

const W: usize = 400;
const H: usize = 300;

#[test]
fn point_marker_extent_is_size_in_points_at_96_dpi() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut plot = PlotWidget::new(&rs, 0);
    plot.add_marker_data(
        &Marker::point(0.5, 0.5)
            .with_color(Color32::RED)
            .with_symbol(Symbol::Square)
            .with_symbol_size(12.0),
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
    let red = |x: usize| {
        let i = (row * W + x) * 4;
        raw[i] > 150 && raw[i + 1] < 100 && raw[i + 2] < 100
    };
    let width = (0..W).filter(|&x| red(x)).count();
    assert!(
        (15..=17).contains(&width),
        "12 pt square spans {width} px, want 16"
    );
}

#[test]
fn add_point_marker_defaults_to_silx_10_pt() {
    // silx Marker `_DEFAULT_SYMBOL_SIZE = 10.0` (items/marker.py:254): a
    // 10 pt square is 13.33 logical px across.
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut plot = PlotWidget::new(&rs, 0);
    plot.add_point_marker(0.5, 0.5, Color32::RED, Symbol::Square);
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
    let width = (0..W)
        .filter(|&x| {
            let i = (row * W + x) * 4;
            raw[i] > 150 && raw[i + 1] < 100 && raw[i + 2] < 100
        })
        .count();
    assert!(
        (13..=14).contains(&width),
        "10 pt square spans {width} px, want 13.3"
    );
}
