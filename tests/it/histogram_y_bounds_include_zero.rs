//! silx `Histogram._getBounds` (items/histogram.py:239-246): on a linear y axis
//! the y bounds are `min(0, min(values)), max(0, max(values))`; a log y axis
//! keeps only the positive values.
//! Needs a GPU (real or software).

use egui_kittest::wgpu::{create_render_state, default_wgpu_setup};
use rsplot::egui::Color32;
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{PlotWidget, YAxis};

fn plot() -> PlotWidget {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    PlotWidget::new(&rs, 0)
}

const EDGES: [f64; 5] = [0.0, 1.0, 2.0, 3.0, 4.0];
const COUNTS: [f64; 4] = [6.0, 7.0, 9.0, 8.0];

#[test]
fn linear_y_histogram_bounds_include_zero() {
    let mut p = plot();
    p.add_histogram(&EDGES, &COUNTS, Color32::GREEN).unwrap();
    p.reset_zoom();
    assert_eq!(p.y_limits(YAxis::Left).unwrap(), (0.0, 9.0));
}

#[test]
fn log_y_histogram_bounds_stay_positive() {
    let mut p = plot();
    p.set_y_log(true);
    p.add_histogram(&EDGES, &COUNTS, Color32::GREEN).unwrap();
    p.reset_zoom();
    assert_eq!(p.y_limits(YAxis::Left).unwrap(), (6.0, 9.0));
}

#[test]
fn leaving_log_y_restores_zero_in_histogram_bounds() {
    let mut p = plot();
    p.set_y_log(true);
    p.add_histogram(&EDGES, &COUNTS, Color32::GREEN).unwrap();
    p.set_y_log(false);
    p.reset_zoom();
    assert_eq!(p.y_limits(YAxis::Left).unwrap(), (0.0, 9.0));
}

#[test]
fn histogram_is_not_filled_by_default() {
    let mut p = plot();
    let h = p.add_histogram(&EDGES, &COUNTS, Color32::GREEN).unwrap();
    assert!(!p.curve_data(h).unwrap().fill);
    assert!(p.set_curve_fill(h, true));
    assert!(p.curve_data(h).unwrap().fill);
}
