//! A plot whose colours were never set takes the host theme's: white on a
//! light theme, a black data area in the panel's grey on a dark one. Once the
//! owner sets one, the theme no longer touches them. Needs a GPU (real or
//! software).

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
fn an_unset_plot_takes_the_host_theme() {
    let (rs, plot) = new_plot();
    let mut h = harness(rs, egui::Visuals::dark(), &plot, egui::vec2(500.0, 300.0));
    {
        let p = plot.borrow();
        assert_eq!(p.background_color(), egui::Visuals::dark().panel_fill);
        assert_eq!(p.data_background_color(), Color32::BLACK);
    }
    h.ctx.set_visuals(egui::Visuals::light());
    h.run();
    let p = plot.borrow();
    assert_eq!(p.background_color(), Color32::WHITE);
    assert_eq!(p.data_background_color(), Color32::WHITE);
    assert_eq!(p.foreground_color(), Color32::BLACK);
}

#[test]
fn a_set_colour_keeps_the_plot_off_the_theme() {
    let (rs, plot) = new_plot();
    plot.borrow_mut()
        .set_data_background_color(Some(Color32::BLUE));
    let _h = harness(rs, egui::Visuals::dark(), &plot, egui::vec2(500.0, 300.0));
    let p = plot.borrow();
    assert_eq!(p.background_color(), Color32::WHITE);
    assert_eq!(p.data_background_color(), Color32::BLUE);
    assert_eq!(p.foreground_color(), Color32::BLACK);
}

#[test]
fn a_colour_written_to_the_plot_model_keeps_the_plot_off_the_theme() {
    let (rs, plot) = new_plot();
    let mut h = harness(rs, egui::Visuals::dark(), &plot, egui::vec2(500.0, 300.0));
    plot.borrow_mut()
        .plot_mut()
        .set_grid_color(Some(Color32::RED));
    h.run();
    h.ctx.set_visuals(egui::Visuals::light());
    h.run();
    let p = plot.borrow();
    assert_eq!(p.grid_color(), Some(Color32::RED));
    assert_eq!(p.background_color(), egui::Visuals::dark().panel_fill);
}

#[test]
fn colours_set_on_the_backend_before_the_first_frame_stay() {
    use rsplot::Backend;
    let (rs, plot) = new_plot();
    plot.borrow_mut()
        .backend_mut()
        .set_background_colors(Color32::from_gray(90), Color32::BLUE);
    let _h = harness(rs, egui::Visuals::dark(), &plot, egui::vec2(500.0, 300.0));
    let p = plot.borrow();
    assert_eq!(p.background_color(), Color32::from_gray(90));
    assert_eq!(p.data_background_color(), Color32::BLUE);
}

#[test]
fn on_a_dark_host_the_rows_take_the_host_panel_grey() {
    let (rs, plot) = new_plot();
    let mut host = egui::Visuals::dark();
    host.panel_fill = Color32::from_gray(40);
    let mut h = harness(rs, host, &plot, egui::vec2(500.0, 300.0));
    assert_eq!(plot.borrow().background_color(), Color32::from_gray(40));
    let caption = h.get_by_label("Limits:").rect();
    let img = h.render().unwrap();
    let (x, y) = (
        caption.max.x.round() as u32 + 1,
        caption.center().y.round() as u32,
    );
    assert_eq!(
        img.get_pixel(x, y).0[0],
        40,
        "the row's ground at ({x},{y})"
    );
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
