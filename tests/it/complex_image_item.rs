//! silx `ImageComplexData` as a `PlotWidget` item.

use egui_kittest::wgpu::{create_render_state, default_wgpu_setup};
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{ComplexDisplayedData, ComplexMode, PlotWidget};

fn plot() -> PlotWidget {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    PlotWidget::new(&rs, 0)
}

const DATA: [(f32, f32); 4] = [(3.0, 4.0), (0.0, 1.0), (-2.0, 0.0), (1.0, 1.0)];

#[test]
fn complex_item_follows_its_mode() {
    let mut plot = plot();
    let h = plot.add_complex_image(2, 2, &DATA).unwrap();
    assert_eq!(plot.item_bounds(h), Some((0.0, 2.0, 0.0, 2.0)));
    assert_eq!(plot.complex_mode(h), Some(ComplexMode::Absolute));
    match plot.complex_displayed_data(h).unwrap() {
        ComplexDisplayedData::Scalar(v) => assert_eq!(v[..3], [5.0, 1.0, 2.0]),
        other => panic!("{other:?}"),
    }
    assert!(plot.set_complex_mode(h, ComplexMode::AmplitudePhase));
    assert_eq!(plot.complex_mode(h), Some(ComplexMode::AmplitudePhase));
    assert!(matches!(
        plot.complex_displayed_data(h),
        Some(ComplexDisplayedData::Rgba(rgba)) if rgba.len() == 4
    ));
    assert_eq!(plot.complex_data(h), Some(((2, 2), &DATA[..])));
}

#[test]
fn complex_item_rejects_bad_length_and_other_items() {
    let mut plot = plot();
    assert!(plot.add_complex_image(3, 2, &DATA).is_err());
    let h = plot.add_complex_image(2, 2, &DATA).unwrap();
    assert!(plot.set_complex_data(h, 1, 2, &DATA[..2]).is_ok());
    assert_eq!(plot.item_bounds(h), Some((0.0, 1.0, 0.0, 2.0)));
    plot.remove(h);
    assert_eq!(plot.complex_mode(h), None);
    assert!(!plot.set_complex_mode(h, ComplexMode::Phase));
}
