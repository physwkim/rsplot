//! A copy, print or save snapshot is taken at the plot widget's size on screen
//! (silx `saveGraph` reads `_plotFrame.size`, in device pixels,
//! BackendOpenGL.py:1432-1439). Needs a GPU.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use egui_kittest::Harness;
use egui_kittest::wgpu::{WgpuTestRenderer, create_render_state, default_wgpu_setup};
use rsplot::Plot1D;
use rsplot::egui;
use rsplot::egui_wgpu::RendererOptions;

#[test]
fn the_snapshot_size_follows_the_shown_widget() {
    for ppp in [1.0_f32, 2.0] {
        let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
        rsplot::install(&rs);
        let plot = Rc::new(RefCell::new(Plot1D::new(&rs, 0)));
        assert_eq!(plot.borrow().snapshot_size(), (1024, 768));
        let shown = Rc::new(Cell::new(egui::Rect::NOTHING));
        let (app, rect) = (plot.clone(), shown.clone());
        let mut h = Harness::builder()
            .with_size(egui::vec2(500.0, 400.0))
            .with_pixels_per_point(ppp)
            .renderer(WgpuTestRenderer::from_render_state(rs))
            .build_ui(move |ui| {
                rect.set(app.borrow_mut().show(ui).response.rect);
            });
        for size in [egui::vec2(500.0, 400.0), egui::vec2(800.0, 300.0)] {
            h.set_size(size);
            h.step();
            h.step();
            let widget = shown.get().size() * ppp;
            let expected = (widget.x.round() as u32, widget.y.round() as u32);
            assert_eq!(plot.borrow().snapshot_size(), expected, "ppp {ppp}");
        }
    }
}
