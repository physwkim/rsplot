//! `LimitsChanged` follows every limits set, changed or not: silx `setLimits`
//! always notifies (PlotWidget.py:2808-2812), `Axis.setLimits` only on a
//! change (items/axis.py:123-136). Needs a GPU (real or software).

use std::cell::RefCell;
use std::rc::Rc;

use egui_kittest::Harness;
use egui_kittest::wgpu::{WgpuTestRenderer, create_render_state, default_wgpu_setup};
use rsplot::egui::{self, Color32};
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{PlotEvent, PlotWidget, YAxis};

fn plot() -> (rsplot::egui_wgpu::RenderState, PlotWidget) {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut p = PlotWidget::new(&rs, 0);
    p.add_curve(&[0.0, 10.0], &[0.0, 10.0], Color32::RED);
    p.drain_events();
    (rs, p)
}

fn limits_events(p: &mut PlotWidget) -> usize {
    p.drain_events()
        .iter()
        .filter(|e| matches!(e, PlotEvent::LimitsChanged { .. }))
        .count()
}

#[test]
fn setting_both_axes_reports_even_the_same_limits() {
    let (_rs, mut p) = plot();
    p.set_limits(0.0, 10.0, 0.0, 10.0, None);
    p.set_limits(0.0, 10.0, 0.0, 10.0, None);
    assert_eq!(limits_events(&mut p), 2);
}

#[test]
fn setting_one_axis_reports_a_change_only() {
    let (_rs, mut p) = plot();
    p.set_graph_x_limits(2.0, 4.0);
    p.set_graph_y_limits(2.0, 4.0, YAxis::Left);
    assert_eq!(limits_events(&mut p), 2);
    p.set_graph_x_limits(2.0, 4.0);
    p.set_graph_y_limits(2.0, 4.0, YAxis::Left);
    assert_eq!(limits_events(&mut p), 0);
}

#[test]
fn every_reset_zoom_reports_while_an_axis_is_auto() {
    let (_rs, mut p) = plot();
    p.reset_zoom();
    p.reset_zoom();
    assert_eq!(limits_events(&mut p), 2);
    p.plot_mut().set_x_autoscale(false);
    p.plot_mut().set_y_autoscale(false);
    p.plot_mut().set_y2_autoscale(false);
    // silx `_resetZoom`: "No reset required".
    p.reset_zoom();
    assert_eq!(limits_events(&mut p), 0);
}

#[test]
fn zoom_back_to_the_view_on_screen_reports() {
    let (_rs, mut p) = plot();
    p.plot_mut().push_limits();
    assert!(p.zoom_back());
    assert_eq!(limits_events(&mut p), 1);
}

#[test]
fn an_arrow_pan_the_constraints_undo_still_reports() {
    let (rs, mut p) = plot();
    p.set_limits(0.0, 10.0, 0.0, 10.0, None);
    p.plot_mut().x_constraints.min_pos = Some(0.0);
    p.plot_mut().x_constraints.max_pos = Some(10.0);
    let app = Rc::new(RefCell::new(p));
    let app_ui = app.clone();
    let mut h = Harness::builder()
        .with_size(egui::vec2(500.0, 400.0))
        .with_pixels_per_point(1.0)
        .renderer(WgpuTestRenderer::from_render_state(rs))
        .build_ui(move |ui| {
            app_ui.borrow_mut().show(ui);
        });
    h.run_steps(2);
    let at = app
        .borrow()
        .plot_bounds_in_pixels()
        .expect("data area")
        .center();
    h.hover_at(at);
    h.step();
    h.drag_at(at);
    h.step();
    h.drop_at(at);
    h.run_steps(2);
    app.borrow_mut().drain_events();
    h.key_press(egui::Key::ArrowRight);
    h.run_steps(2);
    let mut p = app.borrow_mut();
    assert_eq!(p.x_limits(), (0.0, 10.0));
    assert_eq!(limits_events(&mut p), 1);
}
