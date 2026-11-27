//! The StackView frame number is an editable spin box (silx `HorizontalSliderWithBrowser`).

use std::cell::RefCell;
use std::rc::Rc;

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use egui_kittest::wgpu::{create_render_state, default_wgpu_setup};
use rsplot::egui;
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{Colormap, StackView};

#[test]
fn dragging_the_frame_number_browses_the_stack() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut v = StackView::new(&rs, 0);
    v.set_volume(vec![0.0; 40], [10, 2, 2], Colormap::viridis(0.0, 1.0))
        .unwrap();
    let app = Rc::new(RefCell::new(v));
    let app_ui = app.clone();
    let mut harness = Harness::builder()
        .with_size(egui::vec2(900.0, 120.0))
        .with_pixels_per_point(1.0)
        .build_ui(move |ui| {
            app_ui.borrow_mut().show_frame_controls(ui);
        });
    harness.step();
    harness.step();

    let rect = harness
        .get_all_by_role(egui::accesskit::Role::SpinButton)
        .find(|n| n.value().as_deref() == Some("1 / 10"))
        .expect("frame spin box showing `1 / 10`")
        .rect();
    let start = rect.center();
    let end = start + egui::vec2(60.0, 0.0);
    harness.drag_at(start);
    harness.step();
    for t in [0.0f32, 0.25, 0.5, 0.75, 1.0] {
        harness.hover_at(start + (end - start) * t);
        harness.step();
    }
    harness.drop_at(end);
    harness.step();
    assert!(app.borrow().frame() > 0, "frame {}", app.borrow().frame());
}

#[test]
fn hiding_the_options_hides_the_frame_controls() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut v = StackView::new(&rs, 0);
    v.set_volume(vec![0.0; 40], [10, 2, 2], Colormap::viridis(0.0, 1.0))
        .unwrap();
    assert!(v.is_option_visible());
    let app = Rc::new(RefCell::new(v));
    let app_ui = app.clone();
    let mut harness = Harness::builder()
        .with_size(egui::vec2(900.0, 120.0))
        .with_pixels_per_point(1.0)
        .build_ui(move |ui| {
            app_ui.borrow_mut().show_frame_controls(ui);
        });
    harness.step();
    let spin_values = |h: &Harness<'_>| {
        h.query_all_by_role(egui::accesskit::Role::SpinButton)
            .map(|n| n.value())
            .collect::<Vec<_>>()
    };
    // The frame slider and the frame number drag value both carry the role.
    let before = spin_values(&harness);
    assert_eq!(before.len(), 2, "{before:?}");
    assert!(before.contains(&Some("1 / 10".to_owned())), "{before:?}");
    app.borrow_mut().set_option_visible(false);
    harness.step();
    harness.step();
    let after = spin_values(&harness);
    assert!(after.is_empty(), "{after:?}");
}
