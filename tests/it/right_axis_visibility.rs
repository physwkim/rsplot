//! silx keeps right-axis limits always (`PlotWidget.__init__` 0..100) and
//! draws the right axis only while an item is on it (`BackendOpenGL`
//! `_plotFrame.isY2Axis`).

use rsplot::egui::Color32;
use rsplot::{Plot1D, YAxis};

#[test]
fn right_axis_is_drawn_while_an_item_is_on_it() {
    let rs = crate::gpu::render_state();
    rsplot::install(&rs);
    let mut plot = Plot1D::new(&rs, 0);
    assert!(!plot.plot().has_right_axis(), "empty plot");

    let h = plot.add_curve(&[0.0, 1.0], &[0.0, 1.0], Color32::RED);
    assert!(!plot.plot().has_right_axis(), "left curve");
    assert!(plot.set_curve_y_axis(h, YAxis::Right));
    assert!(plot.plot().has_right_axis(), "right curve");
    assert!(plot.set_curve_y_axis(h, YAxis::Left));
    assert!(!plot.plot().has_right_axis(), "moved back to the left");
    assert!(plot.set_curve_y_axis(h, YAxis::Right));
    assert!(plot.remove(h));
    assert!(!plot.plot().has_right_axis(), "right curve removed");
}
