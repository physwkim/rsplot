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
    assert_eq!(p.background_color(), Some(Color32::RED));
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
    assert_eq!(p.foreground_color(), Some(Color32::RED));
    assert_eq!(p.grid_color(), Some(Color32::YELLOW));
    p.set_grid_color(None);
    assert_eq!(p.grid_color(), None);
    assert_eq!(p.foreground_color(), Some(Color32::RED));
}
