//! silx click selection picks only `isSelectable()` items
//! (PlotInteraction.py:1217): curves and scatters default to selectable,
//! shapes, images, histograms and markers do not.
//! Needs a GPU (real or software).

use std::cell::RefCell;
use std::rc::Rc;

use egui_kittest::Harness;
use egui_kittest::wgpu::{WgpuTestRenderer, create_render_state, default_wgpu_setup};
use rsplot::egui::{self, Color32};
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{ItemHandle, PlotEvent, PlotWidget, YAxis};

fn shown() -> (Rc<RefCell<PlotWidget>>, ItemHandle, ItemHandle) {
    let (app, rect, curve, _) = shown_with_harness();
    (app, rect, curve)
}

fn shown_with_harness() -> (
    Rc<RefCell<PlotWidget>>,
    ItemHandle,
    ItemHandle,
    Harness<'static>,
) {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut plot = PlotWidget::new(&rs, 0);
    let rect = plot.add_rectangle(0.0, 0.0, 10.0, 10.0, Color32::BLUE, true);
    let x: Vec<f64> = (0..=200).map(|i| i as f64 / 10.0).collect();
    let curve = plot.add_curve(&x, &x, Color32::RED);
    plot.set_show_colorbar(false);
    plot.set_auto_reset_zoom(false);
    plot.set_graph_x_limits(0.0, 20.0);
    plot.set_graph_y_limits(0.0, 20.0, YAxis::Left);
    plot.set_active_item(None);
    let app = Rc::new(RefCell::new(plot));
    let app_ui = app.clone();
    let mut harness = Harness::builder()
        .with_size(egui::vec2(400.0, 300.0))
        .with_pixels_per_point(1.0)
        .renderer(WgpuTestRenderer::from_render_state(rs))
        .build_ui(move |ui| {
            app_ui.borrow_mut().show(ui);
        });
    harness.step();
    harness.step();
    (app, rect, curve, harness)
}

fn px(plot: &PlotWidget, x: f32, y: f32) -> (f32, f32) {
    let area = plot.plot_bounds_in_pixels().expect("data area");
    (
        area.left() + x / 20.0 * area.width(),
        area.bottom() - y / 20.0 * area.height(),
    )
}

#[test]
fn defaults_follow_silx_item_classes() {
    let (app, rect, curve) = shown();
    let p = app.borrow();
    assert_eq!(p.is_item_selectable(curve), Some(true));
    assert_eq!(p.is_item_selectable(rect), Some(false));
}

#[test]
fn click_skips_unselectable_items_and_setter_enables_them() {
    let (app, rect, curve) = shown();
    let mut p = app.borrow_mut();
    // (8, 2) is inside the rectangle and off the y = x curve.
    let (x, y) = px(&p, 8.0, 2.0);
    assert_eq!(p.select_item_at(x, y), None);
    assert_eq!(p.active_item(), None);
    // (4, 4) is on the curve and inside the rectangle: the curve is
    // selectable, the rectangle underneath is not.
    let (x, y) = px(&p, 4.0, 4.0);
    assert_eq!(p.select_item_at(x, y), Some(curve));
    assert_eq!(p.active_item(), Some(curve));
    p.set_item_selectable(rect, true);
    let (x, y) = px(&p, 8.0, 2.0);
    assert_eq!(p.select_item_at(x, y), Some(rect));
    // A shape is picked but never becomes active: the curve stays current.
    assert_eq!(p.active_item(), Some(curve));
}

/// silx `_handleClick` reports markers, `Curve` and `ImageBase` only.
#[test]
fn a_click_on_a_selectable_histogram_reports_nothing() {
    let (app, _, _, mut harness) = shown_with_harness();
    let histogram = {
        let mut p = app.borrow_mut();
        p.clear();
        let h = p
            .add_histogram(&[0.0, 10.0, 20.0], &[15.0, 15.0], Color32::GREEN)
            .expect("histogram");
        p.set_item_selectable(h, true);
        p.set_graph_x_limits(0.0, 20.0);
        p.set_graph_y_limits(0.0, 20.0, YAxis::Left);
        h
    };
    harness.step();
    harness.step();
    let at = {
        let p = app.borrow();
        let (x, y) = px(&p, 5.0, 15.0);
        assert_eq!(p.pick_items(x, y).first().map(|i| i.0), Some(histogram));
        egui::pos2(x, y)
    };
    app.borrow_mut().drain_events();
    harness.hover_at(at);
    harness.step();
    harness.drag_at(at);
    harness.step();
    harness.drop_at(at);
    harness.step();
    let events = app.borrow_mut().drain_events();
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, PlotEvent::CurveClicked { .. })),
        "{events:?}"
    );
}
