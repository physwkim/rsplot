//! `PlotWidget` honours ROI-creation limits (silx `setMaxRois` /
//! `setValidationMode`): the session ends in `Auto` at the maximum, the
//! oldest ROI is redone away through `RoiAboutToBeRemoved`, and the status
//! message follows the limits.

use std::num::NonZeroUsize;

use egui_kittest::wgpu::{create_render_state, default_wgpu_setup};
use rsplot::egui::{self, Pos2};
use rsplot::egui_wgpu::RendererOptions;
use rsplot::widget::high_level::MaxRoisError;
use rsplot::{
    PlotEvent, PlotInteractionMode, PlotWidget, Roi, RoiDrawKind, RoiLimits, RoiValidationMode,
    YAxis,
};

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

/// Draw one rectangle ROI by dragging from data `(x0, 1)` to `(x0 + 2, 3)`.
fn draw(ctx: &egui::Context, plot: &mut PlotWidget, t: &mut f64, x0: f64) {
    let from = plot.data_to_pixel(x0, 1.0, YAxis::Left).unwrap();
    let to = plot.data_to_pixel(x0 + 2.0, 3.0, YAxis::Left).unwrap();
    let mid = from + (to - from) * 0.5;
    for ev in [
        egui::Event::PointerMoved(from),
        button(from, true),
        egui::Event::PointerMoved(mid),
        egui::Event::PointerMoved(to),
        button(to, false),
    ] {
        *t += 0.02;
        frame(ctx, plot, *t, vec![ev]);
    }
    *t += 0.02;
    frame(ctx, plot, *t, vec![]);
}

fn setup(limits: RoiLimits) -> (egui::Context, PlotWidget, f64) {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut plot = PlotWidget::new(&rs, 0);
    plot.set_max_rois(limits.max_rois().map(NonZeroUsize::get))
        .unwrap();
    plot.set_validation_mode(limits.validation_mode());
    plot.set_graph_x_limits(0.0, 20.0);
    plot.set_graph_y_limits(0.0, 10.0, YAxis::Left);
    plot.set_roi_create_mode(RoiDrawKind::Rect);
    let ctx = egui::Context::default();
    frame(&ctx, &mut plot, 0.0, vec![]);
    frame(&ctx, &mut plot, 0.05, vec![]);
    (ctx, plot, 0.1)
}

fn max(n: usize) -> RoiLimits {
    RoiLimits::default().with_max_rois(NonZeroUsize::new(n))
}

#[test]
fn an_auto_session_ends_at_the_maximum() {
    let limits = max(1).with_validation_mode(RoiValidationMode::Auto);
    let (ctx, mut plot, mut t) = setup(limits);
    draw(&ctx, &mut plot, &mut t, 2.0);
    assert_eq!(plot.rois().len(), 1);
    assert_eq!(plot.interaction_mode(), PlotInteractionMode::Zoom);
}

#[test]
fn an_enter_session_stays_armed_after_the_maximum() {
    let limits = max(1).with_validation_mode(RoiValidationMode::None);
    let (ctx, mut plot, mut t) = setup(limits);
    draw(&ctx, &mut plot, &mut t, 2.0);
    assert!(matches!(
        plot.interaction_mode(),
        PlotInteractionMode::RoiCreate(_)
    ));
}

#[test]
fn exceeding_the_maximum_removes_the_oldest_through_the_event_path() {
    let limits = max(1).with_validation_mode(RoiValidationMode::None);
    let (ctx, mut plot, mut t) = setup(limits);
    draw(&ctx, &mut plot, &mut t, 2.0);
    let oldest = plot.rois()[0].roi.clone();
    plot.drain_events();
    draw(&ctx, &mut plot, &mut t, 10.0);
    let events = plot.drain_events();
    assert!(
        events.iter().any(
            |e| matches!(e, PlotEvent::RoiAboutToBeRemoved { index: 0, roi }
                if roi.roi == oldest)
        ),
        "{events:?}"
    );
    assert_eq!(plot.rois().len(), 1);
}

#[test]
fn the_creation_message_follows_the_limits() {
    let (_ctx, plot, _) = setup(max(2));
    assert_eq!(
        plot.roi_creation_message(),
        PlotInteractionMode::RoiCreate(RoiDrawKind::Rect).roi_creation_message_with(0, max(2))
    );
}

#[test]
fn a_limit_silx_rejects_changes_nothing() {
    let (_ctx, mut plot, _) = setup(max(3));
    for x0 in [1.0, 4.0] {
        plot.add_roi(Roi::Rect {
            x: (x0, x0 + 1.0),
            y: (1.0, 2.0),
        });
    }
    assert_eq!(plot.set_max_rois(Some(0)), Err(MaxRoisError::NotPositive));
    assert_eq!(
        plot.set_max_rois(Some(1)),
        Err(MaxRoisError::TooManyRois { count: 2, max: 1 })
    );
    assert_eq!(plot.roi_limits(), max(3));
    assert_eq!(plot.set_max_rois(Some(2)), Ok(()));
    assert_eq!(plot.roi_limits(), max(2));
    assert_eq!(plot.set_max_rois(None), Ok(()));
    assert_eq!(plot.roi_limits(), RoiLimits::default());
}

#[test]
fn an_auto_validation_mode_ends_a_full_session_at_once() {
    use RoiValidationMode as Mode;
    let create = PlotInteractionMode::RoiCreate(RoiDrawKind::Rect);
    for (mode, ends) in [
        (Mode::Auto, true),
        (Mode::AutoEnter, true),
        (Mode::Enter, false),
        (Mode::None, false),
    ] {
        let (_ctx, mut plot, _) = setup(max(1).with_validation_mode(Mode::Enter));
        plot.set_validation_mode(mode);
        assert_eq!(
            plot.interaction_mode(),
            create,
            "below the maximum, {mode:?}"
        );
        plot.set_validation_mode(Mode::Enter);
        plot.add_roi(Roi::Rect {
            x: (1.0, 2.0),
            y: (1.0, 2.0),
        });
        plot.set_validation_mode(mode);
        assert_eq!(plot.interaction_mode() != create, ends, "{mode:?}");
        assert_eq!(plot.roi_limits().validation_mode(), mode);
    }
}

#[test]
fn the_message_counts_down_the_exec_timeout_like_silx() {
    use std::time::Duration;
    let msg = "Select a rectangle";
    assert_eq!(RoiLimits::message_with_timeout(msg, None), msg);
    assert_eq!(
        RoiLimits::message_with_timeout(msg, Some(Duration::from_millis(9_400))),
        "Select a rectangle - 9 seconds remaining"
    );
    // silx shows at least one second while the timeout has not expired.
    assert_eq!(
        RoiLimits::message_with_timeout(msg, Some(Duration::from_millis(300))),
        "Select a rectangle - 1 seconds remaining"
    );
}
