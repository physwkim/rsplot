//! silx `_PlotInteractionWithClickEvents.click`: a click over a selectable item
//! never counts towards a double click; over anything else it does.

use egui_kittest::wgpu::{create_render_state, default_wgpu_setup};
use rsplot::egui::{self, Pos2};
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{PlotPointerEvent, PlotWidget, YAxis};

fn run_frame(ctx: &egui::Context, raw: egui::RawInput, f: impl FnMut(&mut egui::Ui)) {
    let mut out = ctx.run_ui(raw, f);
    out.textures_delta.clear();
}

fn screen_input(time: f64) -> egui::RawInput {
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

/// Event of the second of two left clicks at `px`, 0.2 s apart. `selectable`
/// sets the flag of the diagonal curve the clicks land on.
fn second_click(selectable: bool, on_curve: bool) -> Option<PlotPointerEvent> {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut plot = PlotWidget::new(&rs, 0);
    let curve = plot.add_curve(&[0.0, 5.0, 10.0], &[0.0, 5.0, 10.0], egui::Color32::RED);
    plot.set_item_selectable(curve, selectable);
    plot.set_graph_x_limits(0.0, 10.0);
    plot.set_graph_y_limits(0.0, 10.0, YAxis::Left);
    let ctx = egui::Context::default();
    run_frame(&ctx, screen_input(0.0), |ui| {
        plot.show(ui);
    });
    run_frame(&ctx, screen_input(0.05), |ui| {
        plot.show(ui);
    });
    let (x, y) = if on_curve { (5.0, 5.0) } else { (8.0, 2.0) };
    let px = plot.data_to_pixel(x, y, YAxis::Left).expect("transform");
    let mut last = None;
    for (pressed, time) in [(true, 0.10), (false, 0.12), (true, 0.30), (false, 0.32)] {
        let mut raw = screen_input(time);
        raw.events.push(egui::Event::PointerMoved(px));
        raw.events.push(egui::Event::PointerButton {
            pos: px,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::default(),
        });
        run_frame(&ctx, raw, |ui| {
            last = plot.show(ui).pointer_event;
        });
    }
    last
}

#[test]
fn double_click_over_a_selectable_item_is_a_plain_click() {
    let e = second_click(true, true);
    assert!(matches!(e, Some(PlotPointerEvent::Clicked { .. })), "{e:?}");
}

#[test]
fn double_click_over_an_unselectable_item_is_a_double_click() {
    let e = second_click(false, true);
    assert!(
        matches!(e, Some(PlotPointerEvent::DoubleClicked { .. })),
        "{e:?}"
    );
}

#[test]
fn double_click_over_empty_space_is_a_double_click() {
    let e = second_click(true, false);
    assert!(
        matches!(e, Some(PlotPointerEvent::DoubleClicked { .. })),
        "{e:?}"
    );
}

/// Whether a single click on the curve vertex at (5, 5) queues `CurveClicked`.
fn click_reports_curve(selectable: bool) -> bool {
    click_with(selectable, egui::PointerButton::Primary)
}

fn click_with(selectable: bool, button: egui::PointerButton) -> bool {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut plot = PlotWidget::new(&rs, 0);
    let curve = plot.add_curve(&[0.0, 5.0, 10.0], &[0.0, 5.0, 10.0], egui::Color32::RED);
    plot.set_item_selectable(curve, selectable);
    plot.set_graph_x_limits(0.0, 10.0);
    plot.set_graph_y_limits(0.0, 10.0, YAxis::Left);
    let ctx = egui::Context::default();
    for t in [0.0, 0.05] {
        run_frame(&ctx, screen_input(t), |ui| {
            plot.show(ui);
        });
    }
    plot.drain_events();
    let px = plot
        .data_to_pixel(5.0, 5.0, YAxis::Left)
        .expect("transform");
    for (pressed, time) in [(true, 0.10), (false, 0.12)] {
        let mut raw = screen_input(time);
        raw.events.push(egui::Event::PointerMoved(px));
        raw.events.push(egui::Event::PointerButton {
            pos: px,
            button,
            pressed,
            modifiers: egui::Modifiers::default(),
        });
        run_frame(&ctx, raw, |ui| {
            plot.show(ui);
        });
    }
    plot.drain_events()
        .iter()
        .any(|e| matches!(e, rsplot::PlotEvent::CurveClicked { .. }))
}

#[test]
fn click_event_is_only_reported_for_selectable_items() {
    assert!(click_reports_curve(true));
    assert!(!click_reports_curve(false));
}

/// silx `ItemsInteraction._handleClick` picks only for the left button; a
/// right click still reaches `mouseClicked` but names no item.
#[test]
fn a_right_click_on_a_selectable_curve_reports_no_item() {
    assert!(click_with(true, egui::PointerButton::Primary));
    assert!(!click_with(true, egui::PointerButton::Secondary));
}
