//! Plot text sits where silx's `Text2D` quads put it: the rasterised text is
//! the ink plus one blank column either side and one blank row below
//! (`utils/matplotlib.py rasterMathText`), aligned as a whole
//! (`GLText.getVertices`). Needs a GPU (real or software).

use std::cell::RefCell;
use std::rc::Rc;

use egui_kittest::Harness;
use egui_kittest::wgpu::{WgpuTestRenderer, create_render_state, default_wgpu_setup};
use rsplot::egui;
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{CurveSpec, PlotWidget, YAxis};

const W: usize = 700;
const H: usize = 520;

struct Shot {
    raw: Vec<u8>,
}

impl Shot {
    fn dark(&self, x: usize, y: usize) -> bool {
        let i = (y * W + x) * 4;
        u32::from(self.raw[i]) + u32::from(self.raw[i + 1]) + u32::from(self.raw[i + 2]) < 510
    }
    /// Ink bounding box `(x0, x1, y0, y1)`, inclusive, of the dark pixels in a box.
    fn ink(
        &self,
        (x0, y0, x1, y1): (usize, usize, usize, usize),
    ) -> Option<(usize, usize, usize, usize)> {
        let mut bb: Option<(usize, usize, usize, usize)> = None;
        for y in y0..y1 {
            for x in x0..x1 {
                if self.dark(x, y) {
                    bb = Some(match bb {
                        None => (x, x, y, y),
                        Some((a, b, c, d)) => (a.min(x), b.max(x), c.min(y), d.max(y)),
                    });
                }
            }
        }
        bb
    }
}

fn shot() -> Shot {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut plot = PlotWidget::new(&rs, 0);
    plot.set_background_colors(egui::Color32::WHITE, egui::Color32::WHITE);
    plot.set_show_colorbar(false);
    plot.set_auto_reset_zoom(false);
    plot.set_graph_title("Title");
    plot.add_curve_spec(CurveSpec::new(&[0.0, 1.0], &[0.0, 1.0], egui::Color32::RED));
    plot.set_graph_x_limits(0.0, 1.0);
    plot.set_graph_y_limits(0.0, 1.0, YAxis::Left);
    let app = Rc::new(RefCell::new(plot));
    let app_ui = app.clone();
    let mut harness = Harness::builder()
        .with_size(egui::vec2(W as f32, H as f32))
        .renderer(WgpuTestRenderer::from_render_state(rs))
        .build_ui(move |ui| {
            app_ui.borrow_mut().show(ui);
        });
    rsplot::set_dots_per_inch(&harness.ctx, 101.6);
    harness.step();
    harness.step();
    let raw = harness.render().expect("headless wgpu render").into_raw();
    Shot { raw }
}

/// The first dark pixel scanning `range` along a row or column.
fn frame(s: &Shot, range: std::ops::Range<usize>, at: impl Fn(usize) -> (usize, usize)) -> usize {
    range
        .clone()
        .find(|&v| {
            let (x, y) = at(v);
            s.dark(x, y)
        })
        .unwrap_or_else(|| panic!("no frame line in {range:?}"))
}

fn frames(s: &Shot) -> (usize, usize, usize) {
    let left = frame(s, 100..130, |x| (x, 250));
    let top = frame(s, 40..70, |y| (300, y));
    let bottom = frame(s, 420..450, |y| (300, y));
    (left, top, bottom)
}

/// silx: a tick label is right-aligned on `frame - 5`, and the raster's blank
/// column puts its ink 2 px left of that (`83` for the frame at `90`).
#[test]
fn y_tick_labels_end_seven_px_left_of_the_frame() {
    let s = shot();
    let (left, top, bottom) = frames(&s);
    let ink = s.ink((60, top + 1, left - 3, bottom)).unwrap();
    assert_eq!(ink.1, left - 7, "{ink:?}");
    // The rows are unchanged: one label per 76 px, 10 rows high.
    let rows: Vec<usize> = (top + 1..bottom)
        .filter(|&y| (60..left - 3).any(|x| s.dark(x, y)))
        .collect();
    assert_eq!(
        &rows[5..15],
        &(129..139).collect::<Vec<_>>()[..],
        "{rows:?}"
    );
}

/// silx: x tick labels are top-aligned on `frame + 5`; the baseline sits
/// `round(0.972 em)` below the quad top, so the digits' ink starts 8 px below
/// the frame row (`442` for the frame at `434`).
#[test]
fn x_tick_labels_start_eight_px_below_the_frame() {
    let s = shot();
    let (left, _, bottom) = frames(&s);
    let ink = s.ink((left + 1, bottom + 3, 620, bottom + 30)).unwrap();
    assert_eq!(ink.2, bottom + 8, "{ink:?}");
}

/// silx: the title quad is bottom-aligned on `margins.top - 5`
/// (`GLPlotFrame.py:335`), `frame - 4`, and the raster keeps one blank row below
/// the ink (`77` for the frame at `83`).
#[test]
fn the_title_ends_seven_px_above_the_frame() {
    let s = shot();
    let (_, top, _) = frames(&s);
    let ink = s.ink((200, 9, 560, top - 1)).unwrap();
    assert_eq!(ink.3, top - 6, "{ink:?}");
}
