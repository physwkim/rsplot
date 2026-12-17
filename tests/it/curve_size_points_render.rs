//! Curve sizes are silx points: `size / 72 * dpi` with dpi = 96 * pixels_per_point
//! (GLPlotCurve.py:426, 490, 897), so the same spec spans 1x and 2x as many
//! framebuffer pixels at pixels_per_point 2. Needs a GPU (real or software).

use std::cell::RefCell;
use std::rc::Rc;

use egui_kittest::Harness;
use egui_kittest::wgpu::WgpuTestRenderer;
use rsplot::egui::{self, Color32};
use rsplot::{CurveSpec, ErrorBars, LineStyle, PlotWidget, Symbol, YAxis};

const W: usize = 400;
const H: usize = 300;

struct Shot {
    raw: Vec<u8>,
    ppp: usize,
    plot: Rc<RefCell<PlotWidget>>,
}

impl Shot {
    /// Red coverage (0..1) of the framebuffer pixel at `(x, y)`.
    fn cov(&self, x: usize, y: usize) -> f32 {
        let i = (y * W * self.ppp + x) * 4;
        (f32::from(self.raw[i]) - f32::from(self.raw[i + 1])) / 255.0
    }
    /// Black coverage (0..1) of the framebuffer pixel at `(x, y)` over the
    /// white data background.
    fn dark(&self, x: usize, y: usize) -> f32 {
        let i = (y * W * self.ppp + x) * 4;
        let sum: f32 = self.raw[i..i + 3].iter().map(|&v| f32::from(v)).sum();
        1.0 - sum / 765.0
    }
    /// Black coverage summed along row `y`, over `±reach` columns of `cx`.
    fn dark_row_sum(&self, y: usize, cx: usize, reach: usize) -> f32 {
        (cx - reach..=cx + reach).map(|x| self.dark(x, y)).sum()
    }
    /// Framebuffer position of a data point.
    fn at(&self, x: f64, y: f64) -> (f32, f32) {
        let p = self.plot.borrow().data_to_pixel(x, y, YAxis::Left).unwrap();
        (p.x * self.ppp as f32, p.y * self.ppp as f32)
    }
    /// Coverage summed down the column `x`, over `±reach` framebuffer rows of `cy`.
    fn column_sum(&self, x: usize, cy: usize, reach: usize) -> f32 {
        (cy - reach..=cy + reach).map(|y| self.cov(x, y)).sum()
    }
    /// Coverage summed along row `y`, over `±reach` framebuffer columns of `cx`.
    fn row_sum(&self, y: usize, cx: usize, reach: usize) -> f32 {
        (cx - reach..=cx + reach).map(|x| self.cov(x, y)).sum()
    }
}

fn shot(ppp: usize, build: impl FnOnce(&mut PlotWidget)) -> Shot {
    let rs = crate::gpu::render_state();
    rsplot::install(&rs);
    let mut plot = PlotWidget::new(&rs, 0);
    build(&mut plot);
    plot.set_show_colorbar(false);
    plot.set_auto_reset_zoom(false);
    plot.set_graph_x_limits(0.0, 1.0);
    plot.set_graph_y_limits(0.0, 1.0, YAxis::Left);
    let app = Rc::new(RefCell::new(plot));
    let app_ui = app.clone();
    let mut harness = Harness::builder()
        .with_accessibility_check(false)
        .with_theme(egui::Theme::Light)
        .with_size(egui::vec2(W as f32, H as f32))
        .with_pixels_per_point(ppp as f32)
        .renderer(WgpuTestRenderer::from_render_state(rs))
        .build_ui(move |ui| {
            app_ui.borrow_mut().show(ui);
        });
    harness.step();
    harness.step();
    let raw = harness.render().expect("headless wgpu render").into_raw();
    Shot {
        raw,
        ppp,
        plot: app,
    }
}

#[test]
fn line_width_is_points_scaled_by_pixels_per_point() {
    for ppp in [1, 2] {
        let s = shot(ppp, |p| {
            let mut c = CurveSpec::new(&[0.1, 0.9], &[0.5, 0.5], Color32::RED);
            c.line_width = 3.0;
            p.add_curve_spec(c);
        });
        let (cx, cy) = s.at(0.5, 0.5);
        let sum = s.column_sum(cx as usize, cy as usize, 20);
        let want = 4.0 * ppp as f32; // 3 pt = 4 logical px
        assert!(
            (sum - want).abs() < 0.3,
            "ppp {ppp}: width {sum}, want {want}"
        );
    }
}

#[test]
fn marker_size_is_points_scaled_by_pixels_per_point() {
    for ppp in [1, 2] {
        let s = shot(ppp, |p| {
            let mut c = CurveSpec::new(&[0.5], &[0.5], Color32::RED);
            c.line_style = LineStyle::None;
            c.symbol = Some(Symbol::Square);
            c.symbol_size = 6.0;
            p.add_curve_spec(c);
        });
        let (cx, cy) = s.at(0.5, 0.5);
        let sum = s.row_sum(cy as usize, cx as usize, 20);
        let want = 8.0 * ppp as f32; // 6 pt = 8 logical px
        assert!(
            (sum - want).abs() < 1.5,
            "ppp {ppp}: marker {sum}, want {want}"
        );
    }
}

#[test]
fn errorbar_width_and_caps_are_points_scaled_by_pixels_per_point() {
    for ppp in [1, 2] {
        let s = shot(ppp, |p| {
            let mut c = CurveSpec::new(&[0.5], &[0.5], Color32::RED);
            c.line_style = LineStyle::None;
            c.y_error = Some(ErrorBars::Symmetric(0.2));
            p.add_curve_spec(c);
        });
        let (cx, cy) = s.at(0.5, 0.5);
        // Bar: 1 pt = 1.33 logical px wide.
        let bar = s.dark_row_sum(cy as usize, cx as usize, 20);
        let want_bar = 4.0 / 3.0 * ppp as f32;
        assert!(
            (bar - want_bar).abs() < 0.7,
            "ppp {ppp}: bar {bar}, want {want_bar}"
        );
        // Cap: a 7 pt marker, odd-rounded in framebuffer px (9 at 1x, 19 at 2x).
        let (_, top) = s.at(0.5, 0.7);
        let cap = (0..=3)
            .map(|d| s.dark_row_sum(top as usize + d - 1, cx as usize, 30))
            .fold(0.0_f32, f32::max);
        let want_cap = if ppp == 1 { 9.0 } else { 19.0 };
        assert!(
            (cap - want_cap).abs() < 1.5,
            "ppp {ppp}: cap {cap}, want {want_cap}"
        );
    }
}

#[test]
fn dash_pattern_scales_with_width_in_points() {
    for ppp in [1, 2] {
        let s = shot(ppp, |p| {
            let mut c = CurveSpec::new(&[0.1, 0.9], &[0.5, 0.5], Color32::RED);
            c.line_width = 3.0;
            c.line_style = LineStyle::Dashed;
            p.add_curve_spec(c);
        });
        let (x0, cy) = s.at(0.1, 0.5);
        // First "on" span, from the line start: silx's 3.7 dash units of 3 pt = 4 logical px.
        let (x, y) = (x0 as usize + 1, cy as usize);
        let on = (x..).take_while(|&c| s.cov(c, y) > 0.5).count() as f32 + 1.0;
        let want = 14.8 * ppp as f32;
        assert!(
            (on - want).abs() < 1.5 * ppp as f32,
            "ppp {ppp}: on {on}, want {want}"
        );
    }
}

/// silx draws every vertex of a dense curve, so many sub-pixel strokes make
/// its interior solid. The default path must not thin them out.
#[test]
fn dense_curve_interior_is_solid_by_default() {
    let n = 1_000_000;
    let mut s = 0x2545_f491_4f6c_dd1du64;
    let mut unit = move || {
        s ^= s << 13;
        s ^= s >> 7;
        s ^= s << 17;
        (s >> 11) as f64 / (1u64 << 53) as f64
    };
    let x: Vec<f64> = (0..n).map(|i| i as f64 / (n - 1) as f64).collect();
    let y: Vec<f64> = x
        .iter()
        .map(|&v| {
            0.5 + 0.15 * (v * 1000.0).sin() + 0.008 * ((0..12).map(|_| unit()).sum::<f64>() - 6.0)
        })
        .collect();
    for ppp in [1, 2] {
        let s = shot(ppp, |p| {
            p.add_curve_spec(CurveSpec::new(&x, &y, Color32::RED));
        });
        let (mut thin, mut total) = (0, 0);
        for k in 1..40 {
            let (cx, cy) = s.at(0.1 + 0.8 * f64::from(k) / 40.0, 0.5);
            for dy in (-30i32..=30).step_by(3) {
                total += 1;
                if s.cov(cx as usize, (cy as i32 + dy * ppp as i32) as usize) < 0.99 {
                    thin += 1;
                }
            }
        }
        assert_eq!(
            thin, 0,
            "ppp {ppp}: {thin}/{total} interior pixels not solid"
        );
    }
}

#[test]
fn lines_at_epoch_timestamps_land_on_their_data_position() {
    // silx subtracts the data minimum in f64 and composes the offset into the
    // matrix in f64 (GLPlotCurve.py:1194-1204). A raw f32 transform of x ~ 1.8e9
    // misplaces a line by up to 0.17 px.
    let l0 = 1.7954460e9_f64;
    let span = 258_600.0;
    let mut errs = Vec::new();
    for k in 0..12 {
        let xv = l0 + 20_000.0 + f64::from(k) * 19_000.5;
        let xv = f64::from(xv as f32);
        let rs = crate::gpu::render_state();
        rsplot::install(&rs);
        let mut plot = PlotWidget::new(&rs, 0);
        let xs = [xv, xv];
        let ys = [0.0, 1.0];
        let mut c = CurveSpec::new(&xs, &ys, Color32::RED);
        c.line_width = 1.0;
        plot.add_curve_spec(c);
        plot.set_show_colorbar(false);
        plot.set_auto_reset_zoom(false);
        plot.set_graph_x_limits(l0, l0 + span);
        plot.set_graph_y_limits(0.0, 1.0, YAxis::Left);
        let app = Rc::new(RefCell::new(plot));
        let a2 = app.clone();
        let mut h = Harness::builder()
            .with_accessibility_check(false)
            .with_theme(egui::Theme::Light)
            .with_size(egui::vec2(W as f32, H as f32))
            .renderer(WgpuTestRenderer::from_render_state(rs))
            .build_ui(move |ui| {
                a2.borrow_mut().show(ui);
            });
        h.step();
        h.step();
        let raw = h.render().unwrap().into_raw();
        let p = app.borrow().data_to_pixel(xv, 0.5, YAxis::Left).unwrap();
        let y = (p.y) as usize;
        let (mut s, mut sx) = (0.0f64, 0.0f64);
        for x in 0..W {
            let i = (y * W + x) * 4;
            let c = (f64::from(raw[i]) - f64::from(raw[i + 1])) / 255.0;
            s += c;
            sx += c * (x as f64 + 0.5);
        }
        let err = sx / s - f64::from(p.x);
        errs.push(err);
    }
    let worst = errs.iter().fold(0.0f64, |m, e| m.max(e.abs()));
    let mean = errs.iter().sum::<f64>() / errs.len() as f64;
    eprintln!("ERRS {errs:+.3?} mean {mean:+.3}");
    assert!(
        worst < 0.1 && mean.abs() < 0.05,
        "line centroids off by up to {worst:.3} px (mean {mean:+.3})"
    );
}

/// silx draws error bars in `_ErrorBars`' default colour, black, whatever the
/// curve's colour (GLPlotCurve.py:979, built without a colour at :1237).
#[test]
fn error_bars_are_black_not_the_curve_colour() {
    for ppp in [1, 2] {
        let s = shot(ppp, |p| {
            let mut c = CurveSpec::new(&[0.5], &[0.5], Color32::from_rgb(0, 0, 255));
            c.line_style = LineStyle::None;
            c.y_error = Some(ErrorBars::Symmetric(0.2));
            p.add_curve_spec(c);
        });
        let (cx, cy) = s.at(0.5, 0.6);
        let (cx, cy) = (cx as usize, cy as usize);
        let darkest = (cx - 1..=cx + 1)
            .map(|x| {
                let i = (cy * W * ppp + x) * 4;
                s.raw[i..i + 3].iter().map(|&v| u32::from(v)).sum::<u32>()
            })
            .min()
            .unwrap();
        assert!(
            darkest < 20,
            "ppp {ppp}: bar pixel channel sum {darkest}, want black"
        );
    }
}

/// Thickness of a dark line across the profile `at(i)` (i in `lo..=hi`).
fn dark_thickness(s: &Shot, pts: impl Iterator<Item = (usize, usize)>) -> f32 {
    pts.map(|(x, y)| s.dark(x, y)).sum()
}

/// Sixteen bars whose sub-pixel x-phases span the pixel: silx draws error bars
/// as antialiased GL lines, so their thickness is the line width at every phase
/// (a flat quad is 1 or 2 pixels wide instead). Coverage steps every 1/16 px of
/// phase, and a bar within the rasterizer's 1/256 px snapping of a step takes
/// it on WARP and Metal but not on lavapipe, so each bar sits midway between
/// two steps.
#[test]
fn error_bar_thickness_is_the_line_width_at_every_subpixel_phase() {
    let ppp = 1;
    let blank = shot(ppp, |_| {});
    let (left, right) = (blank.at(0.0, 0.5).0, blank.at(1.0, 0.5).0);
    let xs: Vec<f64> = (0..16)
        .map(|k| {
            let px = left.floor() + 20.5 + 17.0 * k as f32 + (2 * k + 1) as f32 / 32.0;
            f64::from(px - left) / f64::from(right - left)
        })
        .collect();
    let s = shot(ppp, |p| {
        for &x in &xs {
            let (xv, yv) = ([x], [0.5]);
            let mut c = CurveSpec::new(&xv, &yv, Color32::BLUE);
            c.line_style = LineStyle::None;
            c.y_error = Some(ErrorBars::Symmetric(0.2));
            p.add_curve_spec(c);
        }
    });
    let (_, cy) = s.at(0.5, 0.6);
    let cy = cy as usize;
    for &x in &xs {
        let (cx, _) = s.at(x, 0.5);
        let cx = cx as usize;
        let t = dark_thickness(&s, (cx - 3..=cx + 3).map(|c| (c, cy)));
        assert!(
            (t - 4.0 / 3.0).abs() < 0.12,
            "x {x}: bar thickness {t}, want 1.333"
        );
    }
}

/// silx draws the caps as H_LINE markers, whose coverage is
/// `smoothstep(1.5, 0.5, |dy|)`: 2 px thick at every phase.
#[test]
fn error_bar_cap_thickness_is_two_pixels_at_every_subpixel_phase() {
    let ys: Vec<f64> = (0..8).map(|k| 0.5 + 0.0011 * k as f64).collect();
    let s = shot(1, |p| {
        for (k, &y) in ys.iter().enumerate() {
            let (xv, yv) = ([0.1 + 0.1 * k as f64], [y]);
            let mut c = CurveSpec::new(&xv, &yv, Color32::BLUE);
            c.line_style = LineStyle::None;
            c.y_error = Some(ErrorBars::Symmetric(0.2));
            p.add_curve_spec(c);
        }
    });
    for (k, &y) in ys.iter().enumerate() {
        let (cx, cy) = s.at(0.1 + 0.1 * k as f64, y + 0.2);
        let (cx, cy) = (cx as usize + 2, cy as usize);
        let t = dark_thickness(&s, (cy - 4..=cy + 4).map(|r| (cx, r)));
        assert!((t - 2.0).abs() < 0.12, "y {y}: cap thickness {t}, want 2.0");
    }
}

/// silx rounds the 1 px stroke symbols to the nearest odd integer of their
/// *framebuffer* size (GLPlotCurve.py:900-906): 6 pt is 9 px at 1x, 17 px at 2x.
#[test]
fn plus_marker_size_rounds_to_odd_framebuffer_pixels() {
    for (ppp, want) in [(1, 9), (2, 17)] {
        let s = shot(ppp, |p| {
            let mut c = CurveSpec::new(&[0.5], &[0.5], Color32::RED);
            c.line_style = LineStyle::None;
            c.symbol = Some(Symbol::Plus);
            c.symbol_size = 6.0;
            p.add_curve_spec(c);
        });
        let (cx, cy) = s.at(0.5, 0.5);
        let (cx, cy) = (cx as usize, cy as usize);
        let covered: Vec<usize> = (cx - 14..=cx + 14)
            .filter(|&x| (cy - 2..=cy + 2).any(|y| s.cov(x, y) > 0.3))
            .collect();
        let len = covered.last().unwrap() - covered[0] + 1;
        assert_eq!(len, want, "ppp {ppp}: arm spans {len} px, want {want}");
    }
}
