//! silx `ScatterProfileToolBar` ends in the profile editor's zero-width slot:
//! a hidden widget still takes one item spacing, so the next toolbar starts
//! 1 px later than after a plain button.

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use egui_kittest::wgpu::{WgpuTestRenderer, create_render_state, default_wgpu_setup};
use rsplot::ScatterView;
use rsplot::egui;
use rsplot::egui_wgpu::RendererOptions;
use std::cell::RefCell;
use std::rc::Rc;

#[test]
fn the_output_toolbar_starts_18_px_after_clear_profile() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let v = Rc::new(RefCell::new(ScatterView::new(&rs, 0)));
    let renderer = WgpuTestRenderer::from_render_state(rs);
    let vc = v.clone();
    let mut h = Harness::builder()
        .with_size(egui::vec2(1000.0, 560.0))
        .renderer(renderer)
        .build_ui(move |ui| {
            let mut v = vc.borrow_mut();
            v.show_toolbar(ui);
            v.show(ui);
        });
    h.run();
    let clear = h.get_by_label("Clear the profiles").rect();
    let copy = h
        .get_by_label("Copy a snapshot of the plot into the clipboard")
        .rect();
    // 4 + 9 + 4 of the two toolbars' margins and handle, 1 + 1 of spacing
    // either side of the hidden editor slot.
    assert_eq!(copy.min.x - clear.max.x, 18.0);
}

/// silx `ProfileToolBar` on an image: the 44 px `MenuButtonPopup` button is
/// the icon and its arrow with no gap, then the editor slot's two spacings.
#[test]
fn the_image_profile_arrow_is_glued_and_clear_follows_after_the_editor_slot() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let plot = Rc::new(RefCell::new(rsplot::Plot2D::new(&rs, 0)));
    let renderer = WgpuTestRenderer::from_render_state(rs);
    let pc = plot.clone();
    let mut h = Harness::builder()
        .with_size(egui::vec2(1000.0, 560.0))
        .renderer(renderer)
        .build_ui(move |ui| {
            pc.borrow_mut().show_toolbar(ui);
        });
    h.run();
    let tool = h.get_by_label("Profile tool").rect();
    let arrow = h.get_by_label("Profile modes").rect();
    let clear = h.get_by_label("Clear the profiles").rect();
    assert_eq!(arrow.min.x - tool.max.x, 0.0);
    assert_eq!(clear.min.x - arrow.max.x, 2.0);
}
