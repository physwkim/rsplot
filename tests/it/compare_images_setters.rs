//! silx `CompareImages.setImage1` / `setImage2` / `clear` / `setAutoResetZoom`.

use egui_kittest::wgpu::{create_render_state, default_wgpu_setup};
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{Colormap, CompareImages};

fn view() -> CompareImages {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    CompareImages::new(&rs, 0)
}

#[test]
fn each_image_is_set_on_its_own() {
    let mut v = view();
    v.set_image1((2, 2), &[1.0, 2.0, 3.0, 4.0]).unwrap();
    assert_eq!(v.raw_pixel_data(0.5, 0.5), (Some(1.0), None));
    v.set_image2((2, 2), &[5.0, 6.0, 7.0, 8.0]).unwrap();
    assert_eq!(v.raw_pixel_data(0.5, 0.5), (Some(1.0), Some(5.0)));
    v.set_image1((2, 2), &[9.0, 9.0, 9.0, 9.0]).unwrap();
    assert_eq!(v.raw_pixel_data(0.5, 0.5), (Some(9.0), Some(5.0)));
}

#[test]
fn a_wrong_length_leaves_the_image_unchanged() {
    let mut v = view();
    v.set_image1((2, 2), &[1.0, 2.0, 3.0, 4.0]).unwrap();
    assert!(v.set_image1((2, 2), &[1.0]).is_err());
    assert_eq!(v.raw_pixel_data(0.5, 0.5).0, Some(1.0));
}

/// silx `setData` keeps the colormap (CompareImages.py:454-473).
#[test]
fn set_images_keeps_the_colormap() {
    let mut v = view();
    *v.colormap_mut() = Colormap::viridis(0.0, 8.0);
    v.set_images((1, 1), &[1.0], (1, 1), &[2.0]).unwrap();
    let c = v.colormap();
    assert_eq!((c.vmin, c.vmax, c.vmin_auto), (0.0, 8.0, false));
}

#[test]
fn clear_removes_both_images() {
    let mut v = view();
    v.set_image1((1, 1), &[1.0]).unwrap();
    v.set_image2((1, 1), &[2.0]).unwrap();
    v.clear();
    assert_eq!(v.raw_pixel_data(0.5, 0.5), (None, None));
}

#[test]
fn auto_reset_zoom_is_a_switch() {
    let mut v = view();
    assert!(v.auto_reset_zoom());
    v.set_auto_reset_zoom(false);
    assert!(!v.auto_reset_zoom());
}

#[test]
fn clear_removes_the_displayed_composite() {
    let mut v = view();
    v.set_image1((1, 1), &[1.0]).unwrap();
    v.set_image2((1, 1), &[2.0]).unwrap();
    let ctx = rsplot::egui::Context::default();
    let frame = |t: f64, v: &mut CompareImages| {
        let raw = rsplot::egui::RawInput {
            time: Some(t),
            ..Default::default()
        };
        let mut out = ctx.run_ui(raw, |ui| {
            v.show(ui);
        });
        out.textures_delta.clear();
    };
    frame(0.0, &mut v);
    assert!(v.has_composite());
    v.clear();
    frame(0.1, &mut v);
    assert!(!v.has_composite());
}

#[test]
fn rgba_images_compare_by_luminosity() {
    // silx __luminosityImage: 0.21 R + 0.72 G + 0.07 B, uint8 scaled to 0..1.
    let mut v = view();
    v.set_image1_rgba((1, 1), &[[255, 0, 0, 255]]).unwrap();
    v.set_image2_rgba((1, 1), &[[0, 255, 0, 10]]).unwrap();
    let (a, b) = v.raw_pixel_data(0.5, 0.5);
    assert!((a.unwrap() - 0.21).abs() < 1e-6);
    assert!((b.unwrap() - 0.72).abs() < 1e-6);
    assert!(v.set_image1_rgba((2, 1), &[[0; 4]]).is_err());
}

#[test]
fn rgba_images_stay_rgba_in_the_plain_and_line_modes() {
    // silx shows RGB(A) data as is in ONLY_A / ONLY_B / the line modes and
    // converts to luminosity only for the composite modes.
    use rsplot::CompareMode;
    let mut v = view();
    v.set_image1_rgba((2, 1), &[[255, 0, 0, 255], [0, 0, 255, 255]])
        .unwrap();
    v.set_image2_rgba((2, 1), &[[0, 255, 0, 255], [9, 8, 7, 6]])
        .unwrap();
    v.set_mode(CompareMode::OnlyA);
    let (px, w, h) = v.displayed_rgba();
    assert_eq!((w, h), (2, 1));
    assert_eq!(px, [[255, 0, 0, 255], [0, 0, 255, 255]]);
    v.set_mode(CompareMode::OnlyB);
    assert_eq!(v.displayed_rgba().0, [[0, 255, 0, 255], [9, 8, 7, 6]]);
    // Vertical line at the middle: column 0 from A, column 1 from B.
    v.set_mode(CompareMode::HalfHalf);
    v.center_lines();
    assert_eq!(v.displayed_rgba().0, [[255, 0, 0, 255], [9, 8, 7, 6]]);
    // Composite modes work on luminosity: grey-ish, never the raw colour.
    v.set_mode(CompareMode::RedBlueGray);
    assert_ne!(v.displayed_rgba().0[0], [255, 0, 0, 255]);
}

#[test]
fn an_rgba_image_beside_a_smaller_one_gets_a_transparent_margin() {
    use rsplot::CompareMode;
    let mut v = view();
    v.set_image1_rgba((2, 1), &[[1, 2, 3, 255], [4, 5, 6, 255]])
        .unwrap();
    v.set_image2_rgba((1, 1), &[[7, 8, 9, 255]]).unwrap();
    v.set_mode(CompareMode::OnlyB);
    assert_eq!(v.displayed_rgba().0, [[7, 8, 9, 255], [0, 0, 0, 0]]);
}

#[test]
fn a_new_compare_images_has_no_colorbar() {
    // silx CompareImages is a plot with no ColorBarWidget.
    assert!(!view().show_colorbar());
}

#[test]
fn hidden_modes_leave_the_toolbar_menus() {
    // silx `setVisibleModes` hides the other actions, shortcuts included.
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable;
    use egui_kittest::wgpu::WgpuTestRenderer;
    use rsplot::egui;
    use rsplot::{CompareAlignment, CompareMode};
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut v = CompareImages::new(&rs, 0);
    v.set_visible_modes(&[CompareMode::OnlyB, CompareMode::HalfHalf]);
    v.set_visible_alignments(&[CompareAlignment::Center, CompareAlignment::Origin]);
    let mut h = Harness::builder()
        .with_size(egui::vec2(900.0, 400.0))
        .renderer(WgpuTestRenderer::from_render_state(rs))
        .build_ui_state(
            |ui, v: &mut CompareImages| {
                v.show_toolbar(ui);
            },
            v,
        );
    h.run();
    h.key_press(egui::Key::A);
    h.run();
    assert_eq!(h.state().mode(), CompareMode::HalfHalf, "A is hidden");
    h.key_press(egui::Key::B);
    h.run();
    assert_eq!(h.state().mode(), CompareMode::OnlyB);

    h.get_by_label("Display the second image only").click();
    h.run();
    let shown = |h: &Harness<'_, CompareImages>, text: &str| h.query_all_by_label(text).count();
    assert_eq!(shown(&h, "Vertical compare mode"), 1);
    assert_eq!(shown(&h, "Display the first image only"), 0);
    h.key_press(egui::Key::Escape);
    h.run();

    h.get_by_label("Align images on their upper-left pixel")
        .click();
    h.run();
    assert_eq!(shown(&h, "Center images"), 1);
    assert_eq!(shown(&h, "Stretch the second image on the first one"), 0);
}
