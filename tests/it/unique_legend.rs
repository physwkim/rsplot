//! silx `addCurve` / `addImage` / `addMarker` / `addShape` with an existing
//! legend replace the item of that legend; kinds keep separate namespaces.

use egui_kittest::wgpu::{create_render_state, default_wgpu_setup};
use rsplot::egui::Color32;
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{LegendSelectorAction, PlotItemKind, PlotWidget};

fn plot() -> PlotWidget {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    PlotWidget::new(&rs, 0)
}

fn count(p: &PlotWidget, kind: PlotItemKind) -> usize {
    p.get_items()
        .into_iter()
        .filter(|h| p.item_kind(*h) == Some(kind))
        .count()
}

#[test]
fn adding_a_curve_with_an_existing_legend_replaces_it() {
    let mut p = plot();
    let old = p.add_curve_with_legend(&[0.0, 1.0], &[0.0, 1.0], Color32::RED, "c");
    let new = p.add_curve_with_legend(&[0.0, 1.0], &[5.0, 6.0], Color32::BLUE, "c");
    assert_eq!(count(&p, PlotItemKind::Curve), 1);
    assert_eq!(p.curve_by_legend("c"), Some(new));
    assert!(p.curve_data(old).is_none());
    assert_eq!(p.curve_data(new).unwrap().y, [5.0, 6.0]);
}

#[test]
fn replacement_inherits_the_active_state() {
    let mut p = plot();
    let old = p.add_curve_with_legend(&[0.0, 1.0], &[0.0, 1.0], Color32::RED, "c");
    p.set_active_curve(Some(old));
    let new = p.add_curve_with_legend(&[0.0, 1.0], &[5.0, 6.0], Color32::BLUE, "c");
    assert_eq!(p.active_curve(), Some(new));
}

#[test]
fn different_legends_and_different_kinds_do_not_collide() {
    let mut p = plot();
    p.add_curve_with_legend(&[0.0, 1.0], &[0.0, 1.0], Color32::RED, "a");
    p.add_curve_with_legend(&[0.0, 1.0], &[0.0, 1.0], Color32::RED, "b");
    p.add_image_with_legend(2, 2, &[0.0; 4], "a");
    assert_eq!(count(&p, PlotItemKind::Curve), 2);
    assert_eq!(count(&p, PlotItemKind::Image), 1);
}

#[test]
fn images_and_markers_replace_by_legend_too() {
    let mut p = plot();
    p.add_image_with_legend(2, 2, &[0.0; 4], "i");
    p.add_image_with_legend(2, 2, &[1.0; 4], "i");
    assert_eq!(count(&p, PlotItemKind::Image), 1);
    let m = rsplot::Marker::vline(1.0);
    p.add_marker_data_with_legend(&m, "m");
    p.add_marker_data_with_legend(&m, "m");
    assert_eq!(count(&p, PlotItemKind::Marker), 1);
}

#[test]
fn legend_action_acts_on_the_only_curve_of_that_legend() {
    let mut p = plot();
    p.add_curve_with_legend(&[0.0, 1.0], &[0.0, 1.0], Color32::RED, "c");
    let new = p.add_curve_with_legend(&[0.0, 1.0], &[5.0, 6.0], Color32::BLUE, "c");
    assert!(p.apply_legend_action(&LegendSelectorAction::SetVisible("c".into(), false)));
    assert!(!p.is_item_visible(new));
}

#[test]
fn a_legend_is_replaced_only_within_its_kind() {
    // silx `_getItem(kind, legend)`: a scatter "a" does not replace a curve "a".
    let mut p = plot();
    let curve = p.add_curve_with_legend(&[0.0, 1.0], &[0.0, 1.0], Color32::RED, "a");
    p.add_scatter_with_legend(&[0.0, 1.0], &[0.0, 1.0], &[0.0, 1.0], None, "a");
    p.add_histogram_with_legend(&[0.0, 1.0, 2.0], &[1.0, 2.0], Color32::GREEN, "a")
        .unwrap();
    assert_eq!(count(&p, PlotItemKind::Curve), 1);
    assert_eq!(count(&p, PlotItemKind::Scatter), 1);
    assert_eq!(count(&p, PlotItemKind::Histogram), 1);
    assert_eq!(p.curve_by_legend("a"), Some(curve));
}

#[test]
fn plot_widget_exposes_data_range_and_axes_displayed() {
    let mut p = plot();
    p.add_curve_with_legend(&[1.0, 3.0], &[10.0, 20.0], Color32::RED, "c");
    let r = p.data_range();
    assert_eq!(r.x, Some((1.0, 3.0)));
    assert_eq!(r.y, Some((10.0, 20.0)));
    assert!(p.plot().axes_displayed());
    p.set_axes_displayed(false);
    assert!(!p.plot().axes_displayed());
}
