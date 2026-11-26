//! silx `SymbolMixIn`, `LineMixIn`, `ColorMixIn`, `LineGapColorMixIn` and
//! `FillMixIn` setters on one curve item.

use egui_kittest::wgpu::{create_render_state, default_wgpu_setup};
use rsplot::egui::Color32;
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{ItemHandle, PlotWidget, Symbol};

fn plot_with_curve() -> (PlotWidget, ItemHandle) {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    let mut plot = PlotWidget::new(&rs, 0);
    let h = plot.add_curve(&[0.0, 1.0], &[0.0, 1.0], Color32::RED);
    (plot, h)
}

#[test]
fn symbol_and_symbol_size_are_set_per_curve() {
    let (mut plot, h) = plot_with_curve();
    assert!(plot.set_curve_symbol(h, Some(Symbol::Square)));
    assert!(plot.set_curve_symbol_size(h, 12.0));
    let d = plot.curve_data(h).unwrap();
    assert_eq!((d.symbol, d.marker_size), (Some(Symbol::Square), 12.0));
    assert!(plot.set_curve_symbol(h, None));
    assert_eq!(plot.curve_data(h).unwrap().symbol, None);
    let image = plot.add_curve(&[0.0], &[0.0], Color32::BLUE);
    plot.remove(image);
    assert!(!plot.set_curve_symbol(image, None), "unknown handle");
}

#[test]
fn line_width_and_style_are_set_per_curve() {
    use rsplot::LineStyle;
    let (mut plot, h) = plot_with_curve();
    assert!(plot.set_curve_line_width(h, 3.0));
    assert!(plot.set_curve_line_style(h, LineStyle::Dashed));
    let d = plot.curve_data(h).unwrap();
    assert_eq!((d.width, d.line_style.clone()), (3.0, LineStyle::Dashed));
}

#[test]
fn color_and_gap_color_are_set_per_curve() {
    let (mut plot, h) = plot_with_curve();
    assert!(plot.set_curve_color(h, Color32::GREEN));
    assert!(plot.set_curve_gap_color(h, Some(Color32::YELLOW)));
    let d = plot.curve_data(h).unwrap();
    assert_eq!(
        (d.color, d.gap_color),
        (Color32::GREEN, Some(Color32::YELLOW))
    );
    assert!(plot.set_curve_gap_color(h, None));
    assert_eq!(plot.curve_data(h).unwrap().gap_color, None);
}

#[test]
fn fill_and_baseline_are_set_per_curve() {
    use rsplot::Baseline;
    let (mut plot, h) = plot_with_curve();
    assert!(plot.set_curve_fill(h, true));
    assert!(plot.set_curve_baseline(h, Baseline::Scalar(0.5)));
    let d = plot.curve_data(h).unwrap();
    assert!(d.fill);
    assert_eq!(d.baseline, Baseline::Scalar(0.5));
}
