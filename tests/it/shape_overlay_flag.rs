//! silx `addShape(overlay=)`: the flag chooses the layer a shape is drawn in.

use egui_kittest::wgpu::{create_render_state, default_wgpu_setup};
use rsplot::egui::Color32;
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{LineStyle, PlotWidget, Shape, ShapeKind, ShapeSpec};

fn spec(overlay: bool) -> ShapeSpec<'static> {
    ShapeSpec {
        x: &[0.0, 1.0],
        y: &[0.0, 1.0],
        kind: ShapeKind::Rectangle,
        color: Color32::RED,
        fill: false,
        overlay,
        line_style: LineStyle::Solid,
        line_width: 1.0,
        gap_color: None,
    }
}

fn plot() -> PlotWidget {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    PlotWidget::new(&rs, 0)
}

#[test]
fn spec_overlay_flag_selects_the_layer() {
    let mut p = plot();
    p.add_shape(spec(false));
    p.add_shape(spec(true));
    let flags: Vec<bool> = p.plot().shapes.iter().map(|s| s.is_overlay).collect();
    assert_eq!(flags, [false, true]);
}

#[test]
fn shape_data_keeps_its_layer() {
    let mut p = plot();
    p.add_shape_data(&Shape::rectangle(0.0, 0.0, 1.0, 1.0).with_overlay(false));
    p.add_shape_data(&Shape::rectangle(0.0, 0.0, 1.0, 1.0).with_overlay(true));
    let flags: Vec<bool> = p.plot().shapes.iter().map(|s| s.is_overlay).collect();
    assert_eq!(flags, [false, true]);
}
