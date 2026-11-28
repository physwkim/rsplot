//! silx `PlotWidget.add*` give an unnamed item a per-kind default legend
//! ("Unnamed curve 1.1", markers "Unnamed Marker %d" with an unused index).
//! Every rsplot item carries a legend; an unnamed one takes that text plus a
//! number that keeps it unique, and never replaces another unnamed item.

use egui_kittest::wgpu::{create_render_state, default_wgpu_setup};
use rsplot::egui::Color32;
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{Plot1D, Symbol};

fn plot() -> Plot1D {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    Plot1D::new(&rs, 0)
}

#[test]
fn unnamed_curves_get_distinct_legends_and_none_replaces_another() {
    let mut plot = plot();
    let a = plot.add_curve_auto(&[0.0, 1.0], &[0.0, 1.0]);
    let b = plot.add_curve_auto(&[0.0, 1.0], &[1.0, 0.0]);
    assert_eq!(plot.item_legend(a), Some("Unnamed curve 1"));
    assert_eq!(plot.item_legend(b), Some("Unnamed curve 2"));
    assert_ne!(a, b);
}

#[test]
fn a_freed_default_index_is_reused() {
    let mut plot = plot();
    let a = plot.add_curve_auto(&[0.0, 1.0], &[0.0, 1.0]);
    let _b = plot.add_curve_auto(&[0.0, 1.0], &[1.0, 0.0]);
    plot.remove(a);
    let c = plot.add_curve_auto(&[0.0, 1.0], &[2.0, 2.0]);
    assert_eq!(plot.item_legend(c), Some("Unnamed curve 1"));
}

#[test]
fn markers_follow_the_silx_unused_index_from_zero() {
    let mut plot = plot();
    let a = plot.add_point_marker(0.0, 0.0, Color32::RED, Symbol::Circle);
    let b = plot.add_point_marker(1.0, 1.0, Color32::RED, Symbol::Circle);
    assert_eq!(plot.item_legend(a), Some("Unnamed Marker 0"));
    assert_eq!(plot.item_legend(b), Some("Unnamed Marker 1"));
}

#[test]
fn the_fit_window_names_an_unnamed_curve() {
    let mut plot = plot();
    plot.add_curve_auto(&[0.0, 10.0], &[0.0, 10.0]);
    plot.set_graph_x_limits(2.0, 4.0);
    plot.set_fit_open(true);
    assert_eq!(
        plot.fit_widget().title(),
        "Fitting Unnamed curve 1 on x range 2.000000-4.000000"
    );
}
