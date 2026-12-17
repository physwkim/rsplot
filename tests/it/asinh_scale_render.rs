//! Every 2D draw path places data on an asinh axis at `asinh(v)` (silx
//! `axis_scale.py` / `GLPlotImage` axisScale 2), not at `v`. Needs a GPU
//! (real or software).

use std::cell::RefCell;
use std::rc::Rc;

use egui_kittest::Harness;
use egui_kittest::wgpu::WgpuTestRenderer;
use rsplot::egui::{self, Color32};
use rsplot::{
    Colormap, CurveSpec, ErrorBars, ImageGeometry, LineStyle, PlotWidget, Scale, Symbol, YAxis,
};

const W: usize = 400;
const H: usize = 300;

struct Shot {
    raw: Vec<u8>,
    plot: Rc<RefCell<PlotWidget>>,
}

impl Shot {
    fn px(&self, x: f64, y: f64) -> [u8; 3] {
        let p = self.plot.borrow().data_to_pixel(x, y, YAxis::Left).unwrap();
        let i = (p.y.floor() as usize * W + p.x.floor() as usize) * 4;
        [self.raw[i], self.raw[i + 1], self.raw[i + 2]]
    }
    /// Red coverage (0..1) at a data position.
    fn red(&self, x: f64, y: f64) -> f32 {
        let [r, g, _] = self.px(x, y);
        (f32::from(r) - f32::from(g)) / 255.0
    }
    /// White coverage (0..1) over the dark background (darkest channel 16):
    /// error bars draw in the data foreground, white past a black foreground.
    fn white(&self, x: f64, y: f64) -> f32 {
        let least = self.px(x, y).into_iter().min().unwrap_or(0);
        ((f32::from(least) - 16.0) / (255.0 - 16.0)).clamp(0.0, 1.0)
    }
}

fn shot(x: Scale, y: Scale, build: impl FnOnce(&mut PlotWidget)) -> Shot {
    let rs = crate::gpu::render_state();
    rsplot::install(&rs);
    let mut plot = PlotWidget::new(&rs, 0);
    let dark = Color32::from_rgb(16, 16, 24);
    plot.set_background_colors(dark, dark);
    plot.set_show_colorbar(false);
    plot.set_auto_reset_zoom(false);
    plot.set_x_scale(x);
    plot.set_y_scale(y);
    build(&mut plot);
    plot.set_graph_x_limits(-100.0, 100.0);
    plot.set_graph_y_limits(-100.0, 100.0, YAxis::Left);
    let app = Rc::new(RefCell::new(plot));
    let app_ui = app.clone();
    let mut harness = Harness::builder()
        .with_accessibility_check(false)
        .with_size(egui::vec2(W as f32, H as f32))
        .renderer(WgpuTestRenderer::from_render_state(rs))
        .build_ui(move |ui| {
            app_ui.borrow_mut().show(ui);
        });
    harness.step();
    harness.step();
    let raw = harness.render().expect("headless wgpu render").into_raw();
    Shot { raw, plot: app }
}

#[test]
fn markers_land_at_their_asinh_position() {
    let s = shot(Scale::Asinh, Scale::Asinh, |p| {
        let mut c = CurveSpec::new(&[-10.0, 10.0], &[-10.0, 10.0], Color32::RED);
        c.line_style = LineStyle::None;
        c.symbol = Some(Symbol::Square);
        c.symbol_size = 8.0;
        p.add_curve_spec(c);
    });
    for (x, y) in [(-10.0, -10.0), (10.0, 10.0)] {
        assert!(s.red(x, y) > 0.9, "marker at ({x}, {y})");
    }
}

#[test]
fn line_lands_at_its_asinh_position() {
    let s = shot(Scale::Linear, Scale::Asinh, |p| {
        let mut c = CurveSpec::new(&[-50.0, 50.0], &[10.0, 10.0], Color32::RED);
        c.line_width = 3.0;
        p.add_curve_spec(c);
    });
    assert!(s.red(0.0, 10.0) > 0.9);
    assert!(s.red(0.0, 14.0) < 0.1);
    assert!(s.red(0.0, 7.0) < 0.1);
}

#[test]
fn fill_reaches_the_asinh_position_of_the_curve() {
    let s = shot(Scale::Linear, Scale::Asinh, |p| {
        let mut c = CurveSpec::new(&[-50.0, 50.0], &[10.0, 10.0], Color32::RED);
        c.fill = true;
        c.line_style = LineStyle::None;
        p.add_curve_spec(c);
    });
    assert!(s.red(0.0, 9.0) > 0.2, "inside the fill");
    assert!(s.red(0.0, 12.0) < 0.05, "above the curve");
}

#[test]
fn error_bars_span_their_asinh_interval() {
    let s = shot(Scale::Linear, Scale::Asinh, |p| {
        let mut c = CurveSpec::new(&[0.0], &[10.0], Color32::RED);
        c.line_style = LineStyle::None;
        c.y_error = Some(ErrorBars::Symmetric(5.0));
        p.add_curve_spec(c);
    });
    assert!(s.white(0.0, 13.0) > 0.5, "bar between 10 and 15");
    assert!(s.white(0.0, 6.0) > 0.5, "bar between 5 and 10");
    assert!(s.white(0.0, 20.0) < 0.1, "above the bar");
}

/// A two-column image whose cells meet at data x = 50, drawn on an asinh x
/// axis: the cell edge sits at `asinh(50)`, not at the quad's linear midpoint.
fn two_cell_image_edge(add: impl FnOnce(&mut PlotWidget, ImageGeometry)) {
    let s = shot(Scale::Asinh, Scale::Linear, |p| {
        add(
            p,
            ImageGeometry {
                origin: (0.0, 0.0),
                scale: (50.0, 100.0),
                alpha: 1.0,
            },
        );
    });
    let left = s.px(10.0, 50.0);
    let right = s.px(90.0, 50.0);
    assert_ne!(left, right);
    assert_eq!(s.px(40.0, 50.0), left, "left of the cell edge");
    assert_eq!(s.px(60.0, 50.0), right, "right of the cell edge");
}

#[test]
fn scalar_image_interior_follows_the_asinh_axis() {
    two_cell_image_edge(|p, g| {
        let _ = p
            .add_image_with_geometry(2, 1, &[0.0, 1.0], Colormap::viridis(0.0, 1.0), g)
            .unwrap();
    });
}

#[test]
fn rgba_image_interior_follows_the_asinh_axis() {
    two_cell_image_edge(|p, g| {
        let _ = p
            .add_rgba_image_with_geometry(2, 1, &[[255, 0, 0, 255], [0, 0, 255, 255]], g)
            .unwrap();
    });
}
