//! silx `_ItemsSelection`: the current item is the most recently activated
//! one (or any item set with `setCurrentItem`), the selected items are the
//! active-item history, newest first, with a non-active current item in front.

use egui_kittest::wgpu::{create_render_state, default_wgpu_setup};
use rsplot::egui::Color32;
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{Colormap, ColormapName, Marker, PlotEvent, PlotWidget};

fn plot() -> PlotWidget {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    PlotWidget::new(&rs, 0)
}

#[test]
fn selected_items_are_the_active_history_newest_first() {
    let mut p = plot();
    let c = p.add_curve(&[0.0, 1.0], &[0.0, 1.0], Color32::RED);
    let i = p.add_image(2, 2, &[0.0; 4], Colormap::new(ColormapName::Gray, 0.0, 1.0));
    // The lone image auto-activated; nothing else is active yet.
    assert_eq!(p.current_item(), Some(i));
    assert_eq!(p.selected_items(), vec![i]);
    p.set_active_curve(Some(c));
    assert_eq!(p.current_item(), Some(c));
    assert_eq!(p.selected_items(), vec![c, i]);
    p.set_active_curve(None);
    assert_eq!(p.current_item(), Some(i), "falls back to the most recent");
    assert_eq!(p.selected_items(), vec![i]);
}

#[test]
fn set_current_item_syncs_the_active_slot_and_accepts_inactive_kinds() {
    let mut p = plot();
    let c = p.add_curve(&[0.0, 1.0], &[0.0, 1.0], Color32::RED);
    let m = p.add_marker_data(&Marker::hline(1.0));
    assert!(p.set_current_item(Some(c)));
    assert_eq!(p.active_curve(), Some(c));
    assert!(p.set_current_item(Some(m)));
    assert_eq!(p.current_item(), Some(m));
    assert_eq!(p.active_curve(), Some(c), "a marker has no active slot");
    assert_eq!(p.selected_items(), vec![m, c]);
    assert!(p.set_current_item(None));
    assert_eq!(p.current_item(), None);
    assert_eq!(p.active_curve(), None, "None clears every active slot");
    assert!(p.selected_items().is_empty());
}

#[test]
fn current_and_selected_changes_are_events() {
    let mut p = plot();
    let c = p.add_curve(&[0.0, 1.0], &[0.0, 1.0], Color32::RED);
    p.drain_events();
    p.set_active_curve(Some(c));
    let ev = p.drain_events();
    assert!(ev.contains(&PlotEvent::CurrentItemChanged {
        previous: None,
        current: Some(c)
    }));
    assert!(ev.contains(&PlotEvent::SelectedItemsChanged));
    p.set_current_item(Some(c));
    assert!(
        p.drain_events().is_empty(),
        "setting the same item is a no-op"
    );
}

#[test]
fn removing_the_current_item_clears_it() {
    let mut p = plot();
    let m = p.add_marker_data(&Marker::hline(1.0));
    assert!(p.set_current_item(Some(m)));
    p.remove(m);
    assert_eq!(p.current_item(), None);
    assert!(p.selected_items().is_empty());
}
