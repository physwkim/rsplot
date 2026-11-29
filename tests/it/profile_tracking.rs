//! silx `ProfileManager`: ROIs take the cursor colour of the profiled item's
//! colormap and follow its `ItemChanged::Colormap`; active-item tracking can
//! be switched off.

use std::cell::RefCell;
use std::rc::Rc;

use egui_kittest::Harness;
use egui_kittest::wgpu::{WgpuTestRenderer, create_render_state, default_wgpu_setup};
use rsplot::egui;
use rsplot::egui_wgpu::RendererOptions;
use rsplot::widget::profile_manager::{ManagedGeometry, ManagedKind, ProfileData, ProfileRoiKind};
use rsplot::{Colormap, ColormapName, ImageSpec, Plot2D, ProfileMode};

fn harness() -> (Rc<RefCell<Plot2D>>, Harness<'static>) {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut plot = Plot2D::new(&rs, 0);
    let data: Vec<f32> = (0..48).map(|i| i as f32).collect();
    let spec = ImageSpec::scalar(8, 6, &data, Colormap::viridis(0.0, 47.0));
    plot.add_image_spec(spec);
    plot.set_profile_mode(ProfileMode::Horizontal);
    let app = Rc::new(RefCell::new(plot));
    let ui_app = app.clone();
    let mut h = Harness::builder()
        .with_size(egui::vec2(500.0, 400.0))
        .with_pixels_per_point(1.0)
        .renderer(WgpuTestRenderer::from_render_state(rs))
        .build_ui(move |ui| {
            ui_app.borrow_mut().show(ui);
        });
    h.step();
    h.step();
    (app, h)
}

fn set_image(app: &Rc<RefCell<Plot2D>>, data: &[f32], colormap: Colormap) {
    let handle = app.borrow().active_image_handle().expect("an image");
    let spec = ImageSpec::scalar(8, 6, data, colormap);
    assert!(app.borrow_mut().update_image_spec(handle, spec));
}

fn add_row_roi(app: &Rc<RefCell<Plot2D>>) -> rsplot::widget::profile_manager::ProfileRoiId {
    app.borrow_mut().profile_manager_mut().add_roi(
        ManagedKind::Roi(ProfileRoiKind::ImageHLine),
        ManagedGeometry::Position(2.5),
    )
}

#[test]
fn a_colormap_change_recolors_the_profile_roi() {
    let (app, mut h) = harness();
    let id = add_row_roi(&app);
    h.step();
    h.step();
    let colour = |app: &Rc<RefCell<Plot2D>>| app.borrow().profile_manager().color(id);
    assert_eq!(colour(&app), Some(ColormapName::Viridis.cursor_color()));
    let data: Vec<f32> = (0..48).map(|i| i as f32).collect();
    set_image(&app, &data, Colormap::new(ColormapName::Magma, 0.0, 47.0));
    h.step();
    h.step();
    assert_eq!(colour(&app), Some(ColormapName::Magma.cursor_color()));
}

#[test]
fn without_active_item_tracking_the_profile_keeps_its_item() {
    let (app, mut h) = harness();
    let id = add_row_roi(&app);
    h.step();
    let row = |app: &Rc<RefCell<Plot2D>>| match app.borrow().profile_manager().profile(id) {
        Some(ProfileData::Curve(c)) => c.profile[0],
        other => panic!("a curve, got {other:?}"),
    };
    assert!(app.borrow().profile_manager().is_active_item_tracking());
    app.borrow_mut()
        .profile_manager_mut()
        .set_active_item_tracking(false);
    let data: Vec<f32> = (0..48).map(|i| 100.0 + i as f32).collect();
    set_image(&app, &data, Colormap::viridis(0.0, 147.0));
    h.step();
    h.step();
    assert_eq!(row(&app), 16.0);
    app.borrow_mut()
        .profile_manager_mut()
        .set_active_item_tracking(true);
    set_image(&app, &data, Colormap::viridis(0.0, 147.0));
    h.step();
    h.step();
    assert_eq!(row(&app), 116.0);
}

/// silx `ProfileManager.getDefaultColor`: pink without a named colormap, the
/// colormap's cursor colour with one, silx's red when the cursor colour is
/// switched off.
#[test]
fn default_color_follows_the_colormap_cursor_color() {
    use rsplot::widget::profile_manager::ProfileManager;
    let mut m = ProfileManager::new();
    assert_eq!(m.default_color(), [255, 192, 203, 255]);
    m.set_colormap(Some(&Colormap::new(ColormapName::Viridis, 0.0, 1.0)));
    assert_eq!(m.default_color(), ColormapName::Viridis.cursor_color());
    m.set_default_color_from_cursor_color(false);
    assert_eq!(m.default_color(), [255, 0, 0, 255]);
}

/// silx `__runnerFinished` (plot/tools/profile/manager.py:858-862): a ROI that
/// computes nothing keeps its last profile.
#[test]
fn a_failed_computation_keeps_the_last_profile() {
    let (app, mut h) = harness();
    let line = |end| ManagedGeometry::Segment {
        start: (1.5, 1.5),
        end,
    };
    let id = app.borrow_mut().profile_manager_mut().add_roi(
        ManagedKind::Roi(ProfileRoiKind::ImageDirectedLine),
        line((5.5, 1.5)),
    );
    h.step();
    let drawn = app.borrow().profile_manager().profile(id).cloned();
    assert!(drawn.is_some());
    app.borrow_mut()
        .profile_manager_mut()
        .set_geometry(id, line((1.5, 1.5)));
    h.step();
    h.step();
    assert_eq!(app.borrow().profile_manager().profile(id).cloned(), drawn);
}

/// silx `createProfile` titles the band by `min(area)` and `max(area) - 1`
/// (plot/tools/profile/core.py:380-402).
#[test]
fn a_negative_scale_titles_the_row_by_its_lower_edge() {
    let (app, mut h) = harness();
    let handle = app.borrow().active_image_handle().expect("an image");
    let data: Vec<f32> = (0..48).map(|i| i as f32).collect();
    let mut spec = ImageSpec::scalar(8, 6, &data, Colormap::viridis(0.0, 47.0));
    spec.origin = (0.0, 10.0);
    spec.scale = (1.0, -1.0);
    assert!(app.borrow_mut().update_image_spec(handle, spec));
    h.step();
    let id = app.borrow_mut().profile_manager_mut().add_roi(
        ManagedKind::Roi(ProfileRoiKind::ImageHLine),
        ManagedGeometry::Position(7.5),
    );
    h.step();
    match app.borrow().profile_manager().profile(id) {
        Some(ProfileData::Curve(c)) => assert_eq!(c.title, "Rows = 7; width = 1"),
        other => panic!("a curve, got {other:?}"),
    }
}

/// silx `_alignedPartialProfile` (plot/tools/profile/core.py:316-325) takes
/// `numpy.mean` of no rows: a line beside the image reads NaN, not zero.
#[test]
fn an_aligned_line_beside_the_image_profiles_to_nan() {
    let (app, mut h) = harness();
    let id = app.borrow_mut().profile_manager_mut().add_roi(
        ManagedKind::Roi(ProfileRoiKind::ImageLine),
        ManagedGeometry::Segment {
            start: (1.0, 10.5),
            end: (5.0, 10.5),
        },
    );
    h.step();
    match app.borrow().profile_manager().profile(id) {
        Some(ProfileData::Curve(c)) => {
            assert!(!c.profile.is_empty());
            assert!(c.profile.iter().all(|v| v.is_nan()), "{:?}", c.profile);
        }
        other => panic!("a curve, got {other:?}"),
    }
}
