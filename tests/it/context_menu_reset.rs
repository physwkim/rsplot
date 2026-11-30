//! The plot menu's "Reset Zoom" and "Zoom Back" reset as the toolbar does
//! (silx `resetZoom`, PlotWidget.py:888-960). Needs a GPU (real or software).

use std::cell::RefCell;
use std::rc::Rc;

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use egui_kittest::wgpu::{WgpuTestRenderer, create_render_state, default_wgpu_setup};
use rsplot::egui::{self, Color32};
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{PlotWidget, YAxis};

type Shared = Rc<RefCell<PlotWidget>>;

fn shown(x: &[f64], y: &[f64]) -> (Shared, Harness<'static>) {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut p = PlotWidget::new(&rs, 0);
    p.add_curve(x, y, Color32::RED);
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
    (app, h)
}

fn choose(app: &Shared, h: &mut Harness<'static>, entry: &str) {
    let at = app
        .borrow()
        .plot_bounds_in_pixels()
        .expect("data area")
        .center();
    h.hover_at(at);
    h.step();
    for pressed in [true, false] {
        h.event(egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Secondary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        });
        h.step();
    }
    h.run_steps(2);
    h.get_by_label(entry).click();
    h.run_steps(3);
}

fn squares() -> (Vec<f64>, Vec<f64>) {
    let x: Vec<f64> = (0..10).map(f64::from).collect();
    let y = x.iter().map(|v| v * v).collect();
    (x, y)
}

fn fixed_x_keeps_its_limits(entry: &str) {
    let (x, y) = squares();
    let (app, mut h) = shown(&x, &y);
    {
        let mut p = app.borrow_mut();
        p.set_limits(2.0, 4.0, 0.0, 1.0, None);
        p.plot_mut().set_x_autoscale(false);
        p.drain_events();
    }
    h.step();
    choose(&app, &mut h, entry);
    let p = app.borrow();
    assert_eq!(p.x_limits(), (2.0, 4.0));
    assert_eq!(p.y_limits(YAxis::Left).unwrap(), (4.0, 16.0));
}

#[test]
fn menu_reset_zoom_keeps_a_fixed_axis() {
    fixed_x_keeps_its_limits("Reset Zoom");
}

/// silx `LimitsHistory.pop` calls `resetZoom` on an empty history.
#[test]
fn menu_zoom_back_with_no_history_keeps_a_fixed_axis() {
    fixed_x_keeps_its_limits("Zoom Back");
}

#[test]
fn menu_reset_zoom_leaves_out_what_a_log_axis_cannot_show() {
    let (app, mut h) = shown(&[-5.0, 1.0, 10.0], &[1.0, 2.0, 3.0]);
    app.borrow_mut().set_x_log(true);
    h.step();
    app.borrow_mut().set_limits(2.0, 3.0, 0.0, 1.0, None);
    h.step();
    choose(&app, &mut h, "Reset Zoom");
    let p = app.borrow();
    assert_eq!(p.x_limits(), (1.0, 10.0));
    assert_eq!(p.y_limits(YAxis::Left).unwrap(), (2.0, 3.0));
}
