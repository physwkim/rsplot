//! silx `HistogramWidget` (`setItem`, `getItem`, `reset`, `resetZoom`,
//! `setHistogram`, `getHistogram`, `setStatistics`) and
//! `PixelIntensitiesHistoAction.getHistogramWidget` / `getHistogram`.

use egui_kittest::wgpu::{create_render_state, default_wgpu_setup};
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{Colormap, HistogramStatistics, HistogramWidget, ImageSpec, Plot2D, PlotWidget};

fn render_state() -> rsplot::egui_wgpu::RenderState {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    rs
}

fn pixels() -> Vec<f32> {
    (0..16).map(|i| i as f32).collect()
}

fn image_spec(pixels: &[f32]) -> ImageSpec<'_> {
    ImageSpec::scalar(4, 4, pixels, Colormap::viridis(0.0, 15.0))
}

#[test]
fn set_histogram_get_histogram_and_statistics_round_trip() {
    let rs = render_state();
    let mut w = HistogramWidget::new(&rs, 0);
    assert_eq!(w.item(), None);
    assert_eq!(w.histogram(), None);
    assert_eq!(w.statistics(), HistogramStatistics::default());

    w.set_histogram(&[1.0, 2.0, 3.0], &[0.0, 1.0, 2.0, 3.0])
        .unwrap();
    assert_eq!(
        w.histogram(),
        Some((vec![1.0, 2.0, 3.0], vec![0.0, 1.0, 2.0, 3.0]))
    );
    // A second call replaces the "histogram" item rather than stacking.
    w.set_histogram(&[5.0, 6.0], &[0.0, 1.0, 2.0]).unwrap();
    assert_eq!(w.histogram(), Some((vec![5.0, 6.0], vec![0.0, 1.0, 2.0])));

    let stats = HistogramStatistics {
        min: Some(0.0),
        max: Some(3.0),
        ..Default::default()
    };
    w.set_statistics(stats);
    assert_eq!(w.statistics(), stats);
    assert_eq!(w.statistics().mean, None);

    w.reset();
    assert_eq!(w.histogram(), None);
    assert_eq!(w.statistics(), HistogramStatistics::default());
    w.reset_zoom();
}

#[test]
fn set_item_computes_the_histogram_and_none_resets() {
    let rs = render_state();
    let mut plot = PlotWidget::new(&rs, 0);
    let image = plot.add_image_spec(image_spec(&pixels()));
    let curve = plot.add_curve(&[0.0, 1.0], &[0.0, 1.0], rsplot::egui::Color32::RED);

    let mut w = HistogramWidget::new(&rs, 1);
    w.set_item(&plot, Some(image));
    assert_eq!(w.item(), Some(image));
    let (counts, edges) = w.histogram().expect("histogram of the image");
    assert_eq!(counts.iter().sum::<f64>(), 16.0);
    assert_eq!(edges.len(), counts.len() + 1);
    assert_eq!((edges[0], *edges.last().unwrap()), (0.0, 15.0));
    let s = w.statistics();
    assert_eq!(
        (s.min, s.max, s.mean, s.sum),
        (Some(0.0), Some(15.0), Some(7.5), Some(120.0))
    );

    // An unsupported item (a curve) resets, silx `_updateFromItem`.
    w.set_item(&plot, Some(curve));
    assert_eq!(w.item(), Some(curve));
    assert_eq!(w.histogram(), None);
    assert_eq!(w.statistics(), HistogramStatistics::default());

    w.set_item(&plot, Some(image));
    w.set_item(&plot, None);
    assert_eq!(w.item(), None);
    assert_eq!(w.histogram(), None);
}

#[test]
fn plot2d_pixel_histogram_follows_the_active_image() {
    let rs = render_state();
    let mut plot = Plot2D::new(&rs, 0);
    assert_eq!(plot.pixel_histogram(), None);
    let image = plot.add_image_spec(image_spec(&pixels()));
    plot.set_active_image(Some(image));
    plot.sync_pixel_histogram();
    assert_eq!(plot.pixel_histogram_widget().item(), Some(image));
    let counts = plot.pixel_histogram().expect("counts of the active image");
    assert_eq!(counts.iter().sum::<f64>(), 16.0);
}

/// silx `HistogramWidget` always lays out its controls row ("Histogram:",
/// "N. bins:", "Use weights") and one "<Name>:" indicator per statistic.
#[test]
fn controls_and_statistic_labels_are_silx_s_even_without_an_item() {
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable;

    let rs = render_state();
    let mut plot = PlotWidget::new(&rs, 0);
    let image = plot.add_image_spec(image_spec(&pixels()));
    let mut w = HistogramWidget::new(&rs, 1);
    let mut harness = Harness::new_ui_state(
        |ui, w: &mut HistogramWidget| {
            w.show(ui);
        },
        std::mem::replace(&mut w, HistogramWidget::new(&rs, 2)),
    );
    harness.run();
    for label in ["Histogram:", "N. bins:", "Use weights"] {
        assert!(harness.query_by_label(label).is_some(), "{label} (no item)");
    }
    harness.state_mut().set_item(&plot, Some(image));
    harness.run();
    for label in ["Min:", "Max:", "Mean:", "Std:", "Sum:"] {
        assert!(harness.query_by_label(label).is_some(), "{label}");
    }
}

/// silx `HistogramWidget` builds `Plot1D(self)`, which shows the X/Y
/// `PositionInfo` bar (histogram.py:117).
#[test]
fn the_histogram_plot_shows_the_xy_position_bar() {
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable;
    use egui_kittest::wgpu::WgpuTestRenderer;
    use std::cell::RefCell;
    use std::rc::Rc;

    let rs = render_state();
    let mut w = HistogramWidget::new(&rs, 0);
    w.set_histogram(&[1.0, 2.0, 3.0], &[0.0, 1.0, 2.0, 3.0])
        .unwrap();
    let app = Rc::new(RefCell::new(w));
    let app_ui = app.clone();
    let mut h = Harness::builder()
        .with_size(rsplot::egui::vec2(600.0, 500.0))
        .renderer(WgpuTestRenderer::from_render_state(rs))
        .build_ui(move |ui| {
            app_ui.borrow_mut().show(ui);
        });
    h.step();
    h.step();
    assert!(h.query_by_label("X:").is_some(), "X column");
    assert!(h.query_by_label("Y:").is_some(), "Y column");
}
