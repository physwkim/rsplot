//! `StatsWidget::ui` carries silx `_OptionsWidget`'s choices
//! (StatsWidget.py:1068-1170): exclusive "All items" / "Active items only"
//! and "Use the full data range" / "Use the visible data range", and the
//! update button only in manual mode. No GPU needed.

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use rsplot::egui::accesskit::Role;
use rsplot::{StatsInput, StatsWidget, UpdateMode};

fn harness(widget: std::rc::Rc<std::cell::RefCell<StatsWidget>>) -> Harness<'static> {
    let xs = [0.0, 1.0, 2.0];
    let ys = [1.0, 2.0, 3.0];
    Harness::builder()
        .with_accessibility_check(false)
        .build_ui(move |ui| {
            let inputs = [("c", StatsInput::Curve { xs: &xs, ys: &ys })];
            widget
                .borrow_mut()
                .ui(ui, &inputs, &[], Some(((0.0, 2.0), (1.0, 3.0))));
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
    // silx's _OptionsWidget has no update-mode control, only the API.
    assert!(h.query_by_label("Auto update").is_none());
    w.borrow_mut().set_update_mode(UpdateMode::Manual);
    h.run();
    assert!(h.query_by_label("update statistics").is_some());
    assert!(h.query_by_label("Auto update").is_none());
}

use rsplot::widget::stats_widget::{BasicGridStatsWidget, BasicLineStatsWidget};
use std::cell::RefCell;
use std::rc::Rc;

const XS: [f64; 3] = [0.0, 1.0, 2.0];
const YS: [f64; 3] = [1.0, 2.0, 3.0];

fn grid_harness(w: Rc<RefCell<BasicGridStatsWidget>>) -> Harness<'static> {
    Harness::builder()
        .with_accessibility_check(false)
        .build_ui(move |ui| {
            let inputs = [("c", StatsInput::Curve { xs: &XS, ys: &YS })];
            w.borrow_mut().ui(ui, &inputs, &["c"], None);
        })
}

fn line_harness(w: Rc<RefCell<BasicLineStatsWidget>>) -> Harness<'static> {
    // the whole line, control included, must fit so the nodes are clickable
    Harness::builder()
        .with_accessibility_check(false)
        .with_size(rsplot::egui::vec2(1600.0, 100.0))
        .build_ui(move |ui| {
            let inputs = [("c", StatsInput::Curve { xs: &XS, ys: &YS })];
            w.borrow_mut().ui(ui, &inputs, &["c"], None);
        })
}

#[test]
fn grid_refresh_button_updates_a_manual_widget() {
    let w = Rc::new(RefCell::new(BasicGridStatsWidget::new("curve")));
    w.borrow_mut().set_update_mode(UpdateMode::Manual);
    let mut h = grid_harness(w.clone());
    h.run();
    assert!(w.borrow().values().iter().all(|v| v.is_empty()));
    h.get_by_label("update statistics").click();
    h.run();
    assert_eq!(w.borrow().values()[0], "1.000");
}

#[test]
fn grid_follows_the_active_item_in_auto_mode() {
    let w = Rc::new(RefCell::new(BasicGridStatsWidget::new("curve")));
    let mut h = grid_harness(w.clone());
    h.run();
    assert_eq!(w.borrow().values()[0], "1.000");
}

#[test]
fn line_control_can_be_hidden() {
    let w = Rc::new(RefCell::new(BasicLineStatsWidget::new("curve")));
    let mut h = line_harness(w.clone());
    h.run();
    assert!(h.query_by_label("update statistics").is_some());
    w.borrow_mut().show_control(false);
    h.run();
    assert!(h.query_by_label("update statistics").is_none());
}

#[test]
fn line_radio_buttons_are_hidden_until_requested() {
    let w = Rc::new(RefCell::new(BasicLineStatsWidget::new("curve")));
    let mut h = line_harness(w.clone());
    h.run();
    assert!(h.query_by_label("manual").is_none());
    w.borrow_mut().show_radio_buttons(true);
    h.run();
    h.get_by_role_and_label(Role::RadioButton, "manual").click();
    h.run();
    assert_eq!(w.borrow().update_mode(), UpdateMode::Manual);
    h.get_by_role_and_label(Role::RadioButton, "auto").click();
    h.run();
    assert_eq!(w.borrow().update_mode(), UpdateMode::Auto);
}

#[test]
fn table_cells_are_centered_in_their_column() {
    // silx StatsTable: AlignHCenter | AlignVCenter on every cell. The legend
    // column is as wide as its header, so a centered "c" sits under it.
    let w = Rc::new(RefCell::new(StatsWidget::new()));
    let mut h = harness(w);
    h.run();
    h.run();
    let header = h.get_by_label("Legend").rect().center().x;
    let cell = h.get_by_label("c").rect().center().x;
    assert!((header - cell).abs() < 2.0, "header {header} cell {cell}");
}
