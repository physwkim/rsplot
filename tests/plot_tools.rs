//! Plot1D/Plot2D own their tools, as silx's `PlotWindow` does: a toolbar button
//! opens the tool in silx's slot.

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use egui_kittest::wgpu::{WgpuTestRenderer, create_render_state, default_wgpu_setup};
use rsplot::egui;
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{Plot2D, ProfileMethod, ProfileMode};
use std::cell::RefCell;
use std::rc::Rc;

fn plot2d_harness() -> (Rc<RefCell<Plot2D>>, Harness<'static>) {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let p = Rc::new(RefCell::new(Plot2D::new(&rs, 0)));
    let renderer = WgpuTestRenderer::from_render_state(rs);
    let pc = p.clone();
    let h = Harness::builder()
        .with_size(egui::vec2(1400.0, 100.0))
        .renderer(renderer)
        .build_ui(move |ui| {
            let mut p = pc.borrow_mut();
            p.set_toolbar_compact(false);
            p.show_with_toolbar(ui);
        });
    (p, h)
}

#[test]
fn plot2d_colormap_button_toggles_its_own_dialog() {
    let (p, mut h) = plot2d_harness();
    h.run();
    assert!(!p.borrow().colormap_dialog_open());
    h.get_by_label("Change colormap").click();
    h.run();
    assert!(p.borrow().colormap_dialog_open());
    // The open dialog covers the toolbar in this single-viewport harness, so
    // press the button by keyboard.
    h.get_by_label("Change colormap").focus();
    h.run();
    h.key_press(egui::Key::Enter);
    h.run();
    assert!(!p.borrow().colormap_dialog_open());
}

#[test]
fn plot2d_colormap_dialog_can_be_opened_by_api() {
    let (p, mut h) = plot2d_harness();
    p.borrow_mut().set_colormap_dialog_open(true);
    h.run();
    assert!(p.borrow().colormap_dialog_open());
}

#[test]
fn plot2d_mask_button_toggles_its_own_tools() {
    let (p, mut h) = plot2d_harness();
    h.run();
    assert!(!p.borrow().mask_tools_open());
    h.get_by_label("Display/hide mask tools").click();
    h.run();
    assert!(p.borrow().mask_tools_open());
    h.get_by_label("Display/hide mask tools").focus();
    h.run();
    h.key_press(egui::Key::Enter);
    h.run();
    assert!(!p.borrow().mask_tools_open());
}

#[test]
fn plot2d_mask_follows_the_active_image_shape() {
    let (p, mut h) = plot2d_harness();
    p.borrow_mut()
        .try_add_default_image(4, 3, &[0.0; 12])
        .unwrap();
    h.run();
    assert_eq!((p.borrow().mask().width, p.borrow().mask().height), (4, 3));
}

#[test]
fn plot2d_profile_button_and_menu_select_the_mode() {
    let (p, mut h) = plot2d_harness();
    p.borrow_mut()
        .try_add_default_image(4, 3, &[0.0; 12])
        .unwrap();
    h.run();
    assert_eq!(p.borrow().profile_mode(), ProfileMode::None);
    h.get_by_label("Profile modes").click();
    h.run();
    h.get_by_label("Line profile").click();
    h.run();
    assert_eq!(p.borrow().profile_mode(), ProfileMode::Line);
    // The button toggles the tool off, and back on to the chosen mode.
    h.get_by_label("Profile tool").click();
    h.run();
    assert_eq!(p.borrow().profile_mode(), ProfileMode::None);
    h.get_by_label("Profile tool").click();
    h.run();
    assert_eq!(p.borrow().profile_mode(), ProfileMode::Line);
}

#[test]
fn plot2d_profile_editor_sets_the_profile_method() {
    let (p, mut h) = plot2d_harness();
    p.borrow_mut()
        .try_add_default_image(4, 3, &[0.0; 12])
        .unwrap();
    p.borrow_mut().set_profile_mode(ProfileMode::Line);
    h.run();
    assert_eq!(p.borrow().profile_window().method(), ProfileMethod::Mean);
    h.get_by_label("Compute profile mean").click();
    h.run();
    h.get_by_label("Compute profile sum").click();
    h.run();
    assert_eq!(p.borrow().profile_window().method(), ProfileMethod::Sum);
}

#[test]
fn plot2d_profile_window_leaves_its_options_to_the_toolbar() {
    let (p, _h) = plot2d_harness();
    assert!(!p.borrow().profile_window().options_shown());
}

#[test]
fn plot2d_profile_menu_offers_the_cross() {
    let (p, mut h) = plot2d_harness();
    p.borrow_mut()
        .try_add_default_image(4, 3, &[0.0; 12])
        .unwrap();
    h.run();
    h.get_by_label("Profile modes").click();
    h.run();
    h.get_by_label("Cross profile").click();
    h.run();
    assert_eq!(p.borrow().profile_mode(), ProfileMode::Cross);
}

#[test]
fn plot2d_directed_line_profile_keeps_the_drawn_direction() {
    let (p, mut h) = plot2d_harness();
    let ramp: Vec<f32> = (0..16).map(|i| (i % 4) as f32).collect();
    p.borrow_mut().try_add_default_image(4, 4, &ramp).unwrap();
    h.run();
    h.get_by_label("Profile modes").click();
    h.run();
    h.get_by_label("Directed line profile").click();
    h.run();
    assert_eq!(p.borrow().profile_mode(), ProfileMode::DirectedLine);
    let line = rsplot::Roi::Line {
        start: (3.0, 3.0),
        end: (0.0, 0.0),
    };
    p.borrow_mut()
        .profile_window_mut()
        .update_profile(4, 4, &ramp, &line, "Columns", "Rows");
    let y: Vec<f64> = p
        .borrow()
        .profile_window()
        .active_profile_values()
        .remove(0)
        .into_iter()
        .filter(|v| v.is_finite())
        .collect();
    assert!(y.first() > y.last(), "{y:?}");
    // The plain line orders its endpoints left to right.
    p.borrow_mut().set_profile_mode(ProfileMode::Line);
    p.borrow_mut()
        .profile_window_mut()
        .update_profile(4, 4, &ramp, &line, "Columns", "Rows");
    let y: Vec<f64> = p
        .borrow()
        .profile_window()
        .active_profile_values()
        .remove(0)
        .into_iter()
        .filter(|v| v.is_finite())
        .collect();
    assert!(y.first() < y.last(), "{y:?}");
}

#[test]
fn plot2d_clear_profile_button_drops_the_profile_and_the_mode() {
    let (p, mut h) = plot2d_harness();
    let ramp: Vec<f32> = (0..16).map(|i| (i % 4) as f32).collect();
    p.borrow_mut().try_add_default_image(4, 4, &ramp).unwrap();
    h.run();
    // Nothing to clear yet: the button is disabled (silx `_ClearAction`).
    // kittest exposes the disabled flag only through its Debug output.
    assert!(format!("{:?}", h.get_by_label("Clear the profiles")).contains("disabled: true"));
    p.borrow_mut().set_profile_mode(ProfileMode::Line);
    let line = rsplot::Roi::Line {
        start: (0.0, 0.0),
        end: (3.0, 3.0),
    };
    p.borrow_mut()
        .profile_window_mut()
        .update_profile(4, 4, &ramp, &line, "Columns", "Rows");
    h.run();
    h.get_by_label("Clear the profiles").click();
    h.run();
    assert_eq!(p.borrow().profile_mode(), ProfileMode::None);
    assert!(
        p.borrow()
            .profile_window()
            .active_profile_values()
            .is_empty()
    );
    assert!(!p.borrow().profile_window().is_open());
}
