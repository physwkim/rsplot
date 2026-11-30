//! `StackView::show_toolbar` is the silx StackView toolbar: the Plot2D toolbar
//! with the aggregation action and `Profile3DToolBar` in place of the image
//! profile tools.

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use egui_kittest::wgpu::{WgpuTestRenderer, create_render_state, default_wgpu_setup};
use rsplot::egui;
use rsplot::egui_wgpu::RendererOptions;
use rsplot::widget::profile_manager::{ManagedGeometry, ManagedKind, ProfileRoiKind};
use rsplot::{AggregationMode, Colormap, ProfileMode, StackProfileDimension, StackView};
use std::cell::RefCell;
use std::rc::Rc;

fn harness() -> (Harness<'static>, Rc<RefCell<StackView>>) {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut v = StackView::new(&rs, 0);
    v.set_volume(vec![0.0; 40], [10, 2, 2], Colormap::viridis(0.0, 1.0))
        .unwrap();
    let app = Rc::new(RefCell::new(v));
    let app_ui = app.clone();
    let mut h = Harness::builder()
        .with_size(egui::vec2(1600.0, 100.0))
        .renderer(WgpuTestRenderer::from_render_state(rs))
        .build_ui(move |ui| {
            app_ui.borrow_mut().show_toolbar(ui);
        });
    h.run();
    (h, app)
}

/// silx `Profile3DToolBar`: one multi-mode profile button with its menu, the
/// editor and the clear action, not a button per mode.
#[test]
fn the_toolbar_carries_one_multi_mode_profile_button_and_clear() {
    let (h, _) = harness();
    assert!(h.query_by_label("Profile tool").is_some());
    assert!(h.query_by_label("Profile modes").is_some());
    assert!(h.query_by_label("Clear the profiles").is_some());
    assert!(
        h.query_by_label("Horizontal line profile over the stack")
            .is_none()
    );
    assert!(h.query_by_label("Profile of the current frame").is_none());
}

#[test]
fn the_profile_button_arms_the_chosen_mode_and_clear_disarms_it() {
    let (mut h, app) = harness();
    h.get_by_label("Profile tool").click();
    h.run();
    assert_eq!(app.borrow().profile_mode(), ProfileMode::Horizontal);
    h.get_by_label("Clear the profiles").click();
    h.run();
    assert_eq!(app.borrow().profile_mode(), ProfileMode::None);
}

#[test]
fn the_profile_menu_offers_the_stack_modes_without_the_directed_line() {
    let (mut h, app) = harness();
    h.get_by_label("Profile modes").click();
    h.run();
    assert!(h.query_by_label("Define a cross profile").is_some());
    assert!(h.query_by_label("Define a directed line profile").is_none());
    h.get_by_label("Define a cross profile").click();
    h.run();
    assert_eq!(app.borrow().profile_mode(), ProfileMode::Cross);
}

/// The 1D/2D choice is part of the profile editor (silx
/// `_DefaultImageStackProfileRoiEditor`), shown once a profile ROI exists.
#[test]
fn the_editor_sets_the_profile_dimension() {
    let (mut h, app) = harness();
    assert!(
        h.query_by_label("1D profile is computed on visible image")
            .is_none()
    );
    app.borrow_mut().set_profile_mode(ProfileMode::Horizontal);
    {
        let mut app = app.borrow_mut();
        let manager = app.profile_manager_mut();
        let id = manager.add_interactive_roi(
            ManagedKind::Roi(ProfileRoiKind::StackHLine),
            ManagedGeometry::Position(0.5),
        );
        manager.set_line_width(id, 1500);
    }
    h.run();
    h.get_by_label("1D profile is computed on visible image")
        .click();
    h.run();
    h.get_by_label("2D profile on image stack").click();
    h.run();
    assert_eq!(
        app.borrow().profile_dimension(),
        StackProfileDimension::TwoD
    );
    // silx `setRoiData` writes the width the spin box shows with it.
    let mut app = app.borrow_mut();
    let manager = app.profile_manager_mut();
    let id = manager.current_roi().expect("a current ROI");
    assert_eq!(manager.params(id).expect("its parameters").line_width, 1000);
}

#[test]
fn the_toolbar_sets_the_aggregation_mode() {
    let (mut h, app) = harness();
    h.get_by_label("Enable/disable filter on the image").click();
    h.run();
    h.get_by_label("Max filter").click();
    h.run();
    assert_eq!(app.borrow().aggregation(), AggregationMode::Max);
}

/// silx `StackView` is a `PlotWindow`, not a `Plot2D`: its toolbar has no
/// show-axis action, and the colorbar and mask buttons follow the image tools.
#[test]
fn the_toolbar_has_no_show_axis_button() {
    let (h, _) = harness();
    assert!(
        h.query_by_label("Show plot axis when checked, otherwise hide them")
            .is_none()
    );
    let colorbar = h.get_by_label("Show/Hide the colorbar").rect().min.x;
    let mask = h.get_by_label("Display/hide mask tools").rect().min.x;
    let y_origin = h
        .get_by_label("Y-axis origin is at the bottom")
        .rect()
        .min
        .x;
    assert!(y_origin < colorbar && colorbar < mask);
}

/// silx `StackView.__init__` appends the aggregation action to the plot
/// toolbar, so it sits before the output toolbar (copy, save, print).
#[test]
fn the_aggregation_button_ends_the_plot_toolbar_before_the_output_buttons() {
    let (h, _) = harness();
    let aggregation = h
        .get_by_label("Enable/disable filter on the image")
        .rect()
        .min
        .x;
    let mask = h.get_by_label("Display/hide mask tools").rect().min.x;
    let copy = h
        .get_by_label("Copy a snapshot of the plot into the clipboard")
        .rect()
        .min
        .x;
    let profile = h.get_by_label("Profile tool").rect().min.x;
    assert!(mask < aggregation && aggregation < copy && copy < profile);
}

/// silx `StackView.__init__` shows `getIntensityHistogramAction()`, which sits
/// after the mask button in the plot toolbar.
#[test]
fn the_toolbar_shows_the_intensity_histogram_button_after_the_mask() {
    let (h, _) = harness();
    let mask = h.get_by_label("Display/hide mask tools").rect().min.x;
    let histogram = h
        .get_by_label("Compute image intensity distribution")
        .rect()
        .min
        .x;
    let aggregation = h
        .get_by_label("Enable/disable filter on the image")
        .rect()
        .min
        .x;
    assert!(mask < histogram && histogram < aggregation);
}
