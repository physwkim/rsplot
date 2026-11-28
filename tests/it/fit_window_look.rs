//! How the fit window looks against silx's `ParametersTab` and `Parameters`
//! (gui/fit/FitWidgets.py, Parameters.py): the "Fit" tab, the table frame.

use std::{cell::RefCell, rc::Rc};

use egui_kittest::kittest::{NodeT, Queryable};
use rsplot::FitWidget;
use rsplot::egui::accesskit::Role;

fn open_fit_window() -> egui_kittest::Harness<'static> {
    let fit = Rc::new(RefCell::new(FitWidget::new(1)));
    fit.borrow_mut().set_open(true);
    let mut harness = egui_kittest::Harness::builder()
        .with_size(rsplot::egui::vec2(700.0, 900.0))
        .build_ui(move |ui| fit.borrow_mut().show(ui.ctx()));
    harness.run();
    harness
}

/// silx `ParametersTab` is a `QTabWidget`: "Fit" is a selected tab of normal
/// height, not a small highlighted label.
#[test]
fn fit_is_a_selected_tab_of_normal_height() {
    let h = open_fit_window();
    let tab = h.get_by_role_and_label(Role::Tab, "Fit");
    assert_eq!(tab.accesskit_node().is_selected(), Some(true));
    let r = tab.accesskit_node().raw_bounds().unwrap();
    assert!(r.y1 - r.y0 >= 20.0, "tab height {}", r.y1 - r.y0);
    assert!(r.x1 - r.x0 >= 30.0, "tab width {}", r.x1 - r.x0);
}
