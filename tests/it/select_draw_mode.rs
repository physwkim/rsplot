//! silx `setInteractiveMode('select-draw')`: draw on empty space, while a press
//! on a draggable item goes to the item.

use egui_kittest::wgpu::{create_render_state, default_wgpu_setup};
use rsplot::egui::{self, Pos2};
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{
    Colormap, ColormapName, DrawMode, ImageSpec, PlotEvent, PlotInteractionMode, PlotWidget, YAxis,
};

fn frame(ctx: &egui::Context, plot: &mut PlotWidget, time: f64, events: Vec<egui::Event>) {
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
}

fn button(pos: Pos2, pressed: bool) -> egui::Event {
    egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::default(),
    }
}

/// Drag from data `from` to `to`; returns (draw finished, image origin).
fn drag(from: (f64, f64), to: (f64, f64)) -> (bool, (f64, f64)) {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut plot = PlotWidget::new(&rs, 0);
    let pixels = vec![1.0f32; 100];
    let h = plot.add_image_spec(ImageSpec::scalar(
        10,
        10,
        &pixels,
        Colormap::new(ColormapName::Gray, 0.0, 1.0),
    ));
    plot.set_item_draggable(h, true);
    plot.set_graph_x_limits(-5.0, 15.0);
    plot.set_graph_y_limits(-5.0, 15.0, YAxis::Left);
    plot.set_select_draw_mode(Some(DrawMode::Rectangle));
    assert_eq!(plot.select_draw_mode(), Some(DrawMode::Rectangle));
    let ctx = egui::Context::default();
    frame(&ctx, &mut plot, 0.0, vec![]);
    frame(&ctx, &mut plot, 0.05, vec![]);
    let a = plot.data_to_pixel(from.0, from.1, YAxis::Left).unwrap();
    let b = plot.data_to_pixel(to.0, to.1, YAxis::Left).unwrap();
    let mid = a + (b - a) * 0.5;
    plot.drain_events();
    frame(&ctx, &mut plot, 0.10, vec![egui::Event::PointerMoved(a)]);
    frame(&ctx, &mut plot, 0.12, vec![button(a, true)]);
    frame(&ctx, &mut plot, 0.14, vec![egui::Event::PointerMoved(mid)]);
    frame(&ctx, &mut plot, 0.16, vec![egui::Event::PointerMoved(b)]);
    frame(&ctx, &mut plot, 0.18, vec![button(b, false)]);
    let finished = plot
        .drain_events()
        .iter()
        .any(|e| matches!(e, PlotEvent::DrawingFinished { .. }));
    (finished, plot.image_origin(h).unwrap())
}

#[test]
fn a_drag_over_empty_space_draws() {
    let (finished, origin) = drag((-4.0, -4.0), (-2.0, -3.0));
    assert!(finished);
    assert_eq!(origin, (0.0, 0.0));
}

#[test]
fn a_drag_over_a_draggable_image_moves_it_instead() {
    let (finished, origin) = drag((5.0, 5.0), (7.0, 6.0));
    assert!(!finished);
    assert!(
        (origin.0 - 2.0).abs() < 0.2 && (origin.1 - 1.0).abs() < 0.2,
        "{origin:?}"
    );
}

#[test]
fn setting_an_interaction_mode_leaves_select_draw() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut plot = PlotWidget::new(&rs, 0);
    plot.set_select_draw_mode(Some(DrawMode::Rectangle));
    plot.set_interaction_mode(PlotInteractionMode::Pan);
    assert_eq!(plot.select_draw_mode(), None);
}

#[test]
fn setting_an_interactive_mode_emits_interactive_mode_changed() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut plot = PlotWidget::new(&rs, 0);
    plot.drain_events();
    plot.set_interaction_mode(PlotInteractionMode::Pan);
    plot.set_select_draw_mode(Some(DrawMode::Rectangle));
    assert_eq!(
        plot.drain_events(),
        vec![
            PlotEvent::InteractiveModeChanged {
                mode: PlotInteractionMode::Pan,
                select_draw: None,
            },
            PlotEvent::InteractiveModeChanged {
                mode: PlotInteractionMode::Pan,
                select_draw: Some(DrawMode::Rectangle),
            },
        ]
    );
}

#[test]
fn setting_the_grid_emits_graph_grid_changed_every_time() {
    use rsplot::GraphGrid;
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut plot = PlotWidget::new(&rs, 0);
    plot.drain_events();
    plot.set_graph_grid(true);
    plot.set_graph_grid_mode(GraphGrid::MajorAndMinor);
    plot.set_graph_grid_mode(GraphGrid::MajorAndMinor);
    plot.set_graph_grid(false);
    plot.set_graph_minor_grid(true);
    let modes: Vec<_> = plot
        .drain_events()
        .into_iter()
        .filter_map(|e| match e {
            PlotEvent::GraphGridChanged { mode } => Some(mode),
            _ => None,
        })
        .collect();
    assert_eq!(
        modes,
        [
            GraphGrid::Major,
            GraphGrid::MajorAndMinor,
            GraphGrid::MajorAndMinor,
            GraphGrid::None,
            GraphGrid::MajorAndMinor
        ]
    );
}

#[test]
fn the_cursor_and_aspect_setters_emit_their_silx_signals() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut plot = PlotWidget::new(&rs, 0);
    plot.drain_events();
    plot.set_graph_cursor(true);
    plot.set_graph_cursor(false);
    plot.set_keep_data_aspect_ratio(true);
    plot.set_keep_data_aspect_ratio(true);
    plot.set_keep_data_aspect_ratio(false);
    let events: Vec<_> = plot
        .drain_events()
        .into_iter()
        .filter(|e| {
            matches!(
                e,
                PlotEvent::GraphCursorChanged { .. } | PlotEvent::KeepDataAspectRatioChanged { .. }
            )
        })
        .collect();
    assert_eq!(
        events,
        vec![
            PlotEvent::GraphCursorChanged { enabled: true },
            PlotEvent::GraphCursorChanged { enabled: false },
            PlotEvent::KeepDataAspectRatioChanged { enabled: true },
            PlotEvent::KeepDataAspectRatioChanged { enabled: false },
        ]
    );
}

#[test]
fn removing_an_item_emits_about_to_be_removed_before_removed() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut plot = PlotWidget::new(&rs, 0);
    let a = plot.add_curve_spec(rsplot::CurveSpec::new(
        &[0.0, 1.0],
        &[0.0, 1.0],
        egui::Color32::RED,
    ));
    let b = plot.add_curve_spec(rsplot::CurveSpec::new(
        &[0.0, 1.0],
        &[1.0, 0.0],
        egui::Color32::BLUE,
    ));
    plot.drain_events();
    plot.remove(a);
    plot.clear();
    let order: Vec<_> = plot
        .drain_events()
        .into_iter()
        .filter_map(|e| match e {
            PlotEvent::ItemAboutToBeRemoved { handle, .. } => Some(("about", handle)),
            PlotEvent::ItemRemoved { handle, .. } => Some(("removed", handle)),
            _ => None,
        })
        .collect();
    assert_eq!(
        order,
        [("about", a), ("removed", a), ("about", b), ("removed", b)]
    );
}

#[test]
fn pan_with_arrow_keys_setter_emits_only_on_change_and_the_action_uses_it() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut plot = PlotWidget::new(&rs, 0);
    plot.drain_events();
    assert!(plot.pan_with_arrow_keys(), "silx default is on");
    plot.set_pan_with_arrow_keys(true);
    plot.set_pan_with_arrow_keys(false);
    plot.set_pan_with_arrow_keys(false);
    rsplot::widget::actions::control::toggle_pan_with_arrow_keys(&mut plot);
    assert!(plot.pan_with_arrow_keys());
    assert_eq!(
        plot.drain_events(),
        vec![
            PlotEvent::PanWithArrowKeysChanged { enabled: false },
            PlotEvent::PanWithArrowKeysChanged { enabled: true },
        ]
    );
}

#[test]
fn reset_interactive_mode_returns_to_the_last_zoom_or_pan_mode() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    let mut plot = PlotWidget::new(&rs, 0);
    plot.reset_interactive_mode();
    assert_eq!(plot.interaction_mode(), PlotInteractionMode::Zoom);
    plot.set_interaction_mode(PlotInteractionMode::Pan);
    plot.set_interaction_mode(PlotInteractionMode::Select);
    plot.reset_interactive_mode();
    assert_eq!(plot.interaction_mode(), PlotInteractionMode::Pan);
    plot.set_interaction_mode(PlotInteractionMode::Zoom);
    plot.set_select_draw_mode(Some(DrawMode::Rectangle));
    plot.reset_interactive_mode();
    assert_eq!(plot.interaction_mode(), PlotInteractionMode::Zoom);
    assert_eq!(plot.select_draw_mode(), None);
}
