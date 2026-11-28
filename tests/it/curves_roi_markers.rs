//! Curves ROIs are drawn as silx's `_RoiMarkerHandler` does: per ROI a "min"
//! and a "max" X marker (ICR black and fixed, the others blue and draggable)
//! and an optional yellow "middle" marker that translates the ROI; dragging a
//! marker updates the ROI (silx `_handleROIMarkerEvent`).

use egui_kittest::Harness;
use egui_kittest::wgpu::{WgpuTestRenderer, create_render_state, default_wgpu_setup};
use rsplot::egui;
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{Plot1D, Roi};
use std::cell::RefCell;
use std::rc::Rc;

fn harness() -> (Rc<RefCell<Plot1D>>, Harness<'static>) {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let p = Rc::new(RefCell::new(Plot1D::new(&rs, 0)));
    let renderer = WgpuTestRenderer::from_render_state(rs);
    let pc = p.clone();
    let h = Harness::builder()
        .with_size(egui::vec2(1400.0, 600.0))
        .renderer(renderer)
        .build_ui(move |ui| {
            pc.borrow_mut().show_with_toolbar(ui);
        });
    (p, h)
}

fn setup() -> (Rc<RefCell<Plot1D>>, Harness<'static>) {
    let (p, mut h) = harness();
    let x: Vec<f64> = (0..10).map(f64::from).collect();
    let y: Vec<f64> = x.iter().map(|v| v * 2.0).collect();
    {
        let mut p = p.borrow_mut();
        let curve = p.add_curve_with_legend(&x, &y, egui::Color32::RED, "c");
        p.set_active_curve(Some(curve));
        p.set_curves_roi_open(true);
        p.add_curves_roi();
    }
    h.run();
    (p, h)
}

fn x_of(p: &Plot1D, h: rsplot::ItemHandle) -> f64 {
    p.marker_position(h).unwrap().0
}

#[test]
fn a_roi_has_min_max_markers_named_and_coloured_like_silx() {
    let (p, _h) = setup();
    let p = p.borrow();
    // ROI 0 is ICR (black, fixed); ROI 1 is "newroi 1" (selected, blue).
    let icr = p.curves_roi_markers(0).unwrap();
    let r = p.curves_roi_markers(1).unwrap();
    let m = |h| p.marker(h).unwrap().clone();
    assert_eq!(m(r.min).text.as_deref(), Some("newroi 1 min"));
    assert_eq!(m(r.max).text.as_deref(), Some("newroi 1 max"));
    assert_eq!(m(r.min).color, egui::Color32::BLUE);
    assert!(m(r.min).is_draggable && m(r.max).is_draggable);
    assert_eq!(m(icr.min).color, egui::Color32::BLACK);
    assert!(!m(icr.min).is_draggable);
    // Only the selected ROI shows its markers; the band is not drawn.
    assert!(p.is_item_visible(r.min) && p.is_item_visible(r.max));
    assert!(!p.is_item_visible(icr.min));
    assert!(p.rois().iter().all(|r| !r.visible));
    assert_eq!(x_of(&p, r.min), 2.25);
}

#[test]
fn dragging_a_marker_updates_the_roi_and_the_table() {
    let (p, mut h) = setup();
    let r = p.borrow().curves_roi_markers(1).unwrap();
    p.borrow_mut().set_marker_position(r.min, 3.0, 0.0);
    h.run();
    let p = p.borrow();
    assert_eq!(p.rois()[1].roi, Roi::VRange { x: (3.0, 6.75) });
    assert_eq!(p.curves_roi_widget().rows()[1].from, 3.0);
}

#[test]
fn the_middle_marker_is_off_by_default_and_translates_the_roi() {
    let (p, mut h) = setup();
    assert!(!p.borrow().middle_roi_marker_flag());
    let r = p.borrow().curves_roi_markers(1).unwrap();
    assert!(!p.borrow().is_item_visible(r.middle));
    p.borrow_mut().set_middle_roi_marker_flag(true);
    h.run();
    {
        let p = p.borrow();
        assert!(p.is_item_visible(r.middle));
        assert_eq!(p.marker(r.middle).unwrap().color, egui::Color32::YELLOW);
        // ICR is not draggable, so it never shows a middle marker.
        let icr = p.curves_roi_markers(0).unwrap();
        assert!(!p.is_item_visible(icr.middle));
    }
    // Middle of (2.25, 6.75) is 4.5: dragging it to 5.5 shifts both limits by 1.
    p.borrow_mut().set_marker_position(r.middle, 5.5, 0.0);
    h.run();
    let p = p.borrow();
    assert_eq!(p.rois()[1].roi, Roi::VRange { x: (3.25, 7.75) });
    assert_eq!(x_of(&p, r.min), 3.25);
}

#[test]
fn a_table_change_moves_the_markers() {
    let (p, mut h) = setup();
    p.borrow_mut().rois_mut()[1].roi = Roi::VRange { x: (1.0, 2.0) };
    h.run();
    let p = p.borrow();
    let r = p.curves_roi_markers(1).unwrap();
    assert_eq!((x_of(&p, r.min), x_of(&p, r.max)), (1.0, 2.0));
}
