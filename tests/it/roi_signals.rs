//! Per-ROI signals as `PlotEvent`s carrying the ROI index (silx
//! `sigRegionChanged`, `sigEditingStarted`, `sigEditingFinished`,
//! `sigItemChanged`).

use std::cell::RefCell;
use std::rc::Rc;

use egui_kittest::Harness;
use egui_kittest::wgpu::{WgpuTestRenderer, create_render_state, default_wgpu_setup};
use rsplot::egui;
use rsplot::egui::Color32;
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{ItemChangedType, PlotEvent, PlotWidget, Roi, RoiLineStyle, YAxis};

fn rect_plot() -> (Rc<RefCell<PlotWidget>>, Harness<'static>) {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut plot = PlotWidget::new(&rs, 0);
    plot.set_limits(0.0, 10.0, 0.0, 10.0, None);
    plot.add_roi(Roi::Rect {
        x: (1.0, 9.0),
        y: (1.0, 9.0),
    });
    plot.rois_mut()[0].editable = true;
    let app = Rc::new(RefCell::new(plot));
    let app_ui = app.clone();
    let mut harness = Harness::builder()
        .with_size(egui::vec2(400.0, 400.0))
        .with_pixels_per_point(1.0)
        .renderer(WgpuTestRenderer::from_render_state(rs))
        .build_ui(move |ui| {
            app_ui.borrow_mut().show(ui);
        });
    harness.step();
    harness.step();
    (app, harness)
}

fn drag(harness: &mut Harness<'static>, p0: egui::Pos2, p1: egui::Pos2) {
    harness.drag_at(p0);
    harness.step();
    for t in [0.2f32, 0.5, 0.8, 1.0] {
        harness.hover_at(p0 + (p1 - p0) * t);
        harness.step();
    }
    harness.drop_at(p1);
    harness.step();
    harness.step();
}

fn px(app: &Rc<RefCell<PlotWidget>>, x: f64, y: f64) -> egui::Pos2 {
    app.borrow()
        .data_to_pixel(x, y, YAxis::Left)
        .expect("transform cached")
}

fn roi_signals(events: Vec<PlotEvent>) -> Vec<String> {
    events
        .into_iter()
        .filter_map(|e| match e {
            PlotEvent::RoiEditingStarted { index } => Some(format!("started {index}")),
            PlotEvent::RoiRegionChanged { index } => Some(format!("region {index}")),
            PlotEvent::RoiEditingFinished { index } => Some(format!("finished {index}")),
            _ => None,
        })
        .collect()
}

#[test]
fn a_body_drag_is_bracketed_by_editing_started_and_finished() {
    let (app, mut h) = rect_plot();
    app.borrow_mut().drain_events();
    drag(&mut h, px(&app, 5.0, 5.0), px(&app, 6.0, 6.0));
    let sig = roi_signals(app.borrow_mut().drain_events());
    assert_eq!(
        sig.first().map(String::as_str),
        Some("started 0"),
        "{sig:?}"
    );
    assert_eq!(
        sig.last().map(String::as_str),
        Some("finished 0"),
        "{sig:?}"
    );
    assert_eq!(
        sig.iter().filter(|s| *s == "started 0").count(),
        1,
        "{sig:?}"
    );
    assert_eq!(
        sig.iter().filter(|s| *s == "finished 0").count(),
        1,
        "{sig:?}"
    );
    assert!(sig.iter().any(|s| s == "region 0"), "{sig:?}");
}

#[test]
fn a_drag_that_misses_every_roi_emits_no_roi_signal() {
    let (app, mut h) = rect_plot();
    app.borrow_mut().drain_events();
    // Outside the rect (data 0.2..0.6) in Select mode grabs nothing.
    drag(&mut h, px(&app, 0.2, 0.2), px(&app, 0.6, 0.6));
    assert_eq!(
        roi_signals(app.borrow_mut().drain_events()),
        Vec::<String>::new()
    );
}

fn changes(p: &mut PlotWidget) -> Vec<(usize, ItemChangedType)> {
    p.drain_events()
        .into_iter()
        .filter_map(|e| match e {
            PlotEvent::RoiItemChanged { index, change } => Some((index, change)),
            _ => None,
        })
        .collect()
}

fn plot_with_roi() -> PlotWidget {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut p = PlotWidget::new(&rs, 0);
    p.add_roi(Roi::Rect {
        x: (0.0, 1.0),
        y: (0.0, 1.0),
    });
    p.drain_events();
    p
}

#[test]
fn roi_setters_emit_item_changed_once_per_actual_change() {
    use ItemChangedType as T;
    let mut p = plot_with_roi();

    p.set_roi_name(0, "a");
    assert_eq!(changes(&mut p), [(0, T::Name)]);
    p.set_roi_name(0, "a");
    assert_eq!(changes(&mut p), []);

    p.set_roi_color(0, Color32::BLUE);
    assert_eq!(changes(&mut p), [(0, T::Color)]);
    p.set_roi_color(0, Color32::BLUE);
    assert_eq!(changes(&mut p), []);

    p.set_roi_visible(0, false);
    assert_eq!(changes(&mut p), [(0, T::Visible)]);
    p.set_roi_visible(0, false);
    assert_eq!(changes(&mut p), []);

    p.set_roi_line_width(0, 3.0);
    assert_eq!(changes(&mut p), [(0, T::LineWidth)]);
    p.set_roi_line_style(0, RoiLineStyle::Dashed);
    assert_eq!(changes(&mut p), [(0, T::LineStyle)]);
    p.set_roi_line_gap_color(0, Some(Color32::GREEN));
    assert_eq!(changes(&mut p), [(0, T::LineGapColor)]);
    p.set_roi_fill(0, true);
    assert_eq!(changes(&mut p), [(0, T::Fill)]);

    // Out of range: nothing.
    p.set_roi_name(7, "x");
    assert_eq!(changes(&mut p), []);
}
