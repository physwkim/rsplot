//! `CompareImages` view behaviour driven through the widget.

use std::cell::RefCell;
use std::rc::Rc;

use egui_kittest::Harness;
use egui_kittest::wgpu::{WgpuTestRenderer, create_render_state, default_wgpu_setup};
use rsplot::egui;
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{Colormap, CompareAlignment, CompareImages, CompareMode, YAxis};

type App = Rc<RefCell<CompareImages>>;

/// A shown `CompareImages` after `setup`, with two frames rendered so the
/// transform and composite are cached.
fn harness_with(setup: impl FnOnce(&mut CompareImages)) -> (App, Harness<'static>) {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut view = CompareImages::new(&rs, 0);
    setup(&mut view);
    let app = Rc::new(RefCell::new(view));
    let app_ui = app.clone();
    let mut harness = Harness::builder()
        .with_size(egui::vec2(400.0, 400.0))
        .with_pixels_per_point(1.0)
        .renderer(WgpuTestRenderer::from_render_state(rs.clone()))
        .build_ui(move |ui| {
            app_ui.borrow_mut().show(ui);
        });
    harness.step();
    harness.step();
    (app, harness)
}

fn two_8x8(view: &mut CompareImages) {
    view.set_images(
        (8, 8),
        &[0.2; 64],
        (8, 8),
        &[0.8; 64],
        Colormap::viridis(0.0, 1.0),
    )
    .expect("equal-length image data");
}

fn pixel(app: &App, x: f64, y: f64) -> egui::Pos2 {
    app.borrow()
        .data_to_pixel(x, y, YAxis::Left)
        .expect("transform cached after a frame")
}

fn drag(harness: &mut Harness<'static>, p0: egui::Pos2, p1: egui::Pos2) {
    harness.drag_at(p0);
    harness.step();
    for t in [0.2f32, 0.5, 0.8, 1.0] {
        harness.hover_at(p0 + (p1 - p0) * t);
        harness.step();
    }
    harness.drop_at(p1);
    harness.step();
    harness.step();
}

/// Two screen positions that pin the current view.
fn view_of(app: &App) -> [egui::Pos2; 2] {
    [pixel(app, 1.0, 1.0), pixel(app, 3.0, 3.0)]
}

/// silx resets the zoom only when the images are set (CompareImages.py:472,
/// 493, 514); every redraw adds with `resetzoom=False` (:625-638).
#[test]
fn only_new_images_reset_the_zoom() {
    let (app, mut harness) = harness_with(two_8x8);
    let home = view_of(&app);
    let (p0, p1) = (pixel(&app, 0.5, 0.5), pixel(&app, 3.5, 3.5));
    drag(&mut harness, p0, p1);
    let zoomed = view_of(&app);
    assert_ne!(zoomed, home, "the rubber band must zoom");

    // Separator drag, inside the zoomed view.
    app.borrow_mut().set_vline_split(0.25);
    harness.step();
    let (p0, p1) = (pixel(&app, 2.0, 2.0), pixel(&app, 3.0, 2.0));
    drag(&mut harness, p0, p1);
    assert!(app.borrow().vline_split() > 0.3, "separator must move");
    assert_eq!(view_of(&app), zoomed, "separator drag");

    for mode in [
        CompareMode::SplitHorizontal,
        CompareMode::Subtract,
        CompareMode::OnlyA,
        CompareMode::HalfHalf,
    ] {
        app.borrow_mut().set_mode(mode);
        harness.step();
        harness.step();
        assert_eq!(view_of(&app), zoomed, "{mode:?}");
    }
    app.borrow_mut().set_alignment(CompareAlignment::Center);
    app.borrow_mut().set_keypoints_visible(true);
    harness.step();
    harness.step();
    assert_eq!(view_of(&app), zoomed, "alignment and keypoints");

    app.borrow_mut().set_image2((8, 8), &[0.5; 64]).unwrap();
    harness.step();
    harness.step();
    assert_eq!(view_of(&app), home, "setImage2 resets");

    // silx `setAutoResetZoom(False)` keeps the view across new images too.
    app.borrow_mut().set_auto_reset_zoom(false);
    let (p0, p1) = (pixel(&app, 0.5, 0.5), pixel(&app, 3.5, 3.5));
    drag(&mut harness, p0, p1);
    let zoomed = view_of(&app);
    app.borrow_mut().set_image1((8, 8), &[0.1; 64]).unwrap();
    harness.step();
    harness.step();
    assert_eq!(view_of(&app), zoomed, "auto reset zoom off");
}
