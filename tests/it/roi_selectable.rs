//! ROI `setSelectable` and `setFocusProxy` (silx `_roi_base.py`,
//! `RegionOfInterestManager.setCurrentRoi` and `_plotSignals`).

use std::cell::RefCell;
use std::rc::Rc;

use egui_kittest::Harness;
use egui_kittest::wgpu::{WgpuTestRenderer, create_render_state, default_wgpu_setup};
use rsplot::egui;
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{ItemChangedType, PlotEvent, PlotWidget, Roi, YAxis};

fn rect(x: f64) -> Roi {
    Roi::Rect {
        x: (x, x + 1.0),
        y: (0.0, 1.0),
    }
}

fn plot() -> PlotWidget {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    PlotWidget::new(&rs, 0)
}

#[test]
fn make_current_follows_the_focus_proxy() {
    let mut p = plot();
    for x in [0.0, 2.0, 4.0] {
        p.add_roi(rect(x));
    }
    assert!(p.set_roi_focus_proxy(0, Some(2)));
    assert_eq!(p.roi_focus_proxy(0), Some(2));
    p.drain_events();
    p.set_current_roi(Some(0));
    assert_eq!(p.current_roi(), Some(2));
    assert!(p.rois()[2].selected && !p.rois()[0].selected);
    assert!(p.drain_events().iter().any(|e| matches!(
        e,
        PlotEvent::CurrentRoiChanged {
            previous: None,
            current: Some(2)
        }
    )));
    // Proxy chains are followed to their end.
    assert!(p.set_roi_focus_proxy(2, Some(1)));
    p.set_current_roi(Some(0));
    assert_eq!(p.current_roi(), Some(1));
}

#[test]
fn a_focus_proxy_cycle_is_rejected() {
    let mut p = plot();
    p.add_roi(rect(0.0));
    p.add_roi(rect(2.0));
    assert!(p.set_roi_focus_proxy(0, Some(1)));
    assert!(!p.set_roi_focus_proxy(1, Some(0)));
    assert!(!p.set_roi_focus_proxy(0, Some(0)));
    assert!(!p.set_roi_focus_proxy(0, Some(5)));
    assert_eq!(p.roi_focus_proxy(1), None);
    // Removing the proxy.
    assert!(p.set_roi_focus_proxy(0, None));
    assert_eq!(p.roi_focus_proxy(0), None);
}

#[test]
fn the_focus_proxy_keeps_its_target_across_insertion_and_removal() {
    let mut p = plot();
    for x in [0.0, 2.0, 4.0] {
        p.add_roi(rect(x));
    }
    p.set_roi_focus_proxy(0, Some(2));
    p.add_roi_at(0, rect(9.0));
    // The proxying ROI is now 1, its target 3.
    assert_eq!(p.roi_focus_proxy(1), Some(3));
    p.remove_roi(0);
    assert_eq!(p.roi_focus_proxy(0), Some(2));
    // The target goes away: the proxy is dropped (silx weakref dies).
    p.remove_roi(2);
    assert_eq!(p.roi_focus_proxy(0), None);
}

#[test]
fn set_roi_selectable_emits_item_changed_once_per_change() {
    let mut p = plot();
    p.add_roi(rect(0.0));
    assert!(!p.roi_selectable(0));
    p.drain_events();
    p.set_roi_selectable(0, true);
    p.set_roi_selectable(0, true);
    assert!(p.roi_selectable(0));
    let n = p
        .drain_events()
        .iter()
        .filter(|e| {
            matches!(
                e,
                PlotEvent::RoiItemChanged {
                    index: 0,
                    change: ItemChangedType::Selectable
                }
            )
        })
        .count();
    assert_eq!(n, 1);
}

fn click_plot() -> (Rc<RefCell<PlotWidget>>, Harness<'static>) {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut plot = PlotWidget::new(&rs, 0);
    plot.set_limits(0.0, 10.0, 0.0, 10.0, None);
    plot.add_roi(Roi::Rect {
        x: (1.0, 4.0),
        y: (1.0, 9.0),
    });
    plot.add_roi(Roi::Rect {
        x: (6.0, 9.0),
        y: (1.0, 9.0),
    });
    let app = Rc::new(RefCell::new(plot));
    let app_ui = app.clone();
    let mut harness = Harness::builder()
        .with_size(egui::vec2(400.0, 400.0))
        .with_pixels_per_point(1.0)
        .renderer(WgpuTestRenderer::from_render_state(rs))
        .build_ui(move |ui| {
            app_ui.borrow_mut().show(ui);
        });
    harness.step();
    harness.step();
    (app, harness)
}

fn click(app: &Rc<RefCell<PlotWidget>>, h: &mut Harness<'static>, x: f64, y: f64) {
    let p = app
        .borrow()
        .data_to_pixel(x, y, YAxis::Left)
        .expect("transform cached");
    h.hover_at(p);
    h.step();
    h.drag_at(p);
    h.step();
    h.drop_at(p);
    h.step();
    h.step();
}

#[test]
fn a_click_selects_only_a_selectable_roi() {
    let (app, mut h) = click_plot();
    click(&app, &mut h, 7.5, 5.0);
    assert_eq!(app.borrow().current_roi(), None, "not selectable yet");

    app.borrow_mut().set_roi_selectable(1, true);
    click(&app, &mut h, 7.5, 5.0);
    assert_eq!(app.borrow().current_roi(), Some(1));

    // A click on empty space keeps the selection (silx `_plotSignals` returns
    // early when no ROI is hit).
    click(&app, &mut h, 5.0, 9.8);
    assert_eq!(app.borrow().current_roi(), Some(1));

    // A selectable ROI proxying a non-selectable one selects the target.
    app.borrow_mut().set_roi_selectable(0, true);
    app.borrow_mut().set_roi_focus_proxy(0, Some(1));
    app.borrow_mut().set_current_roi(None);
    click(&app, &mut h, 2.5, 5.0);
    assert_eq!(app.borrow().current_roi(), Some(1));
}
