//! Interaction check for the enriched ROI manager panel
//! (`PlotWidget::show_roi_manager`), the rsplot port of silx
//! `RegionOfInterestTableWidget`. The panel renders one row per ROI — an
//! editable name, the geometry shown as a make-current selector, and a remove
//! button — plus the add / clear-all controls.
//!
//! This drives the panel through a headless egui_kittest harness and asserts,
//! via accesskit queries and a real click, that:
//!   * the table renders a row for every ROI (the per-ROI geometry labels and
//!     the column headers are present), and
//!   * clicking a row's geometry selector makes that ROI the current one
//!     (silx row selection → `sigCurrentRoiChanged`), routed through the
//!     `set_current_roi` owner API.
//!
//! Mirrors `tests/it/scene_window_render.rs`' accesskit interaction harness. Needs
//! a GPU (real or software) for the render backend.

use std::cell::RefCell;
use std::rc::Rc;

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use egui_kittest::wgpu::{WgpuTestRenderer, create_render_state, default_wgpu_setup};
use rsplot::egui;
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{PlotWidget, Roi};

const W: f32 = 640.0;
const H: f32 = 300.0;

/// The Coordinates cell of a `Roi::Rect` (silx `RectangleROI.__str__`, title-cased
/// parameters: origin, width, height). Used to query/click a row's selector.
fn rect_desc(x: (f64, f64), y: (f64, f64)) -> String {
    format!(
        "Origin: {:.6} {:.6}; Width: {:.6}; Height: {:.6}",
        x.0.min(x.1),
        y.0.min(y.1),
        (x.1 - x.0).abs(),
        (y.1 - y.0).abs()
    )
}

#[test]
fn roi_manager_table_renders_rows_and_click_makes_current() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);

    // Two ROIs at distinct positions → distinct geometry labels, so each row's
    // make-current selector is uniquely addressable by accesskit label.
    let alpha = ((1.0, 2.0), (1.0, 2.0));
    let beta = ((5.0, 6.0), (5.0, 6.0));

    let mut plot = PlotWidget::new(&rs, 0);
    let i_alpha = plot.add_roi(Roi::Rect {
        x: alpha.0,
        y: alpha.1,
    });
    plot.set_roi_name(i_alpha, "alpha");
    let i_beta = plot.add_roi(Roi::Rect {
        x: beta.0,
        y: beta.1,
    });
    plot.set_roi_name(i_beta, "beta");

    // No ROI is current until the user selects one.
    assert_eq!(plot.current_roi(), None, "no ROI current before selection");

    let app = Rc::new(RefCell::new(plot));
    let app_ui = app.clone();
    let renderer = WgpuTestRenderer::from_render_state(rs);
    let mut harness = Harness::builder()
        .with_size(egui::vec2(W, H))
        .with_pixels_per_point(1.0)
        .renderer(renderer)
        .build_ui(move |ui| {
            app_ui.borrow_mut().show_roi_manager(ui);
        });

    harness.step();

    // The table rendered: column headers and a geometry row for each ROI.
    assert!(
        harness.query_by_label("Label").is_some(),
        "the manager table must show its Label column header"
    );
    assert!(
        harness.query_by_label("Coordinates").is_some(),
        "the manager table must show its Coordinates column header"
    );
    assert!(
        harness
            .query_by_label(&rect_desc(alpha.0, alpha.1))
            .is_some(),
        "the table must render a row for the first ROI"
    );
    assert!(
        harness.query_by_label(&rect_desc(beta.0, beta.1)).is_some(),
        "the table must render a row for the second ROI"
    );

    // Click the second ROI's geometry selector → it becomes current.
    harness.get_by_label(&rect_desc(beta.0, beta.1)).click();
    harness.run();

    assert_eq!(
        app.borrow().current_roi(),
        Some(i_beta),
        "clicking a row's geometry selector must make that ROI current"
    );
}

#[test]
fn roi_manager_offers_the_silx_creation_actions_not_seed_buttons() {
    use rsplot::widget::roi_manager::CREATE_ROI_KINDS;
    use rsplot::{CreateRoiModeAction, PlotInteractionMode, RoiDrawKind};

    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let app = Rc::new(RefCell::new(PlotWidget::new(&rs, 0)));
    let app_ui = app.clone();
    let renderer = WgpuTestRenderer::from_render_state(rs);
    let mut harness = Harness::builder()
        .with_size(egui::vec2(W, H))
        .with_pixels_per_point(1.0)
        .renderer(renderer)
        .build_ui(move |ui| {
            app_ui.borrow_mut().show_roi_manager(ui);
        });
    harness.step();

    for old in ["+ Rect", "+ HRange", "+ VRange", "+ Point", "+ Line"] {
        assert!(harness.query_by_label(old).is_none(), "{old} seed button");
    }
    // One action per silx ROI class, in ROI_CLASSES order.
    for kind in CREATE_ROI_KINDS {
        let tip = CreateRoiModeAction::new(kind).tooltip();
        assert!(harness.query_by_label(&tip).is_some(), "missing {tip}");
    }
    harness
        .get_by_label(&CreateRoiModeAction::new(RoiDrawKind::Rect).tooltip())
        .click();
    harness.run();
    assert_eq!(
        app.borrow().interaction_mode(),
        PlotInteractionMode::RoiCreate(RoiDrawKind::Rect)
    );
}

#[test]
fn a_single_shot_creation_action_stops_after_the_roi_is_drawn() {
    use rsplot::{PlotInteractionMode, RoiDrawKind, YAxis};

    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut plot = PlotWidget::new(&rs, 0);
    let x: Vec<f64> = (0..=10).map(f64::from).collect();
    plot.add_curve(&x, &x, egui::Color32::WHITE);
    plot.set_limits(0.0, 10.0, 0.0, 10.0, None);
    plot.set_roi_single_shot(true);
    plot.set_interaction_mode(PlotInteractionMode::RoiCreate(RoiDrawKind::Rect));
    let app = Rc::new(RefCell::new(plot));
    let app_ui = app.clone();
    let renderer = WgpuTestRenderer::from_render_state(rs);
    let mut harness = Harness::builder()
        .with_size(egui::vec2(500.0, 600.0))
        .with_pixels_per_point(1.0)
        .renderer(renderer)
        .build_ui(move |ui| {
            let mut plot = app_ui.borrow_mut();
            // The table grows with the live ROI, so it sits below the plot: above
            // it would shift the plot under the pointer mid-draw.
            plot.show(ui);
            plot.show_roi_manager(ui);
        });
    harness.step();
    harness.step();

    let px = |x: f64, y: f64| {
        app.borrow()
            .data_to_pixel(x, y, YAxis::Left)
            .expect("transform cached after a frame")
    };
    let (p0, p1) = (px(2.0, 2.0), px(6.0, 6.0));
    harness.drag_at(p0);
    harness.step();
    for t in [0.0f32, 0.25, 0.5, 0.75, 1.0] {
        harness.hover_at(p0 + (p1 - p0) * t);
        harness.step();
    }
    harness.drop_at(p1);
    harness.step();
    harness.step();
    harness.step();

    assert_eq!(app.borrow().rois().len(), 1, "the rectangle was drawn");
    assert_eq!(
        app.borrow().interaction_mode(),
        PlotInteractionMode::Zoom,
        "a single-shot action must stop once its ROI is finalized"
    );
}

#[test]
fn the_roi_mode_widgets_are_exported_from_the_crate_root() {
    let _ = rsplot::RoiModeSelector::is_visible;
    let _ = rsplot::RoiModeSelectorAction::ui;
    let _ = rsplot::CreateRoiModeAction::new;
}
