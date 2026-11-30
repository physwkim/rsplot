//! ROI collection-change events on `PlotWidget` (silx `RegionOfInterestManager`
//! signals). `PlotWidget` owns a `WgpuBackend`, so it needs a real `RenderState`
//! — built here through egui_kittest's wgpu test setup (headless), the same way
//! the render tests do — but no rendering is exercised; only the ROI mutation
//! API and the events it pushes are asserted.

use egui_kittest::wgpu::{create_render_state, default_wgpu_setup};
use rsplot::core::roi::ArcGeometry;
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{PlotEvent, PlotWidget, Roi, RoiInteractionMode};

fn rect(x: f64) -> Roi {
    Roi::Rect {
        x: (x, x + 1.0),
        y: (0.0, 1.0),
    }
}

fn arc() -> Roi {
    Roi::Arc(ArcGeometry::Circle {
        center: (0.0, 0.0),
        radius: 1.5,
        weight: 1.0,
        start_angle: 0.0,
        end_angle: std::f64::consts::FRAC_PI_2,
    })
}

#[test]
fn remove_roi_emits_about_to_be_removed_before_removal() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    let mut plot = PlotWidget::new(&rs, 0);

    assert_eq!(plot.add_roi(rect(0.0)), 0);
    assert_eq!(plot.add_roi(rect(2.0)), 1);
    plot.drain_events(); // discard the two RoiAdded events

    plot.remove_roi(0);
    let events = plot.drain_events();

    // silx `sigRoiAboutToBeRemoved` fires for the removed index...
    assert!(
        events.iter().any(
            |e| matches!(e, PlotEvent::RoiAboutToBeRemoved { index: 0, roi }
                if roi.roi == rect(0.0))
        ),
        "remove_roi must emit RoiAboutToBeRemoved with the removed ROI, got {events:?}"
    );
    // ...and a single removal must NOT masquerade as a clear-all.
    assert!(
        !events.iter().any(|e| matches!(e, PlotEvent::RoisCleared)),
        "a single-ROI removal must not emit RoisCleared, got {events:?}"
    );
    assert_eq!(plot.rois().len(), 1, "one ROI remains after removing one");
}

#[test]
fn clear_rois_emits_rois_cleared() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    let mut plot = PlotWidget::new(&rs, 0);
    plot.add_roi(rect(0.0));
    plot.add_roi(rect(2.0));
    plot.drain_events();

    plot.clear_rois();
    let events = plot.drain_events();
    assert!(
        events.iter().any(|e| matches!(e, PlotEvent::RoisCleared)),
        "clear_rois emits RoisCleared, got {events:?}"
    );
    assert_eq!(plot.rois().len(), 0);
}

#[test]
fn save_then_load_round_trips_rois_through_the_widget() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    let mut plot = PlotWidget::new(&rs, 0);
    plot.add_roi(rect(0.0));
    plot.add_roi(rect(2.0));
    let before = plot.rois().to_vec();
    plot.drain_events();

    // Unique per-test path (nextest runs each test in its own process).
    let path = std::env::temp_dir().join("rsplot_roi_events_round_trip.rois");
    plot.save_rois_to_path(&path)
        .expect("save_rois_to_path writes");

    // Mutate the live set, then load the file back: the loaded set replaces it.
    plot.add_roi(rect(9.0));
    plot.drain_events();
    plot.load_rois_from_path(&path)
        .expect("load_rois_from_path reads");

    assert_eq!(
        plot.rois(),
        before.as_slice(),
        "the loaded ROIs replace the live set and match what was saved"
    );

    // load = clear-all (RoisCleared) then one RoiAdded per loaded ROI.
    let events = plot.drain_events();
    assert!(
        events.iter().any(|e| matches!(e, PlotEvent::RoisCleared)),
        "load_rois_from_path clears the previous set first, got {events:?}"
    );
    assert_eq!(
        events
            .iter()
            .filter(|e| matches!(e, PlotEvent::RoiAdded { .. }))
            .count(),
        before.len(),
        "load_rois_from_path emits one RoiAdded per loaded ROI, got {events:?}"
    );

    let _ = std::fs::remove_file(&path);
}

#[test]
fn set_roi_interaction_mode_switches_mode_and_emits_event() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    let mut plot = PlotWidget::new(&rs, 0);
    plot.add_roi(arc());
    plot.drain_events();
    // An Arc seeds the silx default (ThreePoint).
    assert_eq!(
        plot.roi_interaction_mode(0),
        Some(RoiInteractionMode::ArcThreePoint)
    );

    // An available mode switches and emits RoiInteractionModeChanged.
    assert!(plot.set_roi_interaction_mode(0, RoiInteractionMode::ArcPolar));
    assert_eq!(
        plot.roi_interaction_mode(0),
        Some(RoiInteractionMode::ArcPolar)
    );
    let events = plot.drain_events();
    assert!(
        events.iter().any(|e| matches!(
            e,
            PlotEvent::RoiInteractionModeChanged {
                index: 0,
                mode: RoiInteractionMode::ArcPolar
            }
        )),
        "set_roi_interaction_mode must emit RoiInteractionModeChanged, got {events:?}"
    );

    // A mode foreign to the kind is rejected — mode unchanged, no event.
    assert!(!plot.set_roi_interaction_mode(0, RoiInteractionMode::BandBounded));
    assert_eq!(
        plot.roi_interaction_mode(0),
        Some(RoiInteractionMode::ArcPolar)
    );
    assert!(
        plot.drain_events().is_empty(),
        "a rejected mode change emits no event"
    );

    // An out-of-range index changes nothing and emits no event.
    assert!(!plot.set_roi_interaction_mode(9, RoiInteractionMode::ArcThreePoint));
    assert!(plot.drain_events().is_empty());
}

#[test]
fn remove_roi_out_of_range_emits_nothing() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    let mut plot = PlotWidget::new(&rs, 0);
    plot.add_roi(rect(0.0));
    plot.drain_events();

    plot.remove_roi(7); // out of range
    assert!(
        plot.drain_events().is_empty(),
        "an out-of-range remove_roi must emit no event"
    );
    assert_eq!(plot.rois().len(), 1, "nothing was removed");
}

mod drag {
    use std::cell::RefCell;
    use std::rc::Rc;

    use egui_kittest::Harness;
    use egui_kittest::wgpu::{WgpuTestRenderer, create_render_state, default_wgpu_setup};
    use rsplot::core::roi::ArcGeometry;
    use rsplot::egui;
    use rsplot::egui_wgpu::RendererOptions;
    use rsplot::{PlotWidget, Roi, RoiInteractionMode, YAxis};

    /// An arc centred at the origin, radius 2, 0..π: mid handle at (0, 2),
    /// start handle at (2, 0).
    fn arc_plot(mode: RoiInteractionMode) -> (Rc<RefCell<PlotWidget>>, Harness<'static>) {
        let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
        rsplot::install(&rs);
        let mut plot = PlotWidget::new(&rs, 0);
        plot.set_limits(-5.0, 5.0, -5.0, 5.0, None);
        let i = plot.add_roi(Roi::Arc(ArcGeometry::Circle {
            center: (0.0, 0.0),
            radius: 2.0,
            weight: 1.0,
            start_angle: 0.0,
            end_angle: std::f64::consts::PI,
        }));
        plot.rois_mut()[i].editable = true;
        assert!(plot.set_roi_interaction_mode(i, mode));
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

    fn center(app: &Rc<RefCell<PlotWidget>>) -> (f64, f64) {
        match app.borrow().rois()[0].roi {
            Roi::Arc(ArcGeometry::Circle { center, .. }) => center,
            _ => unreachable!(),
        }
    }

    #[test]
    fn arc_translation_mode_mid_handle_drag_moves_the_whole_arc() {
        let (app, mut h) = arc_plot(RoiInteractionMode::ArcTranslation);
        drag(&mut h, px(&app, 0.0, 2.0), px(&app, 1.0, 3.0));
        let c = center(&app);
        assert!(
            (c.0 - 1.0).abs() < 0.1 && (c.1 - 1.0).abs() < 0.1,
            "centre {c:?}"
        );
        match app.borrow().rois()[0].roi {
            Roi::Arc(ArcGeometry::Circle { radius, weight, .. }) => {
                assert!((radius - 2.0).abs() < 1e-9 && (weight - 1.0).abs() < 1e-9)
            }
            _ => unreachable!(),
        }
    }

    #[test]
    fn arc_translation_mode_start_handle_is_not_grabbable() {
        let (app, mut h) = arc_plot(RoiInteractionMode::ArcTranslation);
        let before = app.borrow().rois()[0].roi.clone();
        // Start handle (2, 0): hidden in translation mode; dragging it must not
        // reshape the arc (the press falls through to a body translate at most).
        drag(&mut h, px(&app, 2.0, 0.0), px(&app, 3.0, 0.5));
        match (&before, &app.borrow().rois()[0].roi) {
            (
                Roi::Arc(ArcGeometry::Circle {
                    radius: r0,
                    weight: w0,
                    start_angle: s0,
                    end_angle: e0,
                    ..
                }),
                Roi::Arc(ArcGeometry::Circle {
                    radius: r1,
                    weight: w1,
                    start_angle: s1,
                    end_angle: e1,
                    ..
                }),
            ) => assert_eq!((r0, w0, s0, e0), (r1, w1, s1, e1)),
            _ => unreachable!(),
        }
    }
}

#[test]
fn removing_the_current_roi_reports_the_selection_change() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    let mut plot = PlotWidget::new(&rs, 0);
    plot.add_roi(rect(0.0));
    plot.add_roi(rect(2.0));
    plot.set_current_roi(Some(1));
    plot.drain_events();

    plot.remove_roi(1);
    let events = plot.drain_events();

    // silx `removeRoi`: sigRoiAboutToBeRemoved, then setCurrentRoi(None).
    let kinds: Vec<_> = events
        .iter()
        .filter(|e| {
            matches!(
                e,
                PlotEvent::RoiAboutToBeRemoved { .. } | PlotEvent::CurrentRoiChanged { .. }
            )
        })
        .collect();
    assert!(
        matches!(
            kinds.as_slice(),
            [
                PlotEvent::RoiAboutToBeRemoved { index: 1, .. },
                PlotEvent::CurrentRoiChanged {
                    previous: Some(1),
                    current: None
                }
            ]
        ),
        "{events:?}"
    );
}

#[test]
fn clearing_no_rois_reports_nothing() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    let mut plot = PlotWidget::new(&rs, 0);
    assert!(!plot.clear_rois(), "silx `clear` returns False when empty");
    assert!(plot.drain_events().is_empty());
    plot.add_roi(rect(0.0));
    plot.drain_events();
    assert!(plot.clear_rois());
    assert!(matches!(
        plot.drain_events().as_slice(),
        [PlotEvent::RoisCleared]
    ));
}
