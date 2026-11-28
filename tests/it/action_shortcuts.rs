//! silx action shortcuts: ZoomIn `Ctrl++`, ZoomOut `Ctrl+-`, Save `Ctrl+S`,
//! Print `Ctrl+P`, Copy `Ctrl+C`. All are `WidgetShortcut` actions of the
//! PlotWindow, so the plot must have the focus.

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use egui_kittest::wgpu::{WgpuTestRenderer, create_render_state, default_wgpu_setup};
use rsplot::PlotWidget;
use rsplot::egui::{self, Key, Modifiers};
use rsplot::egui_wgpu::RendererOptions;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

fn harness(focus_plot: bool) -> (Harness<'static>, Rc<RefCell<PlotWidget>>) {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut plot = PlotWidget::new(&rs, 0);
    plot.set_limits(0.0, 10.0, 0.0, 10.0, None);
    let plot = Rc::new(RefCell::new(plot));
    let first = Rc::new(Cell::new(focus_plot));
    let (p, f) = (plot.clone(), first);
    let mut h = Harness::builder()
        .with_size(egui::vec2(1400.0, 600.0))
        .renderer(WgpuTestRenderer::from_render_state(rs))
        .build_ui(move |ui| {
            let mut p = p.borrow_mut();
            p.show_toolbar(ui);
            let r = p.show(ui);
            if f.replace(false) {
                ui.memory_mut(|m| m.request_focus(r.response.id));
            }
        });
    h.run();
    h.run();
    (h, plot)
}

fn x_span(p: &Rc<RefCell<PlotWidget>>) -> f64 {
    let (a, b) = p.borrow().x_limits();
    b - a
}

#[test]
fn ctrl_plus_and_minus_zoom_the_plot_only_while_it_has_the_focus() {
    let (mut h, p) = harness(false);
    h.key_combination_modifiers(Modifiers::COMMAND, &[Key::Plus]);
    h.run();
    assert!(
        (x_span(&p) - 10.0).abs() < 1e-9,
        "unfocused plot ignores Ctrl++"
    );
    let (mut h, p) = harness(true);
    h.key_combination_modifiers(Modifiers::COMMAND, &[Key::Plus]);
    h.run();
    assert!(x_span(&p) < 10.0 - 1e-9, "Ctrl++ zooms in");
    let zoomed = x_span(&p);
    h.key_combination_modifiers(Modifiers::COMMAND, &[Key::Minus]);
    h.run();
    assert!(x_span(&p) > zoomed + 1e-9, "Ctrl+- zooms out");
}

/// Qt on xcb binds ZoomIn to `Ctrl++` only (no `Ctrl+=`).
#[test]
fn ctrl_equals_does_not_zoom_the_focused_plot() {
    let (mut h, p) = harness(true);
    h.key_combination_modifiers(Modifiers::COMMAND, &[Key::Equals]);
    h.run();
    assert!((x_span(&p) - 10.0).abs() < 1e-9);
}

#[test]
fn ctrl_p_opens_print_only_with_the_plot_focused() {
    let (mut h, _) = harness(false);
    h.key_combination_modifiers(Modifiers::COMMAND, &[Key::P]);
    h.run();
    assert!(h.query_by_label("Cancel").is_none(), "unfocused plot");
    let (mut h, _) = harness(true);
    h.key_combination_modifiers(Modifiers::COMMAND, &[Key::P]);
    h.run();
    assert!(h.query_by_label("Cancel").is_some(), "focused plot");
}

/// silx `PanWithArrowKeysAction`: a checkable "Pan with arrow keys" action
/// (tooltip "Enable pan with arrow keys when checked") that sets
/// `setPanWithArrowKeys`; the toolbar's overflow menu carries it.
#[test]
fn overflow_menu_toggles_pan_with_arrow_keys() {
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable;
    use rsplot::Plot1D;
    use rsplot::egui_wgpu::RendererOptions;
    use std::cell::RefCell;
    use std::rc::Rc;

    let rs = egui_kittest::wgpu::create_render_state(
        egui_kittest::wgpu::default_wgpu_setup(),
        RendererOptions::default(),
    );
    rsplot::install(&rs);
    let plot = Rc::new(RefCell::new(Plot1D::new(&rs, 0)));
    let pc = plot.clone();
    let mut h = Harness::builder()
        .with_size(rsplot::egui::vec2(1400.0, 300.0))
        .build_ui(move |ui| {
            pc.borrow_mut().show_toolbar(ui);
        });
    h.run();
    assert!(plot.borrow().pan_with_arrow_keys());
    h.get_by_label("Plot options").click();
    h.run();
    h.get_by_label("Pan with arrow keys").click();
    h.run();
    assert!(!plot.borrow().pan_with_arrow_keys());
}
