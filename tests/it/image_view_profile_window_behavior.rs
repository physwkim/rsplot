//! silx `ImageView.setProfileWindowBehavior`: POPUP (default) shows every
//! profile in a pop-up window; EMBEDDED shows horizontal, vertical and cross
//! profiles in the side plots. Needs a GPU (real or software).

use std::cell::RefCell;
use std::rc::Rc;

use egui_kittest::Harness;
use egui_kittest::wgpu::{WgpuTestRenderer, create_render_state, default_wgpu_setup};
use rsplot::egui::{self, Pos2};
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{Colormap, ImageHistogramAxis, ImageView, ProfileMode, ProfileWindowBehavior, YAxis};

fn harness() -> (Rc<RefCell<ImageView>>, Harness<'static>) {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut view = ImageView::new(&rs, 0);
    let data: Vec<f32> = (0..48).map(|i| i as f32).collect();
    view.set_image(8, 6, &data, Colormap::viridis(0.0, 47.0))
        .unwrap();
    let app = Rc::new(RefCell::new(view));
    let app_ui = app.clone();
    let mut h = Harness::builder()
        .with_size(egui::vec2(700.0, 600.0))
        .with_pixels_per_point(1.0)
        .renderer(WgpuTestRenderer::from_render_state(rs))
        .build_ui(move |ui| {
            app_ui.borrow_mut().show(ui, None, None);
        });
    h.step();
    h.step();
    (app, h)
}

fn drag(h: &mut Harness<'static>, p0: Pos2, p1: Pos2) {
    h.hover_at(p0);
    h.step();
    h.drag_at(p0);
    h.step();
    for t in [0.2f32, 0.5, 0.8, 1.0] {
        h.hover_at(p0 + (p1 - p0) * t);
        h.step();
    }
    h.drop_at(p1);
    h.step();
    h.step();
}

fn curves(app: &Rc<RefCell<ImageView>>, axis: ImageHistogramAxis) -> usize {
    app.borrow().histogram_plot(axis).get_all_curves().len()
}

fn legends(app: &Rc<RefCell<ImageView>>, axis: ImageHistogramAxis) -> Vec<String> {
    let view = app.borrow();
    let plot = view.histogram_plot(axis);
    plot.get_all_curves()
        .into_iter()
        .map(|h| plot.item_legend(h).unwrap().to_owned())
        .collect()
}

fn drag_row(app: &Rc<RefCell<ImageView>>, h: &mut Harness<'static>) {
    let (p0, p1) = {
        let v = app.borrow();
        let p = v.image_plot();
        (
            p.data_to_pixel(1.5, 2.5, YAxis::Left).expect("transform"),
            p.data_to_pixel(5.5, 2.5, YAxis::Left).expect("transform"),
        )
    };
    drag(h, p0, p1);
}

#[test]
fn popup_is_the_default_and_opens_the_profile_window() {
    let (app, mut h) = harness();
    assert_eq!(
        app.borrow().profile_window_behavior(),
        ProfileWindowBehavior::Popup
    );
    app.borrow_mut().set_profile_mode(ProfileMode::Horizontal);
    drag_row(&app, &mut h);
    assert!(
        !app.borrow()
            .image_plot()
            .profile_windows()
            .rois()
            .is_empty()
    );
    assert_eq!(curves(&app, ImageHistogramAxis::X), 1, "sum histogram only");
}

#[test]
fn embedded_shows_horizontal_profiles_in_the_side_plot() {
    let (app, mut h) = harness();
    app.borrow_mut()
        .set_profile_window_behavior(ProfileWindowBehavior::Embedded);
    app.borrow_mut().set_profile_mode(ProfileMode::Horizontal);
    drag_row(&app, &mut h);
    assert!(
        app.borrow()
            .image_plot()
            .profile_windows()
            .rois()
            .is_empty()
    );
    assert_eq!(legends(&app, ImageHistogramAxis::X), ["profile"]);
    assert_eq!(legends(&app, ImageHistogramAxis::Y), ["profilesum"]);
    app.borrow_mut().set_profile_mode(ProfileMode::None);
    h.step();
    h.step();
    assert_eq!(legends(&app, ImageHistogramAxis::X), ["profilesum"]);
}

#[test]
fn embedded_keeps_line_profiles_in_a_popup() {
    let (app, mut h) = harness();
    app.borrow_mut()
        .set_profile_window_behavior(ProfileWindowBehavior::Embedded);
    app.borrow_mut().set_profile_mode(ProfileMode::Line);
    drag_row(&app, &mut h);
    assert!(
        !app.borrow()
            .image_plot()
            .profile_windows()
            .rois()
            .is_empty()
    );
    assert_eq!(curves(&app, ImageHistogramAxis::X), 1);
}

#[test]
fn switching_behavior_clears_the_profile() {
    let (app, mut h) = harness();
    app.borrow_mut()
        .set_profile_window_behavior(ProfileWindowBehavior::Embedded);
    app.borrow_mut().set_profile_mode(ProfileMode::Horizontal);
    drag_row(&app, &mut h);
    app.borrow_mut()
        .set_profile_window_behavior(ProfileWindowBehavior::Popup);
    h.step();
    assert_eq!(curves(&app, ImageHistogramAxis::X), 1);
    // silx `clearProfile` leaves the interaction mode alone.
    assert_eq!(app.borrow().profile_mode(), ProfileMode::Horizontal);
}

#[test]
fn an_embedded_profile_stays_in_its_side_plot_when_the_tool_changes() {
    // silx routes by ROI class (ImageView.py:719-724).
    let (app, mut h) = harness();
    app.borrow_mut()
        .set_profile_window_behavior(ProfileWindowBehavior::Embedded);
    app.borrow_mut().set_profile_mode(ProfileMode::Horizontal);
    drag_row(&app, &mut h);
    app.borrow_mut().set_profile_mode(ProfileMode::Vertical);
    h.step();
    h.step();
    assert_eq!(legends(&app, ImageHistogramAxis::X), ["profile"]);
    assert_eq!(legends(&app, ImageHistogramAxis::Y), ["profilesum"]);
}

fn rgba_harness(channels: usize) -> (Rc<RefCell<ImageView>>, Harness<'static>) {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut view = ImageView::new(&rs, 0);
    let pixels: Vec<u8> = (0..8 * 6 * channels).map(|i| (i % 251) as u8).collect();
    view.set_image_rgb(8, 6, channels, &pixels).unwrap();
    let app = Rc::new(RefCell::new(view));
    let app_ui = app.clone();
    let mut h = Harness::builder()
        .with_size(egui::vec2(700.0, 600.0))
        .with_pixels_per_point(1.0)
        .renderer(WgpuTestRenderer::from_render_state(rs))
        .build_ui(move |ui| {
            app_ui.borrow_mut().show(ui, None, None);
        });
    h.step();
    h.step();
    (app, h)
}

#[test]
fn rgba_profile_shows_the_channels_and_rgb_leaves_alpha_out() {
    // silx `RgbaProfileData`: the intensity profile plus R, G, B and, for four
    // channels only, A.
    for (channels, expected) in [
        (4, vec!["level", "red", "green", "blue", "alpha"]),
        (3, vec!["level", "red", "green", "blue"]),
    ] {
        let (app, mut h) = rgba_harness(channels);
        app.borrow_mut().set_profile_mode(ProfileMode::Horizontal);
        drag_row(&app, &mut h);
        let v = app.borrow();
        let windows = v.image_plot().profile_windows();
        let roi = *windows.rois().first().expect("profile window");
        assert_eq!(windows.curve_legends(roi), expected, "{channels} channels");
    }
}

/// silx `ProfileImageDirectedLineROI.computeProfile` reads `getValueData`
/// alone (plot/tools/profile/rois.py:412-470).
#[test]
fn rgba_directed_line_profile_has_the_intensity_only() {
    let (app, mut h) = rgba_harness(4);
    app.borrow_mut().set_profile_mode(ProfileMode::DirectedLine);
    drag_row(&app, &mut h);
    let v = app.borrow();
    let windows = v.image_plot().profile_windows();
    let roi = *windows.rois().first().expect("profile window");
    assert_eq!(windows.curve_legends(roi).len(), 1);
}
