//! silx `PlotWidget._resetZoom`: axes with fixed limits keep them, and the
//! auto axes fit only the data inside those limits (`Item._getResetBounds`).
//! Expected values were read from silx. Needs a GPU (real or software).

use egui_kittest::wgpu::{create_render_state, default_wgpu_setup};
use rsplot::egui::Color32;
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{PlotWidget, Scale, YAxis};

fn plot_with_curve() -> PlotWidget {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut p = PlotWidget::new(&rs, 0);
    let x: Vec<f64> = (0..10).map(f64::from).collect();
    let y: Vec<f64> = x.iter().map(|v| v * v).collect();
    p.add_curve(&x, &y, Color32::RED);
    p
}

#[test]
fn fixed_x_fits_y_to_the_curve_points_inside_it() {
    let mut p = plot_with_curve();
    p.set_limits(2.0, 4.0, 0.0, 1.0, None);
    p.plot_mut().set_x_autoscale(false);
    p.reset_zoom();
    assert_eq!(p.x_limits(), (2.0, 4.0));
    assert_eq!(p.y_limits(YAxis::Left).unwrap(), (4.0, 16.0));
}

#[test]
fn fixed_y_fits_x_to_the_curve_points_inside_it() {
    let mut p = plot_with_curve();
    p.set_limits(0.0, 1.0, 10.0, 30.0, None);
    p.plot_mut().set_y_autoscale(false);
    p.reset_zoom();
    assert_eq!(p.x_limits(), (4.0, 5.0));
    assert_eq!(p.y_limits(YAxis::Left).unwrap(), (10.0, 30.0));
}

#[test]
fn fixed_x_fits_y_to_the_histogram_bins_inside_it() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut p = PlotWidget::new(&rs, 0);
    p.add_histogram(
        &[0.0, 1.0, 2.0, 3.0, 4.0],
        &[6.0, 7.0, 9.0, 8.0],
        Color32::GREEN,
    )
    .unwrap();
    p.set_limits(1.0, 3.0, 0.0, 1.0, None);
    p.plot_mut().set_x_autoscale(false);
    p.reset_zoom();
    assert_eq!(p.y_limits(YAxis::Left).unwrap(), (7.0, 9.0));
}

#[test]
fn fixed_axis_keeps_its_limits_when_no_curve_point_is_inside() {
    let mut p = plot_with_curve();
    p.set_limits(20.0, 40.0, 0.0, 1.0, None);
    p.plot_mut().set_x_autoscale(false);
    p.reset_zoom();
    assert_eq!(p.x_limits(), (20.0, 40.0));
    assert_eq!(p.y_limits(YAxis::Left).unwrap(), (1.0, 100.0));
}

#[test]
fn fixed_axis_keeps_its_limits_when_only_some_points_are_inside() {
    let mut p = plot_with_curve();
    p.set_limits(8.5, 20.0, 0.0, 1.0, None);
    p.plot_mut().set_x_autoscale(false);
    p.reset_zoom();
    assert_eq!(p.x_limits(), (8.5, 20.0));
    let (y0, y1) = p.y_limits(YAxis::Left).unwrap();
    // One point inside: silx widens the degenerate span by 10%.
    assert!(
        (y0 - 72.9).abs() < 1e-9 && (y1 - 89.1).abs() < 1e-9,
        "{y0} {y1}"
    );
}

#[test]
fn data_margins_apply_to_a_fixed_axis_too() {
    let mut p = plot_with_curve();
    p.plot_mut().set_data_margins(rsplot::DataMargins {
        x_min: 0.1,
        x_max: 0.1,
        y_min: 0.1,
        y_max: 0.1,
    });
    p.set_limits(2.0, 4.0, 0.0, 1.0, None);
    p.plot_mut().set_x_autoscale(false);
    p.reset_zoom();
    let (x0, x1) = p.x_limits();
    let (y0, y1) = p.y_limits(YAxis::Left).unwrap();
    for (got, want) in [(x0, 1.8), (x1, 4.2), (y0, 2.8), (y1, 17.2)] {
        assert!((got - want).abs() < 1e-9, "{got} != {want}");
    }
}

#[test]
fn updating_a_curve_refits_to_the_new_points_inside_the_fixed_limits() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut p = PlotWidget::new(&rs, 0);
    let x: Vec<f64> = (0..10).map(f64::from).collect();
    let handle = p.add_curve(&x, &x, Color32::RED);
    p.set_limits(2.0, 4.0, 0.0, 1.0, None);
    p.plot_mut().set_x_autoscale(false);
    let x: Vec<f64> = (0..10).map(f64::from).collect();
    let y: Vec<f64> = x.iter().map(|v| 100.0 + v).collect();
    let spec = rsplot::CurveSpec::new(&x, &y, Color32::RED);
    assert!(p.update_curve_spec(handle, spec));
    assert_eq!(p.y_limits(YAxis::Left).unwrap(), (102.0, 104.0));
}

fn plot_with_right_curve() -> PlotWidget {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut p = PlotWidget::new(&rs, 0);
    let x: Vec<f64> = (0..10).map(f64::from).collect();
    let y: Vec<f64> = x.iter().map(|v| v * v).collect();
    let mut spec = rsplot::CurveSpec::new(&x, &y, Color32::RED);
    spec.y_axis = YAxis::Right;
    p.add_curve_spec(spec);
    p
}

#[test]
fn fixed_x_fits_the_right_axis_to_the_points_inside_it() {
    let mut p = plot_with_right_curve();
    p.set_limits(2.0, 4.0, 0.0, 1.0, Some((0.0, 1.0)));
    p.plot_mut().set_x_autoscale(false);
    p.reset_zoom();
    assert_eq!(p.x_limits(), (2.0, 4.0));
    assert_eq!(p.y_limits(YAxis::Right).unwrap(), (4.0, 16.0));
}

#[test]
fn fixed_right_axis_fits_x_to_the_points_inside_it() {
    let mut p = plot_with_right_curve();
    p.set_limits(0.0, 1.0, 0.0, 1.0, Some((10.0, 30.0)));
    p.plot_mut().set_y2_autoscale(false);
    p.reset_zoom();
    assert_eq!(p.x_limits(), (4.0, 5.0));
    assert_eq!(p.y_limits(YAxis::Right).unwrap(), (10.0, 30.0));
}

#[test]
fn fixed_right_axis_does_not_restrict_a_left_axis_curve() {
    let mut p = plot_with_curve();
    p.set_limits(0.0, 1.0, 0.0, 1.0, Some((10.0, 30.0)));
    p.plot_mut().set_y2_autoscale(false);
    p.reset_zoom();
    assert_eq!(p.x_limits(), (0.0, 9.0));
    assert_eq!(p.y_limits(YAxis::Left).unwrap(), (0.0, 81.0));
    assert_eq!(p.y_limits(YAxis::Right).unwrap(), (10.0, 30.0));
}

#[test]
fn hidden_curve_is_left_out_of_the_reset_range() {
    // silx `_computeDataRange` skips items that are not visible.
    let mut p = plot_with_curve();
    let far = p.add_curve(&[100.0, 104.0], &[0.0, 1.0], Color32::BLUE);
    p.set_item_visible(far, false);
    p.reset_zoom();
    assert!(p.x_limits().1 < 20.0, "{:?}", p.x_limits());
}

/// silx `_getResetDataRange` filters by `isAutoScale` alone (PlotWidget.py:
/// 888-960): the reset a log axis forces (`__getAxesLimitState`) still reads
/// the fixed X limits.
#[test]
fn a_forced_log_reset_keeps_a_fixed_x_in_the_range() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut p = PlotWidget::new(&rs, 0);
    let v = [1.0, 10.0, 100.0, 1000.0];
    p.add_curve(&v, &v, Color32::RED);
    p.plot_mut().set_x_autoscale(false);
    p.plot_mut().set_x_scale(Scale::Log10);
    // Past the setters, which would repair the lower limit at once.
    p.plot_mut().limits = (-1.0, 10.0, 0.0, 1.0);
    p.reset_zoom();
    // The fixed lower limit is then clipped to the log-safe minimum (silx
    // `checkAxisLimits`, _utils/panzoom.py:49-75).
    assert_eq!(p.x_limits(), (f64::from(f32::MIN_POSITIVE), 10.0));
    assert_eq!(p.y_limits(YAxis::Left).unwrap(), (1.0, 10.0));
}
