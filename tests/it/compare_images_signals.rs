//! silx `CompareImages.getColormap` and `sigConfigurationChanged`.

use egui_kittest::wgpu::{create_render_state, default_wgpu_setup};
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{Colormap, ColormapName, CompareImages};

#[test]
fn the_colormap_is_readable() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    let c = CompareImages::new(&rs, 0);
    assert_eq!(*c.colormap(), Colormap::autoscale(ColormapName::Gray));
}

#[test]
fn a_changed_mode_alignment_or_keypoint_flag_reports_the_configuration() {
    use rsplot::{CompareAlignment, CompareImagesEvent, CompareMode};
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    let mut c = CompareImages::new(&rs, 0);
    let changed = vec![CompareImagesEvent::ConfigurationChanged];
    c.set_mode(CompareMode::default());
    c.set_alignment(CompareAlignment::default());
    c.set_keypoints_visible(false);
    assert!(c.drain_compare_events().is_empty(), "nothing changed");
    c.set_mode(CompareMode::Subtract);
    assert_eq!(c.drain_compare_events(), changed);
    c.set_alignment(CompareAlignment::Center);
    assert_eq!(c.drain_compare_events(), changed);
    c.set_keypoints_visible(true);
    assert_eq!(c.drain_compare_events(), changed);
    assert!(c.drain_compare_events().is_empty());
}
