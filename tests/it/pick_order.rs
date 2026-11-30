//! `PlotWidget.pickItems` walks the stack front to back; `PlotWidget.getItems`
//! keeps the order of addition (silx PlotWidget.py:3646, BackendBase.py:311).

use egui_kittest::Harness;
use egui_kittest::wgpu::{WgpuTestRenderer, create_render_state, default_wgpu_setup};
use rsplot::egui::Color32;
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{PlotWidget, Symbol, YAxis, egui};
use std::cell::RefCell;
use std::rc::Rc;

#[test]
fn items_pick_in_stack_order_and_list_in_order_of_addition() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut plot = PlotWidget::new(&rs, 0);
    // Added front to back, so every pair is stacked against its order of addition.
    let marker = plot.add_point_marker(5.0, 5.0, Color32::RED, Symbol::Circle);
    let curve = plot.add_curve(&[0.0, 5.0, 10.0], &[0.0, 5.0, 10.0], Color32::BLUE);
    let image = plot.add_image_default(10, 10, &[0.0; 100]);

    let plot = Rc::new(RefCell::new(plot));
    let plot_ui = plot.clone();
    let mut harness = Harness::builder()
        .with_size(egui::vec2(400.0, 400.0))
        .renderer(WgpuTestRenderer::from_render_state(rs.clone()))
        .build_ui(move |ui| {
            plot_ui.borrow_mut().show(ui);
        });
    harness.step();
    harness.step();

    let plot = plot.borrow();
    let at = plot
        .data_to_pixel(5.0, 5.0, YAxis::Left)
        .expect("transform");
    let picked: Vec<_> = plot.pick_items(at.x, at.y).iter().map(|p| p.0).collect();
    assert_eq!(picked, [marker, curve, image]);
    assert_eq!(plot.items_back_to_front(), [image, curve, marker]);
    assert_eq!(plot.get_items(), [marker, curve, image]);
}
