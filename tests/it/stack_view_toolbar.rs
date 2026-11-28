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
