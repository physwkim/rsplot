//! silx `ComplexImageView` API: supported modes, change signals, empty data.

use egui_kittest::Harness;
use egui_kittest::wgpu::{WgpuTestRenderer, create_render_state, default_wgpu_setup};
use rsplot::egui;
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{ComplexImageView, ComplexMode, ComplexViewEvent};
use std::cell::RefCell;
use std::rc::Rc;

fn view() -> (rsplot::egui_wgpu::RenderState, ComplexImageView) {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let v = ComplexImageView::new(&rs, 0);
    (rs, v)
}

/// `ImageComplexData._SUPPORTED_COMPLEX_MODES` has seven modes; the scalar
/// `log10(|z|)` is a 3D-only mode of rsplot.
#[test]
fn the_view_supports_the_seven_silx_modes_only() {
    assert_eq!(ComplexImageView::supported_complex_modes().len(), 7);
    assert!(!ComplexImageView::supported_complex_modes().contains(&ComplexMode::Log10Amplitude));
    let (_rs, mut v) = view();
    v.set_mode(ComplexMode::Log10Amplitude);
    assert_eq!(v.mode(), ComplexMode::Absolute);
    assert!(v.drain_events().is_empty());
}

/// `setComplexMode` emits VISUALIZATION_MODE then DATA (the value of `getData`
/// changed); `_setAmplitudeRangeInfo` emits VISUALIZATION_MODE alone.
#[test]
fn a_mode_change_reports_the_mode_then_the_data() {
    let (_rs, mut v) = view();
    v.set_mode(ComplexMode::Phase);
    assert_eq!(
        v.drain_events(),
        vec![
            ComplexViewEvent::VisualizationModeChanged(ComplexMode::Phase),
            ComplexViewEvent::DataChanged
        ]
    );
    v.set_amplitude_range_info(Some(3.0), 2.0);
    assert_eq!(
        v.drain_events(),
        vec![ComplexViewEvent::VisualizationModeChanged(
            ComplexMode::Phase
        )]
    );
}

/// `setData(None)` stores an empty array and the backend draws nothing.
#[test]
fn empty_data_removes_the_displayed_image() {
    let (rs, mut v) = view();
    v.set_data(2, 2, &[(1.0, 0.0); 4]).unwrap();
    let v = Rc::new(RefCell::new(v));
    let app = v.clone();
    let mut h = Harness::builder()
        .with_size(egui::vec2(400.0, 300.0))
        .with_pixels_per_point(1.0)
        .renderer(WgpuTestRenderer::from_render_state(rs.clone()))
        .build_ui(move |ui| {
            app.borrow_mut().show(ui);
        });
    h.step();
    h.step();
    assert_eq!(v.borrow().plot().get_all_images().len(), 1);
    v.borrow_mut().set_data(0, 0, &[]).unwrap();
    h.step();
    h.step();
    assert!(v.borrow().plot().get_all_images().is_empty());
}
