//! A plot's rows are drawn on its own background, the spacing below them
//! included, not on the host panel. Needs a GPU (real or software).

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use egui_kittest::wgpu::WgpuTestRenderer;
use rsplot::Plot1D;
use rsplot::egui::{self, Color32};
use rsplot::egui_wgpu::RenderState;
use std::cell::RefCell;
use std::rc::Rc;

fn harness(
    rs: RenderState,
    visuals: egui::Visuals,
    plot: &Rc<RefCell<Plot1D>>,
    size: egui::Vec2,
) -> Harness<'static> {
    let p = plot.clone();
    let mut h = Harness::builder()
        .with_accessibility_check(false)
        .with_size(size)
        .with_pixels_per_point(1.0)
        .renderer(WgpuTestRenderer::from_render_state(rs))
        .build_ui(move |ui| {
            let panel = ui.visuals().panel_fill;
            ui.painter()
                .rect_filled(ui.ctx().content_rect(), 0.0, panel);
            let mut p = p.borrow_mut();
            p.show_limits_toolbar(ui);
            p.show(ui);
        });
    h.ctx.set_visuals(visuals);
    h.run();
    h
}

fn new_plot() -> (RenderState, Rc<RefCell<Plot1D>>) {
    let rs = crate::gpu::render_state();
    rsplot::install(&rs);
    let plot = Rc::new(RefCell::new(Plot1D::new(&rs, 0)));
    (rs, plot)
}

#[test]
fn the_limits_row_covers_the_spacing_below_it() {
    let (rs, plot) = new_plot();
    plot.borrow_mut()
        .set_background_colors(Color32::from_gray(27), Color32::BLACK);
    let mut h = harness(rs, egui::Visuals::light(), &plot, egui::vec2(500.0, 300.0));
    let caption = h.get_by_label("Limits:").rect();
    let img = h.render().unwrap();
    let host = egui::Visuals::light().panel_fill.r();
    // Between the caption and the next label: the row's own ground.
    let x = caption.max.x.round() as u32 + 1;
    // From inside the row down into the plot's own background.
    for y in caption.center().y.round() as u32..caption.max.y.round() as u32 + 30 {
        let px = img.get_pixel(x, y).0[0];
        assert_ne!(px, host, "host panel shows through at ({x},{y})");
    }
}
