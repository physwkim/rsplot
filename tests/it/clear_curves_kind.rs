//! silx `clearCurves` removes `items.Curve` only, and `getAllCurves` skips
//! hidden curves (`withhidden=False`).

use egui_kittest::wgpu::{create_render_state, default_wgpu_setup};
use rsplot::PlotWidget;
use rsplot::egui::Color32;
use rsplot::egui_wgpu::RendererOptions;

fn plot() -> PlotWidget {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    PlotWidget::new(&rs, 0)
}

#[test]
fn clear_curves_keeps_histograms_and_scatters() {
    let mut p = plot();
    let c = p.add_curve(&[0.0, 1.0], &[0.0, 1.0], Color32::RED);
    let h = p
        .add_histogram(&[0.0, 1.0, 2.0], &[1.0, 2.0], Color32::GREEN)
        .unwrap();
    let s = p.add_scatter(&[0.0, 1.0], &[0.0, 1.0], &[0.0, 1.0], None);
    p.clear_curves();
    assert!(p.get_all_histograms().contains(&h));
    assert!(p.get_all_scatters().contains(&s));
    assert!(!p.get_all_curves().contains(&c));
}

#[test]
fn get_all_curves_skips_hidden_curves() {
    let mut p = plot();
    let a = p.add_curve(&[0.0, 1.0], &[0.0, 1.0], Color32::RED);
    let b = p.add_curve(&[0.0, 1.0], &[0.0, 1.0], Color32::BLUE);
    p.set_item_visible(b, false);
    assert_eq!(p.get_all_curves(), vec![a]);
}

#[test]
fn clear_items_removes_extent_and_bounding_rect_items() {
    let mut p = plot();
    let x = p.add_x_axis_extent(0.0, 1000.0).unwrap();
    let r = p
        .add_bounding_rect(0.0, 1.0, 0.0, 1.0, rsplot::YAxis::Left)
        .unwrap();
    p.clear_items();
    assert!(!p.get_items().contains(&x));
    assert!(!p.get_items().contains(&r));
}

#[test]
fn legacy_mode_counts_only_visible_curves() {
    use rsplot::ActiveCurveSelectionMode as Mode;
    let mut p = plot();
    p.set_active_curve_selection_mode(Mode::None);
    let a = p.add_curve(&[0.0, 1.0], &[0.0, 1.0], Color32::RED);
    let b = p.add_curve(&[0.0, 1.0], &[0.0, 1.0], Color32::BLUE);
    p.set_item_visible(b, false);
    assert_eq!(p.active_curve(), None);
    p.set_active_curve_selection_mode(Mode::Legacy);
    assert_eq!(p.active_curve(), Some(a));
}

#[test]
fn programmatic_set_limits_obeys_range_constraints() {
    let mut p = plot();
    p.set_x_min_range(Some(5.0));
    p.set_limits(0.0, 1.0, 0.0, 1.0, None);
    let (lo, hi) = p.x_limits();
    assert!(hi - lo >= 5.0 - 1e-9, "span {}", hi - lo);
}

#[test]
fn set_item_legend_replaces_across_silx_item_kind() {
    let mut p = plot();
    let x = p.add_x_axis_extent(0.0, 1000.0).unwrap();
    let r = p
        .add_bounding_rect(0.0, 1.0, 0.0, 1.0, rsplot::YAxis::Left)
        .unwrap();
    assert!(p.set_item_legend(x, "ext"));
    assert!(p.set_item_legend(r, "ext"));
    assert!(!p.get_items().contains(&x));
    assert!(p.get_items().contains(&r));
}

/// silx `Axis.setLimits` skips the view constraints, which only
/// `PlotWidget.setLimits` runs (PlotWidget.py:2807).
#[test]
fn per_axis_limits_are_set_as_given_despite_constraints() {
    let mut p = plot();
    p.set_x_min_range(Some(5.0));
    p.set_y_max_pos(Some(4.0));
    p.set_graph_x_limits(0.0, 1.0);
    p.set_graph_y_limits(0.0, 9.0, rsplot::YAxis::Left);
    assert_eq!(p.x_limits(), (0.0, 1.0));
    assert_eq!(p.y_limits(rsplot::YAxis::Left), Some((0.0, 9.0)));
}

/// silx `setLimitsConstraints` / `setRangeConstraints` re-apply the current
/// limits when the constraint changes (items/axis.py:299-340).
#[test]
fn a_new_constraint_applies_to_the_current_limits_at_once() {
    let mut p = plot();
    p.set_limits(0.0, 1.0, 0.0, 10.0, None);
    p.drain_events();
    p.set_x_min_range(Some(5.0));
    let (lo, hi) = p.x_limits();
    assert!(hi - lo >= 5.0 - 1e-9, "span {}", hi - lo);
    assert!(
        p.drain_events()
            .iter()
            .any(|e| matches!(e, rsplot::PlotEvent::LimitsChanged { .. }))
    );
    p.set_y_max_pos(Some(4.0));
    assert!(p.y_limits(rsplot::YAxis::Left).unwrap().1 <= 4.0);
    p.drain_events();
    p.set_y_max_pos(Some(4.0));
    assert!(p.drain_events().is_empty(), "an unchanged constraint");
}
