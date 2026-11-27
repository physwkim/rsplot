//! silx `ComplexImageView` API: supported modes, change signals, empty data.

use egui_kittest::wgpu::{create_render_state, default_wgpu_setup};
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{ComplexImageView, ComplexMode};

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
