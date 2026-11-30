//! silx `CompareImages` keeps a separate vline and hline position
//! (`__vline` / `__hline`); `centerLines` recentres both.

use egui_kittest::wgpu::{create_render_state, default_wgpu_setup};
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{CompareImages, CompareMode};

fn view() -> CompareImages {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut v = CompareImages::new(&rs, 0);
    v.set_image1((8, 4), &[0.0; 32]).unwrap();
    v.set_image2((8, 4), &[1.0; 32]).unwrap();
    v
}

#[test]
fn the_two_lines_hold_their_own_positions() {
    let mut v = view();
    v.set_vline_position(2);
    v.set_hline_position(3);
    v.set_mode(CompareMode::HalfHalf);
    assert_eq!(v.vline_position(), 2);
    v.set_mode(CompareMode::SplitHorizontal);
    assert_eq!(v.hline_position(), 3);
    v.set_mode(CompareMode::HalfHalf);
    assert_eq!(v.vline_position(), 2);
}

/// A new widget leaves both lines at 0 until `centerLines`
/// (CompareImages.py:309-325), so a split mode shows B alone.
#[test]
fn the_lines_start_at_zero() {
    let mut v = view();
    v.set_mode(CompareMode::SplitHorizontal);
    v.set_mode(CompareMode::HalfHalf);
    assert_eq!((v.vline_position(), v.hline_position()), (0, 0));
    let (pixels, ..) = v.displayed_rgba();
    assert!(pixels.iter().all(|&p| p == [255, 255, 255, 255]));
}

/// `centerLines` takes the middle of the data range, also before the first
/// frame.
#[test]
fn center_lines_takes_the_middle_of_the_data() {
    let mut v = view();
    v.set_image2((12, 6), &[1.0; 72]).unwrap();
    v.center_lines();
    assert_eq!((v.vline_position(), v.hline_position()), (6, 3));
}

/// A split mode draws nothing of a lone image A while its line is at 0, so
/// there is no data range to centre on; with no image A the constraint gives 0
/// (CompareImages.py:381-395).
#[test]
fn center_lines_without_something_to_centre_on_gives_zero() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut only_a = CompareImages::new(&rs, 0);
    only_a.set_image1((8, 4), &[0.0; 32]).unwrap();
    only_a.center_lines();
    assert_eq!((only_a.vline_position(), only_a.hline_position()), (0, 0));
    let mut only_b = CompareImages::new(&rs, 1);
    only_b.set_image2((8, 4), &[1.0; 32]).unwrap();
    only_b.set_vline_position(2);
    only_b.center_lines();
    assert_eq!((only_b.vline_position(), only_b.hline_position()), (0, 0));
}

#[test]
fn center_lines_recentres_both() {
    let mut v = view();
    v.set_vline_position(1);
    v.set_hline_position(3);
    v.set_mode(CompareMode::HalfHalf);
    v.center_lines();
    // Column 4 of 8: the left half is image A (black), the right one B.
    let (pixels, ..) = v.displayed_rgba();
    assert_eq!(pixels[3], [0, 0, 0, 255]);
    assert_eq!(pixels[4], [255, 255, 255, 255]);
}

#[test]
fn a_line_past_the_image_shows_all_of_a() {
    let mut v = view();
    v.set_vline_position(100);
    v.set_mode(CompareMode::HalfHalf);
    let (pixels, ..) = v.displayed_rgba();
    assert!(pixels.iter().all(|&p| p == [0, 0, 0, 255]));
}
