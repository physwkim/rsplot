//! silx `_SymbolToolButtonBase._addSizeSliderToMenu`: the size is a bare
//! `QSlider` over 1..20, not a numeric field.

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use egui_kittest::wgpu::{WgpuTestRenderer, create_render_state, default_wgpu_setup};
use rsplot::Plot2D;
use rsplot::egui;
use rsplot::egui_wgpu::RendererOptions;
use std::cell::RefCell;
use std::rc::Rc;

#[test]
fn the_symbol_size_is_a_slider() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let plot = Rc::new(RefCell::new(Plot2D::new(&rs, 0)));
    let p = plot.clone();
    let mut h = Harness::builder()
        .with_size(egui::vec2(400.0, 400.0))
        .with_pixels_per_point(1.0)
        .renderer(WgpuTestRenderer::from_render_state(rs))
        .build_ui(move |ui| p.borrow_mut().symbol_tool_button(ui));
    h.get_by_label("Symbol").click();
    h.run();
    assert_eq!(
        h.query_all_by_role(egui::accesskit::Role::Slider).count(),
        1,
        "slider"
    );
    assert_eq!(
        h.query_all_by_role(egui::accesskit::Role::SpinButton)
            .count(),
        0,
        "numeric field"
    );
}

/// A `QMenu` stays open while its slider is used and closes on an action.
#[test]
fn the_symbol_menu_stays_open_on_a_slider_click() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let plot = Rc::new(RefCell::new(Plot2D::new(&rs, 0)));
    let p = plot.clone();
    let mut h = Harness::builder()
        .with_size(egui::vec2(400.0, 400.0))
        .with_pixels_per_point(1.0)
        .renderer(WgpuTestRenderer::from_render_state(rs))
        .build_ui(move |ui| p.borrow_mut().symbol_tool_button(ui));
    h.get_by_label("Symbol").click();
    h.run();
    let track = h.get_by_role(egui::accesskit::Role::Slider).rect();
    for pos in [
        track.left_center() + egui::vec2(4.0, 0.0),
        track.right_center() - egui::vec2(4.0, 0.0),
    ] {
        h.hover_at(pos);
        h.drag_at(pos);
        h.step();
        h.drop_at(pos);
        h.run();
        assert!(
            h.query_by_role(egui::accesskit::Role::Slider).is_some(),
            "closed by a slider click"
        );
    }
    h.get_by_label("Diamond").click();
    h.run();
    assert!(
        h.query_by_role(egui::accesskit::Role::Slider).is_none(),
        "open after a symbol"
    );
}
