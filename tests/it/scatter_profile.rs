//! `ScatterView` line-profile side-plot (silx `ScatterProfileToolBar`): sampling
//! a profile across the scatter and pushing it into the profile side window.
//!
//! The profile *display* lives in its own egui viewport (a separate OS window),
//! so its pixels are not headlessly render-verifiable here; this exercises the
//! data path — a `ScatterLine` ROI of the profile manager samples the retained
//! scatter, and its window opens only when a profile was actually produced. Building a `ScatterView` needs a
//! wgpu render state (real or software).

use std::cell::RefCell;
use std::rc::Rc;

use egui_kittest::Harness;
use egui_kittest::wgpu::{WgpuTestRenderer, create_render_state, default_wgpu_setup};
use rsplot::egui;
use rsplot::egui_wgpu::RendererOptions;
use rsplot::widget::profile_manager::{
    ManagedGeometry, ManagedKind, ProfileData, ProfileItem, ProfileRoiId, ProfileRoiKind,
};
use rsplot::{Colormap, ScatterProfileMode, ScatterView, YAxis};

/// A triangle of scattered points carrying the affine field `v = x + 2y`, plus a
/// 4th point so the convex hull is a quad. Linear interpolation reproduces the
/// field exactly inside the hull.
fn affine_scatter() -> (Vec<f64>, Vec<f64>, Vec<f64>) {
    let x = vec![0.0, 4.0, 0.0, 4.0];
    let y = vec![0.0, 0.0, 4.0, 4.0];
    let values = x.iter().zip(&y).map(|(x, y)| x + 2.0 * y).collect();
    (x, y, values)
}

fn line(view: &mut ScatterView, start: (f64, f64), end: (f64, f64)) -> ProfileRoiId {
    view.profile_manager_mut().add_roi(
        ManagedKind::Roi(ProfileRoiKind::ScatterLine),
        ManagedGeometry::Segment { start, end },
    )
}

#[test]
fn a_line_roi_inside_the_hull_has_a_curve_profile() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);

    let mut view = ScatterView::new(&rs, 0);
    let (x, y, values) = affine_scatter();
    view.set_data(&x, &y, &values, Colormap::viridis(0.0, 12.0))
        .expect("equal-length scatter data");
    let id = line(&mut view, (0.5, 0.5), (3.5, 3.5));
    let Some(ProfileData::Curve(c)) = view.profile_manager().profile(id) else {
        panic!("an in-hull segment must produce a curve profile");
    };
    assert_eq!(c.profile.len(), 1024);
    assert!(c.profile.iter().all(|v| v.is_finite()));
}

#[test]
fn a_line_roi_outside_the_hull_has_no_profile() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);

    let mut view = ScatterView::new(&rs, 0);
    let (x, y, values) = affine_scatter();
    view.set_data(&x, &y, &values, Colormap::viridis(0.0, 12.0))
        .expect("equal-length scatter data");
    let id = line(&mut view, (10.0, 10.0), (20.0, 20.0));
    assert!(view.profile_manager().profile(id).is_none());
}

#[test]
fn a_line_roi_without_data_has_no_profile() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);

    let mut view = ScatterView::new(&rs, 0);
    let id = line(&mut view, (0.0, 0.0), (1.0, 1.0));
    assert!(view.profile_manager().profile(id).is_none());
}

#[test]
fn profile_mode_drag_samples_a_profile_and_opens_the_window() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);

    let mut view = ScatterView::new(&rs, 0);
    let (x, y, values) = affine_scatter();
    view.set_data(&x, &y, &values, Colormap::viridis(0.0, 12.0))
        .expect("equal-length scatter data");
    // Arm the interactive line-profile tool (silx `ScatterProfileToolBar`).
    view.set_profile_scatter_mode(ScatterProfileMode::Line);
    assert!(view.profile_mode());

    let app = Rc::new(RefCell::new(view));
    let app_ui = app.clone();
    let renderer = WgpuTestRenderer::from_render_state(rs.clone());
    let mut harness = Harness::builder()
        .with_size(egui::vec2(420.0, 360.0))
        .with_pixels_per_point(1.0)
        .renderer(renderer)
        .build_ui(move |ui| {
            app_ui.borrow_mut().show(ui);
        });

    // Two frames so the plot caches its data area / transform.
    harness.step();
    harness.step();
    assert!(
        app.borrow().profile_windows().rois().is_empty(),
        "no window until a drag samples a profile"
    );

    // Pixel positions of two hull-interior data points (the quad hull is
    // [0,4]×[0,4]); the segment (1,1)→(3,3) is fully inside.
    let p0 = app
        .borrow()
        .data_to_pixel(1.0, 1.0, YAxis::Left)
        .expect("data area cached after a frame");
    let p1 = app
        .borrow()
        .data_to_pixel(3.0, 3.0, YAxis::Left)
        .expect("data area cached after a frame");

    // Simulate a continuous drag: press near p0, move incrementally to p1, then
    // release (egui reports `drag_started` only on the first move clearing its
    // click-vs-drag threshold, so the start stays near p0).
    harness.drag_at(p0);
    harness.step();
    for t in [0.2f32, 0.5, 0.8, 1.0] {
        harness.hover_at(p0 + (p1 - p0) * t);
        harness.step();
    }
    harness.drop_at(p1);
    harness.step();
    harness.step();

    assert!(
        !app.borrow().profile_windows().rois().is_empty(),
        "dragging the armed profile tool across the hull must sample a profile and open the window"
    );
}

#[test]
fn scatter_view_stats_run_over_the_value_array() {
    // silx _ScatterContext (stats.py:425-498): the stats table reduces the
    // scatter's *value* array with (x, y) as position axes — not the marker
    // curve's y positions. Exercises the ScatterView Points-arm retained-data
    // wiring end-to-end through PlotWidget::feed_all_stats.
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);

    let mut view = ScatterView::new(&rs, 0);
    let (x, y, values) = affine_scatter(); // v = x + 2y on a 4x4 quad
    view.set_data(&x, &y, &values, Colormap::viridis(0.0, 12.0))
        .expect("equal-length scatter data");

    let mut stats = rsplot::StatsWidget::new();
    stats.set_update_mode(rsplot::UpdateMode::Auto);
    let fed = view.feed_all_stats(&mut stats, None);
    assert_eq!(fed, 1, "the scatter item feeds one stats row");
    let s = &stats.rows()[0].1;
    // Values are [0, 4, 8, 12]: max 12 at (4, 4), min 0 at (0, 0) — value
    // extrema at their (x, y), not y extrema.
    assert_eq!(s.max, Some(12.0));
    assert_eq!(s.coord_max.x, Some(4.0));
    assert_eq!(s.coord_max.y, Some(4.0));
    assert_eq!(s.min, Some(0.0));
    assert_eq!(s.sum, Some(24.0));
}

#[test]
fn disarming_profile_mode_keeps_the_profile_until_cleared() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);

    let mut view = ScatterView::new(&rs, 0);
    let (x, y, values) = affine_scatter();
    view.set_data(&x, &y, &values, Colormap::viridis(0.0, 12.0))
        .expect("equal-length scatter data");

    view.set_profile_scatter_mode(ScatterProfileMode::Line);
    line(&mut view, (0.5, 0.5), (3.5, 3.5));
    assert_eq!(view.profile_manager().rois().len(), 1);

    // silx `ProfileManager.clearProfile` removes it; ending the draw mode does
    // not (tools/roi.py:886-902).
    view.set_profile_mode(false);
    assert!(!view.profile_mode());
    assert_eq!(view.profile_manager().rois().len(), 1);
    view.clear_profile();
    assert!(view.profile_manager().rois().is_empty());
}

#[test]
fn scatter_tool_button_changes_drive_the_binned_statistic() {
    use rsplot::{BinnedStatisticFunction, ScatterToolChange, ScatterVisualization};
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);

    let mut view = ScatterView::new(&rs, 0);
    let x = [0.0, 1.0, 2.0, 3.0, 4.0];
    let y = [0.0, 1.0, 0.0, 1.0, 0.0];
    let v = [1.0, 2.0, 3.0, 4.0, 5.0];
    view.set_data(&x, &y, &v, Colormap::viridis(0.0, 5.0))
        .expect("equal-length scatter data");

    // silx: reduction first, then BINNED_STATISTIC; bins set the (n, n) shape.
    view.apply_tool_change(ScatterToolChange::Visualization(
        ScatterVisualization::BinnedStatistic,
        Some(BinnedStatisticFunction::Count),
    ));
    view.apply_tool_change(ScatterToolChange::Bins(10));
    assert_eq!(view.grid_resolution(), (10, 10));
    let img = view.grid_image().expect("binned image");
    assert_eq!(img.shape, (10, 10));
    assert_eq!(img.data.iter().sum::<f64>(), 2.0, "count, not mean");
}

/// The scatter points live once: the view and the profile manager read the same
/// arrays.
#[test]
fn the_manager_shares_the_view_s_scatter_arrays() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);

    let mut view = ScatterView::new(&rs, 0);
    let (x, y, values) = affine_scatter();
    view.set_data(&x, &y, &values, Colormap::viridis(0.0, 12.0))
        .expect("equal-length scatter data");
    let Some(ProfileItem::Scatter(item)) = view.profile_manager().item() else {
        panic!("the manager profiles the scatter");
    };
    let data = view.get_data().expect("data");
    assert_eq!(item.x.as_ptr(), data.x.as_ptr());
    assert_eq!(item.y.as_ptr(), data.y.as_ptr());
    assert_eq!(item.values.as_ptr(), data.values.as_ptr());
}

#[test]
fn profile_rois_take_the_scatter_colormap_cursor_colour() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);

    let mut view = ScatterView::new(&rs, 0);
    let (x, y, values) = affine_scatter();
    view.set_data(&x, &y, &values, Colormap::viridis(0.0, 12.0))
        .expect("equal-length scatter data");
    let id = line(&mut view, (0.5, 0.5), (3.5, 3.5));
    assert_eq!(
        view.profile_manager().color(id),
        Some(rsplot::ColormapName::Viridis.cursor_color())
    );

    // A colormap change recolours the existing ROI (silx `__itemChanged`).
    view.set_colormap(Colormap::new(rsplot::ColormapName::Magma, 0.0, 12.0));
    assert_eq!(
        view.profile_manager().color(id),
        Some(rsplot::ColormapName::Magma.cursor_color())
    );
}

/// silx's scatter profile action lists the scatter actions then the slice
/// actions, and its button shows the first one (the horizontal line).
#[test]
fn the_profile_menu_lists_every_scatter_mode_starting_with_the_horizontal_line() {
    assert_eq!(
        ScatterProfileMode::ALL,
        [
            ScatterProfileMode::Horizontal,
            ScatterProfileMode::Vertical,
            ScatterProfileMode::Line,
            ScatterProfileMode::Cross,
            ScatterProfileMode::HorizontalSlice,
            ScatterProfileMode::VerticalSlice,
            ScatterProfileMode::CrossSlice,
        ]
    );
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let view = ScatterView::new(&rs, 0);
    assert_eq!(view.profile_scatter_mode(), ScatterProfileMode::Horizontal);
}

/// Picking a mode of the menu arms the tool for that mode.
#[test]
fn picking_a_scatter_profile_mode_arms_the_tool_for_it() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut view = ScatterView::new(&rs, 0);
    assert!(!view.profile_mode());
    view.set_profile_scatter_mode(ScatterProfileMode::CrossSlice);
    assert!(view.profile_mode());
    assert_eq!(view.profile_scatter_mode(), ScatterProfileMode::CrossSlice);
}

/// Each mode of the menu creates its ROI (silx's `ScatterProfileToolBar`
/// actions): the lines where a drag ends, a cross on a click
/// (plot/tools/roi.py:481-487).
#[test]
fn the_pointer_creates_the_roi_of_the_selected_scatter_mode() {
    let near = |a: f64, b: f64| (a - b).abs() < 0.1;
    for mode in ScatterProfileMode::ALL {
        let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
        rsplot::install(&rs);
        let mut view = ScatterView::new(&rs, 0);
        let (x, y, values) = affine_scatter();
        view.set_data(&x, &y, &values, Colormap::viridis(0.0, 12.0))
            .expect("equal-length scatter data");
        view.set_profile_scatter_mode(mode);

        let app = Rc::new(RefCell::new(view));
        let app_ui = app.clone();
        let renderer = WgpuTestRenderer::from_render_state(rs.clone());
        let mut harness = Harness::builder()
            .with_size(egui::vec2(420.0, 360.0))
            .with_pixels_per_point(1.0)
            .renderer(renderer)
            .build_ui(move |ui| {
                app_ui.borrow_mut().show(ui);
            });
        harness.step();
        harness.step();

        let p0 = app.borrow().data_to_pixel(1.0, 1.0, YAxis::Left).unwrap();
        let p1 = app.borrow().data_to_pixel(3.0, 2.0, YAxis::Left).unwrap();
        harness.drag_at(p0);
        harness.step();
        for t in [0.2f32, 0.5, 0.8, 1.0] {
            harness.hover_at(p0 + (p1 - p0) * t);
            harness.step();
        }
        harness.drop_at(p1);
        harness.step();
        harness.step();
        if matches!(
            mode,
            ScatterProfileMode::Cross | ScatterProfileMode::CrossSlice
        ) {
            assert!(app.borrow().profile_manager().rois().is_empty(), "{mode:?}");
            harness.hover_at(p1);
            harness.step();
            harness.drag_at(p1);
            harness.step();
            harness.drop_at(p1);
            harness.step();
            harness.step();
        }

        let view = app.borrow();
        let manager = view.profile_manager();
        // The lines of a cross are sub-ROIs of the cross.
        let rois: Vec<_> = manager
            .rois()
            .into_iter()
            .filter(|&id| manager.focus_proxy(id).is_none())
            .collect();
        assert_eq!(rois.len(), 1, "{mode:?}");
        let (kind, geometry) = (
            manager.kind(rois[0]).unwrap(),
            manager.geometry(rois[0]).unwrap(),
        );
        use ProfileRoiKind as K;
        let ok = match (mode, kind, geometry) {
            (
                ScatterProfileMode::Horizontal,
                ManagedKind::Roi(K::ScatterHLine),
                ManagedGeometry::Position(y),
            )
            | (
                ScatterProfileMode::HorizontalSlice,
                ManagedKind::Roi(K::ScatterSliceH),
                ManagedGeometry::Position(y),
            ) => near(y, 2.0),
            (
                ScatterProfileMode::Vertical,
                ManagedKind::Roi(K::ScatterVLine),
                ManagedGeometry::Position(x),
            )
            | (
                ScatterProfileMode::VerticalSlice,
                ManagedKind::Roi(K::ScatterSliceV),
                ManagedGeometry::Position(x),
            ) => near(x, 3.0),
            (
                ScatterProfileMode::Line,
                ManagedKind::Roi(K::ScatterLine),
                ManagedGeometry::Segment { start, end },
            ) => {
                (start.0 - 1.0).abs() < 0.6
                    && (start.1 - 1.0).abs() < 0.6
                    && near(end.0, 3.0)
                    && near(end.1, 2.0)
            }
            (
                ScatterProfileMode::Cross,
                ManagedKind::ScatterCross,
                ManagedGeometry::Cross(x, y),
            )
            | (
                ScatterProfileMode::CrossSlice,
                ManagedKind::ScatterSliceCross,
                ManagedGeometry::Cross(x, y),
            ) => near(x, 3.0) && near(y, 2.0),
            _ => false,
        };
        assert!(ok, "{mode:?}: got {kind:?} {geometry:?}");
    }
}
