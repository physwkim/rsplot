//! silx `Item.getBounds` / `Item.getVisibleBounds`.

use egui_kittest::wgpu::{create_render_state, default_wgpu_setup};
use rsplot::egui::Color32;
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{CurveSpec, PlotWidget, YAxis};

fn plot() -> (PlotWidget, rsplot::ItemHandle) {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    let mut plot = PlotWidget::new(&rs, 0);
    let h = plot.add_curve_spec(CurveSpec::new(&[0.0, 10.0], &[0.0, 20.0], Color32::WHITE));
    (plot, h)
}

#[test]
fn visible_bounds_clip_the_item_bounds_to_the_axis_limits() {
    let (mut plot, h) = plot();
    assert_eq!(plot.item_bounds(h), Some((0.0, 10.0, 0.0, 20.0)));
    plot.set_graph_x_limits(-5.0, 4.0);
    plot.set_graph_y_limits(5.0, 50.0, YAxis::Left);
    assert_eq!(plot.item_visible_bounds(h), Some((0.0, 4.0, 5.0, 20.0)));
}

#[test]
fn visible_bounds_are_none_outside_the_area_or_when_hidden() {
    let (mut plot, h) = plot();
    plot.set_graph_x_limits(20.0, 30.0);
    plot.set_graph_y_limits(0.0, 10.0, YAxis::Left);
    assert_eq!(plot.item_visible_bounds(h), None);
    plot.set_graph_x_limits(0.0, 10.0);
    assert!(plot.item_visible_bounds(h).is_some());
    plot.set_item_visible(h, false);
    assert_eq!(plot.item_visible_bounds(h), None);
}

#[test]
fn histogram_reports_its_alignment() {
    use rsplot::HistogramAlign;
    let (mut plot, _) = plot();
    let c =
        plot.add_histogram_aligned(&[1.0, 2.0], &[3.0, 4.0], Color32::RED, HistogramAlign::Left);
    let c = c.unwrap();
    assert_eq!(plot.histogram_alignment(c), Some(HistogramAlign::Left));
    let e = plot
        .add_histogram(&[0.0, 1.0, 2.0], &[3.0, 4.0], Color32::RED)
        .unwrap();
    assert_eq!(plot.histogram_alignment(e), Some(HistogramAlign::Center));
    let curve = plot.add_curve_spec(CurveSpec::new(&[0.0], &[0.0], Color32::RED));
    assert_eq!(plot.histogram_alignment(curve), None);
}

#[test]
fn new_shape_is_drawn_on_silx_default_layer_two() {
    let mut p = {
        let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
        rsplot::install(&rs);
        PlotWidget::new(&rs, 0)
    };
    let c = p.add_curve(&[0.0, 1.0], &[0.0, 1.0], Color32::RED);
    let r = p.add_rectangle(0.0, 0.0, 1.0, 1.0, Color32::BLUE, true);
    assert_eq!(p.item_z_value(c), 1.0);
    assert_eq!(p.item_z_value(r), 2.0);
}
