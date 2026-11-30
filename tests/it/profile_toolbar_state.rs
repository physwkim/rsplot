//! silx `ProfileToolBar`: the profile modes need an active image, and
//! `ProfileRoiEditorAction` shows its "W:" width and method button only while a
//! profile ROI exists.

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use egui_kittest::wgpu::{WgpuTestRenderer, create_render_state, default_wgpu_setup};
use rsplot::egui;
use rsplot::egui_wgpu::RendererOptions;
use rsplot::widget::profile_manager::{ManagedGeometry, ManagedKind, ProfileRoiKind};
use rsplot::{Plot2D, ProfileMode};
use std::cell::RefCell;
use std::rc::Rc;

fn harness() -> (Rc<RefCell<Plot2D>>, Harness<'static>) {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let p = Rc::new(RefCell::new(Plot2D::new(&rs, 0)));
    let renderer = WgpuTestRenderer::from_render_state(rs);
    let pc = p.clone();
    let h = Harness::builder()
        .with_size(egui::vec2(700.0, 520.0))
        .with_pixels_per_point(1.0)
        .renderer(renderer)
        .build_ui(move |ui| {
            pc.borrow_mut().show_with_toolbar(ui);
        });
    (p, h)
}

fn disabled(h: &Harness<'_>, label: &str) -> bool {
    format!("{:?}", h.get_by_label(label)).contains("disabled: true")
}

#[test]
fn the_profile_editor_shows_only_while_a_profile_roi_exists() {
    let (p, mut h) = harness();
    p.borrow_mut()
        .try_add_default_image(4, 4, &[0.0; 16])
        .unwrap();
    h.run();
    assert!(
        h.query_by_role_and_label(egui::accesskit::Role::Label, "W:")
            .is_none(),
        "no ROI yet"
    );
    assert!(h.query_by_label("Compute profile mean").is_none());
    p.borrow_mut().set_profile_mode(ProfileMode::Line);
    h.run();
    assert!(
        h.query_by_role_and_label(egui::accesskit::Role::Label, "W:")
            .is_none(),
        "a mode alone is no ROI"
    );
    p.borrow_mut().profile_manager_mut().add_interactive_roi(
        ManagedKind::Roi(ProfileRoiKind::ImageLine),
        ManagedGeometry::Segment {
            start: (0.0, 0.0),
            end: (3.0, 3.0),
        },
    );
    h.run();
    assert!(
        h.query_by_role_and_label(egui::accesskit::Role::Label, "W:")
            .is_some()
    );
    assert!(h.query_by_label("Compute profile mean").is_some());
}

#[test]
fn the_profile_modes_need_an_active_image() {
    let (p, mut h) = harness();
    h.run();
    assert!(disabled(&h, "Profile tool"));
    assert!(disabled(&h, "Profile modes"));
    p.borrow_mut()
        .try_add_default_image(4, 4, &[0.0; 16])
        .unwrap();
    h.run();
    assert!(!disabled(&h, "Profile tool"));
    assert!(!disabled(&h, "Profile modes"));
}
