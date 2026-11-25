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
    v.set_vline_split(0.25);
    v.set_hline_split(0.75);
    v.set_mode(CompareMode::HalfHalf);
    assert_eq!(v.vline_split(), 0.25);
    v.set_mode(CompareMode::SplitHorizontal);
    assert_eq!(v.hline_split(), 0.75);
    v.set_mode(CompareMode::HalfHalf);
    assert_eq!(v.vline_split(), 0.25);
}

#[test]
fn center_lines_recentres_both() {
    let mut v = view();
    v.set_vline_split(0.1);
    v.set_hline_split(0.9);
    v.center_lines();
    assert_eq!((v.vline_split(), v.hline_split()), (0.5, 0.5));
}

#[test]
fn positions_are_clamped_to_the_image() {
    let mut v = view();
    v.set_vline_split(-1.0);
    v.set_hline_split(2.0);
    assert_eq!((v.vline_split(), v.hline_split()), (0.0, 1.0));
}
