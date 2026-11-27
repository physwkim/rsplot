//! silx `ComplexImageView.setData` resets the zoom when the data shape
//! changes and keeps it when only the values change.

use egui_kittest::Harness;
use egui_kittest::wgpu::{WgpuTestRenderer, create_render_state, default_wgpu_setup};
use rsplot::egui;
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{ComplexImageView, ComplexMode};
use std::cell::RefCell;
use std::rc::Rc;

#[test]
fn set_data_resets_zoom_only_when_the_shape_changes() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut view = ComplexImageView::new(&rs, 0);
    view.set_mode(ComplexMode::Absolute);
    view.set_data(2, 2, &[(1.0, 0.0); 4]).unwrap();
    let view = Rc::new(RefCell::new(view));
    let v = view.clone();
    let mut harness = Harness::builder()
        .with_size(egui::vec2(400.0, 300.0))
        .with_pixels_per_point(1.0)
        .renderer(WgpuTestRenderer::from_render_state(rs.clone()))
        .build_ui(move |ui| {
            v.borrow_mut().show(ui);
        });
    harness.step();
    harness.step();
    view.borrow_mut()
        .plot_mut()
        .set_limits(0.25, 0.75, 0.25, 0.75, None);
    harness.step();
    let zoomed = view.borrow().plot().x_limits();

    // Same shape: the zoom is kept.
    view.borrow_mut().set_data(2, 2, &[(2.0, 0.0); 4]).unwrap();
    harness.step();
    harness.step();
    assert_eq!(view.borrow().plot().x_limits(), zoomed);

    // New shape: the view resets to the new data bounds.
    view.borrow_mut().set_data(4, 4, &[(1.0, 0.0); 16]).unwrap();
    harness.step();
    harness.step();
    let (lo, hi) = view.borrow().plot().x_limits();
    assert!(
        lo <= 0.0 && hi >= 4.0,
        "limits {lo}..{hi} should cover 0..4"
    );
}
