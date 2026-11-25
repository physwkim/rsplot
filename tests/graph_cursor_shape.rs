//! silx `PlotWidget.setGraphCursorShape` / `getGraphCursorShape`.

use egui_kittest::wgpu::{create_render_state, default_wgpu_setup};
use rsplot::egui::{self, Pos2};
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{CursorShape, PlotInteractionMode, PlotWidget, YAxis};

fn frame(
    ctx: &egui::Context,
    plot: &mut PlotWidget,
    time: f64,
    events: Vec<egui::Event>,
) -> egui::FullOutput {
    let mut raw = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            Pos2::ZERO,
            egui::vec2(300.0, 300.0),
        )),
        events,
        ..Default::default()
    };
    raw.time = Some(time);
    let mut out = ctx.run_ui(raw, |ui| {
        plot.show(ui);
    });
    out.textures_delta.clear();
    out
}

#[test]
fn the_graph_cursor_shape_shows_over_the_plot() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut plot = PlotWidget::new(&rs, 0);
    plot.set_interaction_mode(PlotInteractionMode::Select);
    plot.set_graph_x_limits(0.0, 10.0);
    plot.set_graph_y_limits(0.0, 10.0, YAxis::Left);
    let ctx = egui::Context::default();
    frame(&ctx, &mut plot, 0.0, vec![]);
    frame(&ctx, &mut plot, 0.05, vec![]);
    let at = plot.data_to_pixel(5.0, 5.0, YAxis::Left).unwrap();

    assert_eq!(plot.graph_cursor_shape(), None);
    let out = frame(&ctx, &mut plot, 0.1, vec![egui::Event::PointerMoved(at)]);
    assert_eq!(out.platform_output.cursor_icon, egui::CursorIcon::Default);

    plot.set_graph_cursor_shape(Some(CursorShape::SizeAll));
    assert_eq!(plot.graph_cursor_shape(), Some(CursorShape::SizeAll));
    let out = frame(&ctx, &mut plot, 0.15, vec![egui::Event::PointerMoved(at)]);
    assert_eq!(out.platform_output.cursor_icon, egui::CursorIcon::Move);

    plot.set_graph_cursor_shape(None);
    let out = frame(&ctx, &mut plot, 0.2, vec![egui::Event::PointerMoved(at)]);
    assert_eq!(out.platform_output.cursor_icon, egui::CursorIcon::Default);
}
