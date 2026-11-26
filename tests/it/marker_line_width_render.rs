//! silx line widths are in points: `glLineWidth(width / 72 * dpi)`
//! (GLPlotCurve.py:490), so a 6 pt marker line is 8 px at 96 dpi logical.
//! Needs a GPU (real or software).

use std::cell::RefCell;
use std::rc::Rc;

use egui_kittest::Harness;
use egui_kittest::wgpu::{WgpuTestRenderer, create_render_state, default_wgpu_setup};
use rsplot::egui::{self, Color32};
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{Marker, PlotWidget, YAxis};

const W: usize = 400;
const H: usize = 300;

#[test]
fn vline_marker_width_is_in_points() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut plot = PlotWidget::new(&rs, 0);
    plot.add_marker_data(
        &Marker::vline(0.5)
            .with_color(Color32::RED)
            .with_line_width(6.0),
    );
    plot.set_show_colorbar(false);
    plot.set_graph_grid(false);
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
    let area = app.borrow().plot_bounds_in_pixels().unwrap();
    let row = area.center().y as usize;
    // Red on white: coverage = how far green dropped from 255.
    let coverage: f32 = (0..W)
        .map(|x| {
            let i = (row * W + x) * 4;
            if raw[i] > 200 {
                (255 - raw[i + 1]) as f32 / 255.0
            } else {
                0.0
            }
        })
        .sum();
    assert!(
        (7.5..=8.5).contains(&coverage),
        "6 pt line covers {coverage} px, want 8"
    );
}
