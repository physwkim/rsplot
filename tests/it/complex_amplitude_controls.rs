//! `ComplexImageView` amplitude range dialog (silx
//! `ComplexImageView._AmplitudeRangeDialog`, ComplexImageView.py:50-155),
//! verified through the egui_kittest + wgpu harness.
//!
//! The composite math (`complex_to_rgba_log`) and the
//! `set/get_amplitude_range_info` accessors are unit-tested in
//! `complex_image_view.rs`; this exercises the live UI: the rendered
//! autoscale checkbox and the delta drag-value, when actuated, route through
//! `set_amplitude_range_info` and the displayed range updates. The view holds a
//! `Plot2D`, and changing the range marks the image dirty so the next `show`
//! rebuilds it on the GPU, so a wgpu render state is required.

use std::cell::RefCell;
use std::rc::Rc;

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use egui_kittest::wgpu::{WgpuTestRenderer, create_render_state, default_wgpu_setup};
use rsplot::egui;
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{ComplexImageView, ComplexMode};

/// A `ComplexImageView` over a 2×2 complex field whose maximum modulus is
/// exactly 5.0 (the `(3, 4)` point), in the log-amplitude/phase mode, rendered
/// through the harness so the controls and the image both draw. `build` runs
/// once before the first frame. Returns the shared view, the captured controls
/// rect is not needed (widgets are queried by accesskit).
fn view_harness() -> (Rc<RefCell<ComplexImageView>>, Harness<'static>) {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut view = ComplexImageView::new(&rs, 0);
    // max |z| = |(3,4)| = 5.0; the rest are smaller.
    let data = [(3.0f32, 4.0f32), (1.0, 0.0), (0.0, 1.0), (2.0, 0.0)];
    view.set_data(2, 2, &data).expect("2x2 data");
    view.set_mode(ComplexMode::Log10AmplitudePhase);
    view.open_amplitude_range_dialog();

    let view = Rc::new(RefCell::new(view));
    let view_ui = view.clone();
    let renderer = WgpuTestRenderer::from_render_state(rs.clone());
    let harness = Harness::builder()
        .with_size(egui::vec2(700.0, 300.0))
        .with_pixels_per_point(1.0)
        .renderer(renderer)
        .build_ui(move |ui| {
            view_ui.borrow_mut().show_amplitude_range_dialog(ui.ctx());
            view_ui.borrow_mut().show(ui);
        });
    (view, harness)
}

#[test]
fn autoscale_checkbox_toggles_the_displayed_max() {
    let (view, mut harness) = view_harness();
    harness.step();
    harness.step();
    // Default: autoscale on (max = None), 2 log10 decades.
    assert_eq!(view.borrow().amplitude_range_info(), (None, 2.0));
    harness.get_by_label("Data Amplitude Range: [1, 5]");

    // Unchecking autoscale applies the max the disabled field showed: the data
    // max, exactly 5.0 here (silx `_autoscaleCheckBoxToggled`).
    harness.get_by_label("autoscale").click();
    harness.step();
    harness.step();
    assert_eq!(view.borrow().amplitude_range_info(), (Some(5.0), 2.0));

    // Re-checking autoscale clears the max back to None (autoscale to data).
    harness.get_by_label("autoscale").click();
    harness.step();
    harness.step();
    assert_eq!(view.borrow().amplitude_range_info(), (None, 2.0));
}

#[test]
fn editing_the_delta_applies_when_editing_finishes() {
    let (view, mut harness) = view_harness();
    harness.step();
    harness.step();
    harness
        .get_all_by_role(egui::accesskit::Role::TextInput)
        .last()
        .expect("the delta field")
        .click();
    harness.step();
    harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
    harness.step();
    harness
        .get_all_by_role(egui::accesskit::Role::TextInput)
        .last()
        .unwrap()
        .type_text("3");
    harness.step();
    harness.key_press(egui::Key::Enter);
    harness.step();
    harness.step();
    assert_eq!(view.borrow().amplitude_range_info(), (None, 3.0));
}

#[test]
fn cancel_restores_the_range_the_dialog_opened_with() {
    let (view, mut harness) = view_harness();
    harness.step();
    harness.step();
    harness.get_by_label("autoscale").click();
    harness.step();
    harness.step();
    assert_eq!(view.borrow().amplitude_range_info().0, Some(5.0));
    harness.get_by_label("Cancel").click();
    harness.step();
    harness.step();
    assert_eq!(view.borrow().amplitude_range_info(), (None, 2.0));
    assert!(!view.borrow().amplitude_range_dialog_is_open());
}

#[test]
fn data_and_displayed_data_follow_the_mode() {
    use rsplot::ComplexDisplayedData;
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut v = ComplexImageView::new(&rs, 0);
    v.set_data(2, 1, &[(3.0, 4.0), (0.0, 2.0)]).unwrap();
    assert_eq!(v.data(), ((2, 1), &[(3.0, 4.0), (0.0, 2.0)][..]));
    assert_eq!(
        v.displayed_data(),
        ComplexDisplayedData::Scalar(vec![5.0, 2.0])
    );
    v.set_mode(ComplexMode::Imaginary);
    assert_eq!(
        v.displayed_data(),
        ComplexDisplayedData::Scalar(vec![4.0, 2.0])
    );
    v.set_mode(ComplexMode::AmplitudePhase);
    let ComplexDisplayedData::Rgba(rgba) = v.displayed_data() else {
        panic!("amplitude_phase displays an RGBA image");
    };
    assert_eq!(rgba.len(), 2);
}
