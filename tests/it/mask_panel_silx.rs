//! The mask panel follows silx `MaskToolsWidget` / `MaskToolsDockWidget`.

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use egui_kittest::wgpu::{WgpuTestRenderer, create_render_state, default_wgpu_setup};
use rsplot::Plot2D;
use rsplot::egui;
use rsplot::egui_wgpu::RendererOptions;
use std::cell::RefCell;
use std::rc::Rc;

fn plot2d() -> (Harness<'static>, Rc<RefCell<Plot2D>>) {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut plot = Plot2D::new(&rs, 0);
    plot.try_add_default_image(8, 6, &[0.5; 48]).unwrap();
    plot.set_mask_tools_open(true);
    let p = Rc::new(RefCell::new(plot));
    let pc = p.clone();
    let mut h = Harness::builder()
        .with_size(egui::vec2(900.0, 600.0))
        .with_pixels_per_point(1.0)
        .renderer(WgpuTestRenderer::from_render_state(rs))
        .build_ui(move |ui| {
            pc.borrow_mut().show_with_toolbar(ui);
        });
    h.run();
    (h, p)
}

#[test]
fn there_is_no_eraser_tool() {
    let (h, _) = plot2d();
    assert!(h.query_by_label("Eraser").is_none());
}

#[test]
fn mask_colours_are_api_only() {
    let (h, _) = plot2d();
    assert!(h.query_by_label("Reset color").is_none());
}

#[test]
fn panel_groups_follow_silx_order() {
    let (h, _) = plot2d();
    let y = |label: &str| {
        h.query_all_by_label(label)
            .map(|n| n.rect().min.y)
            .min_by(f32::total_cmp)
            .unwrap_or_else(|| panic!("no {label} group"))
    };
    let ys = [y("Mask"), y("Draw tools"), y("Threshold"), y("Other tools")];
    assert!(ys.windows(2).all(|w| w[0] < w[1]), "{ys:?}");
}

#[test]
fn mask_level_is_a_spinbox_before_the_display_slider() {
    let (h, _) = plot2d();
    let level = h.get_by_label("Mask level:").rect();
    let display = h.get_by_label("Display:").rect();
    assert!(level.min.y < display.min.y);
    assert!(h.query_by_label("Transparent").is_some() && h.query_by_label("Opaque").is_some());
}
