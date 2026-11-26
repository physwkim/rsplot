//! silx `ImageDataAggregated`: the aggregation level of detail comes from the
//! size of a screen pixel in data units, so zooming in refines the image.

use std::cell::RefCell;
use std::rc::Rc;

use egui_kittest::Harness;
use egui_kittest::wgpu::{WgpuTestRenderer, create_render_state, default_wgpu_setup};
use rsplot::egui;
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{AggregationMode, Backend, Colormap, ImageSpec, Plot2D};

#[test]
fn zooming_in_refines_an_aggregated_image() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut plot = Plot2D::new(&rs, 0);
    let data: Vec<f32> = (0..256 * 256).map(|i| i as f32).collect();
    let handle = plot.add_image_spec(ImageSpec::scalar(
        256,
        256,
        &data,
        Colormap::viridis(0.0, 65535.0),
    ));
    assert!(plot.set_image_aggregation(handle, AggregationMode::Max));
    plot.set_limits(0.0, 256.0, 0.0, 256.0, None);
    let app = Rc::new(RefCell::new(plot));
    let ui_app = app.clone();
    let mut h = Harness::builder()
        .with_size(egui::vec2(200.0, 200.0))
        .with_pixels_per_point(1.0)
        .renderer(WgpuTestRenderer::from_render_state(rs))
        .build_ui(move |ui| {
            ui_app.borrow_mut().show(ui);
        });
    h.step();
    h.step();
    let area = app
        .borrow()
        .backend()
        .plot_bounds_in_pixels()
        .expect("area");
    // silx: lod = max(1, ceil(data units per pixel / scale)).
    let lod = |units: f64, pixels: f32| (units / f64::from(pixels)).ceil().max(1.0) as u32;
    let (lx, ly) = (lod(256.0, area.width()), lod(256.0, area.height()));
    assert!(
        lx > 1,
        "the test needs an area narrower than 256 px: {} x {}",
        area.width(),
        area.height()
    );
    let size = |app: &Rc<RefCell<Plot2D>>| app.borrow().backend().image_displayed_size(handle);
    assert_eq!(size(&app), Some((256 / lx, 256 / ly)));

    app.borrow_mut().set_limits(0.0, 8.0, 0.0, 8.0, None);
    h.step();
    h.step();
    let (lx, ly) = (lod(8.0, area.width()), lod(8.0, area.height()));
    assert_eq!(size(&app), Some((256 / lx, 256 / ly)));
}
