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
    shown_with(&[0.0, 20.0, 20.0], &[0.0, 20.0, 0.0])
}

fn shown_with(x: &[f64], y: &[f64]) -> (Rc<RefCell<PlotWidget>>, rsplot::ItemHandle) {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut plot = PlotWidget::new(&rs, 0);
    let c = plot.add_curve(x, y, Color32::RED);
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
            [(h, rsplot::PickResult::CurvePoints { indices, .. })] if *h == c && indices == &[0]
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

/// silx `PickingResult.getIndices`: every vertex inside the pick box, in index
/// order, not only the nearest one.
#[test]
fn every_vertex_inside_the_pick_box_is_reported() {
    let (app, c) = shown_with(&[5.0, 5.1, 5.2, 15.0], &[5.0, 5.0, 5.0, 15.0]);
    let p = app.borrow();
    let area = p.plot_bounds_in_pixels().expect("data area");
    let (x, y) = (
        area.left() + 5.1 / 20.0 * area.width(),
        area.bottom() - 5.0 / 20.0 * area.height(),
    );
    let hit = p.pick_items(x, y);
    match hit.as_slice() {
        [(h, rsplot::PickResult::CurvePoints { indices, x, y })] if *h == c => {
            assert_eq!(indices, &[0, 1, 2]);
            assert_eq!(x, &[5.0, 5.1, 5.2]);
            assert_eq!(y, &[5.0, 5.0, 5.0]);
        }
        other => panic!("{other:?}"),
    }
}
