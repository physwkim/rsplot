//! silx's OpenGL backend scissors the overlay to the plot area and draws a
//! marker or shape line with `GL_LINE_SMOOTH` at `width / 72 * dpi` device px
//! (drawn to 1/8 px, at least 0.5, in 16 coverage steps), centred on the boundary of the truncated device pixel, so its edge pixels
//! carry partial coverage (`GLPlotCurve.py:457, 490`, `GLPlotFrame.dataToPixel`).
//! Needs a GPU (real or software).

use std::cell::RefCell;
use std::rc::Rc;

use egui_kittest::Harness;
use egui_kittest::wgpu::{WgpuTestRenderer, create_render_state, default_wgpu_setup};
use rsplot::egui::{self, Color32, Rect};
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{LineStyle, Marker, PlotWidget, ShapeKind, ShapeSpec, YAxis};

const W: usize = 400;
const H: usize = 300;

struct Shot {
    raw: Vec<u8>,
    area: Rect,
    plot: Rc<RefCell<PlotWidget>>,
}

impl Shot {
    fn px(&self, x: usize, y: usize) -> [u8; 3] {
        let i = (y * W + x) * 4;
        [self.raw[i], self.raw[i + 1], self.raw[i + 2]]
    }
    /// Any pixel that is not the white background.
    fn inked(&self, x: usize, y: usize) -> bool {
        self.px(x, y).iter().any(|&c| c < 245)
    }
    /// Any red coverage: the frame lines beside the plot are grey.
    fn tinted(&self, x: usize, y: usize) -> bool {
        let p = self.px(x, y);
        i32::from(p[0]) - i32::from(p[1]) > 40
    }
    /// The share of the pixel the red line covers, from its green channel.
    fn cover(&self, x: usize, y: usize) -> f32 {
        1.0 - f32::from(self.px(x, y)[1]) / 255.0
    }
    fn blue(&self, x: usize, y: usize) -> bool {
        let p = self.px(x, y);
        p[2] as i32 - p[0] as i32 > 60
    }
}

fn shoot(markers: &[Marker]) -> Shot {
    shoot_with(|plot| {
        for m in markers {
            plot.add_marker_data(m);
        }
    })
}

fn shoot_with(add: impl FnOnce(&mut PlotWidget)) -> Shot {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut plot = PlotWidget::new(&rs, 0);
    add(&mut plot);
    plot.set_show_colorbar(false);
    plot.set_graph_grid(false);
    plot.set_auto_reset_zoom(false);
    plot.set_graph_x_limits(0.0, 1.0);
    plot.set_graph_y_limits(0.0, 1.0, YAxis::Left);
    let plot = Rc::new(RefCell::new(plot));
    let app = plot.clone();
    let mut harness = Harness::builder()
        .with_size(egui::vec2(W as f32, H as f32))
        .with_pixels_per_point(1.0)
        .renderer(WgpuTestRenderer::from_render_state(rs))
        .build_ui(move |ui| {
            app.borrow_mut().show(ui);
        });
    harness.step();
    harness.step();
    let image = harness.render().expect("headless wgpu render");
    let area = plot.borrow().plot_bounds_in_pixels().unwrap();
    Shot {
        raw: image.as_raw().to_vec(),
        area,
        plot,
    }
}

const RED: Color32 = Color32::RED;

/// 1 pt is 1.33 px at 96 dpi, drawn as 1.375: it covers 11/16 of the pixel
/// either side of the truncated pixel's left (top) edge `e`, shown as 189/255.
#[test]
fn a_vline_straddles_the_truncated_pixel_edge() {
    let s = shoot(&[Marker::vline(0.375).with_color(RED)]);
    let e = s
        .plot
        .borrow()
        .data_to_pixel(0.375, 0.5, YAxis::Left)
        .unwrap()
        .x
        .floor() as usize;
    let row = s.area.center().y as usize;
    for x in [e - 1, e] {
        assert!(
            (s.cover(x, row) - 0.741).abs() < 0.05,
            "{x}: {:?}",
            s.px(x, row)
        );
    }
    assert!(!s.inked(e - 2, row) && !s.inked(e + 1, row), "{e}");
}

#[test]
fn an_hline_straddles_the_truncated_pixel_edge() {
    let s = shoot(&[Marker::hline(0.375).with_color(RED)]);
    let e = s
        .plot
        .borrow()
        .data_to_pixel(0.5, 0.375, YAxis::Left)
        .unwrap()
        .y
        .floor() as usize;
    let col = s.area.center().x as usize;
    for y in [e - 1, e] {
        assert!(
            (s.cover(col, y) - 0.741).abs() < 0.05,
            "{y}: {:?}",
            s.px(col, y)
        );
    }
    assert!(!s.inked(col, e - 2) && !s.inked(col, e + 1), "{e}");
}

#[test]
fn a_vline_spans_exactly_the_plot_height() {
    let s = shoot(&[Marker::vline(0.375).with_color(RED)]);
    let col = s
        .plot
        .borrow()
        .data_to_pixel(0.375, 0.5, YAxis::Left)
        .unwrap()
        .x
        .floor() as usize;
    let (top, bottom) = (s.area.top() as usize, s.area.bottom() as usize);
    assert!(
        s.tinted(col, top) && s.tinted(col, bottom - 1),
        "{:?}",
        s.area
    );
    assert!(!s.tinted(col, top - 1), "line above the plot");
    assert!(!s.tinted(col, bottom), "line below the plot");
}

#[test]
fn an_hline_spans_exactly_the_plot_width() {
    let s = shoot(&[Marker::hline(0.375).with_color(RED)]);
    let row = s
        .plot
        .borrow()
        .data_to_pixel(0.5, 0.375, YAxis::Left)
        .unwrap()
        .y
        .floor() as usize;
    let (left, right) = (s.area.left() as usize, s.area.right() as usize);
    assert!(
        s.tinted(left, row) && s.tinted(right - 1, row),
        "{:?}",
        s.area
    );
    assert!(!s.tinted(left - 1, row), "line left of the plot");
    assert!(!s.tinted(right, row), "line right of the plot");
}

/// Count text-coloured pixels outside the plot area on its right.
fn blue_outside_right(s: &Shot) -> usize {
    let right = s.area.right() as usize;
    let mut n = 0;
    for y in 0..H {
        for x in right..W {
            if s.blue(x, y) {
                n += 1;
            }
        }
    }
    n
}

#[test]
fn a_vline_label_is_clipped_to_the_plot_area() {
    let m = Marker::vline(0.95)
        .with_color(Color32::BLUE)
        .with_text("a long marker label");
    let s = shoot(&[m]);
    assert_eq!(blue_outside_right(&s), 0);
}

#[test]
fn a_point_label_is_clipped_to_the_plot_area() {
    let m = Marker::point(0.95, 0.5)
        .with_color(Color32::BLUE)
        .with_text("a long marker label");
    let s = shoot(&[m]);
    assert_eq!(blue_outside_right(&s), 0);
}

/// Coverage of the pixels `e - 4 .. e + 4` along the plot's mid row for a
/// vline shape of `width_pt` at data x = 0.375, `e` being the pixel edge it
/// sits on.
fn shape_columns(width_pt: f32) -> Vec<f32> {
    let s = shoot_with(|p| {
        p.add_shape(ShapeSpec {
            x: &[0.375],
            y: &[0.0],
            kind: ShapeKind::VLine,
            color: RED,
            fill: false,
            overlay: false,
            line_style: LineStyle::Solid,
            line_width: width_pt,
            gap_color: None,
        });
    });
    let e = s
        .plot
        .borrow()
        .data_to_pixel(0.375, 0.5, YAxis::Left)
        .unwrap()
        .x
        .floor() as usize;
    let row = s.area.center().y as usize;
    (e - 4..e + 4).map(|x| s.cover(x, row)).collect()
}

/// As [`shape_columns`] for an hline shape, down the plot's mid column.
fn shape_rows(width_pt: f32) -> Vec<f32> {
    let s = shoot_with(|p| {
        p.add_shape(ShapeSpec {
            x: &[0.0],
            y: &[0.375],
            kind: ShapeKind::HLine,
            color: RED,
            fill: false,
            overlay: false,
            line_style: LineStyle::Solid,
            line_width: width_pt,
            gap_color: None,
        });
    });
    let e = s
        .plot
        .borrow()
        .data_to_pixel(0.5, 0.375, YAxis::Left)
        .unwrap()
        .y
        .floor() as usize;
    let col = s.area.center().x as usize;
    (e - 4..e + 4).map(|y| s.cover(col, y)).collect()
}

/// The line is centred on the edge `e` (index 4): coverage is mirrored about it
/// and sums to the device width.
fn assert_centred(cover: &[f32], device_px: f32) {
    let sum: f32 = cover.iter().sum();
    assert!((sum - device_px).abs() < 0.15, "{cover:?} sums to {sum}");
    for k in 1..4 {
        assert!(
            (cover[4 - k] - cover[3 + k]).abs() < 0.1,
            "{cover:?} not mirrored about the edge"
        );
    }
}

/// 2.25 pt = 3 device px: full on [e - 1, e + 1), half on e - 2 and e + 1.
#[test]
fn an_odd_width_shape_line_is_centred_on_the_pixel_edge() {
    let c = shape_columns(2.25);
    assert_centred(&c, 3.0);
    assert!(
        c[3] > 0.95 && c[4] > 0.95 && (c[2] - 0.5).abs() < 0.1,
        "{c:?}"
    );
}

/// 3 pt = 4 device px: four full columns.
#[test]
fn an_even_width_shape_line_is_centred_on_the_pixel_edge() {
    let c = shape_columns(3.0);
    assert_centred(&c, 4.0);
    assert!(c[2..6].iter().all(|&v| v > 0.95), "{c:?}");
}

/// 0.2 pt is 0.27 device px, drawn at the 0.5 px minimum: 4/16 of each side.
#[test]
fn a_sub_pixel_width_shape_line_keeps_its_partial_coverage() {
    let c = shape_columns(0.2);
    assert_centred(&c, 0.516);
    assert!(c.iter().all(|&v| v < 0.3), "{c:?}");
}

/// The rows are the columns' mirror: GL_LINE_SMOOTH has no flipped-y rule.
#[test]
fn horizontal_shape_lines_are_centred_like_vertical_ones() {
    assert_centred(&shape_rows(3.0), 4.0);
    assert_centred(&shape_rows(2.25), 3.0);
}
