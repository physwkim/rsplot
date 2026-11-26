//! silx `PlotWidget.pickItems(x, y, condition)` (PlotWidget.py:3646): every
//! visible item under a pixel, ordered front to back.
//! Needs a GPU (real or software).

use std::cell::RefCell;
use std::rc::Rc;

use egui_kittest::Harness;
use egui_kittest::wgpu::{WgpuTestRenderer, create_render_state, default_wgpu_setup};
use rsplot::egui::{self, Color32};
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{PlotWidget, YAxis};

fn shown() -> (
    Rc<RefCell<PlotWidget>>,
    rsplot::ItemHandle,
    rsplot::ItemHandle,
) {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut plot = PlotWidget::new(&rs, 0);
    let a = plot.add_rectangle(0.0, 0.0, 10.0, 10.0, Color32::RED, true);
    let b = plot.add_rectangle(5.0, 5.0, 15.0, 15.0, Color32::BLUE, true);
    plot.set_show_colorbar(false);
    plot.set_auto_reset_zoom(false);
    plot.set_graph_x_limits(0.0, 20.0);
    plot.set_graph_y_limits(0.0, 20.0, YAxis::Left);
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
    (app, a, b)
}

fn px(plot: &PlotWidget, x: f32, y: f32) -> (f32, f32) {
    let area = plot.plot_bounds_in_pixels().expect("data area");
    (
        area.left() + x / 20.0 * area.width(),
        area.bottom() - y / 20.0 * area.height(),
    )
}

#[test]
fn items_come_front_to_back() {
    let (app, a, b) = shown();
    let p = app.borrow();
    let (x, y) = px(&p, 7.0, 7.0);
    let hit: Vec<_> = p.pick_items(x, y).into_iter().map(|(h, _)| h).collect();
    assert_eq!(hit, vec![b, a]);
    let (x, y) = px(&p, 2.0, 2.0);
    let hit: Vec<_> = p.pick_items(x, y).into_iter().map(|(h, _)| h).collect();
    assert_eq!(hit, vec![a]);
    let (x, y) = px(&p, 18.0, 18.0);
    assert!(p.pick_items(x, y).is_empty());
}

#[test]
fn hidden_items_and_condition_are_skipped() {
    let (app, a, b) = shown();
    let mut p = app.borrow_mut();
    let (x, y) = px(&p, 7.0, 7.0);
    p.set_item_visible(b, false);
    let hit: Vec<_> = p.pick_items(x, y).into_iter().map(|(h, _)| h).collect();
    assert_eq!(hit, vec![a]);
    p.set_item_visible(b, true);
    let hit: Vec<_> = p
        .pick_items_where(x, y, |h| h != a)
        .into_iter()
        .map(|(h, _)| h)
        .collect();
    assert_eq!(hit, vec![b]);
}
