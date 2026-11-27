//! `StatsWidget::ui` carries silx `_OptionsWidget`'s choices
//! (StatsWidget.py:1068-1170): exclusive "All items" / "Active items only"
//! and "Use the full data range" / "Use the visible data range", and the
//! update button only in manual mode. No GPU needed.

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use rsplot::{StatsInput, StatsWidget, UpdateMode};

fn harness(widget: std::rc::Rc<std::cell::RefCell<StatsWidget>>) -> Harness<'static> {
    let xs = [0.0, 1.0, 2.0];
    let ys = [1.0, 2.0, 3.0];
    Harness::new_ui(move |ui| {
        let inputs = [("c", StatsInput::Curve { xs: &xs, ys: &ys })];
        widget
            .borrow_mut()
            .ui(ui, &inputs, Some(((0.0, 2.0), (1.0, 3.0))));
    })
}

#[test]
fn item_selection_is_an_exclusive_all_or_active_choice() {
    let w = std::rc::Rc::new(std::cell::RefCell::new(StatsWidget::new()));
    let mut h = harness(w.clone());
    h.run();
    assert!(!w.borrow().display_only_active_item());
    h.get_by_label("Active items only").click();
    h.run();
    assert!(w.borrow().display_only_active_item());
    h.get_by_label("All items").click();
    h.run();
    assert!(!w.borrow().display_only_active_item());
}

#[test]
fn data_range_is_an_exclusive_full_or_visible_choice() {
    let w = std::rc::Rc::new(std::cell::RefCell::new(StatsWidget::new()));
    let mut h = harness(w.clone());
    h.run();
    assert!(!w.borrow().on_visible_data());
    h.get_by_label("Use the visible data range").click();
    h.run();
    assert!(w.borrow().on_visible_data());
    h.get_by_label("Use the full data range").click();
    h.run();
    assert!(!w.borrow().on_visible_data());
}

#[test]
fn update_button_shows_only_in_manual_mode() {
    let w = std::rc::Rc::new(std::cell::RefCell::new(StatsWidget::new()));
    let mut h = harness(w.clone());
    h.run();
    assert!(h.query_by_label("update statistics").is_none());
    w.borrow_mut().set_update_mode(UpdateMode::Manual);
    h.run();
    assert!(h.query_by_label("update statistics").is_some());
}
