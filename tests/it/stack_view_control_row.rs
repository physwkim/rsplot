//! The StackView control row follows silx `StackView.__controlWidget`: the
//! "Axes selection" plane combo, the browser label, then the slider with the
//! `FrameBrowser` (first, previous, index, limits, next, last) and the play button.

use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use egui_kittest::wgpu::{WgpuTestRenderer, create_render_state, default_wgpu_setup};
use rsplot::egui;
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{Colormap, StackView};
use std::cell::RefCell;
use std::rc::Rc;

fn show(v: &mut StackView, ui: &mut egui::Ui) {
    v.show_frame_controls(ui);
    v.show(ui);
}

fn harness() -> (Harness<'static>, Rc<RefCell<StackView>>) {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut v = StackView::new(&rs, 0);
    v.set_volume(vec![0.0; 40], [10, 2, 2], Colormap::viridis(0.0, 1.0))
        .unwrap();
    let app = Rc::new(RefCell::new(v));
    let app_ui = app.clone();
    let mut h = Harness::builder()
        .with_size(egui::vec2(1000.0, 500.0))
        .with_pixels_per_point(1.0)
        .renderer(WgpuTestRenderer::from_render_state(rs))
        .build_ui(move |ui| show(&mut app_ui.borrow_mut(), ui));
    h.run();
    (h, app)
}

fn x(h: &Harness<'_>, label: &str) -> f32 {
    h.get_by_label(label).rect().min.x
}

#[test]
fn the_row_reads_axes_selection_then_the_browser_then_play() {
    let (h, _) = harness();
    let axes = x(&h, "Axes selection:");
    let plane = h.get_by_role(egui::accesskit::Role::ComboBox).rect().min.x;
    let browser = x(&h, "Image index (Dim0):");
    let limits = x(&h, " limits: 0, 9 ");
    let play = x(&h, "Display dataset movie.");
    let order = [axes, plane, browser, limits, play];
    assert!(order.windows(2).all(|w| w[0] < w[1]), "{order:?}");
}

#[test]
fn the_row_has_no_aggregation_combo() {
    let (h, _) = harness();
    assert!(h.query_by_label("agg").is_none());
}

#[test]
fn choosing_a_plane_changes_the_browsed_dimension() {
    let (mut h, app) = harness();
    h.get_by_role(egui::accesskit::Role::ComboBox).click();
    h.run();
    h.get_by_label("Dim0-Dim2").click();
    h.run();
    assert_eq!(app.borrow().browser_label(), "Image index (Dim1):");
}

/// silx `setStack` turns a list of 2D frames into a 3D stack, so the plane
/// combo shows and the perspective reslices it.
#[test]
fn frames_loaded_with_set_stack_are_a_volume_with_the_plane_combo() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut v = StackView::new(&rs, 0);
    let frames = (0..4).map(|_| vec![0.0; 6]).collect();
    v.set_stack(3, 2, frames, Colormap::viridis(0.0, 1.0))
        .unwrap();
    let app = Rc::new(RefCell::new(v));
    let app_ui = app.clone();
    let mut h = Harness::builder()
        .with_size(egui::vec2(1000.0, 80.0))
        .with_pixels_per_point(1.0)
        .renderer(WgpuTestRenderer::from_render_state(rs))
        .build_ui(move |ui| app_ui.borrow_mut().show_frame_controls(ui));
    h.run();
    assert!(h.query_by_label("Axes selection:").is_some());
    app.borrow_mut()
        .set_perspective(rsplot::StackPerspective::Axis2);
    h.run();
    assert_eq!(app.borrow().browser_label(), "Image index (Dim2):");
    assert_eq!(app.borrow().frame_count(), 3);
}

/// silx `HorizontalSliderWithBrowser._updateState`: while the play button is
/// checked, each timer tick moves the slider on by the step, and the stack
/// view follows; at the last frame the button unchecks.
#[test]
fn playing_advances_the_stack_view_frame_until_the_last_one() {
    let (mut h, app) = harness();
    h.get_by_label("Display dataset movie.").click();
    h.step();
    assert_eq!(app.borrow().frame(), 0);
    for _ in 0..40 {
        h.step();
    }
    let reached = app.borrow().frame();
    assert!(reached > 0, "no frame was played");
    for _ in 0..2000 {
        h.step();
    }
    assert_eq!(app.borrow().frame(), 9);
    for _ in 0..40 {
        h.step();
    }
    assert_eq!(app.borrow().frame(), 9);
}

/// silx `setOptionVisible` hides the control widget; the play timer inside it
/// keeps running.
#[test]
fn playing_goes_on_with_the_options_hidden() {
    let (mut h, app) = harness();
    h.get_by_label("Display dataset movie.").click();
    h.step();
    app.borrow_mut().set_option_visible(false);
    for _ in 0..2000 {
        h.step();
    }
    assert!(h.query_by_label("Axes selection:").is_none());
    assert_eq!(app.borrow().frame(), 9);
}

/// silx builds the control row with the widget and `clear` leaves the browser
/// disabled on the range 0..0, so the row is there before any stack is set.
#[test]
fn the_row_is_shown_with_a_disabled_browser_before_a_stack_is_set() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let v = StackView::new(&rs, 0);
    let app = Rc::new(RefCell::new(v));
    let app_ui = app.clone();
    let mut h = Harness::builder()
        .with_size(egui::vec2(1000.0, 80.0))
        .with_pixels_per_point(1.0)
        .renderer(WgpuTestRenderer::from_render_state(rs))
        .build_ui(move |ui| app_ui.borrow_mut().show_frame_controls(ui));
    h.run();
    assert!(h.query_by_label("Axes selection:").is_some());
    assert!(h.query_by_label("Image index (Dim0):").is_some());
    assert!(h.query_by_label(" limits: 0, 0 ").is_some());
    assert!(
        h.get_by_label("Display dataset movie.")
            .accesskit_node()
            .is_disabled()
    );
}

/// silx `StackView.clear` leaves the browser disabled on the range 0..0 while
/// the play timer keeps running, so its next tick unchecks the button
/// (`_updateState`) and a stack loaded afterwards stays on its first frame.
#[test]
fn clearing_the_stack_view_stops_the_movie() {
    let (mut h, app) = harness();
    h.get_by_label("Display dataset movie.").click();
    for _ in 0..4 {
        h.step();
    }
    assert!(app.borrow().frame() > 0, "no frame was played");
    app.borrow_mut().clear();
    for _ in 0..4 {
        h.step();
    }
    assert!(h.query_by_label(" limits: 0, 0 ").is_some());
    app.borrow_mut()
        .set_volume(vec![0.0; 40], [10, 2, 2], Colormap::viridis(0.0, 1.0))
        .unwrap();
    for _ in 0..8 {
        h.step();
    }
    assert_eq!(app.borrow().frame(), 0);
}
