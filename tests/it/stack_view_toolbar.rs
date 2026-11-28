//! `StackView::show_toolbar` is the silx StackView toolbar: the Plot2D toolbar
//! with the aggregation action and `Profile3DToolBar` in place of the image
//! profile tools.

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use egui_kittest::wgpu::{WgpuTestRenderer, create_render_state, default_wgpu_setup};
use rsplot::egui;
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{AggregationMode, Colormap, StackProfileDimension, StackView};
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

#[test]
fn the_toolbar_carries_the_stack_profile_tools_instead_of_the_image_ones() {
    let (h, _) = harness();
    assert!(h.query_by_label("Profile tool").is_none());
    assert!(h.query_by_label("Profile of the current frame").is_some());
    assert!(
        h.query_by_label("Profile stacked over all frames")
            .is_some()
    );
}

#[test]
fn the_toolbar_sets_the_profile_dimension() {
    let (mut h, app) = harness();
    h.get_by_label("Profile stacked over all frames").click();
    h.run();
    assert_eq!(
        app.borrow().profile_dimension(),
        StackProfileDimension::TwoD
    );
}

#[test]
fn the_toolbar_sets_the_aggregation_mode() {
    let (mut h, app) = harness();
    h.get_by_label("Pixel aggregation filter").click();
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
    let aggregation = h.get_by_label("Pixel aggregation filter").rect().min.x;
    let mask = h.get_by_label("Display/hide mask tools").rect().min.x;
    let copy = h
        .get_by_label("Copy a snapshot of the plot into the clipboard")
        .rect()
        .min
        .x;
    let profile = h
        .get_by_label("Horizontal line profile over the stack")
        .rect()
        .min
        .x;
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
    let aggregation = h.get_by_label("Pixel aggregation filter").rect().min.x;
    assert!(mask < histogram && histogram < aggregation);
}
