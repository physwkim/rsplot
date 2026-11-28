//! silx `StackView` keeps no colormap of its own: it reads the image's.

use std::cell::RefCell;
use std::rc::Rc;

use egui_kittest::Harness;
use egui_kittest::wgpu::{WgpuTestRenderer, create_render_state, default_wgpu_setup};
use rsplot::egui;
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{Colormap, StackView};

#[test]
fn an_edit_of_the_image_colormap_survives_a_frame_change() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut v = StackView::new(&rs, 0);
    v.set_volume(
        (0..40).map(|i| i as f32).collect(),
        [10, 2, 2],
        Colormap::viridis(0.0, 1.0),
    )
    .unwrap();
    let v = Rc::new(RefCell::new(v));
    let vc = v.clone();
    let mut h = Harness::builder()
        .with_size(egui::vec2(700.0, 520.0))
        .renderer(WgpuTestRenderer::from_render_state(rs))
        .build_ui(move |ui| {
            vc.borrow_mut().show(ui);
        });
    h.run();
    // What the colormap dialog does: edit the active image's colormap.
    assert!(v.borrow_mut().set_active_image_levels(2.0, 3.0));
    v.borrow_mut().set_frame(1);
    h.run();
    let cm = v.borrow().colormap().clone();
    assert_eq!((cm.vmin, cm.vmax), (2.0, 3.0));
}
