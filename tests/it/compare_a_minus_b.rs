//! silx `COMPOSITE_A_MINUS_B`: the float `A - B` shown through the shared
//! colormap, autoscaled over the difference.

use egui_kittest::wgpu::{create_render_state, default_wgpu_setup};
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
