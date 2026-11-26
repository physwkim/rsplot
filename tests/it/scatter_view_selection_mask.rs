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
fn scatter_item_is_the_displayed_scatter() {
    let mut v = view();
    assert_eq!(v.scatter_item(), None);
    v.set_data(&[0.0], &[0.0], &[1.0], Colormap::viridis(0.0, 1.0))
        .unwrap();
    let item = v.scatter_item().expect("scatter after set_data");
    assert_eq!(v.item_legend(item), Some("scatter"));
    v.clear_data();
    assert_eq!(v.scatter_item(), None);
}
