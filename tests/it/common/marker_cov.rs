//! Shared by the marker-coverage render tests: renders one curve vertex with a
//! symbol and compares its total red coverage with the integral of silx's own
//! `alphaSymbol` (GLPlotCurve.py:612-745) over the marker quad.
#![allow(dead_code)]

use std::cell::RefCell;
use std::rc::Rc;

use egui_kittest::Harness;
use egui_kittest::wgpu::WgpuTestRenderer;
use rsplot::egui::{self, Color32};
use rsplot::{CurveSpec, LineStyle, Margins, PlotWidget, Symbol, YAxis};

const W: usize = 200;
const H: usize = 150;

fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// silx `alphaSymbol(coord, size)`; `coord` is gl_PointCoord (y down).
pub fn silx_alpha(sym: Symbol, c: (f32, f32), size: f32) -> f32 {
    let (cx, cy) = c;
    let (ox, oy) = (cx - 0.5, cy - 0.5);
    let (px, py) = (size * ox, size * oy);
    match sym {
        Symbol::Circle => (size * (0.5 - ox.hypot(oy))).clamp(0.0, 1.0),
        Symbol::Diamond => (size * (0.5 - (ox.abs() + oy.abs()))).clamp(0.0, 1.0),
        Symbol::Plus => smoothstep(1.5, 0.5, px.abs().min(py.abs())),
        Symbol::HorizontalLine => smoothstep(1.5, 0.5, py.abs()),
        Symbol::VerticalLine => smoothstep(1.5, 0.5, px.abs()),
        Symbol::TickLeft => {
            if px > 0.5 {
                0.0
            } else {
                smoothstep(1.5, 0.5, py.abs())
            }
        }
        Symbol::TickUp => {
            if py > 0.5 {
                0.0
            } else {
                smoothstep(1.5, 0.5, px.abs())
            }
        }
        Symbol::Cross => {
            let (qx, qy) = ((size * cx).floor() + 0.5, (size * cy).floor() + 0.5);
            let d1 = (qx - qy).abs();
            let d2 = (qx + qy - size).abs();
            smoothstep(1.5, 0.5, d1.min(d2))
        }
        Symbol::CaretUp => {
            let d = py.abs() - px.abs();
            if d >= -0.1 && py > 0.5 {
                smoothstep(-0.1, 0.1, d)
            } else {
                0.0
            }
        }
        Symbol::CaretLeft => {
            let d = px.abs() - py.abs();
            if d >= -0.1 && px > 0.5 {
                smoothstep(-0.1, 0.1, d)
            } else {
                0.0
            }
        }
        Symbol::Heart => {
            let (mut x, mut y) = (ox * 2.0 * 0.75, oy * 2.0 * 0.75);
            y += 0.25;
            let a = x.atan2(-y) / std::f32::consts::PI;
            let r = (x * x + y * y).sqrt();
            let h = a.abs();
            let d = (13.0 * h - 22.0 * h * h + 10.0 * h * h * h) / (6.0 - 5.0 * h);
            x = (r - d).clamp(0.0, 1.0);
            smoothstep(0.1, 0.001, x)
        }
        _ => panic!("no reference for {sym:?}"),
    }
}

/// Integral of silx's alpha over the `size`-px quad, supersampled 32x32 per px.
pub fn silx_area(sym: Symbol, size: f32) -> f32 {
    let n = (size.ceil() as usize) * 32;
    let mut sum = 0.0;
    for j in 0..n {
        for i in 0..n {
            let c = ((i as f32 + 0.5) / n as f32, (j as f32 + 0.5) / n as f32);
            sum += silx_alpha(sym, c, size);
        }
    }
    sum * (size / n as f32).powi(2)
}

/// Total red coverage of one marker of `symbol_size` points, `size_px` px
/// wide at ppp 1. An odd-sized marker centred on a pixel corner would put
/// pixel centres on its quad's edges and on the tick's cut at 0.5 px, which
/// each driver's float rounding settles its own way, so it is centred on a
/// pixel centre.
pub fn rendered_area(sym: Symbol, symbol_size: f32, size_px: f32) -> f32 {
    let rs = crate::gpu::render_state();
    rsplot::install(&rs);
    let mut plot = PlotWidget::new(&rs, 0);
    let half = if size_px % 2.0 == 1.0 { 0.5 } else { 0.0 };
    let (x, y) = ([0.5 + half / 136.0], [0.5 - half / 108.0]);
    let mut c = CurveSpec::new(&x, &y, Color32::RED);
    c.line_style = LineStyle::None;
    c.symbol = Some(sym);
    c.symbol_size = symbol_size;
    plot.add_curve_spec(c);
    plot.set_show_colorbar(false);
    // Pin the data area to x 52..188, y 12..120, so (0.5, 0.5) is the pixel
    // corner (120, 66).
    plot.set_axes_margins(Margins {
        left: 0.2601,
        top: 0.0801,
        right: 0.0601,
        bottom: 0.2001,
    });
    plot.set_auto_reset_zoom(false);
    plot.set_graph_x_limits(0.0, 1.0);
    plot.set_graph_y_limits(0.0, 1.0, YAxis::Left);
    let app = Rc::new(RefCell::new(plot));
    let app_ui = app.clone();
    let mut harness = Harness::builder()
        .with_accessibility_check(false)
        .with_size(egui::vec2(W as f32, H as f32))
        .with_pixels_per_point(1.0)
        .renderer(WgpuTestRenderer::from_render_state(rs))
        .build_ui(move |ui| {
            app_ui.borrow_mut().show(ui);
        });
    harness.step();
    harness.step();
    let raw = harness.render().expect("headless wgpu render").into_raw();
    let p = app.borrow().data_to_pixel(x[0], y[0], YAxis::Left).unwrap();
    let (cx, cy) = (p.x as usize, p.y as usize);
    let mut sum = 0.0;
    for y in cy - 14..=cy + 14 {
        for x in cx - 14..=cx + 14 {
            let i = (y * W + x) * 4;
            sum += (f32::from(raw[i]) - f32::from(raw[i + 1])) / 255.0;
        }
    }
    sum
}

/// Assert rendered coverage is within `tol` (relative) of silx's.
pub fn assert_parity(sym: Symbol, symbol_size: f32, silx_size_px: f32, tol: f32) {
    let want = silx_area(sym, silx_size_px);
    let got = rendered_area(sym, symbol_size, silx_size_px);
    assert!(
        (got - want).abs() <= tol * want,
        "{sym:?}: rendered coverage {got:.2}, silx {want:.2}"
    );
}
