//! silx `markerMoving` carries the cursor's data position and pixel
//! (`prepareMarkerSignal`); a programmatic move has no cursor.

use egui_kittest::wgpu::{create_render_state, default_wgpu_setup};
use rsplot::egui::{self, Pos2};
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{ItemChangedType, Marker, PlotEvent, PlotInteractionMode, PlotWidget, YAxis};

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
    // silx `ItemsInteraction.beginDrag` reports `markerMoving` at the press
    // before the first drag step does.
    let [
        PlotEvent::MarkerMoved {
            cursor: first,
            pixel: pressed,
            ..
        },
        PlotEvent::MarkerMoved { cursor, pixel, .. },
    ] = moved.as_slice()
    else {
        panic!("{moved:?}");
    };
    let (x, y) = first.expect("press data");
    assert!((x - 5.0).abs() < 0.05 && (y - 5.0).abs() < 0.05, "{x} {y}");
    assert_eq!(*pressed, Some((from.x, from.y)));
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
    assert_eq!(label.as_str(), plot.item_legend(h).unwrap());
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

#[test]
fn a_marker_drag_reports_each_position_change() {
    // silx `MarkerBase.setPosition`: `_updated(POSITION)` on every move that
    // changes the position, none while the constraint holds it.
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut plot = PlotWidget::new(&rs, 0);
    plot.set_interaction_mode(PlotInteractionMode::Select);
    let mut marker = Marker::vline(5.0);
    marker.is_draggable = true;
    let h = plot.add_marker_data(&marker);
    plot.set_graph_x_limits(0.0, 10.0);
    plot.set_graph_y_limits(0.0, 10.0, YAxis::Left);
    let ctx = egui::Context::default();
    frame(&ctx, &mut plot, 0.0, vec![]);
    frame(&ctx, &mut plot, 0.05, vec![]);
    let at = |x, y| plot.data_to_pixel(x, y, YAxis::Left).unwrap();
    let from = at(5.0, 5.0);
    // Two x moves, then one along the line only.
    let path = [at(6.0, 5.0), at(7.0, 5.0), at(7.0, 8.0)];
    frame(&ctx, &mut plot, 0.10, vec![egui::Event::PointerMoved(from)]);
    frame(&ctx, &mut plot, 0.12, vec![button(from, true)]);
    plot.drain_events();
    let mut counts = Vec::new();
    for (i, pos) in path.into_iter().enumerate() {
        let time = 0.14 + 0.02 * i as f64;
        frame(&ctx, &mut plot, time, vec![egui::Event::PointerMoved(pos)]);
        counts.push(
            plot.drain_events()
                .into_iter()
                .filter(|e| {
                    matches!(e, PlotEvent::ItemChanged { handle, change: ItemChangedType::Position } if *handle == h)
                })
                .count(),
        );
    }
    frame(&ctx, &mut plot, 0.22, vec![button(path[2], false)]);
    assert_eq!(counts, [1, 1, 0]);
}

/// silx `setPosition` reports nothing when the position stays, which a line
/// marker's other coordinate cannot change (items/marker.py:202, 323).
#[test]
fn set_marker_position_reports_only_a_change() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut plot = PlotWidget::new(&rs, 0);
    let h = plot.add_marker_data(&Marker::vline(5.0));
    plot.drain_events();
    let moves = |plot: &mut PlotWidget| {
        plot.drain_events()
            .iter()
            .filter(|e| matches!(e, PlotEvent::MarkerMoved { .. }))
            .count()
    };
    assert!(plot.set_marker_position(h, 5.0, 8.0));
    assert_eq!(moves(&mut plot), 0);
    assert!(plot.set_marker_position(h, 6.0, 8.0));
    assert_eq!(moves(&mut plot), 1);
}
