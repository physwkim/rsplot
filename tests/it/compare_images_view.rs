//! `CompareImages` view behaviour driven through the widget.

use std::cell::RefCell;
use std::rc::Rc;

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use egui_kittest::wgpu::{WgpuTestRenderer, create_render_state, default_wgpu_setup};
use rsplot::egui;
use rsplot::egui_wgpu::RendererOptions;
use rsplot::widget::print_dialog::PrintDialog;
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
    view.set_images((8, 8), &[0.2; 64], (8, 8), &[0.8; 64])
        .expect("equal-length image data");
    *view.colormap_mut() = Colormap::viridis(0.0, 1.0);
    view.center_lines();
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
    app.borrow_mut().set_vline_position(2);
    harness.step();
    let (p0, p1) = (pixel(&app, 2.0, 2.0), pixel(&app, 3.0, 2.0));
    drag(&mut harness, p0, p1);
    assert!(app.borrow().vline_position() > 2, "separator must move");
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

fn opaque(pixels: &[[u8; 4]]) -> usize {
    pixels.iter().filter(|p| p[3] == 255).count()
}

/// A missing image is empty, not black (CompareImages.py:536-547): a split
/// shows image B alone, and the range is the present image's
/// (tools/compare/core.py:166-183).
#[test]
fn image_b_alone_is_shown_and_sets_the_range() {
    let b: Vec<f32> = (0..64).map(|i| 100.0 + i as f32).collect();
    let (app, mut harness) = harness_with(|v| {
        v.set_image2((8, 8), &b).unwrap();
    });
    assert!(app.borrow().has_composite());
    let (pixels, w, h) = app.borrow().displayed_rgba();
    assert_eq!((w, h, opaque(&pixels)), (8, 8, 64));
    // The gray autoscale spans 100..163, with no zero pulling it down.
    assert_eq!(pixels[0], [0, 0, 0, 255]);
    assert_eq!(pixels[63], [255, 255, 255, 255]);

    app.borrow_mut().set_mode(CompareMode::RedBlueGray);
    harness.step();
    let (pixels, ..) = app.borrow().displayed_rgba();
    assert_eq!(
        pixels[63],
        [0, 127, 255, 255],
        "missing A is zero intensity"
    );

    app.borrow_mut().set_mode(CompareMode::OnlyA);
    harness.step();
    assert_eq!(opaque(&app.borrow().displayed_rgba().0), 0);
}

/// With A alone the half left of the separator shows it and the rest is
/// empty (CompareImages.py:422-433); A − B is A itself (:766-769).
#[test]
fn image_a_alone_leaves_the_b_half_empty() {
    let a: Vec<f32> = (0..64).map(|i| 100.0 + i as f32).collect();
    let (app, mut harness) = harness_with(|v| {
        v.set_image1((8, 8), &a).unwrap();
        v.set_vline_position(4);
    });
    let (pixels, ..) = app.borrow().displayed_rgba();
    assert_eq!(opaque(&pixels), 32);
    assert_eq!(pixels[3][3], 255);
    assert_eq!(pixels[4][3], 0);

    app.borrow_mut().set_mode(CompareMode::Subtract);
    harness.step();
    assert_eq!(opaque(&app.borrow().displayed_rgba().0), 64);
}

/// silx aligns only when both images exist (CompareImages.py:536-547), so
/// AUTO with one image is not a failed registration.
#[test]
fn auto_alignment_survives_a_single_image() {
    let (app, _harness) = harness_with(|v| {
        v.set_alignment(CompareAlignment::Auto);
        v.set_image1((8, 8), &[0.5; 64]).unwrap();
    });
    assert_eq!(app.borrow().alignment(), CompareAlignment::Auto);
}

/// The separator moves over whole pixels inside image A
/// (silx `__separatorConstraint`, CompareImages.py:381-395).
#[test]
fn the_dragged_separator_snaps_to_whole_pixels() {
    let (app, mut harness) = harness_with(two_8x8);
    let (p0, p1) = (pixel(&app, 4.0, 4.0), pixel(&app, 6.4, 4.0));
    drag(&mut harness, p0, p1);
    assert_eq!(app.borrow().vline_position(), 6);

    app.borrow_mut().set_mode(CompareMode::SplitHorizontal);
    harness.step();
    harness.step();
    let (p0, p1) = (pixel(&app, 4.0, 4.0), pixel(&app, 4.0, 2.7));
    drag(&mut harness, p0, p1);
    assert_eq!(app.borrow().hline_position(), 2);
}

/// silx keeps the separator at its pixel when the images change size
/// (CompareImages.py:648-654).
#[test]
fn new_images_keep_the_separator_pixel() {
    let (app, mut harness) = harness_with(two_8x8);
    assert_eq!(app.borrow().vline_position(), 4);
    let data = [0.5f32; 256];
    app.borrow_mut()
        .set_images((16, 16), &data, (16, 16), &data)
        .unwrap();
    harness.step();
    harness.step();
    assert_eq!(app.borrow().vline_position(), 4);
}

fn limits(app: &App) -> ((f64, f64), (f64, f64)) {
    let view = app.borrow();
    let y = view.get_graph_y_limits(YAxis::Left).expect("left axis");
    (view.get_graph_x_limits(), y)
}

/// The view with only one 8 wide x 4 high image set, aspect free.
fn one_image(first: bool, mode: CompareMode) -> (App, Harness<'static>) {
    harness_with(|view| {
        view.set_keep_data_aspect_ratio(false);
        view.set_mode(mode);
        let data = [0.5; 32];
        if first {
            view.set_image1((8, 4), &data).expect("image A");
        } else {
            view.set_image2((8, 4), &data).expect("image B");
        }
        view.set_vline_position(4);
        view.set_hline_position(2);
    })
}

/// silx fits the image items it draws (CompareImages.py:405-441, 557-567): a
/// missing image is empty, so a line leaves only A's side of it.
#[test]
fn reset_zoom_fits_what_one_image_draws() {
    let (half, _h) = one_image(true, CompareMode::HalfHalf);
    assert_eq!(limits(&half), ((0.0, 4.0), (0.0, 4.0)));
    let (split, _h) = one_image(true, CompareMode::SplitHorizontal);
    assert_eq!(limits(&split), ((0.0, 8.0), (0.0, 2.0)));
    for (first, mode) in [
        (true, CompareMode::OnlyA),
        (true, CompareMode::Subtract),
        (false, CompareMode::OnlyB),
        (false, CompareMode::HalfHalf),
    ] {
        let (app, _h) = one_image(first, mode);
        assert_eq!(limits(&app), ((0.0, 8.0), (0.0, 4.0)), "{first} {mode:?}");
    }
    for (first, mode) in [(true, CompareMode::OnlyB), (false, CompareMode::OnlyA)] {
        let (app, _h) = one_image(first, mode);
        assert_eq!(
            limits(&app),
            ((1.0, 100.0), (1.0, 100.0)),
            "{first} {mode:?}"
        );
    }
}

/// The image shows again once a mode has something to draw.
#[test]
fn a_mode_with_nothing_to_draw_gives_way_to_the_next() {
    let (app, mut harness) = one_image(true, CompareMode::OnlyB);
    app.borrow_mut().set_mode(CompareMode::OnlyA);
    harness.step();
    app.borrow_mut().reset_zoom_to_data();
    assert_eq!(limits(&app), ((0.0, 8.0), (0.0, 4.0)));
}

/// Two 8x8 images whose difference is the pixel index, shown with the toolbar
/// and the open colormap dialog; wide enough to leave the image free.
fn with_dialog(mode: CompareMode) -> (App, Harness<'static>) {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut view = CompareImages::new(&rs, 0);
    view.set_mode(mode);
    let a: Vec<f32> = (0..64).map(|i| i as f32).collect();
    view.set_images((8, 8), &a, (8, 8), &[0.0; 64])
        .expect("equal-length image data");
    view.set_colormap_dialog_open(true);
    let app = Rc::new(RefCell::new(view));
    let app_ui = app.clone();
    let mut harness = Harness::builder()
        .with_size(egui::vec2(1600.0, 600.0))
        .with_pixels_per_point(1.0)
        .renderer(WgpuTestRenderer::from_render_state(rs))
        .build_ui(move |ui| {
            let mut view = app_ui.borrow_mut();
            view.show_toolbar(ui);
            view.show(ui);
        });
    harness.run_steps(3);
    (app, harness)
}

/// The colormap's `(vmin, vmax)`, `None` while both bounds autoscale.
fn pinned(app: &App) -> Option<(f64, f64)> {
    let view = app.borrow();
    let c = view.colormap();
    (!c.vmin_auto && !c.vmax_auto).then_some((c.vmin, c.vmax))
}

/// "Selection", then a rectangle over columns 2..5 and rows 1..4.
fn select_area(app: &App, harness: &mut Harness<'static>) {
    harness.get_by_label("Selection").click();
    harness.run_steps(3);
    let (p0, p1) = (pixel(app, 2.5, 1.5), pixel(app, 4.5, 3.5));
    harness.hover_at(p0);
    harness.step();
    drag(harness, p0, p1);
    harness.run_steps(2);
}

/// silx's dialog item holds `A - B` (tools/compare/core.py:189), so there
/// "Selection" scales to the drawn area (ColormapDialog.py:1505-1530).
#[test]
fn selection_scales_the_colormap_to_the_difference_in_the_area() {
    let (app, mut harness) = with_dialog(CompareMode::Subtract);
    select_area(&app, &mut harness);
    assert_eq!(pinned(&app), Some((10.0, 28.0)));
}

/// In the other modes the item's data is both images end to end, which silx
/// cannot cut by area.
#[test]
fn selection_changes_nothing_while_the_data_is_both_images() {
    let (app, mut harness) = with_dialog(CompareMode::HalfHalf);
    select_area(&app, &mut harness);
    assert_eq!(pinned(&app), None);
}

/// silx shows "Visible Area" for its item, which has no bounds to scale to
/// (`getVisibleBounds` is None).
#[test]
fn visible_area_changes_nothing() {
    for mode in [CompareMode::Subtract, CompareMode::HalfHalf] {
        let (app, mut harness) = with_dialog(mode);
        harness.get_by_label("Visible Area").click();
        harness.run_steps(3);
        assert_eq!(pinned(&app), None, "{mode:?}");
    }
}

/// A modal dialog in the same window keeps the mode shortcuts from the widget.
#[test]
fn a_modal_dialog_stops_the_mode_shortcuts() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let view = Rc::new(RefCell::new(CompareImages::new(&rs, 0)));
    let dialog = Rc::new(RefCell::new(PrintDialog::new()));
    dialog.borrow_mut().open_with(Vec::new(), None);
    let (v, d) = (view.clone(), dialog.clone());
    let mut h = Harness::builder()
        .with_size(egui::vec2(700.0, 600.0))
        .renderer(WgpuTestRenderer::from_render_state(rs.clone()))
        .build_ui(move |ui| {
            d.borrow_mut().show(ui.ctx());
            v.borrow_mut().show_toolbar(ui);
        });
    h.step();
    h.step();
    let before = view.borrow().mode();
    assert_ne!(before, CompareMode::OnlyB);
    h.key_press(CompareMode::OnlyB.shortcut());
    h.step();
    assert_eq!(view.borrow().mode(), before);

    *dialog.borrow_mut() = PrintDialog::new();
    h.step();
    h.step();
    h.key_press(CompareMode::OnlyB.shortcut());
    h.step();
    assert_eq!(view.borrow().mode(), CompareMode::OnlyB);
}
