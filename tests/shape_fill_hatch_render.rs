//! silx's OpenGL backend draws `fill=True` shapes as the outline plus 1-px
//! diagonal hatch lines every 20 px (`FilledShape2D`, `hatchStep = 20`), not a
//! solid fill.
//! Needs a GPU (real or software).

use std::cell::RefCell;
use std::rc::Rc;

use egui_kittest::Harness;
use egui_kittest::wgpu::{WgpuTestRenderer, create_render_state, default_wgpu_setup};
use rsplot::egui::{self, Color32};
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{PlotWidget, Shape, YAxis};

const W: usize = 400;
const H: usize = 300;

#[test]
fn filled_rectangle_is_hatched_not_solid() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut plot = PlotWidget::new(&rs, 0);
    plot.add_shape_data(
        &Shape::rectangle(2.0, 2.0, 18.0, 18.0)
            .with_color(Color32::from_rgb(255, 0, 255))
            .with_fill(true),
    );
    plot.set_show_colorbar(false);
    plot.set_auto_reset_zoom(false);
    plot.set_graph_x_limits(0.0, 20.0);
    plot.set_graph_y_limits(0.0, 20.0, YAxis::Left);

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
    let area = app.borrow().plot_bounds_in_pixels().expect("data area");
    // Interior of the rectangle, well inside its outline (10%..90% of the area).
    let (x0, x1) = (
        (area.left() + 0.2 * area.width()) as usize,
        (area.left() + 0.8 * area.width()) as usize,
    );
    let (y0, y1) = (
        (area.top() + 0.2 * area.height()) as usize,
        (area.top() + 0.8 * area.height()) as usize,
    );
    let (mut magenta, mut total) = (0usize, 0usize);
    for y in y0..y1 {
        for x in x0..x1 {
            let i = (y * W + x) * 4;
            let p = &image.as_raw()[i..i + 4];
            total += 1;
            if p[0] > 200 && p[1] < 80 && p[2] > 200 {
                magenta += 1;
            }
        }
    }
    let share = magenta as f64 / total as f64;
    assert!(
        share > 0.01 && share < 0.15,
        "hatch lines only: magenta share {share}"
    );
}
