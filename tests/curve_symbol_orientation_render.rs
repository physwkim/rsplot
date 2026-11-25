//! silx draws marker symbols with `gl_PointCoord` (origin top-left, y down):
//! `caretup` is ▲ (apex at the center, base on the lower edge), `caretdown`
//! ▼, `tickup` the upper half of a vertical stroke, and the heart is upright
//! (cleft on top, tip below). Needs a GPU (real or software).

use std::cell::RefCell;
use std::rc::Rc;

use egui_kittest::Harness;
use egui_kittest::wgpu::{WgpuTestRenderer, create_render_state, default_wgpu_setup};
use rsplot::egui::{self, Color32};
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{CurveSpec, LineStyle, PlotWidget, Symbol, YAxis};

const W: usize = 400;
const H: usize = 300;

/// Red pixel counts `(above, below)` the marker's center row, and whether the
/// center column is red at `0.8 * half` above / below the center.
struct Probe {
    above: usize,
    below: usize,
    top_center: bool,
    bottom_center: bool,
}

fn probe(symbol: Symbol) -> Probe {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut plot = PlotWidget::new(&rs, 0);
    let mut spec = CurveSpec::new(&[0.5], &[0.5], Color32::RED);
    spec.symbol = Some(symbol);
    spec.symbol_size = 40.0;
    spec.line_style = LineStyle::None;
    plot.add_curve_spec(spec);
    plot.set_show_colorbar(false);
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
    let c = app
        .borrow()
        .data_to_pixel(0.5, 0.5, YAxis::Left)
        .expect("transform");
    let red = |x: f32, y: f32| {
        let i = (y.round() as usize * W + x.round() as usize) * 4;
        raw[i] > 150 && raw[i + 1] < 100 && raw[i + 2] < 100
    };
    let (mut above, mut below) = (0, 0);
    for dy in -30i32..=30 {
        for dx in -30i32..=30 {
            if red(c.x + dx as f32, c.y + dy as f32) {
                match dy.cmp(&0) {
                    std::cmp::Ordering::Less => above += 1,
                    std::cmp::Ordering::Greater => below += 1,
                    _ => {}
                }
            }
        }
    }
    Probe {
        above,
        below,
        top_center: red(c.x, c.y - 16.0),
        bottom_center: red(c.x, c.y + 16.0),
    }
}

#[test]
fn caret_up_is_the_lower_wedge_and_caret_down_the_upper() {
    let up = probe(Symbol::CaretUp);
    assert!(
        up.below > 100 && up.above < 20,
        "caretup ▲: {} above, {} below",
        up.above,
        up.below
    );
    let down = probe(Symbol::CaretDown);
    assert!(
        down.above > 100 && down.below < 20,
        "caretdown ▼: {} above, {} below",
        down.above,
        down.below
    );
}

#[test]
fn tick_up_is_the_upper_stroke_and_tick_down_the_lower() {
    let up = probe(Symbol::TickUp);
    assert!(
        up.above > 10 && up.below < 5,
        "tickup: {} above, {} below",
        up.above,
        up.below
    );
    let down = probe(Symbol::TickDown);
    assert!(
        down.below > 10 && down.above < 5,
        "tickdown: {} above, {} below",
        down.above,
        down.below
    );
}

#[test]
fn heart_is_upright() {
    let h = probe(Symbol::Heart);
    assert!(h.bottom_center, "the tip points down");
    assert!(!h.top_center, "the cleft is on top");
}

#[test]
fn triangle_keeps_its_apex_up() {
    let t = probe(Symbol::Triangle);
    assert!(
        t.below > t.above,
        "apex up: {} above, {} below",
        t.above,
        t.below
    );
}
