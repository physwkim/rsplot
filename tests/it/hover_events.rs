//! silx `ItemsInteraction.Idle.onMove` emits the `hover` signal for markers
//! only (`_getMarkerAt`); a curve under the cursor is not announced.

use egui_kittest::wgpu::{create_render_state, default_wgpu_setup};
use rsplot::egui::{self, Pos2};
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{PlotEvent, PlotInteractionMode, PlotWidget, RoiDrawKind, YAxis};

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

/// Hover events queued while the pointer rests on data point (5, 5), where a
/// diagonal curve passes and, if `marker`, a vertical marker line stands.
fn hovers_at_centre(marker: bool) -> Vec<PlotEvent> {
    hovers_with(marker, false)
}

/// As [`hovers_at_centre`], with the marker's selectable flag set to `selectable`.
fn hovers_with(marker: bool, selectable: bool) -> Vec<PlotEvent> {
    hovers_in(PlotInteractionMode::Zoom, marker, selectable)
}

/// As [`hovers_with`], in interaction mode `mode`.
fn hovers_in(mode: PlotInteractionMode, marker: bool, selectable: bool) -> Vec<PlotEvent> {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut plot = PlotWidget::new(&rs, 0);
    plot.add_curve(&[0.0, 5.0, 10.0], &[0.0, 5.0, 10.0], egui::Color32::RED);
    if marker {
        let h = plot.add_x_marker(5.0, egui::Color32::BLUE);
        plot.set_item_selectable(h, selectable);
    }
    plot.set_graph_x_limits(0.0, 10.0);
    plot.set_graph_y_limits(0.0, 10.0, YAxis::Left);
    plot.set_interaction_mode(mode);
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
    for (pos, time) in [(px + egui::vec2(30.0, 0.0), 0.10), (px, 0.12)] {
        let mut raw = screen_input(time);
        raw.events.push(egui::Event::PointerMoved(pos));
        run_frame(&ctx, raw, |ui| {
            plot.show(ui);
        });
    }
    plot.drain_events()
        .into_iter()
        .filter(|e| matches!(e, PlotEvent::ItemHovered { .. }))
        .collect()
}

#[test]
fn hovering_a_marker_reports_it() {
    assert!(!hovers_at_centre(true).is_empty());
}

#[test]
fn hovering_a_curve_alone_reports_nothing() {
    let hovers = hovers_at_centre(false);
    assert!(hovers.is_empty(), "{hovers:?}");
}

#[test]
fn hover_reports_the_marker_selectable_flag() {
    // silx `prepareHoverSignal(..., marker.isDraggable(), marker.isSelectable())`.
    for selectable in [false, true] {
        let hovers = hovers_with(true, selectable);
        assert!(!hovers.is_empty());
        for e in hovers {
            let PlotEvent::ItemHovered {
                selectable: got, ..
            } = e
            else {
                unreachable!()
            };
            assert_eq!(got, selectable);
        }
    }
}

#[test]
fn a_draw_mode_reports_no_marker_hover() {
    // silx `DrawMode` has no `ItemsInteraction`; a point ROI is drawn in
    // select mode (`tools/roi.py` `_restart`), which has one.
    use PlotInteractionMode as Mode;
    for (mode, hovers) in [
        (Mode::Zoom, true),
        (Mode::Pan, true),
        (Mode::Select, true),
        (Mode::RoiCreate(RoiDrawKind::Point), true),
        (Mode::RoiCreate(RoiDrawKind::Cross), true),
        (Mode::RoiCreate(RoiDrawKind::Rect), false),
        (Mode::MaskDraw, false),
        (Mode::Draw, false),
    ] {
        let got = hovers_in(mode, true, false);
        assert_eq!(!got.is_empty(), hovers, "{mode:?}: {got:?}");
    }
}
