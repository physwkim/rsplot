//! silx `setLimits` under keep-aspect widens the tighter axis about its
//! centre from the plot pixel size, so `getLimits` right after it already
//! returns the adjusted range. Needs a GPU (real or software).

use std::cell::RefCell;
use std::rc::Rc;

use egui_kittest::Harness;
use egui_kittest::wgpu::{WgpuTestRenderer, create_render_state, default_wgpu_setup};
use rsplot::egui;
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{PlotWidget, YAxis};

fn shown_plot() -> (Harness<'static>, Rc<RefCell<PlotWidget>>) {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut plot = PlotWidget::new(&rs, 0);
    plot.set_show_colorbar(false);
    plot.set_auto_reset_zoom(false);
    let app = Rc::new(RefCell::new(plot));
    let app_ui = app.clone();
    let mut harness = Harness::builder()
        .with_size(egui::vec2(600.0, 300.0))
        .with_pixels_per_point(1.0)
        .renderer(WgpuTestRenderer::from_render_state(rs))
        .build_ui(move |ui| {
            app_ui.borrow_mut().show(ui);
        });
    harness.run();
    (harness, app)
}

#[test]
fn set_limits_returns_the_aspect_adjusted_range() {
    let (_h, app) = shown_plot();
    let mut p = app.borrow_mut();
    p.add_curve(&[0.0, 1.0], &[0.0, 100.0], egui::Color32::RED);
    p.set_keep_data_aspect_ratio(true);
    let area = p.plot_bounds_in_pixels().unwrap();
    let (w, h) = (f64::from(area.width()), f64::from(area.height()));

    p.set_limits(0.0, 10.0, 0.0, 10.0, None);
    let (x0, x1) = p.x_limits();
    assert_eq!(p.y_limits(YAxis::Left), Some((0.0, 10.0)));
    let want = 10.0 * w / h;
    assert!(
        (x1 - x0 - want).abs() < 1e-6,
        "x span {} want {want}",
        x1 - x0
    );
    assert!((0.5 * (x0 + x1) - 5.0).abs() < 1e-9);

    p.set_limits(0.0, 10.0, 0.0, 100.0, None);
    let (x0, x1) = p.x_limits();
    let want = 100.0 * w / h;
    assert!((x1 - x0 - want).abs() < 1e-6);
    assert_eq!(p.y_limits(YAxis::Left), Some((0.0, 100.0)));
}

#[test]
fn set_limits_without_keep_aspect_is_unchanged() {
    let (_h, app) = shown_plot();
    let mut p = app.borrow_mut();
    p.set_limits(0.0, 10.0, 0.0, 10.0, None);
    assert_eq!(p.x_limits(), (0.0, 10.0));
}

/// The stored range is the displayed range on every write path.
fn assert_stored_is_displayed(p: &PlotWidget) {
    let (x0, x1) = p.x_limits();
    let (y0, y1) = p.y_limits(YAxis::Left).unwrap();
    assert_eq!(p.plot().limits, (x0, x1, y0, y1));
    let area = p.plot_bounds_in_pixels().unwrap();
    let ratio = f64::from(area.width()) / f64::from(area.height());
    assert!(
        ((x1 - x0) / (y1 - y0) - ratio).abs() < 1e-6,
        "{x0} {x1} {y0} {y1}"
    );
}

#[test]
fn a_resize_refits_the_stored_limits_and_resizing_back_restores_them() {
    let (mut h, app) = shown_plot();
    {
        let mut p = app.borrow_mut();
        p.add_curve(&[0.0, 1.0], &[0.0, 100.0], egui::Color32::RED);
        p.set_keep_data_aspect_ratio(true);
        p.set_limits(0.0, 10.0, 0.0, 10.0, None);
    }
    let first = app.borrow().plot().limits;
    h.set_size(egui::vec2(300.0, 300.0));
    h.run();
    h.run();
    {
        let p = app.borrow();
        assert_stored_is_displayed(&p);
        // The Y range set by the caller was kept; X was recomputed.
        assert_eq!(p.y_limits(YAxis::Left), Some((0.0, 10.0)));
        assert_ne!(p.plot().limits, first);
    }
    h.set_size(egui::vec2(600.0, 300.0));
    h.run();
    h.run();
    assert_eq!(app.borrow().plot().limits, first);
}

#[test]
fn toggling_keep_aspect_on_fits_the_stored_limits() {
    let (_h, app) = shown_plot();
    let mut p = app.borrow_mut();
    p.set_limits(0.0, 10.0, 0.0, 10.0, None);
    assert_eq!(p.x_limits(), (0.0, 10.0));
    p.set_keep_data_aspect_ratio(true);
    assert_stored_is_displayed(&p);
}

#[test]
fn reset_zoom_and_zoom_back_store_the_displayed_range() {
    let (_h, app) = shown_plot();
    let mut p = app.borrow_mut();
    p.set_keep_data_aspect_ratio(true);
    p.add_curve(&[0.0, 10.0], &[0.0, 1.0], egui::Color32::RED);
    p.reset_zoom();
    assert_stored_is_displayed(&p);
    p.set_limits(0.0, 4.0, 0.0, 4.0, None);
    assert_stored_is_displayed(&p);
}

/// silx `setLimits` grows the request before the backend picks a dimension
/// from the data range (PlotWidget.py:2785-2805).
#[test]
fn set_limits_contains_the_request_whatever_the_data_range() {
    // Data 100x wider than tall would keep X and crop Y.
    let (_h, app) = shown_plot();
    let mut p = app.borrow_mut();
    p.add_curve(&[0.0, 100.0], &[0.0, 1.0], egui::Color32::RED);
    p.set_keep_data_aspect_ratio(true);
    p.set_limits(0.0, 10.0, 0.0, 10.0, None);
    assert_eq!(p.y_limits(YAxis::Left), Some((0.0, 10.0)));
    assert!(p.x_limits().0 < 0.0 && p.x_limits().1 > 10.0);
    assert_stored_is_displayed(&p);
}

#[test]
fn a_resize_keeps_the_dimension_the_data_range_picks() {
    // Data 100x wider than tall: a resize keeps X (silx `resizeGL`).
    let (mut h, app) = shown_plot();
    let x = {
        let mut p = app.borrow_mut();
        p.add_curve(&[0.0, 100.0], &[0.0, 1.0], egui::Color32::RED);
        p.set_keep_data_aspect_ratio(true);
        p.set_limits(0.0, 10.0, 0.0, 10.0, None);
        p.x_limits()
    };
    h.set_size(egui::vec2(300.0, 300.0));
    h.run();
    h.run();
    let p = app.borrow();
    assert_eq!(p.x_limits(), x);
    assert_stored_is_displayed(&p);
}

#[test]
fn set_graph_x_limits_keeps_x_and_set_graph_y_limits_keeps_y() {
    // Tall data would keep Y for a plain write; the per-axis setters override.
    let (_h, app) = shown_plot();
    let mut p = app.borrow_mut();
    p.add_curve(&[0.0, 1.0], &[0.0, 100.0], egui::Color32::RED);
    p.set_keep_data_aspect_ratio(true);
    p.set_graph_x_limits(0.0, 10.0);
    assert_eq!(p.x_limits(), (0.0, 10.0));
    assert_stored_is_displayed(&p);

    // Wide data would keep X for a plain write.
    p.clear();
    p.add_curve(&[0.0, 100.0], &[0.0, 1.0], egui::Color32::RED);
    p.set_graph_y_limits(0.0, 10.0, YAxis::Left);
    assert_eq!(p.y_limits(YAxis::Left), Some((0.0, 10.0)));
    assert_stored_is_displayed(&p);
}
