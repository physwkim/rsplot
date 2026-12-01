//! silx `ImageView` defaults (ImageView.py, PlotWindow.py): a `PlotWindow`, not
//! a `Plot2D` — hidden colorbar, "X"/"Y" axis labels, keep-aspect off.

use rsplot::{ImageView, YAxis};

fn view() -> ImageView {
    let rs = crate::gpu::render_state();
    ImageView::new(&rs, 0)
}

#[test]
fn the_axis_labels_default_to_x_and_y() {
    let v = view();
    assert_eq!(v.image_plot().graph_x_label(), Some("X"));
    assert_eq!(v.image_plot().graph_y_label(YAxis::Left), Some("Y"));
}
