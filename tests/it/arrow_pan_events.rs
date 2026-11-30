//! An arrow-key pan reports the new limits, then the pointer over them (silx
//! `PlotWidget.keyPressEvent`, PlotWidget.py:3897-3911). Needs a GPU (real or
//! software).

use std::cell::RefCell;
use std::rc::Rc;

use egui_kittest::Harness;
use egui_kittest::wgpu::{WgpuTestRenderer, create_render_state, default_wgpu_setup};
use rsplot::egui::{self, Color32};
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{PlotEvent, PlotWidget, YAxis};

#[test]
fn an_arrow_pan_reports_limits_changed_before_the_pointer() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut p = PlotWidget::new(&rs, 0);
    p.set_auto_reset_zoom(false);
    p.set_limits(0.0, 10.0, 0.0, 10.0, None);
    p.add_x_marker(6.0, Color32::RED);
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
    // Over x = 5, which the pan by a tenth of the range puts on the marker.
    let area = app.borrow().plot_bounds_in_pixels().expect("data area");
    let at = area.center();
    h.hover_at(at);
    h.step();
    h.drag_at(at);
    h.step();
    h.drop_at(at);
    h.run_steps(2);
    h.hover_at(at);
    h.run_steps(2);
    app.borrow_mut().drain_events();
    h.key_press(egui::Key::ArrowRight);
    h.step();
    let mut p = app.borrow_mut();
    assert_eq!(p.x_limits(), (1.0, 11.0));
    assert_eq!(p.y_limits(YAxis::Left).unwrap(), (0.0, 10.0));
    let events = p.drain_events();
    let limits = events
        .iter()
        .position(|e| matches!(e, PlotEvent::LimitsChanged { .. }))
        .expect("limits changed");
    let pointer = events
        .iter()
        .position(|e| matches!(e, PlotEvent::ItemHovered { .. }))
        .expect("the marker under the still pointer");
    assert!(limits < pointer, "{events:?}");
}
