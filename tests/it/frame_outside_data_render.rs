//! silx draws the plot frame on the boundary just outside the data viewport
//! (GLPlotFrame.py:907-913: margins.left - 0.5, width - margins.right + 0.5),
//! so it never covers the outermost data pixels. Needs a GPU (real or software).

use std::cell::RefCell;
use std::rc::Rc;

use egui_kittest::Harness;
use egui_kittest::wgpu::{WgpuTestRenderer, create_render_state, default_wgpu_setup};
use rsplot::egui::{self, Color32};
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{Colormap, ImageSpec, PlotWidget, YAxis};

const W: usize = 400;
const H: usize = 300;

#[test]
fn frame_is_drawn_outside_the_data_area() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut plot = PlotWidget::new(&rs, 0);
    let data = vec![0.5f32; 400];
    plot.add_image_spec(ImageSpec::scalar(
        20,
        20,
        &data,
        Colormap::viridis(0.0, 1.0),
    ));
    plot.set_show_colorbar(false);
    plot.set_graph_grid(false);
    plot.set_foreground_colors(Color32::from_rgb(255, 0, 0), Color32::BLACK);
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
    let raw = image.as_raw();
    let area = app.borrow().plot_bounds_in_pixels().unwrap();
    let red = |x: f32, y: f32| {
        let i = (y as usize * W + x as usize) * 4;
        raw[i] > 200 && raw[i + 1] < 60 && raw[i + 2] < 60
    };
    // Off the middle: tick marks reach into the data area (silx `_PlotAxis`) and
    // the middle of an edge is a tick.
    let cx = area.center().x + 10.0;
    let cy = area.center().y + 10.0;
    for (name, inside, outside) in [
        ("left", (area.left(), cy), (area.left() - 1.0, cy)),
        ("right", (area.right() - 1.0, cy), (area.right(), cy)),
        ("top", (cx, area.top()), (cx, area.top() - 1.0)),
        ("bottom", (cx, area.bottom() - 1.0), (cx, area.bottom())),
    ] {
        assert!(!red(inside.0, inside.1), "{name}: frame covers data");
        assert!(red(outside.0, outside.1), "{name}: frame missing outside");
    }
}

/// GL snaps a vertex to 1/256 of a device pixel before rasterising, so a tick
/// 0.0012 px above a row boundary lands on the boundary and lights the row
/// below it.
#[test]
fn a_tick_just_above_a_row_boundary_lights_the_row_gl_snaps_it_to() {
    let ppp = 2.0_f64;
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut plot = PlotWidget::new(&rs, 0);
    plot.set_show_colorbar(false);
    plot.set_graph_grid(false);
    plot.set_foreground_colors(Color32::from_rgb(255, 0, 0), Color32::BLACK);
    plot.set_auto_reset_zoom(false);
    plot.set_graph_y_limits(-1.0, 1.0, YAxis::Left);
    let app = Rc::new(RefCell::new(plot));
    let app_ui = app.clone();
    let mut harness = Harness::builder()
        .with_size(egui::vec2(W as f32, 2.0 * H as f32))
        .with_pixels_per_point(ppp as f32)
        .renderer(WgpuTestRenderer::from_render_state(rs))
        .build_ui(move |ui| {
            app_ui.borrow_mut().show(ui);
        });
    harness.step();
    harness.step();
    let area = app.borrow().plot_bounds_in_pixels().unwrap();
    // Ticks span one device px more than the data area (GLPlotFrame.py:907-913).
    let lo = f64::from(area.top()) * ppp - 0.5;
    let len = f64::from(area.height()) * ppp + 1.0;
    let boundary = (lo + 0.25 * len).round();
    let frac = (boundary - 0.0012 - lo) / len;
    let ymax = 0.5 / (1.0 - 2.0 * frac);
    app.borrow_mut()
        .set_graph_y_limits(-ymax, ymax, YAxis::Left);
    harness.step();
    harness.step();
    assert_eq!(app.borrow().plot_bounds_in_pixels().unwrap(), area);
    let image = harness.render().expect("headless wgpu render");
    let raw = image.as_raw();
    let x = (f64::from(area.left()) * ppp) as usize + 3;
    let lit: Vec<usize> = (boundary as usize - 3..boundary as usize + 3)
        .filter(|y| {
            let i = (y * image.width() as usize + x) * 4;
            raw[i] > 200 && raw[i + 1] < 60 && raw[i + 2] < 60
        })
        .collect();
    assert_eq!(lit, [boundary as usize]);
}
