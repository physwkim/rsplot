//! silx's OpenGL backend draws a horizontal-line marker's text above the line,
//! right-aligned 3 px inside the plot's right edge (`BackendOpenGL`
//! `align=RIGHT, valign=BOTTOM`, `pixelOffset = 3`).
//! Needs a GPU (real or software).

use std::cell::RefCell;
use std::rc::Rc;

use egui_kittest::Harness;
use egui_kittest::wgpu::{WgpuTestRenderer, create_render_state, default_wgpu_setup};
use rsplot::egui::{self, Color32};
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{Marker, PlotWidget, YAxis};

const W: usize = 400;
const H: usize = 300;

#[test]
fn hline_label_sits_above_the_line_at_the_right() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut plot = PlotWidget::new(&rs, 0);
    plot.add_marker_data(
        &Marker::hline(10.0)
            .with_color(Color32::from_rgb(255, 0, 0))
            .with_text("HHHHHH"),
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
    let line_row = (area.top() + area.height() / 2.0) as usize;

    // Red pixels that are not the full-width line itself (the line row ±1).
    let (mut above, mut below, mut min_x) = (0usize, 0usize, usize::MAX);
    for y in area.top() as usize..area.bottom() as usize {
        for x in area.left() as usize..area.right() as usize {
            let i = (y * W + x) * 4;
            let p = &image.as_raw()[i..i + 4];
            if p[0] > 150 && p[1] < 100 && p[2] < 100 && y.abs_diff(line_row) > 1 {
                if y < line_row {
                    above += 1;
                } else {
                    below += 1;
                }
                min_x = min_x.min(x);
            }
        }
    }
    assert!(above > 10, "label text above the line: {above} px");
    assert_eq!(below, 0, "no label text below the line");
    assert!(
        min_x as f32 > area.center().x,
        "label is right-aligned, starts at x={min_x}"
    );
}
