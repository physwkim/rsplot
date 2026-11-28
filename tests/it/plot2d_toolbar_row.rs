//! silx's Plot2D toolbar is one row at 700 px; the trailing "…" menu stays on it.

use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use egui_kittest::wgpu::{WgpuTestRenderer, create_render_state, default_wgpu_setup};
use rsplot::Plot2D;
use rsplot::egui;
use rsplot::egui_wgpu::RendererOptions;
use std::cell::RefCell;
use std::rc::Rc;

#[test]
fn the_plot2d_toolbar_is_one_row_ending_with_the_more_menu() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut plot = Plot2D::new(&rs, 0);
    plot.try_add_default_image(4, 3, &[0.0; 12]).unwrap();
    let p = Rc::new(RefCell::new(plot));
    let pc = p.clone();
    let mut h = Harness::builder()
        .with_size(egui::vec2(700.0, 520.0))
        .with_pixels_per_point(1.0)
        .renderer(WgpuTestRenderer::from_render_state(rs))
        .build_ui(move |ui| {
            pc.borrow_mut().show_toolbar(ui);
        });
    h.run();
    let ys: Vec<f32> = h
        .get_all_by_role(egui::accesskit::Role::Button)
        .map(|n| n.rect().center().y)
        .collect();
    let more = h.get_by_label("…").rect();
    let (min, max) = ys
        .iter()
        .fold((f32::MAX, f32::MIN), |a, y| (a.0.min(*y), a.1.max(*y)));
    assert!(max - min < 4.0, "toolbar spans several rows: {ys:?}");
    assert!(ys.iter().all(|y| *y <= more.center().y + 4.0));
}
