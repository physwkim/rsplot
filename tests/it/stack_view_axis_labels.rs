//! silx `StackView` labels its axes "Columns" / "Rows" until the first stack
//! (StackView.py:263-264), then by dimension (`__updatePlotLabels`, :624).

use rsplot::{Colormap, StackView, YAxis};

#[test]
fn the_axes_are_labelled_by_dimension_from_the_first_stack() {
    let rs = crate::gpu::render_state();
    rsplot::install(&rs);
    let mut v = StackView::new(&rs, 0);
    assert_eq!(v.graph_x_label(), Some("Columns"));
    assert_eq!(v.graph_y_label(YAxis::Left), Some("Rows"));
    v.set_volume(vec![0.0; 40], [10, 2, 2], Colormap::viridis(0.0, 1.0))
        .unwrap();
    assert_eq!(v.graph_x_label(), Some("Dimension 2"));
    assert_eq!(v.graph_y_label(YAxis::Left), Some("Dimension 1"));
}
