//! `PlotWidget::show_curve_legends` feeds the legends row from the curves and
//! makes a clicked curve the active one (silx `CurveLegendsWidget`).

use std::cell::RefCell;
use std::rc::Rc;

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use egui_kittest::wgpu::{WgpuTestRenderer, create_render_state, default_wgpu_setup};
use rsplot::egui::{self, Color32};
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{CurveLegendsWidget, PlotWidget};

#[test]
fn clicking_a_legend_activates_that_curve() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut plot = PlotWidget::new(&rs, 0);
    let x = [0.0, 1.0, 2.0];
    let a = plot.add_curve_with_legend(&x, &[0.0, 1.0, 0.0], Color32::RED, "first");
    let b = plot.add_curve_with_legend(&x, &[1.0, 0.0, 1.0], Color32::BLUE, "second");
    plot.set_active_curve(Some(a));

    let app = Rc::new(RefCell::new((plot, CurveLegendsWidget::new())));
    let app_ui = app.clone();
    let renderer = WgpuTestRenderer::from_render_state(rs.clone());
    let mut harness = Harness::builder()
        .with_size(egui::vec2(400.0, 100.0))
        .renderer(renderer)
        .build_ui(move |ui| {
            let (plot, legends) = &mut *app_ui.borrow_mut();
            plot.show_curve_legends(ui, legends);
        });
    harness.step();
    harness.get_by_label("first");
    harness.get_by_label("second").click();
    harness.step();
    harness.step();
    assert_eq!(app.borrow().0.active_curve(), Some(b));
}

#[test]
fn clicking_the_second_of_two_same_named_legends_activates_it() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut plot = PlotWidget::new(&rs, 0);
    let x = [0.0, 1.0, 2.0];
    let a = plot.add_curve_with_legend(&x, &[0.0, 1.0, 0.0], Color32::RED, "same");
    let b = plot.add_curve_with_legend(&x, &[1.0, 0.0, 1.0], Color32::BLUE, "same");
    plot.set_active_curve(Some(a));

    let app = Rc::new(RefCell::new((plot, CurveLegendsWidget::new())));
    let app_ui = app.clone();
    let renderer = WgpuTestRenderer::from_render_state(rs.clone());
    let mut harness = Harness::builder()
        .with_size(egui::vec2(400.0, 100.0))
        .renderer(renderer)
        .build_ui(move |ui| {
            let (plot, legends) = &mut *app_ui.borrow_mut();
            plot.show_curve_legends(ui, legends);
        });
    harness.step();
    harness.get_all_by_label("same").nth(1).unwrap().click();
    harness.step();
    harness.step();
    assert_eq!(app.borrow().0.active_curve(), Some(b));
}
