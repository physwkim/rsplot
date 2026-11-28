//! silx `addMarker(selectable=)`: a selectable marker that cannot be dragged
//! shows the pointing cursor, and only a selectable marker reports clicks.

use egui_kittest::wgpu::{create_render_state, default_wgpu_setup};
use rsplot::egui::{self, Pos2};
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{Marker, PlotEvent, PlotInteractionMode, PlotWidget, YAxis};

fn run_frame(
    ctx: &egui::Context,
    raw: egui::RawInput,
    f: impl FnMut(&mut egui::Ui),
) -> egui::FullOutput {
    let mut out = ctx.run_ui(raw, f);
    out.textures_delta.clear();
    out
}

fn input(time: f64) -> egui::RawInput {
    let mut raw = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            Pos2::ZERO,
            egui::vec2(300.0, 300.0),
        )),
        ..Default::default()
    };
    raw.time = Some(time);
    raw
}

fn setup(selectable: bool) -> (PlotWidget, egui::Context, Pos2) {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut plot = PlotWidget::new(&rs, 0);
    plot.set_interaction_mode(PlotInteractionMode::Select);
    plot.add_marker_data(&Marker::point(5.0, 5.0).with_selectable(selectable));
    plot.set_graph_x_limits(0.0, 10.0);
    plot.set_graph_y_limits(0.0, 10.0, YAxis::Left);
    let ctx = egui::Context::default();
    for t in [0.0, 0.05] {
        run_frame(&ctx, input(t), |ui| {
            plot.show(ui);
        });
    }
    let px = plot
        .data_to_pixel(5.0, 5.0, YAxis::Left)
        .expect("transform");
    plot.drain_events();
    (plot, ctx, px)
}

#[test]
fn selectable_marker_shows_the_pointing_cursor() {
    for (selectable, want) in [
        (true, egui::CursorIcon::PointingHand),
        (false, egui::CursorIcon::Default),
    ] {
        let (mut plot, ctx, px) = setup(selectable);
        let mut raw = input(0.1);
        raw.events.push(egui::Event::PointerMoved(px));
        let out = run_frame(&ctx, raw, |ui| {
            plot.show(ui);
        });
        assert_eq!(
            out.platform_output.cursor_icon, want,
            "selectable={selectable}"
        );
    }
}

#[test]
fn only_a_selectable_marker_reports_clicks() {
    for selectable in [true, false] {
        let (mut plot, ctx, px) = setup(selectable);
        for (pressed, time) in [(true, 0.10), (false, 0.12)] {
            let mut raw = input(time);
            raw.events.push(egui::Event::PointerMoved(px));
            raw.events.push(egui::Event::PointerButton {
                pos: px,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::default(),
            });
            run_frame(&ctx, raw, |ui| {
                plot.show(ui);
            });
        }
        let events = plot.drain_events();
        let clicks: Vec<_> = events
            .iter()
            .filter_map(|e| match e {
                PlotEvent::MarkerClicked {
                    button,
                    draggable,
                    selectable: sel,
                    marker,
                    pixel,
                    ..
                } => Some((*button, *draggable, *sel, *marker, *pixel)),
                _ => None,
            })
            .collect();
        assert_eq!(clicks.len(), usize::from(selectable), "{events:?}");
        // silx `prepareMarkerSignal("markerClicked", ...)`: the marker's own
        // position and flags, and the cursor pixel.
        if let Some((button, draggable, sel, marker, pixel)) = clicks.first() {
            assert_eq!(*button, rsplot::MouseButton::Left);
            assert!(!draggable && *sel);
            assert_eq!(*marker, (Some(5.0), Some(5.0)));
            assert_eq!((pixel.0, pixel.1), (px.x, px.y));
        }
    }
}
