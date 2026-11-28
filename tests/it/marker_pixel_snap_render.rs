//! silx `GLPlotFrame.dataToPixel` truncates to an integer device pixel
//! (GLPlotFrame.py:758), and every overlay item (markers, shapes, ROIs, lines)
//! is placed through it, so a vertical line is centred on a pixel edge, never
//! on a fractional position. Needs a GPU (real or software).

use std::cell::RefCell;
use std::rc::Rc;

use egui_kittest::Harness;
use egui_kittest::wgpu::{WgpuTestRenderer, create_render_state, default_wgpu_setup};
use rsplot::egui::{self, Color32};
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{LineStyle, Marker, PlotWidget, ShapeKind, ShapeSpec, YAxis};

const W: usize = 400;
const H: usize = 300;
const X: f64 = 0.375;

/// Render a plot over 0..1 x 0..1 holding one red vertical line at `X` and
/// assert its centre lies on a pixel edge.
fn assert_line_on_pixel_edge(add: impl FnOnce(&mut PlotWidget)) {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut plot = PlotWidget::new(&rs, 0);
    add(&mut plot);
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
    let area = app.borrow().plot_bounds_in_pixels().unwrap();
    let row = area.center().y as usize;
    let frac = app
        .borrow()
        .data_to_pixel(X, 0.5, YAxis::Left)
        .unwrap()
        .x
        .fract();
    assert!(
        (0.2..0.8).contains(&frac),
        "fixture lands on a fraction: {frac}"
    );
    // Red on white: coverage = how far green dropped from 255. Red stays at
    // 255; the black frame's antialiased edge drops red too, so it is skipped.
    let (mut sum, mut moment) = (0.0_f32, 0.0_f32);
    for x in 0..W {
        let i = (row * W + x) * 4;
        if raw[i] > 250 {
            let c = (255 - raw[i + 1]) as f32 / 255.0;
            sum += c;
            moment += c * (x as f32 + 0.5);
        }
    }
    let centre = moment / sum;
    assert!(
        (centre - centre.round()).abs() < 0.05,
        "line centre {centre} is not on a pixel edge"
    );
}

fn shape(kind: ShapeKind, x: &[f64], y: &[f64]) -> ShapeSpec<'static> {
    // The slices are leaked into 'static for the one-shot spec.
    ShapeSpec {
        x: Box::leak(x.to_vec().into_boxed_slice()),
        y: Box::leak(y.to_vec().into_boxed_slice()),
        kind,
        color: Color32::RED,
        fill: false,
        overlay: false,
        line_style: LineStyle::Solid,
        line_width: 3.0,
        gap_color: None,
    }
}

#[test]
fn vline_marker_sits_on_an_integer_device_pixel() {
    assert_line_on_pixel_edge(|p| {
        p.add_marker_data(
            &Marker::vline(X)
                .with_color(Color32::RED)
                .with_line_width(3.0),
        );
    });
}

#[test]
fn vline_shape_sits_on_an_integer_device_pixel() {
    assert_line_on_pixel_edge(|p| {
        p.add_shape(shape(ShapeKind::VLine, &[X], &[0.0]));
    });
}

#[test]
fn polyline_shape_vertices_sit_on_integer_device_pixels() {
    assert_line_on_pixel_edge(|p| {
        p.add_shape(shape(ShapeKind::Polyline, &[X, X], &[0.1, 0.9]));
    });
}
