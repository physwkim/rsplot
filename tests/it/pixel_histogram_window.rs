//! The pixel-intensity histogram window is a real `Plot1D` with axes and a
//! histogram item (silx `PixelIntensitiesHistoAction` / `HistogramWidget`).

use egui_kittest::Harness;
use egui_kittest::wgpu::{WgpuTestRenderer, create_render_state, default_wgpu_setup};
use rsplot::egui;
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{Plot2D, PlotItemKind};
use std::cell::RefCell;
use std::rc::Rc;

#[test]
fn the_window_plots_the_histogram_in_a_plot1d_with_axis_labels() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut plot = Plot2D::new(&rs, 0);
    let data: Vec<f32> = (0..64).map(|i| i as f32).collect();
    plot.add_default_image(8, 8, &data);
    assert!(plot.pixel_histogram_plot().is_none());
    plot.set_pixel_histogram_open(true);
    let app = Rc::new(RefCell::new(plot));
    let ui_app = app.clone();
    let mut h = Harness::builder()
        .with_size(egui::vec2(700.0, 600.0))
        .with_pixels_per_point(1.0)
        .renderer(WgpuTestRenderer::from_render_state(rs))
        .build_ui(move |ui| {
            ui_app.borrow_mut().show_pixel_histogram_toolbar(ui);
        });
    h.step();
    h.step();
    let app = app.borrow();
    let histo = app.pixel_histogram_plot().expect("the window plot");
    assert_eq!(histo.graph_x_label(), Some("Value"));
    assert_eq!(histo.graph_y_label(rsplot::YAxis::Left), Some("Count"));
    let handles = histo.items_back_to_front();
    assert_eq!(handles.len(), 1);
    assert_eq!(histo.item_kind(handles[0]), Some(PlotItemKind::Histogram));
}

/// silx `PixelIntensitiesHistoAction` is never disabled: the button is
/// enabled with no image.
#[test]
fn the_toolbar_button_is_enabled_without_an_image() {
    use egui_kittest::kittest::{NodeT, Queryable};
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let app = Rc::new(RefCell::new(Plot2D::new(&rs, 0)));
    let ui_app = app.clone();
    let mut h = Harness::builder()
        .with_size(egui::vec2(700.0, 600.0))
        .renderer(WgpuTestRenderer::from_render_state(rs))
        .build_ui(move |ui| {
            ui_app.borrow_mut().show_pixel_histogram_toolbar(ui);
        });
    h.run();
    let button = h.get_by_label("Compute image intensity distribution");
    assert!(!button.accesskit_node().is_disabled());
}

/// A 520×480 window showing a `HistogramWidget` with a five-bin histogram.
fn histogram_widget() -> (Rc<RefCell<rsplot::HistogramWidget>>, Harness<'static>) {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut widget = rsplot::HistogramWidget::new(&rs, 0);
    let edges: Vec<f64> = (0..=5).map(|i| 2.0 * i as f64).collect();
    widget
        .set_histogram(&[2.0, 6.0, 4.0, 8.0, 9.0], &edges)
        .expect("N + 1 edges for N counts");
    widget.reset_zoom();
    let widget = Rc::new(RefCell::new(widget));
    let ui_widget = widget.clone();
    let mut h = Harness::builder()
        .with_size(egui::vec2(520.0, 480.0))
        .with_pixels_per_point(1.0)
        .renderer(WgpuTestRenderer::from_render_state(rs))
        .build_ui(move |ui| {
            ui_widget.borrow_mut().show(ui);
        });
    h.run();
    (widget, h)
}

/// silx `HistogramWidget.setHistogram` adds the histogram with `fill=True`:
/// a click inside a bar, far under its top, picks it.
#[test]
fn the_histogram_is_filled() {
    let (widget, _h) = histogram_widget();
    let widget = widget.borrow();
    let plot = widget.plot().expect("the plot");
    let handle = plot.items_back_to_front()[0];
    let p = plot
        .data_to_pixel(9.0, 2.0, rsplot::YAxis::Left)
        .expect("cached transform");
    assert!(plot.pick_item(p, handle).is_some());
}

/// silx `HistogramWidget` stacks the `Plot1D` (toolbar, canvas, position
/// row), the 4 px-margin controls row and the 4 px-margin statistics row,
/// top to bottom, with no spacing.
#[test]
fn the_plot_sits_above_the_controls_and_the_statistics() {
    use egui_kittest::kittest::Queryable;
    let (_widget, h) = histogram_widget();
    let y = |label: &str| h.get_by_label_contains(label).rect().center().y;
    let toolbar = y("Zoom-in on mouse selection");
    let position = y("X:");
    let controls = y("N. bins:");
    let stats = y("Min:");
    assert!(toolbar < 39.0, "toolbar on top: {toolbar}");
    assert!(
        position < controls && controls < stats,
        "position {position}, controls {controls}, stats {stats}"
    );
    // silx: controls row 422..455, statistics row 455..480.
    assert!((422.0..455.0).contains(&controls), "{controls}");
    assert!((455.0..480.0).contains(&stats), "{stats}");
}
