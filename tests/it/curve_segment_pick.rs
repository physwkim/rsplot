//! silx `GLPlotCurve2D.pick`: a curve with a line is picked along its segments,
//! not only at its vertices; the segment reports its lower index.
//! Needs a GPU (real or software).

use std::cell::RefCell;
use std::rc::Rc;

use egui_kittest::Harness;
use egui_kittest::wgpu::{WgpuTestRenderer, create_render_state, default_wgpu_setup};
use rsplot::egui::{self, Color32};
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{PlotWidget, YAxis};

fn shown() -> (Rc<RefCell<PlotWidget>>, rsplot::ItemHandle) {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut plot = PlotWidget::new(&rs, 0);
    let c = plot.add_curve(&[0.0, 20.0, 20.0], &[0.0, 20.0, 0.0], Color32::RED);
    plot.set_show_colorbar(false);
    plot.set_auto_reset_zoom(false);
    plot.set_graph_x_limits(0.0, 20.0);
    plot.set_graph_y_limits(0.0, 20.0, YAxis::Left);
    let app = Rc::new(RefCell::new(plot));
    let app_ui = app.clone();
    let mut harness = Harness::builder()
        .with_size(egui::vec2(400.0, 300.0))
        .with_pixels_per_point(1.0)
        .renderer(WgpuTestRenderer::from_render_state(rs))
        .build_ui(move |ui| {
            app_ui.borrow_mut().show(ui);
        });
    harness.step();
    harness.step();
    (app, c)
}

#[test]
fn a_line_curve_is_picked_between_its_vertices() {
    let (app, c) = shown();
    let p = app.borrow();
    let area = p.plot_bounds_in_pixels().expect("data area");
    let (x, y) = (
        area.left() + 10.0 / 20.0 * area.width(),
        area.bottom() - 10.0 / 20.0 * area.height(),
    );
    let hit = p.pick_items(x, y);
    assert!(
        matches!(
            hit.as_slice(),
            [(h, rsplot::PickResult::CurvePoint { index: 0, .. })] if *h == c
        ),
        "{hit:?}"
    );
}

#[test]
fn a_curve_with_neither_line_nor_symbol_is_not_picked() {
    let (app, c) = shown();
    let mut p = app.borrow_mut();
    p.set_curve_line_style(c, rsplot::LineStyle::None);
    let area = p.plot_bounds_in_pixels().expect("data area");
    let (x, y) = (
        area.left() + 10.0 / 20.0 * area.width(),
        area.bottom() - 10.0 / 20.0 * area.height(),
    );
    assert!(p.pick_items(x, y).is_empty());
}
