//! silx `Item.sigItemChanged`: one event per property that actually changed.

use egui_kittest::wgpu::{create_render_state, default_wgpu_setup};
use rsplot::egui::Color32;
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{ComplexMode, CurveSpec, ItemChangedType, ItemHandle, Marker, PlotEvent, PlotWidget};

fn changes(plot: &mut PlotWidget, handle: ItemHandle) -> Vec<ItemChangedType> {
    plot.drain_events()
        .into_iter()
        .filter_map(|e| match e {
            PlotEvent::ItemChanged { handle: h, change } if h == handle => Some(change),
            _ => None,
        })
        .collect()
}

fn plot() -> PlotWidget {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    PlotWidget::new(&rs, 0)
}

#[test]
fn curve_setters_emit_only_when_the_value_changes() {
    let mut plot = plot();
    let h = plot.add_curve_spec(CurveSpec::new(&[0.0, 1.0], &[0.0, 1.0], Color32::WHITE));
    plot.drain_events();
    plot.set_curve_color(h, Color32::RED);
    plot.set_curve_color(h, Color32::RED);
    plot.set_curve_line_width(h, 3.0);
    plot.set_item_visible(h, false);
    plot.set_item_visible(h, false);
    assert_eq!(
        changes(&mut plot, h),
        [
            ItemChangedType::Color,
            ItemChangedType::LineWidth,
            ItemChangedType::Visible
        ]
    );
}

#[test]
fn marker_and_data_changes_are_reported() {
    let mut plot = plot();
    let m = plot.add_marker_data(&Marker::point(1.0, 2.0));
    plot.drain_events();
    plot.set_marker_text(m, Some("a"));
    plot.set_marker_bg_color(m, Some(Color32::RED));
    assert_eq!(
        changes(&mut plot, m),
        [ItemChangedType::Text, ItemChangedType::BackgroundColor]
    );
    let c = plot.add_curve_spec(CurveSpec::new(&[0.0], &[0.0], Color32::WHITE));
    plot.drain_events();
    plot.update_curve_spec(c, CurveSpec::new(&[0.0, 1.0], &[2.0, 3.0], Color32::WHITE));
    assert_eq!(changes(&mut plot, c), [ItemChangedType::Data]);
}

#[test]
fn complex_mode_change_is_reported() {
    let mut plot = plot();
    let h = plot.add_complex_image(1, 1, &[(1.0, 1.0)]).unwrap();
    plot.drain_events();
    plot.set_complex_mode(h, ComplexMode::Phase);
    plot.set_complex_mode(h, ComplexMode::Phase);
    // silx setComplexMode: COMPLEX_MODE, VISUALIZATION_MODE, then the
    // displayed data and colormap the new mode swaps; a repeat reports nothing.
    assert_eq!(
        changes(&mut plot, h),
        [
            ItemChangedType::ComplexMode,
            ItemChangedType::VisualizationMode,
            ItemChangedType::Data,
            ItemChangedType::Colormap
        ]
    );
}
