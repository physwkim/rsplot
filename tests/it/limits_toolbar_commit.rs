//! silx `LimitsToolBar` applies a limit only on `editingFinished`
//! (LimitsToolBar.py:75-90), not at every keystroke.

use std::cell::RefCell;
use std::rc::Rc;

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use egui_kittest::wgpu::{WgpuTestRenderer, create_render_state, default_wgpu_setup};
use rsplot::PlotWidget;
use rsplot::egui;
use rsplot::egui_wgpu::RendererOptions;

#[test]
fn limit_is_applied_when_editing_finishes() {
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

    let field = h
        .get_all_by_role(egui::accesskit::Role::TextInput)
        .next()
        .expect("x-min field");
    field.click();
    h.step();
    h.get_all_by_role(egui::accesskit::Role::TextInput)
        .next()
        .unwrap()
        .type_text("-5");
    h.step();
    assert_eq!(
        app.borrow().get_graph_x_limits(),
        (0.0, 10.0),
        "typing must not change the limits"
    );
    h.key_press(egui::Key::Enter);
    h.step();
    h.step();
    assert_eq!(
        app.borrow().get_graph_x_limits(),
        (-50.0, 10.0),
        "\"-5\" typed before the 0"
    );
}
