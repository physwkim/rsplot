//! silx sets the foreground, grid, background and data-area background one
//! at a time; the data area follows the background until set on its own, and
//! the grid follows the foreground until set on its own.

use egui_kittest::wgpu::{create_render_state, default_wgpu_setup};
use rsplot::PlotWidget;
use rsplot::egui::Color32;
use rsplot::egui_wgpu::RendererOptions;

fn plot() -> PlotWidget {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    PlotWidget::new(&rs, 0)
}

#[test]
fn data_area_follows_the_background_until_set_on_its_own() {
    let mut p = plot();
    p.set_background_color(Color32::RED);
    assert_eq!(p.background_color(), Color32::RED);
    assert_eq!(p.data_background_color(), Color32::RED);
    p.set_data_background_color(Some(Color32::BLUE));
    p.set_background_color(Color32::GREEN);
    assert_eq!(p.data_background_color(), Color32::BLUE);
    p.set_data_background_color(None);
    assert_eq!(p.data_background_color(), Color32::GREEN);
}

#[test]
fn foreground_and_grid_are_independent() {
    let mut p = plot();
    p.set_grid_color(Some(Color32::YELLOW));
    p.set_foreground_color(Color32::RED);
    assert_eq!(p.foreground_color(), Color32::RED);
    assert_eq!(p.grid_color(), Some(Color32::YELLOW));
    p.set_grid_color(None);
    assert_eq!(p.grid_color(), None);
    assert_eq!(p.foreground_color(), Color32::RED);
}

#[test]
fn defaults_are_white_background_and_black_foreground() {
    let p = plot();
    assert_eq!(p.background_color(), Color32::WHITE);
    assert_eq!(p.foreground_color(), Color32::BLACK);
    assert_eq!(p.data_background_color(), Color32::WHITE);
}

#[test]
fn margin_renders_white_under_a_dark_host_theme() {
    use egui_kittest::Harness;
    use egui_kittest::wgpu::WgpuTestRenderer;
    use rsplot::egui;
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut plot = PlotWidget::new(&rs, 0);
    plot.set_show_colorbar(false);
    let plot = std::rc::Rc::new(std::cell::RefCell::new(plot));
    let plot_ui = plot.clone();
    let mut harness = Harness::builder()
        .with_size(egui::vec2(300.0, 200.0))
        .with_pixels_per_point(1.0)
        .renderer(WgpuTestRenderer::from_render_state(rs))
        .build_ui(move |ui| {
            ui.ctx().set_visuals(egui::Visuals::dark());
            plot_ui.borrow_mut().show(ui);
        });
    harness.step();
    harness.step();
    let image = harness.render().expect("headless wgpu render");
    // Just above the data area: margin, no tick or label.
    let area = plot.borrow().plot_bounds_in_pixels().unwrap();
    let px = image.get_pixel(area.center().x as u32, area.min.y as u32 - 3);
    assert_eq!(px.0[..3], [255, 255, 255], "margin pixel {px:?}");
}
