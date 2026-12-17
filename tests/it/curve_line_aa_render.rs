//! A solid curve line is drawn as the reference GL driver draws silx's
//! GL_LINE_SMOOTH lines, so a column through a horizontal line sums to its
//! width in pixels (points at 96 dpi). Needs a GPU.

use std::cell::RefCell;
use std::rc::Rc;

use egui_kittest::Harness;
use egui_kittest::wgpu::WgpuTestRenderer;
use rsplot::egui::{self, Color32};
use rsplot::{CurveSpec, LineStyle, PlotWidget, Shape, YAxis};

const W: usize = 400;
const H: usize = 300;

/// Sum of red coverage down the column through the middle of a horizontal red
/// line of `width`, with the line centred at data `y`.
fn column_coverage(width: f32, y: f64) -> f32 {
    let rs = crate::gpu::render_state();
    rsplot::install(&rs);
    let mut plot = PlotWidget::new(&rs, 0);
    let ys = [y, y];
    let mut spec = CurveSpec::new(&[0.1, 0.9], &ys, Color32::RED);
    spec.line_width = width;
    plot.add_curve_spec(spec);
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
        .with_pixels_per_point(1.0)
        .renderer(WgpuTestRenderer::from_render_state(rs))
        .build_ui(move |ui| {
            app_ui.borrow_mut().show(ui);
        });
    harness.step();
    harness.step();
    let image = harness.render().expect("headless wgpu render");
    let raw = image.as_raw();
    let c = app.borrow().data_to_pixel(0.5, y, YAxis::Left).unwrap();
    let col = c.x.round() as usize;
    let row = c.y.round() as i64;
    (row - 20..row + 20)
        .map(|r| {
            let i = (r as usize * W + col) * 4;
            (f32::from(raw[i]) - f32::from(raw[i + 1])) / 255.0
        })
        .sum()
}

#[test]
fn line_column_sums_to_its_width() {
    // Several sub-pixel phases of the line centre; each must sum to the width.
    for width in [2.0_f32, 3.0] {
        for y in [0.5, 0.503, 0.507, 0.51] {
            let sum = column_coverage(width, y);
            let want = width * 4.0 / 3.0; // points at 96 dpi
            assert!(
                (sum - want).abs() < 0.2,
                "width {width} pt at y {y}: column coverage {sum}, want {want}"
            );
        }
    }
}

/// Green channel of the column through the middle of horizontal red lines of
/// `width_px` device pixels at 2x, one line per `1/32` px of sub-pixel phase.
fn phase_column_at_2x(width_px: f32) -> Vec<u8> {
    let rs = crate::gpu::render_state();
    rsplot::install(&rs);
    let mut plot = PlotWidget::new(&rs, 0);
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
        .with_pixels_per_point(2.0)
        .renderer(WgpuTestRenderer::from_render_state(rs))
        .build_ui(move |ui| {
            app_ui.borrow_mut().show(ui);
        });
    harness.step();
    harness.step();
    // Data units per device pixel along y.
    let row = |y: f64| 2.0 * app.borrow().data_to_pixel(0.5, y, YAxis::Left).unwrap().y;
    let unit = 0.5 / f64::from(row(0.25) - row(0.75));
    for i in 0..32 {
        let y = 0.1 + f64::from(i) * (10.0 + 1.0 / 32.0) * unit;
        let ys = [y, y];
        let mut spec = CurveSpec::new(&[0.1, 0.9], &ys, Color32::RED);
        spec.line_width = width_px * 72.0 / 96.0 / 2.0;
        app.borrow_mut().add_curve_spec(spec);
    }
    harness.step();
    harness.step();
    let image = harness.render().expect("headless wgpu render");
    let raw = image.as_raw();
    let col = app.borrow().data_to_pixel(0.5, 0.5, YAxis::Left).unwrap().x;
    let col = (2.0 * col).round() as usize;
    let (top, bottom) = (row(0.95).round() as usize, row(0.05).round() as usize);
    (top..bottom)
        .map(|r| raw[(r * 2 * W + col) * 4 + 1])
        .collect()
}

#[test]
fn line_width_rounds_to_an_eighth_pixel_and_at_least_half() {
    for (width, drawn) in [(2.70, 2.75), (2.65, 2.625), (0.2, 0.5)] {
        assert_eq!(
            phase_column_at_2x(width),
            phase_column_at_2x(drawn),
            "a {width} px line must draw as {drawn} px"
        );
    }
}

#[test]
fn line_edge_coverage_takes_sixteen_steps_and_blanks_under_a_sixteenth() {
    // 255 * coverage of each step, as read back from the reference driver.
    const STEPS: [u8; 16] = [
        0, 16, 33, 49, 66, 82, 99, 115, 140, 156, 173, 189, 205, 222, 238, 255,
    ];
    let column = phase_column_at_2x(2.625);
    let mut seen: Vec<u8> = column.iter().map(|g| 255 - g).collect();
    seen.sort_unstable();
    seen.dedup();
    assert!(
        seen.iter()
            .all(|c| STEPS.iter().any(|s| c.abs_diff(*s) <= 1)),
        "coverage values off the 16 steps: {seen:?}"
    );
    assert!(
        seen.len() >= 12,
        "the phases must reach the steps: {seen:?}"
    );
}

/// Which path draws a line: the curve shader or the overlay painter.
#[derive(Clone, Copy)]
enum Path {
    Curve,
    Overlay,
}

/// The columns a red line of `width_pt` covers, drawn between the screen
/// positions `a` and `b` (pixels at 1x, in the data area), each with its
/// largest coverage out of 255.
fn column_ends(width_pt: f32, a: (f32, f32), b: (f32, f32)) -> Vec<(usize, u8)> {
    let patch = line_patch(Path::Curve, &LineStyle::Solid, width_pt, a, b);
    let left = a.0.min(b.0) as usize - 4;
    (0..patch[0].len())
        .filter_map(|i| {
            let most = patch.iter().map(|row| row[i]).max()?;
            (most > 8).then_some((left + i, most))
        })
        .collect()
}

/// The red coverage out of 255 of the pixels within 4 px of the box of the line
/// from `a` to `b`, as rows.
fn line_patch(
    path: Path,
    style: &LineStyle,
    width_pt: f32,
    a: (f32, f32),
    b: (f32, f32),
) -> Vec<Vec<u8>> {
    let rs = crate::gpu::render_state();
    rsplot::install(&rs);
    let mut plot = PlotWidget::new(&rs, 0);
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
        .with_pixels_per_point(1.0)
        .renderer(WgpuTestRenderer::from_render_state(rs))
        .build_ui(move |ui| {
            app_ui.borrow_mut().show(ui);
        });
    harness.step();
    harness.step();
    let data = |(px, py): (f32, f32)| {
        let plot = app.borrow();
        let at = |x, y| plot.data_to_pixel(x, y, YAxis::Left).unwrap();
        let (lo, hi) = (at(0.0, 0.0), at(1.0, 1.0));
        (
            f64::from((px - lo.x) / (hi.x - lo.x)),
            f64::from((py - lo.y) / (hi.y - lo.y)),
        )
    };
    let ((x0, y0), (x1, y1)) = (data(a), data(b));
    let (xs, ys) = ([x0, x1], [y0, y1]);
    match path {
        Path::Curve => {
            let mut spec = CurveSpec::new(&xs, &ys, Color32::RED);
            spec.line_width = width_pt;
            spec.line_style = style.clone();
            app.borrow_mut().add_curve_spec(spec);
        }
        Path::Overlay => {
            let shape = Shape::polyline(xs.to_vec(), ys.to_vec())
                .with_color(Color32::RED)
                .with_line_width(width_pt)
                .with_line_style(style.clone());
            app.borrow_mut().add_shape_data(&shape);
        }
    }
    harness.step();
    harness.step();
    let image = harness.render().expect("headless wgpu render");
    let raw = image.as_raw();
    let cols = a.0.min(b.0) as usize - 4..a.0.max(b.0) as usize + 5;
    (a.1.min(b.1) as usize - 4..a.1.max(b.1) as usize + 5)
        .map(|row| {
            cols.clone()
                .map(|col| {
                    let i = (row * W + col) * 4;
                    raw[i].saturating_sub(raw[i + 1])
                })
                .collect()
        })
        .collect()
}

/// silx draws curves and overlay lines with one program (`GLLines2D`,
/// GLPlotCurve.py:457, 490), so the painter covers the pixels the curve shader
/// does. The overlay vertices truncate to the pixel boundary the curve is
/// given (GLPlotFrame.py:758). Where the covered area is a whole number of
/// 16ths, the shader's interpolated distance may fall one step short (25 of 255
/// at the half step).
#[test]
fn an_overlay_line_covers_the_pixels_a_curve_does() {
    let lines = [
        ((150.0, 100.0), (170.0, 100.0)),
        ((170.0, 100.0), (150.0, 100.0)),
        ((150.0, 100.0), (150.0, 120.0)),
        ((150.0, 100.0), (170.0, 106.0)),
        ((170.0, 107.0), (150.0, 100.0)),
        ((150.0, 100.0), (158.0, 121.0)),
    ];
    for style in [LineStyle::Solid, LineStyle::Dashed] {
        for width in [1.0, 1.5, 3.0] {
            for (a, b) in lines {
                let inside = |(x, y): (f32, f32)| (x + 0.3, y + 0.3);
                let curve = line_patch(Path::Curve, &style, width, a, b);
                let overlay = line_patch(Path::Overlay, &style, width, inside(a), inside(b));
                let off: Vec<_> = (0..curve.len())
                    .flat_map(|r| (0..curve[r].len()).map(move |c| (r, c)))
                    .filter(|&(r, c)| curve[r][c].abs_diff(overlay[r][c]) > 25)
                    .map(|(r, c)| (r, c, curve[r][c], overlay[r][c]))
                    .collect();
                assert!(
                    off.is_empty(),
                    "{style:?} {width} pt {a:?} to {b:?}: (row, col, curve, overlay) {off:?}"
                );
            }
        }
    }
}

#[test]
fn thin_line_ends_cover_the_columns_a_gl_line_leaves_the_diamond_of() {
    // Segment ends in pixels, and the first of the 20 columns the reference
    // driver covers.
    let cases = [
        ((150.9, 100.5), (170.9, 100.5), 150),
        ((151.1, 100.5), (171.1, 100.5), 151),
        ((170.9, 100.5), (150.9, 100.5), 151),
        // Sloped, 0.3 down per pixel: the row offset moves the diamond's exit.
        ((150.5, 100.2), (170.5, 106.2), 150),
        ((150.75, 100.2), (170.75, 106.2), 151),
        ((170.75, 106.2), (150.75, 100.2), 151),
    ];
    for (a, b, first) in cases {
        for width in [1.0, 1.5] {
            let columns: Vec<_> = column_ends(width, a, b).iter().map(|c| c.0).collect();
            assert_eq!(
                columns,
                (first..first + 20).collect::<Vec<_>>(),
                "width {width} pt from {a:?} to {b:?}"
            );
        }
    }
}

#[test]
fn wide_line_ends_cover_an_eighth_pixel_past_the_segment() {
    // 3 pt is 4 px. Coverage of the two partly covered columns, as read back
    // from the reference driver.
    for (a, b, first, last) in [
        (150.5, 170.5, (150, 164), (170, 164)),
        (150.9375, 170.9375, (150, 49), (171, 16)),
        (170.9375, 150.9375, (150, 49), (171, 16)),
    ] {
        let columns = column_ends(3.0, (a, 100.5), (b, 100.5));
        let ends = [columns[0], columns[columns.len() - 1]];
        for (got, want) in ends.iter().zip([first, last]) {
            assert!(
                got.0 == want.0 && got.1.abs_diff(want.1) <= 1,
                "from {a} to {b}: ends {ends:?}, want {first:?} {last:?}"
            );
        }
        assert!(columns[1..columns.len() - 1].iter().all(|c| c.1 == 255));
    }
}
