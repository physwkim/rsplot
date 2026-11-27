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
