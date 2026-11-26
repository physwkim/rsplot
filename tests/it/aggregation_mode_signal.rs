//! silx `AggregationModeAction.sigAggregationModeChanged`: emitted when the
//! aggregation mode changes, not when it is set to what it already is.

use egui_kittest::wgpu::{create_render_state, default_wgpu_setup};
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{AggregationMode, ImageView, ImageViewEvent, StackView, StackViewEvent};

#[test]
fn image_view_reports_aggregation_changes_once() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut v = ImageView::new(&rs, 0);
    assert!(v.drain_image_events().is_empty());
    v.set_aggregation(AggregationMode::Max, (2, 2));
    v.set_aggregation(AggregationMode::Max, (2, 2));
    assert_eq!(
        v.drain_image_events(),
        vec![ImageViewEvent::AggregationModeChanged]
    );
}

#[test]
fn stack_view_reports_aggregation_changes_once() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut v = StackView::new(&rs, 0);
    v.drain_stack_events();
    v.set_aggregation(AggregationMode::Mean, (2, 1));
    v.set_aggregation(AggregationMode::Mean, (2, 1));
    assert_eq!(
        v.drain_stack_events(),
        vec![StackViewEvent::AggregationModeChanged]
    );
}
