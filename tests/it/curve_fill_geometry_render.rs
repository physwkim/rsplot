//! A curve fill covers what silx's `_Fill2D` covers (GLPlotCurve.py). The
//! expected points are the even-odd coverage of the triangle strip silx builds
//! for the same data. Needs a GPU (real or software).

use std::cell::RefCell;
use std::rc::Rc;

use egui_kittest::Harness;
use egui_kittest::wgpu::{WgpuTestRenderer, create_render_state, default_wgpu_setup};
use rsplot::egui::{self, Color32};
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{CurveSpec, PlotWidget, YAxis};

const W: usize = 400;
const H: usize = 300;

/// Render a red filled curve (baseline 0) and check each data point of
/// `probes` for fill.
fn assert_fill(x: &[f64], y: &[f64], probes: &[((f64, f64), bool)]) {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut plot = PlotWidget::new(&rs, 0);
    let mut spec = CurveSpec::new(x, y, Color32::RED);
    spec.fill = true;
    plot.add_curve_spec(spec);
    plot.set_show_colorbar(false);
    plot.set_graph_grid(false);
    plot.set_auto_reset_zoom(false);
    plot.set_graph_x_limits(0.0, 10.0);
    plot.set_graph_y_limits(-6.0, 6.0, YAxis::Left);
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
    for &((px, py), filled) in probes {
        let col = (f64::from(area.min.x) + px / 10.0 * f64::from(area.width())) as usize;
        let row = (f64::from(area.max.y) - (py + 6.0) / 12.0 * f64::from(area.height())) as usize;
        let i = (row * W + col) * 4;
        let rgb = &raw[i..i + 3];
        assert_eq!(
            rgb[0] > 200 && rgb[1] < 100,
            filled,
            "at ({px}, {py}): rgb = {rgb:?}"
        );
    }
}

/// silx splits the fill at NaN, so neither segment touching a NaN is filled.
#[test]
fn fill_breaks_on_both_sides_of_a_nan() {
    assert_fill(
        &[0.0, 2.0, 4.0, 6.0, 8.0],
        &[4.0, 4.0, f64::NAN, 4.0, 4.0],
        &[
            ((1.0, 1.0), true),
            ((2.5, 0.5), false),
            ((3.5, 0.5), false),
            ((4.5, 0.5), false),
            ((5.5, 0.5), false),
            ((7.0, 1.0), true),
        ],
    );
}

/// silx's two triangles of a segment crossing the baseline overlap, and its
/// stencil leaves the overlap empty: a bow tie meeting at the crossing.
#[test]
fn fill_meets_the_baseline_where_a_segment_crosses_it() {
    assert_fill(
        &[0.0, 10.0],
        &[5.0, -5.0],
        &[
            ((1.0, 2.0), true),
            ((3.0, -0.7), false),
            ((5.0, -1.0), false),
            ((5.0, 1.0), false),
            ((7.0, -1.0), true),
            ((9.0, -2.0), true),
        ],
    );
}

/// Where a curve's x goes back on itself, silx's stencil empties the area two
/// segments both cover.
#[test]
fn fill_is_empty_where_two_segments_cover_it() {
    assert_fill(
        &[1.0, 9.0, 9.0, 1.0],
        &[2.0, 2.0, 6.0, 6.0],
        &[
            ((4.0, 0.5), false),
            ((6.0, 1.7), false),
            ((5.0, 4.0), true),
            ((4.0, 2.5), true),
        ],
    );
}
