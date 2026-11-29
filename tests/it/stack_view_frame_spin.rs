//! The StackView frame number is an editable line edit (silx `FrameBrowser`).

use std::cell::RefCell;
use std::rc::Rc;

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use egui_kittest::wgpu::{create_render_state, default_wgpu_setup};
use rsplot::egui;
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{Colormap, StackView};

/// silx `FrameBrowser._textChangedSlot` goes to the frame typed into the
/// index edit once Enter finishes it.
#[test]
fn typing_the_frame_number_browses_the_stack() {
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

    harness
        .get_by_role(egui::accesskit::Role::TextInput)
        .click();
    harness.step();
    harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
    harness.step();
    harness
        .get_by_role(egui::accesskit::Role::TextInput)
        .type_text("7");
    harness.step();
    assert_eq!(app.borrow().frame(), 0, "typing alone browses nothing");
    harness.key_press(egui::Key::Enter);
    harness.step();
    harness.step();
    assert_eq!(app.borrow().frame(), 7);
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
    let index_values = |h: &Harness<'_>| {
        h.query_all_by_role(egui::accesskit::Role::TextInput)
            .map(|n| n.value())
            .collect::<Vec<_>>()
    };
    // The 0-based index edit of silx `FrameBrowser` carries the role.
    let before = index_values(&harness);
    assert_eq!(before, [Some("0".to_owned())]);
    app.borrow_mut().set_option_visible(false);
    harness.step();
    harness.step();
    let after = index_values(&harness);
    assert!(after.is_empty(), "{after:?}");
}
