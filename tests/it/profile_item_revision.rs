//! The profile manager follows the active image by a data revision, not by
//! copying and comparing the pixels every frame.

use std::cell::RefCell;
use std::rc::Rc;

use egui_kittest::Harness;
use egui_kittest::wgpu::{WgpuTestRenderer, create_render_state, default_wgpu_setup};
use rsplot::egui;
use rsplot::egui_wgpu::RendererOptions;
use rsplot::widget::profile_manager::{ManagedGeometry, ManagedKind, ProfileData, ProfileRoiKind};
use rsplot::{Colormap, ImageSpec, Plot2D, ProfileMode};

fn harness() -> (Rc<RefCell<Plot2D>>, Harness<'static>) {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut plot = Plot2D::new(&rs, 0);
    let data: Vec<f32> = (0..48).map(|i| i as f32).collect();
    plot.add_default_image(8, 6, &data);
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

fn replace(app: &Rc<RefCell<Plot2D>>, data: &[f32]) {
    let handle = app.borrow().active_image_handle().expect("an image");
    let spec = ImageSpec::scalar(8, 6, data, Colormap::viridis(0.0, 147.0));
    assert!(app.borrow_mut().update_image_spec(handle, spec));
}

#[test]
fn the_data_revision_changes_only_when_the_image_is_replaced() {
    let (app, mut h) = harness();
    let handle = app.borrow().active_image_handle().expect("an image");
    let first = app.borrow().item_data_revision(handle).expect("revision");
    h.step();
    h.step();
    assert_eq!(app.borrow().item_data_revision(handle), Some(first));
    let data: Vec<f32> = (0..48).map(|i| 100.0 + i as f32).collect();
    replace(&app, &data);
    assert_ne!(app.borrow().item_data_revision(handle), Some(first));
}

#[test]
fn the_profile_follows_a_replaced_image() {
    let (app, mut h) = harness();
    let id = app.borrow_mut().profile_manager_mut().add_roi(
        ManagedKind::Roi(ProfileRoiKind::ImageHLine),
        ManagedGeometry::Position(2.5),
    );
    h.step();
    let row = |app: &Rc<RefCell<Plot2D>>| match app.borrow().profile_manager().profile(id) {
        Some(ProfileData::Curve(c)) => c.profile.clone(),
        other => panic!("a curve, got {other:?}"),
    };
    assert_eq!(row(&app)[0], 16.0);
    let data: Vec<f32> = (0..48).map(|i| 100.0 + i as f32).collect();
    replace(&app, &data);
    h.step();
    h.step();
    assert_eq!(row(&app)[0], 116.0);
}
