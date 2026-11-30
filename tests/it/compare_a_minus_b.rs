//! silx `COMPOSITE_A_MINUS_B`: the float `A - B` shown through the shared
//! colormap, autoscaled over the difference.

use egui_kittest::wgpu::{create_render_state, default_wgpu_setup};
use rsplot::egui;
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{CompareImages, CompareMode};

#[test]
fn a_minus_b_is_the_difference_through_the_autoscaled_colormap() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut v = CompareImages::new(&rs, 0);
    v.set_image1((2, 2), &[1.0, 2.0, 3.0, 4.0]).unwrap();
    v.set_image2((2, 2), &[1.0, 1.0, 1.0, 1.0]).unwrap();
    v.set_mode(CompareMode::Subtract);
    let (px, w, h) = v.displayed_rgba();
    assert_eq!((w, h), (2, 2));
    // A - B = [0, 1, 2, 3]; gray autoscale over [0, 3].
    assert_eq!(px[0], [0, 0, 0, 255]);
    assert_eq!(px[3], [255, 255, 255, 255]);
    for p in &px {
        assert!(p[0] == p[1] && p[1] == p[2], "{p:?}");
    }
    assert!(px[1][0] < px[2][0]);
}

/// silx `__matching_keypoints` is set by every alignment mode, and
/// `setKeypointsVisible` shows it: the origin, the grid centre or the corners
/// of image A's grid.
#[test]
fn keypoints_are_shown_for_every_alignment_mode() {
    use rsplot::CompareAlignment;
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut v = CompareImages::new(&rs, 0);
    v.set_image1((4, 2), &[0.0; 8]).unwrap();
    v.set_image2((6, 4), &[0.0; 24]).unwrap();
    assert!(v.displayed_keypoints().is_empty());
    v.set_keypoints_visible(true);
    assert_eq!(v.displayed_keypoints(), vec![(0.0, 0.0)]);
    v.set_alignment(CompareAlignment::Center);
    assert_eq!(v.displayed_keypoints(), vec![(3.0, 2.0)]);
    v.set_alignment(CompareAlignment::Stretch);
    assert_eq!(
        v.displayed_keypoints(),
        vec![(0.0, 0.0), (4.0, 0.0), (4.0, 2.0), (0.0, 2.0)]
    );
    v.clear();
    assert!(v.displayed_keypoints().is_empty());
}

/// silx `CompareImagesStatusBar._updateStatusBar`: a missing image or a
/// position outside image A reads `NA`; a position outside image B reads
/// `No data`; values print as `%f`.
#[test]
fn status_bar_texts_follow_silx() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut v = CompareImages::new(&rs, 0);
    let na = |a: &str, b: &str| (format!("ImageA: {a}"), format!("ImageB: {b}"));
    assert_eq!(v.status_bar_texts(None), na("NA", "NA"));
    v.set_image1((2, 2), &[1.0, 2.0, 3.0, 4.0]).unwrap();
    assert_eq!(v.status_bar_texts(Some([0.5, 0.5])), na("1.000000", "NA"));
    v.set_image2((1, 1), &[7.0]).unwrap();
    assert_eq!(
        v.status_bar_texts(Some([0.5, 0.5])),
        na("1.000000", "7.000000")
    );
    assert_eq!(
        v.status_bar_texts(Some([1.5, 0.5])),
        na("2.000000", "No data")
    );
    assert_eq!(v.status_bar_texts(Some([5.5, 0.5])), na("NA", "No data"));
    // silx `getRawPixelData` truncates with `int()` before the range test
    // (CompareImages.py:274-281): the pixel left of and above the image reads
    // as pixel 0.
    assert_eq!(
        v.status_bar_texts(Some([-0.5, -0.5])),
        na("1.000000", "7.000000")
    );
    assert_eq!(v.status_bar_texts(Some([-1.0, 0.5])), na("NA", "No data"));
    // silx `_formatData` is `"%f"` (statusbar.py:127), which writes `nan`.
    v.set_image1((1, 1), &[f32::NAN]).unwrap();
    assert_eq!(v.status_bar_texts(Some([0.5, 0.5])), na("nan", "7.000000"));
}

/// silx places the separator at an integer pixel (`int(pos)`, initially
/// `shape // 2`): on 5 columns the centre line shows 2 columns of A.
#[test]
fn the_centred_separator_truncates_to_a_whole_pixel() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut v = CompareImages::new(&rs, 0);
    v.set_image1((5, 3), &[0.0; 15]).unwrap();
    v.set_image2((5, 3), &[1.0; 15]).unwrap();
    let (px, ..) = v.displayed_rgba();
    let a_columns = (0..5).filter(|&c| px[c][0] == 0).count();
    assert_eq!(a_columns, 2);
    v.set_mode(CompareMode::SplitHorizontal);
    let (px, ..) = v.displayed_rgba();
    let a_rows = (0..3).filter(|&r| px[r * 5][0] == 0).count();
    assert_eq!(a_rows, 1);
}

/// silx `CompareImages.__init__`: `setAxesDisplayed(False)` and the axes are
/// labelled "Columns" and "Rows".
#[test]
fn the_plot_hides_its_axes_and_labels_columns_and_rows() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let v = CompareImages::new(&rs, 0);
    assert!(!v.plot().axes_displayed());
    assert_eq!(v.graph_x_label(), Some("Columns"));
    assert_eq!(v.graph_y_label(rsplot::YAxis::Left), Some("Rows"));
}

/// silx `CompareImages.getColormap` is the shared, editable colormap the
/// toolbar's colormap action modifies: an edit changes what is displayed.
#[test]
fn an_in_place_colormap_edit_changes_the_displayed_image() {
    use rsplot::{Colormap, ColormapName};
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut v = CompareImages::new(&rs, 0);
    v.set_image1((2, 1), &[0.0, 1.0]).unwrap();
    v.set_image2((2, 1), &[0.0, 1.0]).unwrap();
    v.set_mode(CompareMode::OnlyA);
    let before = v.displayed_rgba().0;
    assert_eq!(before[1], [255, 255, 255, 255]);
    *v.colormap_mut() = Colormap::autoscale(ColormapName::Viridis);
    let after = v.displayed_rgba().0;
    assert_ne!(before, after);
    assert_eq!(after[0], v.colormap().resolve(&[0.0, 1.0]).color_at(0.0));
}

/// The toolbar's colormap button opens the dialog on the shared colormap, and
/// an edit there reaches `CompareImages::colormap`.
#[test]
fn the_colormap_dialog_edits_the_compare_colormap() {
    use egui_kittest::kittest::Queryable;
    use egui_kittest::{Harness, wgpu::WgpuTestRenderer};
    use rsplot::Normalization;
    use std::{cell::RefCell, rc::Rc};
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut v = CompareImages::new(&rs, 0);
    v.set_image1((2, 1), &[1.0, 10.0]).unwrap();
    v.set_image2((2, 1), &[2.0, 20.0]).unwrap();
    let v = Rc::new(RefCell::new(v));
    let app = v.clone();
    let mut h = Harness::builder()
        .with_size(egui::vec2(900.0, 600.0))
        .with_pixels_per_point(1.0)
        .renderer(WgpuTestRenderer::from_render_state(rs.clone()))
        .build_ui(move |ui| {
            let mut v = app.borrow_mut();
            v.show_toolbar(ui);
            v.show(ui);
        });
    h.step();
    h.step();
    assert!(!v.borrow().colormap_dialog_open());
    h.get_by_label("Change colormap").click();
    h.run();
    assert!(v.borrow().colormap_dialog_open());
    h.get_by_label("Linear").click();
    h.run();
    h.get_by_label("Logarithmic").click();
    h.run();
    assert_eq!(v.borrow().colormap().normalization, Normalization::Log);
}

/// silx `ColormapAction._actionTriggered` (actions/control.py:408-421) updates
/// the dialog on every open, so images set while it was closed are binned.
#[test]
fn reopening_the_colormap_dialog_bins_the_current_images() {
    use egui_kittest::kittest::Queryable;
    use egui_kittest::{Harness, wgpu::WgpuTestRenderer};
    use std::{cell::RefCell, rc::Rc};
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut v = CompareImages::new(&rs, 0);
    v.set_mode(CompareMode::OnlyA);
    v.set_image1((2, 1), &[1.0, 10.0]).unwrap();
    let v = Rc::new(RefCell::new(v));
    let app = v.clone();
    let mut h = Harness::builder()
        .with_size(egui::vec2(900.0, 600.0))
        .with_pixels_per_point(1.0)
        .renderer(WgpuTestRenderer::from_render_state(rs.clone()))
        .build_ui(move |ui| {
            let mut v = app.borrow_mut();
            v.show_toolbar(ui);
            v.show(ui);
        });
    h.step();
    h.step();
    h.get_by_label("Change colormap").click();
    h.run();
    v.borrow_mut().set_colormap_dialog_open(false);
    h.run();
    v.borrow_mut().set_image1((2, 1), &[100.0, 200.0]).unwrap();
    h.run();
    v.borrow_mut().set_colormap_dialog_open(true);
    h.run();
    let view = v.borrow();
    let (_, edges) = view.colormap_dialog().histogram().unwrap();
    assert_eq!((edges[0], edges[edges.len() - 1]), (100.0, 200.0));
}

/// silx `VisualizationModeToolButton`: the menu order, tooltips and the
/// A/B/V/H/C/Y/W shortcuts.
#[test]
fn visualization_modes_follow_the_silx_menu() {
    use rsplot::egui::Key;
    let got: Vec<_> = CompareMode::MENU
        .iter()
        .map(|m| (m.tooltip(), m.shortcut()))
        .collect();
    assert_eq!(
        got,
        vec![
            ("Display the first image only", Key::A),
            ("Display the second image only", Key::B),
            ("Vertical compare mode", Key::V),
            ("Horizontal compare mode", Key::H),
            ("Blue/red compare mode (additive mode)", Key::C),
            ("Yellow/cyan compare mode (subtractive mode)", Key::Y),
            ("Raw A minus B compare mode", Key::W),
        ]
    );
    assert_eq!(
        CompareMode::MENU,
        [
            CompareMode::OnlyA,
            CompareMode::OnlyB,
            CompareMode::HalfHalf,
            CompareMode::SplitHorizontal,
            CompareMode::RedBlueGray,
            CompareMode::RedBlueGrayNeg,
            CompareMode::Subtract,
        ]
    );
}

#[test]
fn a_shortcut_key_selects_its_visualization_mode() {
    use egui_kittest::{Harness, wgpu::WgpuTestRenderer};
    use std::{cell::RefCell, rc::Rc};
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut v = CompareImages::new(&rs, 0);
    v.set_image1((2, 1), &[1.0, 10.0]).unwrap();
    v.set_image2((2, 1), &[2.0, 20.0]).unwrap();
    let v = Rc::new(RefCell::new(v));
    let app = v.clone();
    let mut h = Harness::builder()
        .with_size(egui::vec2(900.0, 600.0))
        .with_pixels_per_point(1.0)
        .renderer(WgpuTestRenderer::from_render_state(rs.clone()))
        .build_ui(move |ui| {
            let mut v = app.borrow_mut();
            v.show_toolbar(ui);
            v.show(ui);
        });
    h.step();
    for (key, mode) in [
        (egui::Key::B, CompareMode::OnlyB),
        (egui::Key::W, CompareMode::Subtract),
        (egui::Key::H, CompareMode::SplitHorizontal),
    ] {
        h.key_press(key);
        h.run();
        assert_eq!(v.borrow().mode(), mode, "{key:?}");
    }
}

/// silx has no split slider: the separator marker is the only control.
#[test]
fn the_toolbar_has_no_split_slider() {
    use egui_kittest::{Harness, kittest::Queryable, wgpu::WgpuTestRenderer};
    use std::{cell::RefCell, rc::Rc};
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut v = CompareImages::new(&rs, 0);
    v.set_image1((2, 1), &[1.0, 10.0]).unwrap();
    v.set_image2((2, 1), &[2.0, 20.0]).unwrap();
    let v = Rc::new(RefCell::new(v));
    let app = v.clone();
    let mut h = Harness::builder()
        .with_size(egui::vec2(900.0, 600.0))
        .with_pixels_per_point(1.0)
        .renderer(WgpuTestRenderer::from_render_state(rs.clone()))
        .build_ui(move |ui| {
            let mut v = app.borrow_mut();
            v.show_toolbar(ui);
            v.show(ui);
        });
    h.step();
    h.step();
    assert!(h.query_by_label("split").is_none());
    assert!(h.query_by_label_contains("split").is_none());
}

/// silx `_CompareImageItem._updateColormapRange`: a pinned range is moved
/// between the data of the two modes by mean and standard deviation when the
/// mode changes to or from A-B; an autoscaled bound stays autoscaled.
#[test]
fn a_pinned_range_follows_the_data_statistics_across_a_minus_b() {
    use rsplot::{Colormap, ColormapName};
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut v = CompareImages::new(&rs, 0);
    v.set_image1((4, 1), &[0.0, 1.0, 2.0, 3.0]).unwrap();
    v.set_image2((4, 1), &[0.0, 0.0, 0.0, 0.0]).unwrap();
    v.set_mode(CompareMode::OnlyA);
    *v.colormap_mut() = Colormap::new(ColormapName::Gray, 0.0, 3.0);

    let stats = |d: &[f64]| {
        let m = d.iter().sum::<f64>() / d.len() as f64;
        let s = (d.iter().map(|x| (x - m).powi(2)).sum::<f64>() / d.len() as f64).sqrt();
        (m, s)
    };
    let (m1, s1) = stats(&[0.0, 1.0, 2.0, 3.0, 0.0, 0.0, 0.0, 0.0]);
    let (m2, s2) = stats(&[0.0, 1.0, 2.0, 3.0]);
    v.set_mode(CompareMode::Subtract);
    let c = v.colormap();
    let near = |a: f64, b: f64| (a - b).abs() < 1e-9;
    assert!(near(c.vmin, (0.0 - m1) / s1 * s2 + m2), "{}", c.vmin);
    assert!(near(c.vmax, (3.0 - m1) / s1 * s2 + m2), "{}", c.vmax);

    // Subtract -> other mode transfers back; a mode change between two
    // non-A-B modes leaves the range alone.
    v.set_mode(CompareMode::OnlyB);
    assert!(near(v.colormap().vmin, 0.0) && near(v.colormap().vmax, 3.0));
    v.set_mode(CompareMode::OnlyA);
    assert!(near(v.colormap().vmin, 0.0) && near(v.colormap().vmax, 3.0));

    // An autoscaled bound stays autoscaled (silx `vmin is None`).
    *v.colormap_mut() = Colormap::autoscale(ColormapName::Gray);
    v.set_mode(CompareMode::Subtract);
    assert!(v.colormap().vmin_auto && v.colormap().vmax_auto);
}

/// silx seals the colormap on the finite values of both images
/// (`_getConcatenatedData`): NaN and infinities do not set the range.
#[test]
fn the_autoscale_ignores_non_finite_values() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut v = CompareImages::new(&rs, 0);
    v.set_image1((3, 1), &[0.0, f32::INFINITY, 4.0]).unwrap();
    v.set_image2((3, 1), &[f32::NAN, 2.0, f32::NEG_INFINITY])
        .unwrap();
    v.set_mode(CompareMode::OnlyA);
    let px = v.displayed_rgba().0;
    // Range [0, 4]: 4 -> white, 0 -> black.
    assert_eq!(px[0], [0, 0, 0, 255]);
    assert_eq!(px[2], [255, 255, 255, 255]);
}

const SCREEN: egui::Vec2 = egui::vec2(400.0, 300.0);
/// The status bar is the widget's bottom 26 px.
const BAR_TOP: f32 = SCREEN.y - 26.0;

fn show_frame(ctx: &egui::Context, v: &mut CompareImages) -> egui::FullOutput {
    let input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, SCREEN)),
        ..Default::default()
    };
    let mut out = ctx.run_ui(input, |ui| {
        v.show(ui);
    });
    out.textures_delta.clear();
    out
}

/// silx `CompareImagesStatusBar` draws each field in a sunken `WinPanel`
/// `QFrame`: a bevel of four edge lines per panel, with no gap between them.
#[test]
fn status_bar_fields_sit_in_sunken_panels() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut v = CompareImages::new(&rs, 0);
    v.set_image1((2, 2), &[1.0, 2.0, 3.0, 4.0]).unwrap();
    let ctx = egui::Context::default();
    let out = show_frame(&ctx, &mut v);
    let rects: Vec<(egui::Rect, egui::Color32)> = out
        .shapes
        .iter()
        .filter_map(|s| match &s.shape {
            egui::epaint::Shape::Rect(r) => Some((r.rect, r.fill)),
            _ => None,
        })
        .filter(|(r, _)| r.min.y >= BAR_TOP)
        .collect();
    // Qt `QFrame.WinPanel` + `Sunken` on a 239 panel, measured on silx's
    // render: outer top/left 2/3, inner top/left 100/202, inner
    // bottom/right 100/118, outer bottom/right `lighter(150)`.
    let bg = ctx.global_style().visuals.panel_fill;
    let f = |num: u32, den: u32| {
        let c = |v: u8| ((u32::from(v) * num + den / 2) / den).min(255) as u8;
        egui::Color32::from_rgb(c(bg.r()), c(bg.g()), c(bg.b()))
    };
    for (num, den) in [(2, 3), (100, 202), (100, 118), (3, 2)] {
        let want = f(num, den);
        assert!(
            rects.iter().any(|(_, c)| *c == want),
            "no frame strip of {want:?}"
        );
    }
    // Two fields (no transformation outside AUTO): each frame is 21 px tall
    // and the second starts 6 px after the first.
    let outer: Vec<egui::Rect> = rects
        .iter()
        .filter(|(_, c)| *c == f(2, 3))
        .map(|(r, _)| *r)
        .collect();
    let tops: Vec<&egui::Rect> = outer
        .iter()
        .filter(|r| r.height() == 1.0 && r.width() > 1.0)
        .collect();
    assert_eq!(tops.len(), 2, "{outer:?}");
    let all_left = rects.iter().map(|(r, _)| r.min.x).fold(f32::MAX, f32::min);
    let all_top = rects.iter().map(|(r, _)| r.min.y).fold(f32::MAX, f32::min);
    let all_bottom = rects.iter().map(|(r, _)| r.max.y).fold(f32::MIN, f32::max);
    assert_eq!(all_bottom - all_top, 21.0);
    // `QStatusBar::reformat`: fields 3 px below the bar's top and 2 px from its
    // left, the 26 px bar at the widget's bottom.
    assert_eq!((all_left, all_top), (2.0, BAR_TOP + 3.0));
    let (first, second) = (tops[0], tops[1]);
    let gap = second.min.x - first.max.x;
    assert_eq!(gap, 6.0, "{first:?} {second:?}");
}

/// silx `_formatData`: an RGBA pixel reads `R:%d G:%d B:%d A:%d`, not its
/// luminosity.
#[test]
fn status_bar_shows_rgba_pixels_as_channels() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut v = CompareImages::new(&rs, 0);
    v.set_image1_rgba((1, 1), &[[10, 20, 30, 255]]).unwrap();
    v.set_image2_rgba((1, 1), &[[1, 2, 3, 4]]).unwrap();
    assert_eq!(
        v.status_bar_texts(Some([0.5, 0.5])),
        (
            "ImageA: R:10 G:20 B:30 A:255".to_owned(),
            "ImageB: R:1 G:2 B:3 A:4".to_owned()
        )
    );
}

/// silx `_formatData`: an integer pixel reads `%d`, past what `f32` holds.
#[test]
fn status_bar_shows_integer_pixels_whole() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut v = CompareImages::new(&rs, 0);
    v.set_image1_int((1, 1), &[16_777_217]).unwrap();
    v.set_image2_int((1, 1), &[-3]).unwrap();
    assert_eq!(
        v.status_bar_texts(Some([0.5, 0.5])),
        ("ImageA: 16777217".to_owned(), "ImageB: -3".to_owned())
    );
    // Setting floats again drops the integers.
    v.set_image1((1, 1), &[2.0]).unwrap();
    assert_eq!(v.status_bar_texts(Some([0.5, 0.5])).0, "ImageA: 2.000000");
}

/// silx `CompareImagesStatusBar` puts `getRawPixelData`'s string (`No image
/// A`/`No image B`) in the field's tooltip; a position off the image has none.
#[test]
fn status_bar_tooltips_name_a_missing_image() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut v = CompareImages::new(&rs, 0);
    let none = |a: &str, b: &str| (a.to_owned(), b.to_owned());
    assert_eq!(v.status_bar_tooltips(None), none("", ""));
    v.set_image1((1, 1), &[1.0]).unwrap();
    assert_eq!(
        v.status_bar_tooltips(Some([0.5, 0.5])),
        none("", "No image B")
    );
    assert_eq!(
        v.status_bar_tooltips(Some([5.5, 0.5])),
        none("", "No image B")
    );
    v.set_image2((1, 1), &[2.0]).unwrap();
    assert_eq!(v.status_bar_tooltips(Some([5.5, 0.5])), none("", ""));
}

/// silx `getRawPixelData` answers `"Not implemented with sift"` for image B in
/// AUTO alignment, so the status bar shows `ImageB: NA` with that tooltip; a
/// missing image B still wins with `No image B`.
#[test]
fn status_bar_b_is_not_implemented_with_sift_in_auto() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut v = CompareImages::new(&rs, 0);
    v.set_image1((1, 1), &[1.0]).unwrap();
    v.set_alignment(rsplot::CompareAlignment::Auto);
    assert_eq!(v.status_bar_tooltips(Some([0.5, 0.5])).1, "No image B");
    v.set_image2((1, 1), &[2.0]).unwrap();
    v.set_alignment(rsplot::CompareAlignment::Auto);
    let (a, b) = v.status_bar_texts(Some([0.5, 0.5]));
    assert_eq!(a, "ImageA: 1.000000");
    assert_eq!(b, "ImageB: NA");
    assert_eq!(
        v.status_bar_tooltips(Some([0.5, 0.5])).1,
        "Not implemented with sift"
    );
    assert_eq!(v.status_bar_tooltips(None).1, "");
}

/// `QLabel` hints in the status bar (qtgeom/compare_images.txt): "ImageA: NA"
/// is 77 px wide, whole pixels, in Qt's desktop font
/// (Noto Sans 9 pt, 12 px).
#[test]
fn status_bar_labels_take_their_qt_size_hints() {
    let Ok(noto) = std::fs::read("/usr/share/fonts/truetype/noto/NotoSans-Regular.ttf") else {
        eprintln!("Noto Sans is not installed; skipped");
        return;
    };
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut v = CompareImages::new(&rs, 0);
    let ctx = egui::Context::default();
    let mut defs = egui::FontDefinitions::default();
    defs.font_data.insert(
        "noto".into(),
        std::sync::Arc::new(egui::FontData::from_owned(noto)),
    );
    defs.families
        .get_mut(&egui::FontFamily::Proportional)
        .unwrap()
        .insert(0, "noto".into());
    ctx.set_fonts(defs);
    ctx.all_styles_mut(|s| {
        for style in [egui::TextStyle::Body, egui::TextStyle::Button] {
            s.text_styles.get_mut(&style).unwrap().size = 12.0;
        }
    });
    show_frame(&ctx, &mut v);
    let out = show_frame(&ctx, &mut v);
    let bg = ctx.global_style().visuals.panel_fill;
    let outer = egui::Color32::from_rgb(
        ((u32::from(bg.r()) * 2 + 1) / 3) as u8,
        ((u32::from(bg.g()) * 2 + 1) / 3) as u8,
        ((u32::from(bg.b()) * 2 + 1) / 3) as u8,
    );
    let tops: Vec<egui::Rect> = out
        .shapes
        .iter()
        .filter_map(|s| match &s.shape {
            egui::epaint::Shape::Rect(r)
                if r.fill == outer && r.rect.height() == 1.0 && r.rect.min.y >= BAR_TOP =>
            {
                Some(r.rect)
            }
            _ => None,
        })
        .filter(|r| r.width() > 1.0)
        .collect();
    let widths: Vec<f32> = tops.iter().map(|r| r.width()).collect();
    // `QLabel::sizeHint` uses `boundingRect(..).width()`: "ImageB: NA" is 68 px
    // of text, so 78 with the frame and indent; the 6 px gap puts x at 2, 85.
    assert_eq!(widths[0], 77.0, "{tops:?}");
    assert_eq!(widths[1], 78.0, "{tops:?}");
    assert_eq!(tops[1].min.x - tops[0].max.x, 6.0);
    // The 17 px text rect is 2 px inside the 21 px field, so the baseline sits
    // 2 px plus Qt's 13 px ascent under its top.
    let baselines: Vec<f32> = out
        .shapes
        .iter()
        .filter_map(|s| match &s.shape {
            egui::epaint::Shape::Text(t) if t.pos.y >= BAR_TOP => {
                Some(t.pos.y + t.galley.rows[0].pos.y + t.galley.rows[0].glyphs[0].pos.y)
            }
            _ => None,
        })
        .collect();
    assert_eq!(baselines, [tops[0].min.y + 15.0; 2]);
}
