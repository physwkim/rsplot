//! silx `ColormapAction`: opening the dialog edits the active image's
//! colormap, or the plot's default colormap when there is no image.

use egui_kittest::Harness;
use egui_kittest::wgpu::{WgpuTestRenderer, create_render_state, default_wgpu_setup};
use rsplot::egui;
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{Colormap, Plot2D};
use std::cell::RefCell;
use std::rc::Rc;

fn harness() -> (Rc<RefCell<Plot2D>>, Harness<'static>) {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let p = Rc::new(RefCell::new(Plot2D::new(&rs, 0)));
    let renderer = WgpuTestRenderer::from_render_state(rs);
    let pc = p.clone();
    let h = Harness::builder()
        .with_size(egui::vec2(1400.0, 600.0))
        .renderer(renderer)
        .build_ui(move |ui| {
            pc.borrow_mut().show_with_toolbar(ui);
        });
    (p, h)
}

fn gaussian() -> Vec<f32> {
    (0..96 * 128)
        .map(|i| {
            let (x, y) = ((i % 128) as f32 - 64.0, (i / 128) as f32 - 48.0);
            (-(x * x + y * y) / 800.0).exp()
        })
        .collect()
}

#[test]
fn opening_the_dialog_loads_the_plots_colormap() {
    let (p, mut h) = harness();
    p.borrow_mut()
        .set_default_colormap(Colormap::viridis(0.0, 1.0));
    p.borrow_mut()
        .try_add_default_image(128, 96, &gaussian())
        .unwrap();
    p.borrow_mut().set_colormap_dialog_open(true);
    h.run();
    let want = Colormap::viridis(0.0, 1.0);
    let got = p.borrow().colormap_dialog().colormap();
    assert_eq!(got.lut, want.lut, "dialog shows the plot's lut");
    assert_eq!((got.vmin, got.vmax), (0.0, 1.0));
    assert_eq!(p.borrow().default_colormap().lut, want.lut);
    assert_eq!(p.borrow().colorbar_colormap().unwrap().lut, want.lut);
}
