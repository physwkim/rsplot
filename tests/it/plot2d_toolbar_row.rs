//! silx's Plot2D toolbar is one row at 700 px; it has no options button (silx `Plot2D` is `control=False`).

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use egui_kittest::wgpu::{WgpuTestRenderer, create_render_state, default_wgpu_setup};
use rsplot::Plot2D;
use rsplot::egui;
use rsplot::egui_wgpu::RendererOptions;
use std::cell::RefCell;
use std::rc::Rc;

#[test]
fn the_plot2d_toolbar_is_one_row_without_an_options_button() {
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
    assert!(h.query_by_label("…").is_none());
    assert!(h.query_by_label("Plot options").is_none());
    let (min, max) = ys
        .iter()
        .fold((f32::MAX, f32::MIN), |a, y| (a.0.min(*y), a.1.max(*y)));
    assert!(max - min < 4.0, "toolbar spans several rows: {ys:?}");
}

/// silx `Plot1D` (`control=True`): the options button is the last item of its
/// own toolbar, ending at its 4 px margin.
#[test]
fn the_plot1d_options_button_is_right_aligned() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let p = Rc::new(RefCell::new(rsplot::Plot1D::new(&rs, 0)));
    let mut h = Harness::builder()
        .with_size(egui::vec2(1400.0, 200.0))
        .with_pixels_per_point(1.0)
        .renderer(WgpuTestRenderer::from_render_state(rs))
        .build_ui(move |ui| {
            p.borrow_mut().show_toolbar(ui);
        });
    for _ in 0..4 {
        h.step();
    }
    let button = h.get_by_label("Plot options").rect();
    assert!(button.max.x >= 1400.0 - 12.0, "{button:?}");
    assert!(h.query_by_label("…").is_none());
}

/// The option button's QToolBar keeps Fusion's margins (frame width 2 plus
/// item margin 2), so the button ends 4 px inside the toolbar's right edge
/// (silx capture: the menu arrow ends at x634 of 640).
#[test]
fn the_plot1d_options_button_ends_4_px_inside_the_toolbar() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let p = Rc::new(RefCell::new(rsplot::Plot1D::new(&rs, 0)));
    let right = Rc::new(std::cell::Cell::new(0.0_f32));
    let right_in = right.clone();
    let mut h = Harness::builder()
        .with_size(egui::vec2(640.0, 200.0))
        .with_pixels_per_point(1.0)
        .renderer(WgpuTestRenderer::from_render_state(rs))
        .build_ui(move |ui| {
            right_in.set(ui.max_rect().right());
            p.borrow_mut().show_toolbar(ui);
        });
    for _ in 0..4 {
        h.step();
    }
    let button = h.get_by_label("Plot options").rect();
    assert_eq!(button.max.x, right.get() - 4.0, "{button:?}");
}

fn toolbar_harness(width: f32) -> Harness<'static> {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut plot = Plot2D::new(&rs, 0);
    plot.try_add_default_image(4, 3, &[0.0; 12]).unwrap();
    let p = Rc::new(RefCell::new(plot));
    let mut h = Harness::builder()
        .with_size(egui::vec2(width, 520.0))
        .with_pixels_per_point(1.0)
        .renderer(WgpuTestRenderer::from_render_state(rs))
        .build_ui(move |ui| {
            p.borrow_mut().show_toolbar(ui);
        });
    for _ in 0..4 {
        h.step();
    }
    h
}

/// A QToolBar never wraps: what does not fit goes behind the extension button.
#[test]
fn a_narrow_toolbar_keeps_one_row_and_moves_the_rest_behind_the_extension_button() {
    let h = toolbar_harness(300.0);
    let ys: Vec<f32> = h
        .get_all_by_role(egui::accesskit::Role::Button)
        .map(|n| n.rect().center().y)
        .collect();
    let (min, max) = ys
        .iter()
        .fold((f32::MAX, f32::MIN), |a, y| (a.0.min(*y), a.1.max(*y)));
    assert!(max - min < 4.0, "toolbar spans several rows: {ys:?}");
    // Every toolbar that does not fit has its own extension button.
    let ext = h.query_all_by_label("»").next().expect("a button").rect();
    let mut h = h;
    h.query_all_by_label("»").next().unwrap().click();
    for _ in 0..4 {
        h.step();
    }
    let in_menu = h
        .get_all_by_role(egui::accesskit::Role::Button)
        .filter(|n| n.rect().min.y > ext.max.y)
        .count();
    assert!(in_menu > 0, "the hidden items are not in the menu");
}

#[test]
fn a_toolbar_that_fits_has_no_extension_button() {
    let h = toolbar_harness(1400.0);
    assert!(h.query_by_label("»").is_none());
}
