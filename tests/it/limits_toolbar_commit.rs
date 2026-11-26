//! silx `LimitsToolBar` applies a limit only on `editingFinished`
//! (LimitsToolBar.py:75-90), not at every step of a drag.

use std::cell::RefCell;
use std::rc::Rc;

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use egui_kittest::wgpu::{WgpuTestRenderer, create_render_state, default_wgpu_setup};
use rsplot::PlotWidget;
use rsplot::egui;
use rsplot::egui_wgpu::RendererOptions;

#[test]
fn limit_is_applied_when_the_drag_ends() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut plot = PlotWidget::new(&rs, 0);
    plot.set_graph_x_limits(0.0, 10.0);
    let app = Rc::new(RefCell::new(plot));
    let app_ui = app.clone();
    let mut h = Harness::builder()
        .with_size(egui::vec2(600.0, 60.0))
        .with_pixels_per_point(1.0)
        .renderer(WgpuTestRenderer::from_render_state(rs))
        .build_ui(move |ui| {
            app_ui.borrow_mut().show_limits_toolbar(ui);
        });
    h.step();
    h.step();
    assert_eq!(app.borrow().get_graph_x_limits(), (0.0, 10.0));

    let start = h
        .get_all_by_role(egui::accesskit::Role::SpinButton)
        .next()
        .expect("x-min field")
        .rect()
        .center();
    let end = egui::pos2(start.x + 60.0, start.y);
    h.hover_at(start);
    h.step();
    h.drag_at(start);
    h.step();
    for t in [0.25f32, 0.5, 0.75, 1.0] {
        h.hover_at(start + (end - start) * t);
        h.step();
    }
    assert_eq!(
        app.borrow().get_graph_x_limits(),
        (0.0, 10.0),
        "mid-drag must not change the limits"
    );
    h.drop_at(end);
    h.step();
    h.step();
    let (lo, _) = app.borrow().get_graph_x_limits();
    assert!(lo > 0.0, "the drag result is applied on release, got {lo}");
}
