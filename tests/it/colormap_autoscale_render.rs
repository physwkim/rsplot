//! Headless readback: an autoscale colormap (`Colormap::autoscale`, silx
//! `Colormap(name)` with `vmin = vmax = None`) maps a 2D item's own data range
//! onto the full LUT. Data in `[10, 20]` must render its minimum dark and its
//! maximum bright through the gray LUT, not saturate against the `[0, 1]`
//! placeholder the colormap carries before it sees data. Needs a GPU (real or
//! software).

use std::cell::RefCell;
use std::rc::Rc;

use egui_kittest::Harness;
use egui_kittest::wgpu::{WgpuTestRenderer, create_render_state, default_wgpu_setup};
use rsplot::egui::{self, Pos2};
use rsplot::egui_wgpu::{RenderState, RendererOptions};
use rsplot::{
    Colormap, ColormapName, ImageView, PlotWidget, ScatterView, ScatterVisualization, YAxis,
};

const W: usize = 400;
const H: usize = 300;

/// A widget drawn by [`render_gray`]: a bare plot or a `ScatterView`.
trait Shown: 'static {
    fn plot(&mut self) -> &mut PlotWidget;
    fn draw(&mut self, ui: &mut egui::Ui);
}

impl Shown for PlotWidget {
    fn plot(&mut self) -> &mut PlotWidget {
        self
    }
    fn draw(&mut self, ui: &mut egui::Ui) {
        self.show(ui);
    }
}

impl Shown for ScatterView {
    fn plot(&mut self) -> &mut PlotWidget {
        self
    }
    fn draw(&mut self, ui: &mut egui::Ui) {
        self.show(ui);
    }
}

/// Render `item` over the pinned view `[0, 2] x [0, 1]` and return the gray
/// level (red channel) at each data point of `probes`.
fn render_gray(rs: RenderState, mut item: impl Shown, probes: &[(f64, f64)]) -> Vec<u8> {
    let plot = item.plot();
    plot.set_show_colorbar(false);
    plot.set_auto_reset_zoom(false);
    plot.set_graph_x_limits(0.0, 2.0);
    plot.set_graph_y_limits(0.0, 1.0, YAxis::Left);
    let app = Rc::new(RefCell::new(item));
    let app_ui = app.clone();
    let mut harness = Harness::builder()
        .with_size(egui::vec2(W as f32, H as f32))
        .with_pixels_per_point(1.0)
        .renderer(WgpuTestRenderer::from_render_state(rs))
        .build_ui(move |ui| app_ui.borrow_mut().draw(ui));
    harness.step();
    harness.step();
    let image = harness.render().expect("headless wgpu render");
    let raw = image.as_raw();
    probes
        .iter()
        .map(|&(x, y)| {
            let p: Pos2 = app
                .borrow_mut()
                .plot()
                .data_to_pixel(x, y, YAxis::Left)
                .expect("display transform cached after render");
            let (px, py) = (p.x.round() as usize, p.y.round() as usize);
            raw[(py * W + px) * 4]
        })
        .collect()
}

fn new_render_state() -> RenderState {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    rs
}

#[test]
fn autoscale_image_spans_its_data_range() {
    let rs = new_render_state();
    let mut plot = PlotWidget::new(&rs, 0);
    // Two pixels, 10 and 20, covering x in [0, 1] and [1, 2].
    plot.add_image(2, 1, &[10.0, 20.0], Colormap::autoscale(ColormapName::Gray));
    let gray = render_gray(rs, plot, &[(0.5, 0.5), (1.5, 0.5)]);
    assert!(
        gray[0] < 30,
        "data minimum must map to the dark end, got {gray:?}"
    );
    assert!(
        gray[1] > 225,
        "data maximum must map to the bright end, got {gray:?}"
    );
}

#[test]
fn explicit_levels_on_an_autoscale_image_are_kept() {
    // silx `setVRange`: levels set on an auto image pin it, so drawing must
    // not re-autoscale them. Levels (0, 40) put 10 and 20 at gray 64 and 128.
    let rs = new_render_state();
    let mut plot = PlotWidget::new(&rs, 0);
    plot.add_image(2, 1, &[10.0, 20.0], Colormap::autoscale(ColormapName::Gray));
    assert!(plot.set_active_image_levels(0.0, 40.0));
    let gray = render_gray(rs, plot, &[(0.5, 0.5), (1.5, 0.5)]);
    assert!(
        gray[0].abs_diff(64) <= 4 && gray[1].abs_diff(128) <= 4,
        "levels (0, 40) must hold, got {gray:?}"
    );
}

#[test]
fn image_view_colorbar_shows_the_autoscaled_range() {
    let rs = new_render_state();
    let mut view = ImageView::new(&rs, 0);
    view.set_image(2, 1, &[10.0, 20.0], Colormap::autoscale(ColormapName::Gray))
        .expect("image data");
    let bar = view.colorbar();
    assert_eq!(
        (
            bar.colormap.as_ref().unwrap().vmin,
            bar.colormap.as_ref().unwrap().vmax
        ),
        (10.0, 20.0)
    );
}

#[test]
fn autoscale_scatter_points_span_their_value_range() {
    let rs = new_render_state();
    let mut scatter = ScatterView::new(&rs, 0);
    scatter.set_y_inverted(false);
    scatter.set_keep_data_aspect_ratio(false);
    scatter
        .set_data(
            &[0.5, 1.5],
            &[0.5, 0.5],
            &[10.0, 20.0],
            Colormap::autoscale(ColormapName::Gray),
        )
        .expect("scatter data");
    scatter.set_visualization(ScatterVisualization::Points);
    let bar = scatter.colorbar().expect("colorbar after set_data");
    assert_eq!(
        (
            bar.colormap.as_ref().unwrap().vmin,
            bar.colormap.as_ref().unwrap().vmax
        ),
        (10.0, 20.0),
        "the colorbar shows the autoscaled range"
    );
    let gray = render_gray(rs, scatter, &[(0.5, 0.5), (1.5, 0.5)]);
    assert!(
        gray[0] < 30,
        "value minimum must map to the dark end, got {gray:?}"
    );
    assert!(
        gray[1] > 225,
        "value maximum must map to the bright end, got {gray:?}"
    );
}

#[test]
fn image_view_colorbar_is_empty_for_an_rgba_or_removed_active_image() {
    // silx `ColorBarWidget._activeImageChanged`: RGB(A) image -> no colormap;
    // no active image -> no colormap.
    let rs = new_render_state();
    let mut view = ImageView::new(&rs, 0);
    view.set_image(2, 1, &[10.0, 20.0], Colormap::autoscale(ColormapName::Gray))
        .expect("image data");
    assert!(view.colorbar().colormap.is_some());

    let rgba = view
        .image_plot_mut()
        .add_image_spec(rsplot::ImageSpec::rgba(1, 1, &[[255, 0, 0, 255]]));
    view.image_plot_mut().set_active_image(Some(rgba));
    assert!(view.colorbar().colormap.is_none(), "RGBA gives no colormap");

    view.image_plot_mut().remove(rgba);
    assert!(view.colorbar().colormap.is_none(), "removed image");
}

#[test]
fn image_view_colorbar_tracks_a_colormap_change() {
    let rs = new_render_state();
    let mut view = ImageView::new(&rs, 0);
    view.set_image(2, 1, &[10.0, 20.0], Colormap::autoscale(ColormapName::Gray))
        .expect("image data");
    view.set_colormap(Colormap::new(ColormapName::Gray, 12.0, 18.0));
    let cm = view.colorbar().colormap.expect("colormap");
    assert_eq!((cm.vmin, cm.vmax), (12.0, 18.0));
}

/// silx `ScatterView` fills the colorbar with a white background.
#[test]
fn scatter_view_colorbar_has_a_white_background() {
    let rs = new_render_state();
    let mut scatter = ScatterView::new(&rs, 0);
    scatter
        .set_data(
            &[0.5, 1.5],
            &[0.5, 0.5],
            &[10.0, 20.0],
            Colormap::autoscale(ColormapName::Gray),
        )
        .expect("scatter data");
    let app = Rc::new(RefCell::new(scatter));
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
    let raw = image.as_raw();
    // Right of the gradient, clear of the tick labels.
    let at = (8 * W + 370) * 4;
    assert_eq!(&raw[at..at + 3], &[255, 255, 255]);
}

#[test]
fn image_view_colorbar_before_any_image_shows_the_plot_default_colormap() {
    // silx `ColorBarWidget._connectPlot`: no active image or scatter syncs the
    // bar with the plot's default colormap (gray), not a private viridis.
    let rs = new_render_state();
    let view = ImageView::new(&rs, 0);
    let cm = view.colorbar().colormap.expect("default colormap bar");
    assert_eq!(cm.name(), view.image_plot().default_colormap().name());
    assert_eq!(cm.name(), Some("gray".to_owned()));
}

/// Distinct colours in the right-hand `strip` columns of an `ImageView` drawn
/// with its interactive colorbar.
fn interactive_bar_colours(rgba_image: bool) -> usize {
    let rs = new_render_state();
    let mut view = ImageView::new(&rs, 0);
    view.set_image(
        2,
        1,
        &[10.0, 20.0],
        Colormap::autoscale(ColormapName::Viridis),
    )
    .expect("image data");
    if rgba_image {
        let rgba = view
            .image_plot_mut()
            .add_image_spec(rsplot::ImageSpec::rgba(1, 1, &[[255, 0, 0, 255]]));
        view.image_plot_mut().set_active_image(Some(rgba));
    }
    view.set_interactive_colorbar(true);
    let app = Rc::new(RefCell::new(view));
    let app_ui = app.clone();
    let mut harness = Harness::builder()
        .with_size(egui::vec2(W as f32, H as f32))
        .with_pixels_per_point(1.0)
        .renderer(WgpuTestRenderer::from_render_state(rs))
        .build_ui(move |ui| {
            app_ui.borrow_mut().show(ui, None, None);
        });
    harness.step();
    harness.step();
    let image = harness.render().expect("headless wgpu render");
    let raw = image.as_raw();
    let mut seen = std::collections::HashSet::new();
    for y in 0..H {
        for x in (W - 70)..W {
            let at = (y * W + x) * 4;
            seen.insert([raw[at], raw[at + 1], raw[at + 2]]);
        }
    }
    seen.len()
}

#[test]
fn image_view_interactive_colorbar_is_empty_for_an_rgba_active_image() {
    // silx `ColorBarWidget._activeImageChanged`: an RGB(A) active image shows
    // no colormap, so the histogram bar must not draw its gradient.
    let scalar = interactive_bar_colours(false);
    let rgba = interactive_bar_colours(true);
    assert!(
        rgba * 4 < scalar,
        "RGBA image: {rgba} colours in the bar strip vs {scalar} for a scalar image"
    );
}

#[test]
fn image_view_shows_rgba_data_without_a_colormap() {
    // silx `ImageView.setImage` accepts an (h, w, 3|4) array; the bar then
    // shows no colormap, and a later 2D image brings it back.
    let rs = new_render_state();
    let mut view = ImageView::new(&rs, 0);
    view.set_image(2, 1, &[10.0, 20.0], Colormap::autoscale(ColormapName::Gray))
        .expect("image data");
    view.set_image_rgb(1, 1, 4, &[255, 0, 0, 255])
        .expect("rgba data");
    assert!(view.colorbar().colormap.is_none());
    assert_eq!(view.image_plot().get_all_images().len(), 1);
    assert!(
        view.set_image_rgb(2, 2, 4, &[0; 4]).is_err(),
        "length mismatch is refused"
    );
    view.set_image(2, 1, &[10.0, 20.0], Colormap::autoscale(ColormapName::Gray))
        .expect("image data");
    assert!(view.colorbar().colormap.is_some());
    assert_eq!(view.image_plot().get_all_images().len(), 1);
}

#[test]
fn image_view_rgba_side_histograms_sum_the_intensity() {
    // silx `ImageRgba._getValueData`: (0.299 R + 0.587 G + 0.114 B) * A / 255,
    // summed per column / row by `computeProfileSumOnRange`.
    let rs = new_render_state();
    let mut view = ImageView::new(&rs, 0);
    view.set_image_rgb(2, 1, 4, &[100, 0, 0, 255, 0, 200, 0, 128])
        .expect("rgba data");
    let cols = view
        .histogram(rsplot::ImageHistogramAxis::X)
        .expect("histogram");
    let expected = [100.0 * 0.299, 200.0 * 0.587 * 128.0 / 255.0];
    for (got, want) in cols.data.iter().zip(expected) {
        assert!((got - want).abs() < 1e-3, "got {got}, want {want}");
    }
    let rows = view
        .histogram(rsplot::ImageHistogramAxis::Y)
        .expect("histogram");
    assert!((rows.data[0] - (expected[0] + expected[1])).abs() < 1e-3);
}

#[test]
fn image_view_accepts_rgb_without_alpha_as_opaque() {
    // silx `setImage` takes (h, w, 3): `_convertImageToRgba32` adds alpha 255.
    let rs = new_render_state();
    let mut view = ImageView::new(&rs, 0);
    view.set_image_rgb(2, 1, 3, &[100, 0, 0, 0, 200, 0])
        .expect("rgb data");
    assert!(view.colorbar().colormap.is_none());
    let cols = view
        .histogram(rsplot::ImageHistogramAxis::X)
        .expect("histogram");
    for (got, want) in cols.data.iter().zip([100.0 * 0.299, 200.0 * 0.587]) {
        assert!((got - want).abs() < 1e-3, "got {got}, want {want}");
    }
    assert!(view.set_image_rgb(2, 1, 2, &[0; 4]).is_err(), "2 channels");
    assert!(view.set_image_rgb(2, 1, 3, &[0; 5]).is_err(), "length");
}

/// Pixels that read as opaque red in an `ImageView` showing one red RGBA image
/// at `alpha`.
fn opaque_red_pixels(alpha: f32) -> usize {
    let rs = new_render_state();
    let mut view = ImageView::new(&rs, 0);
    view.set_image_rgb(1, 1, 4, &[255, 0, 0, 255])
        .expect("rgba data");
    view.set_alpha(alpha);
    let app = Rc::new(RefCell::new(view));
    let app_ui = app.clone();
    let mut harness = Harness::builder()
        .with_size(egui::vec2(W as f32, H as f32))
        .with_pixels_per_point(1.0)
        .renderer(WgpuTestRenderer::from_render_state(rs))
        .build_ui(move |ui| {
            app_ui.borrow_mut().show(ui, None, None);
        });
    harness.step();
    harness.step();
    let image = harness.render().expect("headless wgpu render");
    image
        .pixels()
        .filter(|p| p.0[0] > 230 && p.0[1] < 40 && p.0[2] < 40)
        .count()
}

#[test]
fn image_view_alpha_slider_applies_to_an_rgba_image() {
    // silx `ImageRgba._addBackendRenderer` passes `alpha=self.getAlpha()`, and
    // `ActiveImageAlphaSlider` sets it on the active image.
    let solid = opaque_red_pixels(1.0);
    assert!(solid > 100, "opaque image is solid red, got {solid}");
    assert_eq!(opaque_red_pixels(0.5), 0, "half alpha blends with the page");
}

/// Show `view` for two frames so `show` runs its per-frame updates.
fn show_frames(view: ImageView, rs: egui_wgpu::RenderState) -> ImageView {
    let app = Rc::new(RefCell::new(view));
    let app_ui = app.clone();
    let mut harness = Harness::builder()
        .with_size(egui::vec2(W as f32, H as f32))
        .with_pixels_per_point(1.0)
        .renderer(WgpuTestRenderer::from_render_state(rs))
        .build_ui(move |ui| {
            app_ui.borrow_mut().show(ui, None, None);
        });
    harness.step();
    harness.step();
    drop(harness);
    Rc::try_unwrap(app).ok().expect("single owner").into_inner()
}

#[test]
fn image_view_side_histograms_cover_the_visible_range() {
    // silx `computeProfileSumOnRange`: limits become pixel indices with
    // `int((lim - origin) / scale)`, the subset is `[min, min(max, size) + 1)`.
    let rs = new_render_state();
    let mut view = ImageView::new(&rs, 0);
    let data: Vec<f32> = (0..16).map(|i| i as f32).collect();
    view.set_image(4, 4, &data, Colormap::autoscale(ColormapName::Gray))
        .expect("image");
    let full = view
        .histogram(rsplot::ImageHistogramAxis::X)
        .expect("histogram");
    assert_eq!(full.extent, (0.0, 4.0));

    view.image_plot_mut().set_graph_x_limits(1.2, 2.7);
    view.image_plot_mut()
        .set_graph_y_limits(0.0, 1.5, rsplot::YAxis::Left);
    let view = show_frames(view, rs);
    let cols = view
        .histogram(rsplot::ImageHistogramAxis::X)
        .expect("histogram");
    assert_eq!(cols.extent, (1.0, 3.0));
    // rows 0-1, columns 1-2: (1 + 5, 2 + 6)
    assert_eq!(cols.data, vec![6.0, 8.0]);
    let rows = view
        .histogram(rsplot::ImageHistogramAxis::Y)
        .expect("histogram");
    assert_eq!(rows.extent, (0.0, 2.0));
    // columns 1-2: (1 + 2, 5 + 6)
    assert_eq!(rows.data, vec![3.0, 11.0]);
}

/// The `(column, row, value)` and status text under the cursor after hovering
/// data point `(x, y)` of an `ImageView` that `fill` has loaded.
fn hovered_value(
    fill: impl FnOnce(&mut ImageView),
    x: f64,
    y: f64,
) -> Option<(f64, f64, rsplot::PixelValue)> {
    let rs = new_render_state();
    let mut view = ImageView::new(&rs, 0);
    fill(&mut view);
    let app = Rc::new(RefCell::new(view));
    let app_ui = app.clone();
    let mut harness = Harness::builder()
        .with_size(egui::vec2(W as f32, H as f32))
        .with_pixels_per_point(1.0)
        .renderer(WgpuTestRenderer::from_render_state(rs))
        .build_ui(move |ui| {
            app_ui.borrow_mut().show(ui, None, None);
        });
    harness.step();
    harness.step();
    let at = app
        .borrow()
        .image_plot()
        .data_to_pixel(x, y, rsplot::YAxis::Left)
        .expect("transform");
    harness.hover_at(at);
    harness.step();
    harness.hover_at(at + egui::vec2(1.0, 0.0));
    harness.step();
    app.borrow().value_changed()
}

#[test]
fn image_view_pixel_readout_carries_the_colour_of_an_rgba_image() {
    // silx `valueChanged` emits the raw (h, w, 3|4) element and the status bar
    // formats it as "RGBA: r, g, b, a" / "RGB: r, g, b" (`%.3g`).
    let rgba = hovered_value(
        |v| {
            v.set_image_rgb(2, 1, 4, &[100, 0, 0, 255, 0, 200, 0, 128])
                .unwrap()
        },
        1.5,
        0.5,
    )
    .expect("over the image");
    assert_eq!(rgba.2, rsplot::PixelValue::Rgba([0, 200, 0, 128]));
    assert_eq!(rgba.2.status_text(), "RGBA: 0, 200, 0, 128");
    let rgb = hovered_value(
        |v| v.set_image_rgb(2, 1, 3, &[100, 0, 0, 0, 200, 0]).unwrap(),
        0.5,
        0.5,
    )
    .expect("over the image");
    assert_eq!(rgb.2, rsplot::PixelValue::Rgb([100, 0, 0]));
    assert_eq!(rgb.2.status_text(), "RGB: 100, 0, 0");
    let scalar = hovered_value(
        |v| {
            v.set_image(2, 1, &[10.0, 20.5], Colormap::autoscale(ColormapName::Gray))
                .unwrap()
        },
        1.5,
        0.5,
    )
    .expect("over the image");
    assert_eq!(scalar.2, rsplot::PixelValue::Scalar(20.5));
    assert_eq!(scalar.2.status_text(), "Value: 20.5");
}
