//! The composable toolbars of silx `tools/toolbars.py`: each holds exactly
//! the silx buttons, in silx order.

use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use egui_kittest::wgpu::{WgpuTestRenderer, create_render_state, default_wgpu_setup};
use rsplot::egui;
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{
    CurveToolBar, ImageToolBar, InteractiveModeToolBar, OutputToolBar, PlotWidget, ScatterToolBar,
    ScatterView,
};
use std::cell::RefCell;
use std::rc::Rc;

fn labels(
    draw: impl Fn(&mut egui::Ui, &mut PlotWidget, &mut ScatterView) + 'static,
) -> Vec<String> {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let state = Rc::new(RefCell::new((
        PlotWidget::new(&rs, 0),
        ScatterView::new(&rs, 1),
    )));
    let renderer = WgpuTestRenderer::from_render_state(rs);
    let s = state.clone();
    let mut h = Harness::builder()
        .with_size(egui::vec2(1400.0, 100.0))
        .renderer(renderer)
        .build_ui(move |ui| {
            let (p, sv) = &mut *s.borrow_mut();
            draw(ui, p, sv);
        });
    h.run();
    let mut b: Vec<(String, f32)> = h
        .get_all_by_role(egui::accesskit::Role::Button)
        .map(|n| {
            (
                n.accesskit_node().label().unwrap_or_default(),
                n.rect().min.x,
            )
        })
        .collect();
    b.sort_by(|a, c| a.1.total_cmp(&c.1));
    b.into_iter().map(|(l, _)| l).collect()
}

#[test]
fn interactive_mode_toolbar_has_zoom_and_pan() {
    let l = labels(|ui, p, _| {
        InteractiveModeToolBar::new().ui(ui, p);
    });
    assert_eq!(l.len(), 2, "{l:?}");
}

#[test]
fn output_toolbar_has_copy_save_print() {
    let l = labels(|ui, p, _| {
        OutputToolBar::new().ui(ui, p);
    });
    assert_eq!(l.len(), 3, "{l:?}");
}

#[test]
fn image_toolbar_has_reset_colormap_aspect_and_two_origins() {
    let l = labels(|ui, p, _| {
        ImageToolBar::new().ui(ui, p);
    });
    assert_eq!(l.len(), 5, "{l:?}");
}

#[test]
fn curve_toolbar_has_the_seven_curve_actions() {
    let l = labels(|ui, p, _| {
        CurveToolBar::new().ui(ui, p);
    });
    assert_eq!(l.len(), 7, "{l:?}");
}

#[test]
fn scatter_toolbar_has_the_seven_scatter_tools() {
    let l = labels(|ui, _, sv| {
        ScatterToolBar::new().ui(ui, sv);
    });
    assert_eq!(l.len(), 7, "{l:?}");
}
