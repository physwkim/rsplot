//! silx `ImageDataAggregated.setAggregationMode` / `getAggregationMode`, per image.

use egui_kittest::wgpu::{create_render_state, default_wgpu_setup};
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{AggregationMode, Colormap, ColormapName, ImageSpec, PlotWidget};

#[test]
fn aggregation_is_set_and_kept_per_image() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    let mut plot = PlotWidget::new(&rs, 0);
    let pixels = vec![1.0f32; 16];
    let h = plot.add_image_spec(ImageSpec::scalar(
        4,
        4,
        &pixels,
        Colormap::new(ColormapName::Gray, 0.0, 1.0),
    ));
    assert_eq!(
        plot.image_aggregation(h),
        Some((AggregationMode::None, (1, 1)))
    );
    assert!(plot.set_image_aggregation(h, AggregationMode::Max, (2, 2)));
    assert_eq!(
        plot.image_aggregation(h),
        Some((AggregationMode::Max, (2, 2)))
    );
    assert!(plot.set_image_alpha(h, 0.5));
    assert_eq!(
        plot.image_aggregation(h),
        Some((AggregationMode::Max, (2, 2)))
    );
    plot.remove(h);
    assert!(!plot.set_image_aggregation(h, AggregationMode::Min, (1, 1)));
    assert_eq!(plot.image_aggregation(h), None);
}
