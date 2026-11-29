//! `StackView` Profile3D toolbar (silx `Profile3DToolBar` / `ProfileImageStack*ROI`).
//!
//! The profile extraction cores (`stack_aligned_profile` / `stack_line_profile`)
//! are unit-tested in `high_level`; these tests exercise the *wiring* that was
//! the remaining gap: arming the profile tool, a drag on the image, and the
//! resulting 1D-vs-2D profile window opening with the extracted profile, all
//! through the view's `ProfileManager` and `ProfileWindows`. Building
//! a `StackView` and caching its transform both need a real rendered frame, so
//! this runs through the egui_kittest + wgpu harness like `compare_separator`.

use std::cell::RefCell;
use std::rc::Rc;

use egui_kittest::Harness;
use egui_kittest::wgpu::{WgpuTestRenderer, create_render_state, default_wgpu_setup};
use rsplot::egui;
use rsplot::egui_wgpu::RendererOptions;
use rsplot::widget::profile_manager::ProfileData;
use rsplot::{Colormap, ProfileMethod, ProfileMode, StackProfileDimension, StackView, YAxis};

/// A `[2, 3, 4]` volume (2 frames, each 3 rows × 4 cols under the default
/// `Axis0` perspective) whose element `(i, j, k)` encodes its indices as
/// `100*i + 10*j + k`, so a stacked row/column profile is verifiable by hand.
fn sample_volume() -> (Vec<f32>, [usize; 3]) {
    let shape = [2usize, 3, 4];
    let [d0, d1, d2] = shape;
    let mut data = vec![0.0f32; d0 * d1 * d2];
    for i in 0..d0 {
        for j in 0..d1 {
            for k in 0..d2 {
                data[(i * d1 + j) * d2 + k] = (100 * i + 10 * j + k) as f32;
            }
        }
    }
    (data, shape)
}

/// Build a harness around a `StackView` holding [`sample_volume`], render two
/// frames so the transform is cached, and return the shared widget + harness.
fn harness() -> (Rc<RefCell<StackView>>, Harness<'static>) {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);

    let mut view = StackView::new(&rs, 0);
    let (data, shape) = sample_volume();
    view.set_volume(data, shape, Colormap::viridis(0.0, 200.0))
        .expect("volume matches shape");

    let app = Rc::new(RefCell::new(view));
    let app_ui = app.clone();
    let renderer = WgpuTestRenderer::from_render_state(rs.clone());
    let mut harness = Harness::builder()
        .with_size(egui::vec2(400.0, 400.0))
        .with_pixels_per_point(1.0)
        .renderer(renderer)
        .build_ui(move |ui| {
            app_ui.borrow_mut().show(ui);
        });
    harness.step();
    harness.step();
    (app, harness)
}

/// Drag from `p0` to `p1` with an incremental ramp so egui reports a genuine
/// drag (a single jump makes `drag_started` fire already at the end point).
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

/// Drag a horizontal profile over data row `y` and return the ROI it made.
fn drag_horizontal(
    app: &Rc<RefCell<StackView>>,
    harness: &mut Harness<'static>,
    y: f64,
) -> rsplot::widget::profile_manager::ProfileRoiId {
    let p0 = app
        .borrow()
        .data_to_pixel(0.5, y, YAxis::Left)
        .expect("transform cached after a frame");
    let p1 = app
        .borrow()
        .data_to_pixel(3.5, y, YAxis::Left)
        .expect("transform cached after a frame");
    drag(harness, p0, p1);
    let rois = app.borrow().profile_manager().rois();
    assert_eq!(rois.len(), 1, "one drag makes one ROI");
    rois[0]
}

#[test]
fn dragging_a_horizontal_line_opens_the_2d_stacked_profile_window() {
    let (app, mut harness) = harness();
    app.borrow_mut().set_profile_mode(ProfileMode::Horizontal);
    app.borrow_mut()
        .set_profile_dimension(StackProfileDimension::TwoD);
    assert!(app.borrow().profile_windows().rois().is_empty());

    let id = drag_horizontal(&app, &mut harness, 1.5);
    assert_eq!(app.borrow().profile_windows().rois(), vec![id]);

    // The row-1 profile stacked over both frames: frame i, col k -> 100*i + 10 + k.
    let view = app.borrow();
    let Some(ProfileData::Image(p)) = view.profile_manager().profile(id) else {
        panic!("a 2D stack profile is an image");
    };
    assert_eq!(p.shape, (2, 4));
    assert_eq!(
        p.profile,
        vec![10.0, 11.0, 12.0, 13.0, 110.0, 111.0, 112.0, 113.0]
    );
}

#[test]
fn dragging_in_1d_mode_opens_the_curve_profile_window() {
    let (app, mut harness) = harness();
    // The default profile type is 1D (silx profileType default).
    assert_eq!(
        app.borrow().profile_dimension(),
        StackProfileDimension::OneD
    );
    app.borrow_mut().set_profile_mode(ProfileMode::Horizontal);
    let id = drag_horizontal(&app, &mut harness, 1.5);

    assert_eq!(app.borrow().profile_windows().rois(), vec![id]);
    let view = app.borrow();
    let Some(ProfileData::Curve(c)) = view.profile_manager().profile(id) else {
        panic!("a 1D stack profile is a curve");
    };
    assert_eq!(c.profile, vec![10.0, 11.0, 12.0, 13.0]);
}

#[test]
fn switching_dimension_turns_the_window_into_the_other_kind() {
    let (app, mut harness) = harness();
    app.borrow_mut().set_profile_mode(ProfileMode::Horizontal);
    app.borrow_mut()
        .set_profile_dimension(StackProfileDimension::TwoD);
    let id = drag_horizontal(&app, &mut harness, 1.5);
    assert!(matches!(
        app.borrow().profile_manager().profile(id),
        Some(ProfileData::Image(_))
    ));

    app.borrow_mut()
        .set_profile_dimension(StackProfileDimension::OneD);
    harness.step();
    harness.step();
    let view = app.borrow();
    assert!(matches!(
        view.profile_manager().profile(id),
        Some(ProfileData::Curve(_))
    ));
    assert_eq!(view.profile_windows().rois(), vec![id]);
}

/// The 2D stacked profile honors the shared line width / reduction method
/// (silx Profile3DToolBar's single setting).
#[test]
fn two_d_profile_honors_the_shared_width_and_method() {
    let (app, mut harness) = harness();
    app.borrow_mut().set_profile_mode(ProfileMode::Horizontal);
    app.borrow_mut()
        .set_profile_dimension(StackProfileDimension::TwoD);
    let id = drag_horizontal(&app, &mut harness, 1.5);

    app.borrow_mut().edit_profile_params(|p| {
        p.line_width = 3;
        p.method = ProfileMethod::Sum;
    });
    harness.step();

    let expected = app
        .borrow()
        .stack_aligned_profile(1.0, 3, true, ProfileMethod::Sum)
        .expect("horizontal stack profile");
    let view = app.borrow();
    let Some(ProfileData::Image(p)) = view.profile_manager().profile(id) else {
        panic!("a 2D stack profile is an image");
    };
    assert_eq!(p.profile, expected.values);
    assert_eq!(view.profile_manager().params(id).unwrap().line_width, 3);
}

/// Scrubbing to another frame re-derives the current-frame (1D) profile: the
/// profile tracks the image data, not just the last drag.
#[test]
fn scrubbing_frames_recomputes_the_current_frame_profile() {
    let (app, mut harness) = harness();
    app.borrow_mut().set_profile_mode(ProfileMode::Horizontal);
    let id = drag_horizontal(&app, &mut harness, 1.0);
    let before = match app.borrow().profile_manager().profile(id) {
        Some(ProfileData::Curve(c)) => c.profile.clone(),
        _ => panic!("a 1D stack profile is a curve"),
    };

    app.borrow_mut().set_frame(1);
    harness.step();
    harness.step();
    let view = app.borrow();
    let Some(ProfileData::Curve(after)) = view.profile_manager().profile(id) else {
        panic!("still a curve");
    };
    // Frame index only adds 100 per element.
    let expected: Vec<f64> = before.iter().map(|v| v + 100.0).collect();
    assert_eq!(after.profile, expected);
}

/// silx `StackView.__init__` clears the profile when the plane changes
/// (plot/StackView.py:297-300).
#[test]
fn changing_the_perspective_clears_the_profile() {
    let (app, mut harness) = harness();
    app.borrow_mut().set_profile_mode(ProfileMode::Horizontal);
    drag_horizontal(&app, &mut harness, 1.5);

    app.borrow_mut()
        .set_perspective(rsplot::StackPerspective::Axis1);
    harness.step();
    harness.step();
    let view = app.borrow();
    assert!(view.profile_manager().rois().is_empty());
    assert!(view.profile_windows().rois().is_empty());
    drop(view);

    // silx `clearProfile` also ends a draw mode that has drawn nothing yet
    // (plot/tools/profile/manager.py:799-801).
    app.borrow_mut().set_profile_mode(ProfileMode::Horizontal);
    app.borrow_mut()
        .set_perspective(rsplot::StackPerspective::Axis0);
    assert_eq!(app.borrow().profile_mode(), ProfileMode::None);
    app.borrow_mut()
        .set_perspective(rsplot::StackPerspective::Axis1);
    harness.step();
    app.borrow_mut().set_profile_mode(ProfileMode::Horizontal);

    drag_horizontal(&app, &mut harness, 0.5);
    let (data, shape) = sample_volume();
    app.borrow_mut()
        .set_volume_with(
            data,
            shape,
            Colormap::viridis(0.0, 200.0),
            Some(rsplot::StackPerspective::Axis2),
            true,
            None,
        )
        .expect("volume matches shape");
    assert!(app.borrow().profile_manager().rois().is_empty());
}

#[test]
fn two_d_profile_requires_a_volume_or_frames() {
    // Flat frames (`set_stack`) stack along dimension 0, so the 2D profile has
    // the same source as for a volume.
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut view = StackView::new(&rs, 0);
    let frames = vec![vec![1.0f32; 4 * 3], vec![2.0f32; 4 * 3]];
    view.set_stack(4, 3, frames, Colormap::viridis(0.0, 2.0))
        .expect("uniform frames");
    view.set_profile_mode(ProfileMode::Horizontal);
    view.set_profile_dimension(StackProfileDimension::TwoD);
    let id = view.profile_manager_mut().add_roi(
        rsplot::widget::profile_manager::ManagedKind::Roi(
            rsplot::widget::profile_manager::ProfileRoiKind::StackHLine,
        ),
        rsplot::widget::profile_manager::ManagedGeometry::Position(1.5),
    );
    view.profile_manager_mut()
        .set_profile_type(id, StackProfileDimension::TwoD);
    let Some(ProfileData::Image(p)) = view.profile_manager().profile(id) else {
        panic!("frames give a 2D profile");
    };
    assert_eq!(p.shape, (2, 4));
    assert_eq!(p.profile, vec![1.0, 1.0, 1.0, 1.0, 2.0, 2.0, 2.0, 2.0]);
}
