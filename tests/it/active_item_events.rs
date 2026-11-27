//! silx `_setActiveItem` notifies `activeCurveChanged` with `updated`
//! (False when the item is already active), and `removeItem` deactivates the
//! item before `sigItemRemoved`.

use egui_kittest::wgpu::{create_render_state, default_wgpu_setup};
use rsplot::egui::Color32;
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{PlotEvent, PlotWidget};

fn plot() -> PlotWidget {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    PlotWidget::new(&rs, 0)
}

fn active_events(p: &mut PlotWidget) -> Vec<(bool, Option<u64>)> {
    p.drain_events()
        .into_iter()
        .filter_map(|e| match e {
            PlotEvent::ActiveItemChanged {
                updated, current, ..
            } => Some((updated, current)),
            _ => None,
        })
        .collect()
}

#[test]
fn reactivating_the_active_curve_notifies_with_updated_false() {
    let mut p = plot();
    let c = p.add_curve(&[0.0, 1.0], &[0.0, 1.0], Color32::RED);
    p.set_active_curve(Some(c));
    p.drain_events();
    p.set_active_curve(Some(c));
    assert_eq!(active_events(&mut p), vec![(false, Some(c))]);
}

#[test]
fn activating_another_curve_notifies_with_updated_true() {
    let mut p = plot();
    let a = p.add_curve(&[0.0, 1.0], &[0.0, 1.0], Color32::RED);
    let b = p.add_curve(&[0.0, 1.0], &[0.0, 1.0], Color32::BLUE);
    p.set_active_curve(Some(a));
    p.drain_events();
    p.set_active_curve(Some(b));
    assert_eq!(active_events(&mut p), vec![(true, Some(b))]);
}

#[test]
fn clearing_an_empty_slot_does_not_notify() {
    let mut p = plot();
    p.drain_events();
    p.set_active_curve(None);
    assert!(active_events(&mut p).is_empty());
}

#[test]
fn removing_the_active_curve_deactivates_it_before_item_removed() {
    let mut p = plot();
    let c = p.add_curve(&[0.0, 1.0], &[0.0, 1.0], Color32::RED);
    p.set_active_curve(Some(c));
    p.drain_events();
    p.remove(c);
    let order: Vec<&str> = p
        .drain_events()
        .iter()
        .filter_map(|e| match e {
            PlotEvent::ItemAboutToBeRemoved { .. } => Some("about"),
            PlotEvent::ActiveItemChanged { .. } => Some("active"),
            PlotEvent::ItemRemoved { .. } => Some("removed"),
            _ => None,
        })
        .collect();
    assert_eq!(order, ["about", "active", "removed"]);
}

#[test]
fn clearing_curves_deactivates_each_before_its_removal() {
    let mut p = plot();
    let a = p.add_curve(&[0.0, 1.0], &[0.0, 1.0], Color32::RED);
    let _b = p.add_curve(&[0.0, 1.0], &[0.0, 1.0], Color32::BLUE);
    p.set_active_curve(Some(a));
    p.drain_events();
    p.clear_curves();
    let order: Vec<&str> = p
        .drain_events()
        .iter()
        .filter_map(|e| match e {
            PlotEvent::ItemAboutToBeRemoved { .. } => Some("about"),
            PlotEvent::ActiveItemChanged { .. } => Some("active"),
            PlotEvent::ItemRemoved { .. } => Some("removed"),
            _ => None,
        })
        .collect();
    assert_eq!(order, ["about", "active", "removed", "about", "removed"]);
}
