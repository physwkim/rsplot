//! silx `ScatterMaskToolsWidget.setSelectionMask` (ScatterMaskToolsWidget.py:213-247):
//! an empty scatter accepts a mask of any length; otherwise the length must
//! match the data.

use egui_kittest::wgpu::{create_render_state, default_wgpu_setup};
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{Colormap, ScatterView};

fn view() -> ScatterView {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    ScatterView::new(&rs, 0)
}

#[test]
fn empty_scatter_accepts_any_mask_length() {
    let mut v = view();
    v.set_data(&[], &[], &[], Colormap::viridis(0.0, 1.0))
        .unwrap();
    assert_eq!(v.set_selection_mask(&[1, 0, 1]).unwrap(), 3);
    assert_eq!(v.selection_mask(), &[1, 0, 1]);
}

#[test]
fn scatter_with_points_rejects_a_mismatched_mask() {
    let mut v = view();
    v.set_data(
        &[0.0, 1.0],
        &[0.0, 1.0],
        &[0.0, 1.0],
        Colormap::viridis(0.0, 1.0),
    )
    .unwrap();
    assert!(v.set_selection_mask(&[1, 0, 1]).is_err());
    assert_eq!(v.selection_mask(), &[0, 0]);
    assert_eq!(v.set_selection_mask(&[0, 1]).unwrap(), 2);
}

#[test]
fn scatter_item_exists_from_construction_and_survives_clear() {
    let mut v = view();
    let item = v.scatter_item();
    assert_eq!(v.item_legend(item), Some("scatter"));
    v.set_data(&[0.0], &[0.0], &[1.0], Colormap::viridis(0.0, 1.0))
        .unwrap();
    assert_eq!(v.scatter_item(), item);
    v.clear_data();
    assert_eq!(v.scatter_item(), item);
    assert_eq!(v.item_legend(item), Some("scatter"));
}

#[test]
fn clear_leaves_a_live_scatter_item_that_shows_new_data() {
    let mut v = view();
    v.set_data(&[0.0], &[0.0], &[1.0], Colormap::viridis(0.0, 1.0))
        .unwrap();
    v.clear();
    let item = v.scatter_item();
    assert_eq!(v.item_legend(item), Some("scatter"));
    v.set_data(
        &[0.0, 1.0],
        &[0.0, 1.0],
        &[1.0, 2.0],
        Colormap::viridis(0.0, 1.0),
    )
    .unwrap();
    assert_eq!(v.curve_data(item).map(|d| d.x.len()), Some(2));
}
