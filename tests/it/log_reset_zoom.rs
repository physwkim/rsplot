//! silx `getDataRange` drops points a log axis cannot show — from both of the
//! point's coordinates — so a reset on a log axis fits the plottable points.

use egui_kittest::wgpu::{create_render_state, default_wgpu_setup};
use rsplot::egui::Color32;
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{PlotWidget, YAxis};

fn plot() -> PlotWidget {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    PlotWidget::new(&rs, 0)
}

fn close(a: (f64, f64), b: (f64, f64)) {
    assert!(
        (a.0 - b.0).abs() < 1e-9 * b.0.abs().max(1.0),
        "{a:?} vs {b:?}"
    );
    assert!(
        (a.1 - b.1).abs() < 1e-9 * b.1.abs().max(1.0),
        "{a:?} vs {b:?}"
    );
}

#[test]
fn log_y_reset_ignores_the_x_of_points_with_non_positive_y() {
    let mut p = plot();
    p.set_y_log(true);
    p.add_curve(&[1., 2., 3., 4.], &[-1., 0., 5., 50.], Color32::RED);
    p.reset_zoom();
    close(p.x_limits(), (3.0, 4.0));
    close(p.y_limits(YAxis::Left).unwrap(), (5.0, 50.0));
}

#[test]
fn log_x_reset_ignores_the_y_of_points_with_non_positive_x() {
    let mut p = plot();
    p.set_x_log(true);
    p.add_curve(&[-1., 0., 5., 50.], &[1., 2., 3., 4.], Color32::RED);
    p.reset_zoom();
    close(p.x_limits(), (5.0, 50.0));
    close(p.y_limits(YAxis::Left).unwrap(), (3.0, 4.0));
}
