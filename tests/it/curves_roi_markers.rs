//! Curves ROIs are drawn as silx's `_RoiMarkerHandler` does: per ROI a "min"
//! and a "max" X marker (ICR black and fixed, the others blue and draggable)
//! and an optional yellow "middle" marker that translates the ROI; dragging a
//! marker updates the ROI (silx `_handleROIMarkerEvent`).

use egui_kittest::Harness;
use egui_kittest::wgpu::{WgpuTestRenderer, create_render_state, default_wgpu_setup};
use rsplot::Plot1D;
use rsplot::egui;
use rsplot::egui_wgpu::RendererOptions;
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
    assert_eq!(x_of(&p, r.min), 2.25);
}

#[test]
fn dragging_a_marker_updates_the_roi_and_the_table() {
    let (p, mut h) = setup();
    let r = p.borrow().curves_roi_markers(1).unwrap();
    p.borrow_mut().set_marker_position(r.min, 3.0, 0.0);
    h.run();
    let p = p.borrow();
    let row = &p.curves_roi_widget().rows()[1];
    assert_eq!((row.from, row.to), (3.0, 6.75));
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
    let row = &p.curves_roi_widget().rows()[1];
    assert_eq!((row.from, row.to), (3.25, 7.75));
    assert_eq!(x_of(&p, r.min), 3.25);
}

fn press(pos: egui::Pos2, pressed: bool) -> egui::Event {
    egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::default(),
    }
}

/// A real press / move / release on the min marker moves the ROI's `from`
/// and the table row (silx `markerMoved` → `_handleROIMarkerEvent`).
#[test]
fn a_pointer_drag_of_the_min_marker_updates_from_and_the_table() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut p = Plot1D::new(&rs, 0);
    let x: Vec<f64> = (0..10).map(f64::from).collect();
    let curve = p.add_curve_with_legend(&x, &x, egui::Color32::RED, "c");
    p.set_active_curve(Some(curve));
    p.set_graph_x_limits(0.0, 10.0);
    p.set_curves_roi_open(true);
    p.add_curves_roi();
    let ctx = egui::Context::default();
    let mut time = 0.0;
    let mut frame = |p: &mut Plot1D, events: Vec<egui::Event>| {
        time += 0.05;
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(900.0, 600.0),
            )),
            events,
            time: Some(time),
            ..Default::default()
        };
        let mut out = ctx.run_ui(raw, |ui| {
            p.show_with_toolbar(ui);
        });
        out.textures_delta.clear();
    };
    frame(&mut p, vec![]);
    frame(&mut p, vec![]);
    let min = p.curves_roi_markers(1).unwrap().min;
    let (x0, _) = p.marker_position(min).unwrap();
    assert_eq!(x0, 2.5);
    let from = p.data_to_pixel(x0, 5.0, rsplot::YAxis::Left).unwrap();
    let to = p.data_to_pixel(4.0, 5.0, rsplot::YAxis::Left).unwrap();
    frame(&mut p, vec![egui::Event::PointerMoved(from)]);
    frame(&mut p, vec![press(from, true)]);
    frame(&mut p, vec![egui::Event::PointerMoved(to)]);
    frame(&mut p, vec![press(to, false)]);
    frame(&mut p, vec![]);
    let row = &p.curves_roi_widget().rows()[1];
    assert!((row.from - 4.0).abs() < 0.05, "{}", row.from);
    assert_eq!(row.to, 7.5);
}

/// silx keeps curves ROIs out of the plot's ROI manager: markers are their
/// only presence in the plot.
#[test]
fn curves_rois_are_not_in_the_plots_roi_list() {
    let (p, _h) = setup();
    let p = p.borrow();
    assert!(p.rois().is_empty());
    assert_eq!(p.curves_roi_widget().rows().len(), 2);
}

/// silx `ROITable._itemChanged`: editing From / To / name in the table
/// changes the ROI and moves its markers.
#[test]
fn a_table_edit_changes_the_roi_and_moves_the_markers() {
    use rsplot::CurvesRoiColumn as C;
    let (p, mut h) = setup();
    p.borrow_mut()
        .curves_roi_widget_mut()
        .commit_edit(1, C::From, "1.0");
    p.borrow_mut()
        .curves_roi_widget_mut()
        .commit_edit(1, C::To, "2.0");
    p.borrow_mut()
        .curves_roi_widget_mut()
        .commit_edit(1, C::Roi, "peak");
    h.run();
    h.run();
    let p = p.borrow();
    let r = p.curves_roi_markers(1).unwrap();
    assert_eq!((x_of(&p, r.min), x_of(&p, r.max)), (1.0, 2.0));
    assert_eq!(p.marker(r.min).unwrap().text.as_deref(), Some("peak min"));
    let row = &p.curves_roi_widget().rows()[1];
    assert_eq!((row.from, row.to, row.label.as_str()), (1.0, 2.0, "peak"));
}
