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
