//! A scale switch on the plot model refits a log axis to the positive data the
//! widget holds (silx `_internalSetScale`, items/axis.py:398-420, over items'
//! log-filtered bounds). Needs a GPU (real or software).

use egui_kittest::wgpu::{create_render_state, default_wgpu_setup};
use rsplot::egui::Color32;
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{CurveData, PlotEvent, PlotWidget, Scale, SyncAxes};

fn plot_with(x: &[f64], y: &[f64]) -> PlotWidget {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut p = PlotWidget::new(&rs, 0);
    p.add_curve(x, y, Color32::RED);
    p
}

/// `(1, 8)` is dropped by a log Y only, `(-2, 40)` by a log X only.
const X: [f64; 4] = [-2.0, 1.0, 3.0, 9.0];
const Y: [f64; 4] = [40.0, -8.0, 5.0, 20.0];

fn limits(p: &PlotWidget) -> (f64, f64, f64, f64) {
    p.plot().limits
}

#[test]
fn a_model_scale_switch_fits_the_positive_data() {
    let mut p = plot_with(&X, &Y);
    p.plot_mut().limits = (-5.0, 50.0, -10.0, 50.0);
    p.plot_mut().set_x_scale(Scale::Log10);
    assert_eq!((limits(&p).0, limits(&p).1), (1.0, 50.0));
    // X is log now: only (3, 5) and (9, 20) are left for Y.
    p.plot_mut().set_y_scale(Scale::Log10);
    assert_eq!((limits(&p).2, limits(&p).3), (5.0, 50.0));
}

#[test]
fn a_model_y_switch_on_a_linear_x_keeps_points_left_of_zero() {
    let mut p = plot_with(&X, &Y);
    p.plot_mut().limits = (-5.0, 50.0, -10.0, 100.0);
    p.plot_mut().set_y_scale(Scale::Log10);
    assert_eq!((limits(&p).2, limits(&p).3), (5.0, 100.0));
}

#[test]
fn replaced_and_removed_data_leave_the_log_range() {
    let mut p = plot_with(&X, &Y);
    let h = p.add_curve(&[-1.0, 0.5], &[1.0, 1.0], Color32::BLUE);
    assert!(p.update_curve_data(
        h,
        &CurveData::new(vec![-1.0, 2.0], vec![1.0, 1.0], Color32::BLUE)
    ));
    p.plot_mut().limits = (-5.0, 50.0, -10.0, 50.0);
    p.plot_mut().set_x_scale(Scale::Log10);
    assert_eq!(limits(&p).0, 1.0);
    p.plot_mut().set_x_scale(Scale::Linear);
    let only = plot_with(&[-1.0, 2.0], &[1.0, 1.0]);
    let mut only = only;
    only.plot_mut().limits = (-5.0, 50.0, -10.0, 50.0);
    only.plot_mut().set_x_scale(Scale::Log10);
    assert_eq!(limits(&only).0, 2.0);
}

#[test]
fn a_synced_plot_refits_to_its_own_positive_data() {
    let mut a = plot_with(&[1.0, 10.0], &[1.0, 10.0]);
    let mut b = plot_with(&X, &Y);
    b.plot_mut().limits = (-5.0, 50.0, -10.0, 50.0);
    let mut sync = SyncAxes::new().with_sync_limits(false);
    sync.sync(&mut [a.plot_mut(), b.plot_mut()]).unwrap();
    a.plot_mut().set_x_scale(Scale::Log10);
    sync.sync(&mut [a.plot_mut(), b.plot_mut()]).unwrap();
    assert_eq!((limits(&b).0, limits(&b).1), (1.0, 50.0));
}

/// The right axis shares the log scale and keeps its limits (silx
/// `YAxis._internalSetScale`, items/axis.py:463-482).
#[test]
fn a_widget_y_switch_refits_the_left_axis_only() {
    let mut p = plot_with(&X, &Y);
    p.set_limits(1.0, 9.0, -10.0, 100.0, Some((-3.0, 7.0)));
    p.drain_events();
    p.set_y_log(true);
    assert_eq!((limits(&p).2, limits(&p).3), (5.0, 100.0));
    assert_eq!(p.plot().y2, (-3.0, 7.0));
    let reports = p
        .drain_events()
        .into_iter()
        .filter(|e| matches!(e, PlotEvent::LimitsChanged { .. }))
        .count();
    assert_eq!(reports, 1);
}
