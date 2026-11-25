//! silx `StackView.getData` / `getColormap` / `scaleColormapRangeToStack`.

use egui_kittest::wgpu::{create_render_state, default_wgpu_setup};
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{AutoscaleMode, Colormap, StackView};

fn view() -> StackView {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    StackView::new(&rs, 0)
}

#[test]
fn get_data_is_none_until_a_stack_is_set() {
    assert!(view().get_data().is_none());
}

#[test]
fn get_data_returns_a_volume_as_it_was_set() {
    let mut v = view();
    let data: Vec<f32> = (0..24).map(|i| i as f32).collect();
    v.set_volume(data.clone(), [2, 3, 4], Colormap::viridis(0.0, 1.0))
        .unwrap();
    assert_eq!(v.get_data(), Some((data, [2, 3, 4])));
}

#[test]
fn get_data_flattens_frames_as_frames_height_width() {
    let mut v = view();
    v.set_stack(
        3,
        2,
        vec![vec![0.0; 6], vec![1.0; 6]],
        Colormap::viridis(0.0, 1.0),
    )
    .unwrap();
    let (data, shape) = v.get_data().unwrap();
    assert_eq!(shape, [2, 2, 3]);
    assert_eq!(data[..6], [0.0; 6]);
    assert_eq!(data[6..], [1.0; 6]);
}

#[test]
fn scale_colormap_range_to_stack_pins_the_stack_range() {
    let mut v = view();
    let data: Vec<f32> = (0..24).map(|i| i as f32).collect();
    v.set_volume(data, [2, 3, 4], Colormap::viridis(0.0, 1.0))
        .unwrap();
    v.scale_colormap_range_to_stack(AutoscaleMode::MinMax);
    let cm = v.colormap();
    assert_eq!((cm.vmin, cm.vmax), (0.0, 23.0));
}

#[test]
fn scale_colormap_range_without_a_stack_is_a_no_op() {
    let mut v = view();
    v.set_colormap(Colormap::viridis(5.0, 6.0));
    v.scale_colormap_range_to_stack(AutoscaleMode::MinMax);
    let cm = v.colormap();
    assert_eq!((cm.vmin, cm.vmax), (5.0, 6.0));
}
