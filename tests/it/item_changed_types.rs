//! silx `Item.sigItemChanged`: each setter reports the property it changed.

use egui_kittest::wgpu::{create_render_state, default_wgpu_setup};
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{
    AggregationMode, Colormap, ImageSpec, ItemChangedType, PlotEvent, PlotWidget, ScatterView,
    ScatterVisualization,
};

fn plot() -> PlotWidget {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    PlotWidget::new(&rs, 0)
}

fn changes(p: &mut PlotWidget) -> Vec<ItemChangedType> {
    p.drain_events()
        .into_iter()
        .filter_map(|e| match e {
            PlotEvent::ItemChanged { change, .. } => Some(change),
            _ => None,
        })
        .collect()
}

const PIXELS: [f32; 4] = [0.0, 1.0, 2.0, 3.0];

fn image(p: &mut PlotWidget) -> rsplot::ItemHandle {
    let h = p.add_image_default(2, 2, &PIXELS);
    p.set_active_image(Some(h));
    p.drain_events();
    h
}

#[test]
fn alpha_setter_reports_alpha_only() {
    let mut p = plot();
    let h = image(&mut p);
    p.set_image_alpha(h, 0.5);
    assert_eq!(changes(&mut p), [ItemChangedType::Alpha]);
}

#[test]
fn level_setter_reports_colormap_only() {
    let mut p = plot();
    image(&mut p);
    p.set_active_image_levels(1.0, 2.0);
    assert_eq!(changes(&mut p), [ItemChangedType::Colormap]);
}

#[test]
fn aggregation_setter_reports_visualization_mode_only() {
    let mut p = plot();
    let h = image(&mut p);
    p.set_image_aggregation(h, AggregationMode::Max, (2, 2));
    assert_eq!(changes(&mut p), [ItemChangedType::VisualizationMode]);
}

#[test]
fn rescaling_an_image_reports_scale_not_data() {
    let mut p = plot();
    let h = image(&mut p);
    let mut spec = ImageSpec::scalar(2, 2, &PIXELS, p.default_colormap().clone());
    spec.scale = (2.0, 2.0);
    p.update_image_spec(h, spec);
    assert_eq!(changes(&mut p), [ItemChangedType::Scale]);
}

#[test]
fn new_pixels_report_data() {
    let mut p = plot();
    let h = image(&mut p);
    let other = [9.0f32; 4];
    p.update_image_spec(
        h,
        ImageSpec::scalar(2, 2, &other, p.default_colormap().clone()),
    );
    assert_eq!(changes(&mut p), [ItemChangedType::Data]);
}

#[test]
fn scatter_view_setters_report_their_property() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut s = ScatterView::new(&rs, 0);
    s.set_data(
        &[0.0, 1.0, 2.0],
        &[0.0, 1.0, 0.0],
        &[1.0, 2.0, 3.0],
        Colormap::viridis(0.0, 3.0),
    )
    .unwrap();
    s.drain_events();
    s.set_visualization(ScatterVisualization::Solid);
    assert!(changes(&mut s).contains(&ItemChangedType::VisualizationMode));
    s.set_colormap(Colormap::viridis(0.0, 2.0));
    assert!(changes(&mut s).contains(&ItemChangedType::Colormap));
    s.set_alpha(vec![0.5, 0.5, 0.5]);
    assert!(changes(&mut s).contains(&ItemChangedType::Alpha));
}
