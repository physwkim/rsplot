//! Item data bounds follow the current axis scales as silx's do
//! (`_getBounds` / `_computeResetBounds` of items/core.py, histogram.py and
//! shape.py). The expected values are silx's own unless a test says otherwise.
//! Needs a GPU (real or software).

use egui_kittest::wgpu::{create_render_state, default_wgpu_setup};
use rsplot::egui::Color32;
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{
    Colormap, CurveData, ErrorBars, ImageGeometry, ItemHandle, LineStyle, PlotWidget, ShapeKind,
    ShapeSpec, YAxis,
};

const NAN: f64 = f64::NAN;

fn plot() -> PlotWidget {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    PlotWidget::new(&rs, 0)
}

/// `(x, y, y2)` of the data range.
fn range(p: &PlotWidget) -> [Option<(f64, f64)>; 3] {
    let r = p.data_range();
    [r.x, r.y, r.y2]
}

/// The limits a reset zoom leaves.
fn reset(p: &mut PlotWidget) -> ((f64, f64), (f64, f64)) {
    p.reset_zoom();
    (p.x_limits(), p.y_limits(YAxis::Left).unwrap())
}

#[track_caller]
fn assert_near(got: (f64, f64), want: (f64, f64)) {
    assert!(
        (got.0 - want.0).abs() < 1e-9 && (got.1 - want.1).abs() < 1e-9,
        "{got:?} != {want:?}"
    );
}

const X: [f64; 4] = [-1.0, 0.0, 1.0, 2.0];
const Y: [f64; 4] = [5.0, -4.0, 0.0, 3.0];

fn check_log_x_points(add: fn(&mut PlotWidget) -> ItemHandle) {
    for log_first in [true, false] {
        let mut p = plot();
        if log_first {
            p.set_x_log(true);
        }
        let h = add(&mut p);
        p.set_x_log(true);
        assert_eq!(p.item_bounds(h), Some((1.0, 2.0, 0.0, 3.0)));
        assert_eq!(range(&p), [Some((1.0, 2.0)), Some((0.0, 3.0)), None]);
        assert_eq!(reset(&mut p), ((1.0, 2.0), (0.0, 3.0)));
        p.set_x_log(false);
        assert_eq!(range(&p), [Some((-1.0, 2.0)), Some((-4.0, 5.0)), None]);
    }
}

#[test]
fn curve_bounds_follow_the_log_scale() {
    check_log_x_points(|p| p.add_curve(&X, &Y, Color32::RED));
}

#[test]
fn scatter_bounds_follow_the_log_scale() {
    check_log_x_points(|p| p.add_scatter(&X, &Y, &[1.0, 2.0, 3.0, 4.0], None));
}

#[test]
fn a_curve_a_log_axis_cannot_show_has_no_range() {
    let mut p = plot();
    p.set_x_log(true);
    p.add_curve(&[-3.0, -2.0], &[1.0, 2.0], Color32::RED);
    assert_eq!(range(&p), [None, None, None]);
    assert_eq!(reset(&mut p), ((1.0, 100.0), (1.0, 100.0)));
}

#[test]
fn a_log_reset_counts_the_error_bars() {
    let mut p = plot();
    let mut curve = CurveData::new(vec![1.0, 2.0, 3.0], vec![1.0, 5.0, 10.0], Color32::RED);
    curve.x_error = Some(ErrorBars::Asymmetric {
        lower: vec![0.5, 2.0, 1.0],
        upper: vec![1.0, 1.0, 1.0],
    });
    curve.y_error = Some(ErrorBars::Symmetric(2.0));
    p.add_curve_data(&curve);
    p.set_x_log(true);
    assert_eq!(reset(&mut p), ((0.5, 4.0), (-1.0, 12.0)));
}

#[test]
fn a_right_axis_curve_is_log_filtered() {
    let mut p = plot();
    let mut curve = CurveData::new(vec![1.0, 2.0, 3.0], vec![-1.0, 3.0, 4.0], Color32::RED);
    curve.y_axis = YAxis::Right;
    p.add_curve_data(&curve);
    p.set_y_log(true);
    assert_eq!(range(&p), [Some((2.0, 3.0)), None, Some((3.0, 4.0))]);
    p.reset_zoom();
    assert_eq!(p.y_limits(YAxis::Right), Some((3.0, 4.0)));
}

#[test]
fn a_log_x_histogram_keeps_zero_on_a_linear_y() {
    let mut p = plot();
    p.add_histogram(&[-2.0, -1.0, 1.0, 2.0], &[1.0, 2.0, 3.0], Color32::RED)
        .unwrap();
    p.set_x_log(true);
    assert_eq!(reset(&mut p), ((1.0, 2.0), (0.0, 3.0)));
}

#[test]
fn a_histogram_of_nan_counts_keeps_its_x_range_on_a_log_y() {
    let mut p = plot();
    p.add_histogram(&[1.0, 2.0, 3.0], &[NAN, NAN], Color32::RED)
        .unwrap();
    p.set_y_log(true);
    assert_eq!(range(&p), [Some((1.0, 3.0)), None, None]);
    assert_eq!(reset(&mut p), ((1.0, 3.0), (1.0, 100.0)));
}

#[test]
fn a_linear_histogram_item_includes_zero() {
    let mut p = plot();
    let h = p
        .add_histogram(&[1.0, 2.0, 3.0], &[6.0, 9.0], Color32::RED)
        .unwrap();
    assert_eq!(p.item_bounds(h), Some((1.0, 3.0, 0.0, 9.0)));
}

#[test]
fn an_all_nan_axis_leaves_the_other_one() {
    let mut p = plot();
    p.add_curve(&[NAN, NAN], &[1.0, 2.0], Color32::RED);
    assert_eq!(range(&p), [None, Some((1.0, 2.0)), None]);
    assert_eq!(reset(&mut p), ((1.0, 100.0), (1.0, 2.0)));
    let mut p = plot();
    p.add_scatter(&[NAN, NAN], &[1.0, 2.0], &[1.0, 2.0], None);
    assert_eq!(range(&p), [None, Some((1.0, 2.0)), None]);
}

/// rsplot draws an image on a log axis, so its bounds cover the pixels past
/// the first positive edge (silx, which draws none there, has no bounds).
#[test]
fn an_image_on_a_log_axis_bounds_what_is_drawn() {
    for log_first in [true, false] {
        let mut p = plot();
        if log_first {
            p.set_x_log(true);
        }
        let h = p
            .add_image_with_geometry(
                5,
                3,
                &[1.0; 15],
                Colormap::viridis(0.0, 1.0),
                ImageGeometry {
                    origin: (-2.0, 1.0),
                    scale: (1.0, 1.0),
                    alpha: 1.0,
                },
            )
            .unwrap();
        p.set_x_log(true);
        assert_eq!(p.item_bounds(h), Some((1.0, 3.0, 1.0, 4.0)));
        assert_eq!(reset(&mut p), ((1.0, 3.0), (1.0, 4.0)));
    }
}

/// An infinite count is left out, where silx lets it stretch Y to the float32
/// limit.
#[test]
fn an_infinite_histogram_count_stays_out_of_the_range() {
    let mut p = plot();
    p.add_histogram(
        &[1.0, 2.0, 3.0, 4.0],
        &[1.0, f64::INFINITY, 3.0],
        Color32::RED,
    )
    .unwrap();
    assert_eq!(reset(&mut p), ((1.0, 4.0), (0.0, 3.0)));
}

#[test]
fn a_shape_adds_nothing_to_the_data_range() {
    let mut p = plot();
    p.add_curve(&[1.0, 2.0], &[1.0, 2.0], Color32::RED);
    let h = p.add_shape(ShapeSpec {
        x: &[10.0, 20.0],
        y: &[30.0, 40.0],
        kind: ShapeKind::Rectangle,
        color: Color32::BLUE,
        fill: false,
        overlay: false,
        line_style: LineStyle::Solid,
        line_width: 1.0,
        gap_color: None,
    });
    assert_eq!(p.item_bounds(h), None);
    assert_eq!(reset(&mut p), ((1.0, 2.0), (1.0, 2.0)));
}

#[test]
fn invisible_items_have_item_bounds() {
    let mut p = plot();
    let x = p.add_x_axis_extent(-5.0, 20.0).unwrap();
    let rect = p
        .add_bounding_rect(-1.0, 5.0, -2.0, 7.0, YAxis::Left)
        .unwrap();
    let (x0, x1, y0, y1) = p.item_bounds(x).unwrap();
    assert_eq!((x0, x1), (-5.0, 20.0));
    assert!(y0.is_nan() && y1.is_nan());
    assert_eq!(p.item_bounds(rect), Some((-1.0, 5.0, -2.0, 7.0)));
    p.set_x_log(true);
    assert_eq!(p.item_bounds(rect), Some((5.0, 5.0, -2.0, 7.0)));
}

/// silx `PointsBase._computeResetBounds`: only the points inside the fixed X
/// limits that the log Y axis can show set Y.
#[test]
fn a_fixed_x_reset_fits_the_shown_points_inside_it() {
    let mut p = plot();
    p.add_curve(&[1.0, 2.0, 3.0], &[-5.0, 3.0, 4.0], Color32::RED);
    p.set_y_log(true);
    p.plot_mut().set_x_autoscale(false);
    p.set_graph_x_limits(0.5, 2.5);
    p.reset_zoom();
    assert_eq!(p.x_limits(), (0.5, 2.5));
    assert_near(p.y_limits(YAxis::Left).unwrap(), (2.7, 3.3));
}
