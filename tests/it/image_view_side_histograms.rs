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

#[test]
fn the_grid_is_image_histograms_radar_with_spacing_zero() {
    use rsplot::YAxis;
    let (app, _h) = harness();
    let view = app.borrow();
    let px = |p: &rsplot::Plot1D, x: f64, y: f64| p.data_to_pixel(x, y, YAxis::Left).unwrap();
    let img = view
        .image_plot()
        .data_to_pixel(0.0, 0.0, YAxis::Left)
        .unwrap();
    let img_far = view
        .image_plot()
        .data_to_pixel(8.0, 6.0, YAxis::Left)
        .unwrap();
    let (img_top, img_bottom) = (img.y.min(img_far.y), img.y.max(img_far.y));
    let (img_left, img_right) = (img.x.min(img_far.x), img.x.max(img_far.x));
    let (hx0, hx1) = view
        .histogram_plot(ImageHistogramAxis::X)
        .y_limits(YAxis::Left)
        .unwrap();
    let histo_h = px(
        view.histogram_plot(ImageHistogramAxis::X),
        3.0,
        (hx0 + hx1) / 2.0,
    );
    let (vx0, vx1) = view.histogram_plot(ImageHistogramAxis::Y).x_limits();
    let histo_v = px(
        view.histogram_plot(ImageHistogramAxis::Y),
        (vx0 + vx1) / 2.0,
        3.0,
    );
    assert!(
        histo_h.y > img_bottom,
        "horizontal histogram below the image"
    );
    assert!((img_left..=img_right).contains(&histo_h.x));
    assert!(
        histo_v.x > img_right,
        "vertical histogram right of the image"
    );
    assert!((img_top..=img_bottom).contains(&histo_v.y));

    // Radar (1,1) spans columns 1-2: right of the horizontal histogram's column,
    // 200 px tall, reaching the window's right edge; no gap (spacing 0).
    let radar = view.radar().rect();
    assert_eq!(radar.height(), 200.0);
    assert_eq!(
        radar.right(),
        692.0,
        "window edge less the 8 px panel margin"
    );
    assert_eq!(radar.bottom(), 692.0);
    assert_eq!(radar.width(), 200.0, "histogram column, colorbar hidden");
    assert!(radar.top() > histo_h.y - 100.0);
}

/// silx clips each plot to its widget: the vertical histogram's Y label hangs
/// 3/4 of the left margin left of the axis, so its fork falls left of the
/// widget and only the stem survives (image_view.silx.png x=500..504).
#[test]
fn the_vertical_histograms_y_label_is_clipped_at_its_widget_edge() {
    let (_app, mut h) = harness();
    let img = h.render().expect("render");
    // Root ui margin 8 px; the strip is 200 wide and ends at the window's right
    // edge less that margin, so its left edge is at 700 - 8 - 200.
    let edge = 700 - 8 - 200;
    let dark = |x: u32, y: u32| {
        let p = img.get_pixel(x, y).0;
        p[0] < 110 && p[1] < 110 && p[2] < 110
    };
    let mut hits = Vec::new();
    for x in edge - 8..edge {
        for y in 8..692 {
            if dark(x, y) {
                hits.push((x, y));
            }
        }
    }
    assert!(hits.is_empty(), "painted left of the strip: {hits:?}");
}
