//! silx draws the grid in the frame layer, under the plot items
//! (`GLPlotFrame` before the item pass in `BackendOpenGL.paintGL`), so an
//! opaque image hides the grid lines behind it.
//! Needs a GPU (real or software).

use std::cell::RefCell;
use std::rc::Rc;

use egui_kittest::Harness;
use egui_kittest::wgpu::{WgpuTestRenderer, create_render_state, default_wgpu_setup};
use rsplot::egui::{self, Color32};
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{Colormap, ImageSpec, PlotWidget, YAxis};

const W: usize = 400;
const H: usize = 300;

/// Pure-red pixels (the grid color; nothing else on the plot is red).
fn red_pixels(with_image: bool) -> usize {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut plot = PlotWidget::new(&rs, 0);
    if with_image {
        let data = vec![0.5f32; 400];
        plot.add_image_spec(ImageSpec::scalar(
            20,
            20,
            &data,
            Colormap::viridis(0.0, 1.0),
        ));
    }
    plot.set_show_colorbar(false);
    plot.set_graph_grid(true);
    plot.set_foreground_colors(Color32::BLACK, Color32::from_rgb(255, 0, 0));
    plot.set_auto_reset_zoom(false);
    plot.set_graph_x_limits(0.0, 20.0);
    plot.set_graph_y_limits(0.0, 20.0, YAxis::Left);

    let app = Rc::new(RefCell::new(plot));
    let app_ui = app.clone();
    let mut harness = Harness::builder()
        .with_size(egui::vec2(W as f32, H as f32))
        .with_pixels_per_point(1.0)
        .renderer(WgpuTestRenderer::from_render_state(rs))
        .build_ui(move |ui| {
            app_ui.borrow_mut().show(ui);
        });
    harness.step();
    harness.step();
    let image = harness.render().expect("headless wgpu render");
    image
        .as_raw()
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|p| p[0] > 200 && p[1] < 60 && p[2] < 60)
        .count()
}

#[test]
fn opaque_image_hides_the_grid_behind_it() {
    assert!(
        red_pixels(false) > 200,
        "control: grid visible without an image"
    );
    assert_eq!(red_pixels(true), 0, "grid must not be drawn over the image");
}
