//! silx's OpenGL backend scissors the overlay to the plot area and rasterises
//! a 1 px marker line on one pixel column (row) at the truncated device pixel
//! (`BackendOpenGL._renderItems`, `GLPlotFrame.dataToPixel`). Needs a GPU
//! (real or software).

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
    fn red(&self, x: usize, y: usize) -> bool {
        let p = self.px(x, y);
        p[0] > 200 && p[1] < 60 && p[2] < 60
    }
    /// Any pixel that is not the white background.
    fn inked(&self, x: usize, y: usize) -> bool {
        self.px(x, y).iter().any(|&c| c < 245)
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

#[test]
fn a_vline_is_one_opaque_column_at_the_truncated_pixel() {
    let s = shoot(&[Marker::vline(0.375).with_color(RED)]);
    let at = s
        .plot
        .borrow()
        .data_to_pixel(0.375, 0.5, YAxis::Left)
        .unwrap()
        .x;
    let col = at.floor() as usize;
    let row = s.area.center().y as usize;
    assert!(s.red(col, row), "column {col}: {:?}", s.px(col, row));
    assert!(!s.inked(col - 1, row) && !s.inked(col + 1, row), "{col}");
}

#[test]
fn an_hline_is_one_opaque_row_at_the_truncated_pixel() {
    let s = shoot(&[Marker::hline(0.375).with_color(RED)]);
    let at = s
        .plot
        .borrow()
        .data_to_pixel(0.5, 0.375, YAxis::Left)
        .unwrap()
        .y;
    let row = at.floor() as usize;
    let col = s.area.center().x as usize;
    assert!(s.red(col, row), "row {row}: {:?}", s.px(col, row));
    assert!(!s.inked(col, row - 1) && !s.inked(col, row + 1), "{row}");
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
    assert!(s.red(col, top) && s.red(col, bottom - 1), "{:?}", s.area);
    assert!(!s.red(col, top - 1), "line above the plot");
    assert!(!s.red(col, bottom), "line below the plot");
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
    assert!(s.red(left, row) && s.red(right - 1, row), "{:?}", s.area);
    assert!(!s.red(left - 1, row), "line left of the plot");
    assert!(!s.red(right, row), "line right of the plot");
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

/// Columns of the plot's mid row that carry the line's red, for a vline shape
/// of `width_pt` at data x = 0.375, with the pixel edge `e` it was placed at.
fn shape_columns(width_pt: f32) -> (Vec<usize>, usize) {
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
    let cols = (0..W).filter(|&x| s.red(x, row)).collect();
    // No partly covered neighbour: every inked column beside the line is red.
    for x in e - 6..e + 6 {
        if s.inked(x, row) {
            assert!(s.red(x, row), "column {x} is a blend: {:?}", s.px(x, row));
        }
    }
    (cols, e)
}

/// 2.25 pt = 3 device px at 96 dpi: an odd width covers [e - 1, e + 2).
#[test]
fn an_odd_width_shape_line_covers_the_pixel_either_side() {
    let (cols, e) = shape_columns(2.25);
    assert_eq!(cols, vec![e - 1, e, e + 1]);
}

/// 3 pt = 4 device px: an even width is centred on the pixel edge.
#[test]
fn an_even_width_shape_line_is_centred_on_the_pixel_edge() {
    let (cols, e) = shape_columns(3.0);
    assert_eq!(cols, vec![e - 2, e - 1, e, e + 1]);
}

/// 0.2 pt is under one device pixel; GL still draws one whole pixel.
#[test]
fn a_sub_pixel_width_shape_line_is_one_opaque_column() {
    let (cols, e) = shape_columns(0.2);
    assert_eq!(cols, vec![e]);
}

/// Rows of the plot's mid column that carry an hline shape's red, with the
/// pixel edge `e` it was placed at.
fn shape_rows(width_pt: f32) -> (Vec<usize>, usize) {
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
    ((0..H).filter(|&y| s.red(col, y)).collect(), e)
}

/// GL's window y is flipped, so an even width lights one row lower than the
/// vertical case: rows [e - 1, e + 2] against columns [e - 2, e + 1].
#[test]
fn an_even_width_horizontal_shape_line_lights_one_row_lower() {
    let (rows, e) = shape_rows(3.0);
    assert_eq!(rows, vec![e - 1, e, e + 1, e + 2]);
}

#[test]
fn an_odd_width_horizontal_shape_line_covers_the_row_either_side() {
    let (rows, e) = shape_rows(2.25);
    assert_eq!(rows, vec![e - 1, e, e + 1]);
}
