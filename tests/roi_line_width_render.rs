//! ROI strokes take widths in points like every silx GLLines2D item
//! (`glLineWidth(width / 72 * dpi)`, GLPlotCurve.py:490): a 12 pt point-ROI
//! ring is 16 px thick. Needs a GPU (real or software).

use std::cell::RefCell;
use std::rc::Rc;

use egui_kittest::Harness;
use egui_kittest::wgpu::{WgpuTestRenderer, create_render_state, default_wgpu_setup};
use rsplot::egui::{self, Color32};
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{PlotWidget, Roi, YAxis};

const W: usize = 400;
const H: usize = 300;

#[test]
fn point_roi_ring_width_is_in_points() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut plot = PlotWidget::new(&rs, 0);
    let i = plot.add_roi(Roi::Point { x: 0.5, y: 0.5 });
    plot.set_roi_color(i, Color32::RED);
    plot.set_roi_line_width(i, 12.0);
    plot.set_roi_fill(i, false);
    plot.set_show_colorbar(false);
    plot.set_graph_grid(false);
    plot.set_auto_reset_zoom(false);
    plot.set_graph_x_limits(0.0, 1.0);
    plot.set_graph_y_limits(0.0, 1.0, YAxis::Left);
    let app = Rc::new(RefCell::new(plot));
    let app_ui = app.clone();
    let mut harness = Harness::builder()
        .with_size(egui::vec2(W as f32, H as f32))
        .with_pixels_per_point(1.0)
        .renderer(WgpuTestRenderer::from_render_state(rs))
        .build_ui(move |ui| {
            app_ui.borrow_mut().show(ui);
        });
    harness.step();
    harness.step();
    let image = harness.render().expect("headless wgpu render");
    let raw = image.as_raw();
    let c = app.borrow().data_to_pixel(0.5, 0.5, YAxis::Left).unwrap();
    let row = c.y.round() as usize;
    // Past the 6 px center handle (|dx| < 3): egui strokes the 5 px radius
    // circle outward, so the ring is as thick as the stroke width (16 px).
    let cx = c.x.round() as usize;
    let coverage: f32 = (cx + 4..cx + 40)
        .map(|x| {
            let i = (row * W + x) * 4;
            if raw[i] > 200 {
                (255 - raw[i + 1]) as f32 / 255.0
            } else {
                0.0
            }
        })
        .sum();
    assert!(
        (15.5..=16.5).contains(&coverage),
        "12 pt ring covers {coverage} px past the handle, want 16"
    );
}
