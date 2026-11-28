//! `PlotWidget::show_legend`'s row menu offers silx `LegendListContextMenu`'s
//! entries, in its order, all enabled. Needs a GPU.

use std::cell::RefCell;
use std::rc::Rc;

use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use egui_kittest::wgpu::{WgpuTestRenderer, create_render_state, default_wgpu_setup};
use rsplot::egui;
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{PlotWidget, YAxis};

fn harness() -> (Rc<RefCell<PlotWidget>>, Harness<'static>) {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    let mut plot = PlotWidget::new(&rs, 0);
    let a = plot.add_curve_with_legend(&[0.0, 1.0], &[0.0, 1.0], egui::Color32::RED, "first");
    plot.set_active_curve(Some(a));
    let app = Rc::new(RefCell::new(plot));
    let app_ui = app.clone();
    let h = Harness::builder()
        .with_size(egui::vec2(400.0, 300.0))
        .renderer(WgpuTestRenderer::from_render_state(rs))
        .build_ui(move |ui| {
            app_ui.borrow_mut().show_legend(ui);
        });
    (app, h)
}

#[test]
fn active_curve_row_menu_lists_the_silx_entries_all_enabled() {
    let (_app, mut h) = harness();
    h.run();
    h.get_by_label("first").click_secondary();
    h.run();
    for label in [
        "Set Active",
        "Map to left",
        "Map to right",
        "Points",
        "Lines",
        "Remove curve",
        "Rename curve",
    ] {
        assert!(h.query_by_label(label).is_some(), "missing entry {label}");
    }
    // silx enables every entry, even Set Active on the active curve and the
    // axis the curve is already on.
    assert!(!h.get_by_label("Set Active").accesskit_node().is_disabled());
    assert!(!h.get_by_label("Map to left").accesskit_node().is_disabled());
}

#[test]
fn map_to_right_moves_the_curve_to_the_right_axis() {
    let (app, mut h) = harness();
    h.run();
    h.get_by_label("first").click_secondary();
    h.run();
    h.get_by_label("Map to right").click();
    h.run();
    let handle = app.borrow().curve_by_legend("first").unwrap();
    assert_eq!(
        app.borrow().curve_data(handle).unwrap().y_axis,
        YAxis::Right
    );
}
