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
/// own toolbar, flush with the window's right edge.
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
    assert!(button.max.x > 1400.0 - 12.0, "{button:?}");
    assert!(h.query_by_label("…").is_none());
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
    let ext = h.get_by_label("»").rect();
    let mut h = h;
    h.get_by_label("»").click();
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

/// silx fits every ImageView and StackView button in a 700 px window.
#[test]
fn the_image_and_stack_view_toolbars_fit_700_px_without_an_extension_button() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let iv = Rc::new(RefCell::new(rsplot::ImageView::new(&rs, 0)));
    let (a, b) = (iv.clone(), iv);
    let mut h = Harness::builder()
        .with_size(egui::vec2(700.0, 200.0))
        .with_pixels_per_point(1.0)
        .build_ui(move |ui| {
            a.borrow_mut().show_toolbar(ui);
        });
    for _ in 0..4 {
        h.step();
    }
    assert!(h.query_by_label("»").is_none(), "ImageView overflows");
    drop(b);
    let rs2 = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs2);
    let sv = Rc::new(RefCell::new(rsplot::StackView::new(&rs2, 0)));
    let mut h = Harness::builder()
        .with_size(egui::vec2(700.0, 200.0))
        .with_pixels_per_point(1.0)
        .build_ui(move |ui| {
            sv.borrow_mut().show_toolbar(ui);
        });
    for _ in 0..4 {
        h.step();
    }
    assert!(h.query_by_label("»").is_none(), "StackView overflows");
}

/// silx `ImageView` is a `PlotWindow` (`ImageView.py:420`): its toolbar has
/// neither the `Plot2D` show-axis button nor a colorbar button.
#[test]
fn the_image_view_toolbar_has_no_show_axis_or_colorbar_button() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let iv = Rc::new(RefCell::new(rsplot::ImageView::new(&rs, 0)));
    let mut h = Harness::builder()
        .with_size(egui::vec2(1400.0, 200.0))
        .with_pixels_per_point(1.0)
        .build_ui(move |ui| {
            iv.borrow_mut().show_toolbar(ui);
        });
    for _ in 0..4 {
        h.step();
    }
    assert!(
        h.query_by_label("Show plot axis when checked, otherwise hide them")
            .is_none()
    );
    assert!(h.query_by_label("Show/Hide the colorbar").is_none());
    assert!(h.query_by_label("Show/hide side histogram").is_some());
}
