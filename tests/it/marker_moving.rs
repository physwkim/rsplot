//! silx `markerMoving` carries the cursor's data position and pixel
//! (`prepareMarkerSignal`); a programmatic move has no cursor.

use egui_kittest::wgpu::{create_render_state, default_wgpu_setup};
use rsplot::egui::{self, Pos2};
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{Marker, PlotEvent, PlotInteractionMode, PlotWidget, YAxis};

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
fn marker_moved_carries_the_cursor_of_a_drag_and_none_for_a_programmatic_move() {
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
    plot.drain_events();
    let from = plot.data_to_pixel(5.0, 5.0, YAxis::Left).unwrap();
    let to = plot.data_to_pixel(7.0, 6.0, YAxis::Left).unwrap();
    frame(&ctx, &mut plot, 0.10, vec![egui::Event::PointerMoved(from)]);
    frame(&ctx, &mut plot, 0.12, vec![button(from, true)]);
    frame(&ctx, &mut plot, 0.14, vec![egui::Event::PointerMoved(to)]);
    let moved: Vec<_> = plot
        .drain_events()
        .into_iter()
        .filter(|e| matches!(e, PlotEvent::MarkerMoved { .. }))
        .collect();
    let [PlotEvent::MarkerMoved { cursor, pixel, .. }] = moved.as_slice() else {
        panic!("{moved:?}");
    };
    let (x, y) = cursor.expect("cursor data");
    assert!((x - 7.0).abs() < 0.05 && (y - 6.0).abs() < 0.05, "{x} {y}");
    assert_eq!(*pixel, Some((to.x, to.y)));

    // silx `markerMoved` at the release: label, flags and the marker position.
    frame(&ctx, &mut plot, 0.18, vec![button(to, false)]);
    let done: Vec<_> = plot
        .drain_events()
        .into_iter()
        .filter(|e| matches!(e, PlotEvent::MarkerDragFinished { .. }))
        .collect();
    let [
        PlotEvent::MarkerDragFinished {
            handle,
            label,
            draggable,
            selectable,
            marker,
        },
    ] = done.as_slice()
    else {
        panic!("{done:?}");
    };
    assert_eq!(*handle, h);
    assert_eq!(*label, plot.item_legend(h).map(str::to_owned));
    assert!(*draggable && !*selectable);
    let (mx, my) = (marker.0.expect("x"), marker.1.expect("y"));
    assert!(
        (mx - 7.0).abs() < 0.05 && (my - 6.0).abs() < 0.05,
        "{mx} {my}"
    );

    plot.set_marker_position(h, 1.0, 1.0);
    let moved = plot.drain_events();
    assert!(
        matches!(
            moved.as_slice(),
            [PlotEvent::MarkerMoved {
                cursor: None,
                pixel: None,
                ..
            }]
        ) || moved.iter().any(|e| matches!(
            e,
            PlotEvent::MarkerMoved {
                cursor: None,
                pixel: None,
                ..
            }
        )),
        "{moved:?}"
    );
}
