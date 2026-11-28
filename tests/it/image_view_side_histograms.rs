//! silx `ImageView` side histograms: `HISTOGRAMS_COLOR = "blue"` curves
//! (ImageView.py:384) in a layout of image (0,0), vertical histogram (0,1),
//! horizontal histogram (1,0) below the image.

use std::cell::RefCell;
use std::rc::Rc;

use egui_kittest::Harness;
use egui_kittest::wgpu::{WgpuTestRenderer, create_render_state, default_wgpu_setup};
use rsplot::egui::{self, Color32};
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{Colormap, ImageHistogramAxis, ImageView};

fn harness() -> (Rc<RefCell<ImageView>>, Harness<'static>) {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut view = ImageView::new(&rs, 0);
    let data: Vec<f32> = (0..48).map(|i| i as f32).collect();
    view.set_image(8, 6, &data, Colormap::viridis(0.0, 47.0))
        .unwrap();
    let app = Rc::new(RefCell::new(view));
    let app_ui = app.clone();
    let mut h = Harness::builder()
        .with_size(egui::vec2(700.0, 700.0))
        .with_pixels_per_point(1.0)
        .renderer(WgpuTestRenderer::from_render_state(rs))
        .build_ui(move |ui| {
            app_ui.borrow_mut().show(ui, None, None);
        });
    h.step();
    h.step();
    (app, h)
}

#[test]
fn the_side_histogram_curves_are_blue() {
    let (app, _h) = harness();
    let view = app.borrow();
    for axis in [ImageHistogramAxis::X, ImageHistogramAxis::Y] {
        let plot = view.histogram_plot(axis);
        let curves = plot.get_all_curves();
        assert_eq!(curves.len(), 1, "{axis:?}");
        let color = plot.curve_data(curves[0]).expect("curve").color;
        assert_eq!(color, Color32::from_rgb(0, 0, 255), "{axis:?}");
    }
}
