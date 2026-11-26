//! silx `MarkerBase.isBeingDragged`: true between the drag start and finish.

use egui_kittest::wgpu::{create_render_state, default_wgpu_setup};
use rsplot::egui::{self, Pos2};
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{Marker, PlotInteractionMode, PlotWidget, YAxis};

fn frame(ctx: &egui::Context, plot: &mut PlotWidget, time: f64, events: Vec<egui::Event>) {
    let raw = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            Pos2::ZERO,
            egui::vec2(300.0, 300.0),
        )),
        events,
        time: Some(time),
        ..Default::default()
    };
    let mut out = ctx.run_ui(raw, |ui| {
        plot.show(ui);
    });
    out.textures_delta.clear();
}

fn button(pos: Pos2, pressed: bool) -> egui::Event {
    egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::default(),
    }
}

#[test]
fn flag_is_set_only_while_the_marker_is_dragged() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut plot = PlotWidget::new(&rs, 0);
    plot.set_interaction_mode(PlotInteractionMode::Select);
    let mut marker = Marker::point(5.0, 5.0);
    marker.is_draggable = true;
    let h = plot.add_marker_data(&marker);
    plot.set_graph_x_limits(0.0, 10.0);
    plot.set_graph_y_limits(0.0, 10.0, YAxis::Left);
    let ctx = egui::Context::default();
    frame(&ctx, &mut plot, 0.0, vec![]);
    frame(&ctx, &mut plot, 0.05, vec![]);
    assert!(!plot.is_marker_being_dragged(h));
    let from = plot.data_to_pixel(5.0, 5.0, YAxis::Left).unwrap();
    let to = plot.data_to_pixel(7.0, 6.0, YAxis::Left).unwrap();
    frame(&ctx, &mut plot, 0.10, vec![egui::Event::PointerMoved(from)]);
    frame(&ctx, &mut plot, 0.12, vec![button(from, true)]);
    frame(&ctx, &mut plot, 0.14, vec![egui::Event::PointerMoved(to)]);
    assert!(plot.is_marker_being_dragged(h));
    frame(&ctx, &mut plot, 0.18, vec![button(to, false)]);
    assert!(!plot.is_marker_being_dragged(h));
}
