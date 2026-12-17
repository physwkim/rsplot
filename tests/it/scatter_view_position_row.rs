//! The ScatterView position row is silx's `PositionInfo` strip: the window
//! grey, with nothing drawn at its right end. With no colours set the plot
//! takes the host theme, so on a dark host the strip is the dark panel.

use egui_kittest::Harness;
use egui_kittest::wgpu::WgpuTestRenderer;
use rsplot::egui;
use rsplot::{Colormap, ScatterView};

fn pixels(host: egui::Visuals) -> (u32, u32, impl Fn(u32, u32) -> [u8; 3]) {
    let rs = crate::gpu::render_state();
    rsplot::install(&rs);
    let mut sv = ScatterView::new(&rs, 0);
    let (x, y, v): (Vec<f64>, Vec<f64>, Vec<f64>) = (0..100)
        .map(|i| ((i % 10) as f64, (i / 10) as f64, i as f64 / 100.0))
        .fold((vec![], vec![], vec![]), |mut a, p| {
            a.0.push(p.0);
            a.1.push(p.1);
            a.2.push(p.2);
            a
        });
    sv.set_data(&x, &y, &v, Colormap::viridis(0.0, 1.0))
        .unwrap();
    let mut h = Harness::builder()
        .with_accessibility_check(false)
        .with_size(egui::vec2(700.0, 520.0))
        .with_pixels_per_point(1.0)
        .renderer(WgpuTestRenderer::from_render_state(rs))
        .build_ui(move |ui| {
            sv.show_toolbar(ui);
            sv.show(ui);
        });
    h.ctx.set_visuals(host);
    h.run();
    let img = h.render().unwrap();
    let (w, hh) = img.dimensions();
    (w, hh, move |x, y| {
        let p = img.get_pixel(x, y).0;
        [p[0], p[1], p[2]]
    })
}

#[test]
fn the_position_row_is_window_grey_with_nothing_at_its_right_end() {
    let (w, h, at) = pixels(rsplot::widget::palette::fusion_visuals());
    // Right end of the row, inside the harness margin; the row is 14 px high,
    // sampled on its top pixel row above the glyphs
    // (Ubuntu-Light at 13 ppem).
    assert_eq!(at(w - 8 - 5, h - 8 - 8), [239; 3]);
    assert_eq!(at(w - 8 - 200, h - 8 - 13), [239; 3]);
}

#[test]
fn the_position_row_takes_the_dark_panel_on_a_dark_host() {
    let (w, h, at) = pixels(egui::Visuals::dark());
    assert_eq!(at(w - 8 - 200, h - 8 - 13), [27; 3]);
}
