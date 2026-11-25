//! silx `XAxisExtent`, `YAxisExtent` and `BoundingRect` (items/shape.py:160-325):
//! invisible items that widen the autoscale range; hidden ones are ignored, and
//! on a log axis a non-positive lower bound snaps to the upper one.
//! Needs a GPU (real or software).

use egui_kittest::wgpu::{create_render_state, default_wgpu_setup};
use rsplot::egui::Color32;
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{PlotDataError, PlotWidget, YAxis};

fn plot() -> PlotWidget {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut p = PlotWidget::new(&rs, 0);
    p.add_curve(&[1.0, 2.0], &[1.0, 2.0], Color32::RED);
    p
}

#[test]
fn x_extent_widens_only_x() {
    let mut p = plot();
    p.add_x_axis_extent(-5.0, 20.0).unwrap();
    p.reset_zoom();
    assert_eq!(p.x_limits(), (-5.0, 20.0));
    assert_eq!(p.y_limits(YAxis::Left).unwrap(), (1.0, 2.0));
}

#[test]
fn y_extent_widens_only_its_axis() {
    let mut p = plot();
    p.add_y_axis_extent(-3.0, 9.0, YAxis::Left).unwrap();
    p.reset_zoom();
    assert_eq!(p.x_limits(), (1.0, 2.0));
    assert_eq!(p.y_limits(YAxis::Left).unwrap(), (-3.0, 9.0));
}

#[test]
fn bounding_rect_counts_only_while_visible() {
    let mut p = plot();
    let h = p
        .add_bounding_rect(-1.0, 5.0, -2.0, 7.0, YAxis::Left)
        .unwrap();
    p.reset_zoom();
    assert_eq!(p.x_limits(), (-1.0, 5.0));
    assert_eq!(p.y_limits(YAxis::Left).unwrap(), (-2.0, 7.0));
    p.set_item_visible(h, false);
    p.reset_zoom();
    assert_eq!(p.x_limits(), (1.0, 2.0));
    p.set_item_visible(h, true);
    p.reset_zoom();
    assert_eq!(p.x_limits(), (-1.0, 5.0));
}

#[test]
fn extent_range_setter_and_validation() {
    let mut p = plot();
    let h = p.add_x_axis_extent(0.0, 3.0).unwrap();
    assert_eq!(
        p.set_axis_extent_range(h, 4.0, 3.0),
        Err(PlotDataError::InvalidRange { min: 4.0, max: 3.0 })
    );
    assert!(p.add_x_axis_extent(f64::NAN, 1.0).is_err());
    assert_eq!(p.set_axis_extent_range(h, 0.0, 8.0), Ok(true));
    p.reset_zoom();
    assert_eq!(p.x_limits(), (0.0, 8.0));
}

#[test]
fn log_axis_snaps_non_positive_lower_bound() {
    let mut p = plot();
    p.add_x_axis_extent(-4.0, 10.0).unwrap();
    p.set_x_log(true);
    p.reset_zoom();
    assert_eq!(p.x_limits(), (1.0, 10.0));
    // An extent wholly <= 0 contributes nothing on a log axis.
    let mut q = plot();
    q.add_x_axis_extent(-4.0, 0.0).unwrap();
    q.set_x_log(true);
    q.reset_zoom();
    assert_eq!(q.x_limits(), (1.0, 2.0));
}
