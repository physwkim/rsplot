//! On a dark host a plot with no colours set has a black data area. Items and
//! overlays with no colour of their own draw in its light foreground there,
//! not in silx's black. Needs a GPU (real or software).

use egui_kittest::Harness;
use egui_kittest::wgpu::WgpuTestRenderer;
use rsplot::egui::{self, Color32, Pos2};
use rsplot::{CurveSpec, DrawMode, ErrorBars, ItemColor, Line, PlotWidget, Symbol, YAxis};
use std::cell::RefCell;
use std::rc::Rc;

type Shared = Rc<RefCell<PlotWidget>>;

fn dark_plot(setup: impl FnOnce(&mut PlotWidget)) -> (Shared, Harness<'static>) {
    let rs = crate::gpu::render_state();
    rsplot::install(&rs);
    let mut plot = PlotWidget::new(&rs, 0);
    plot.set_show_colorbar(false);
    plot.set_auto_reset_zoom(false);
    setup(&mut plot);
    plot.set_graph_x_limits(0.0, 10.0);
    plot.set_graph_y_limits(0.0, 1.0, YAxis::Left);
    let plot = Rc::new(RefCell::new(plot));
    let p = plot.clone();
    let mut h = Harness::builder()
        .with_accessibility_check(false)
        .with_size(egui::vec2(500.0, 400.0))
        .with_pixels_per_point(1.0)
        .renderer(WgpuTestRenderer::from_render_state(rs))
        .build_ui(move |ui| {
            p.borrow_mut().show(ui);
        });
    h.ctx.set_visuals(egui::Visuals::dark());
    h.run();
    h.run();
    (plot, h)
}

fn at(plot: &Shared, x: f64, y: f64) -> Pos2 {
    plot.borrow()
        .data_to_pixel(x, y, YAxis::Left)
        .expect("inside the data area")
}

/// The greys within `r` px of `p`. Black, the colour silx draws these items
/// in, leaves only 0 on the black data area.
fn greys_near(h: &mut Harness<'_>, plot: &Shared, p: Pos2, r: i32) -> Vec<u8> {
    let fg = plot.borrow().data_foreground_color();
    assert!(
        fg.r() == fg.g() && fg.g() == fg.b() && fg.r() > 128,
        "{fg:?}"
    );
    assert_eq!(plot.borrow().data_background_color(), Color32::BLACK);
    let img = h.render().expect("render");
    let mut greys = Vec::new();
    for dy in -r..=r {
        for dx in -r..=r {
            let (x, y) = ((p.x as i32 + dx) as u32, (p.y as i32 + dy) as u32);
            let [cr, cg, cb, _] = img.get_pixel(x, y).0;
            if cr.abs_diff(cg) <= 2 && cg.abs_diff(cb) <= 2 {
                greys.push(cr);
            }
        }
    }
    greys
}

/// The brightest grey near `p`: an item in the plot's grey foreground,
/// blended over the black data area by antialiasing.
fn grey_near(h: &mut Harness<'_>, plot: &Shared, p: Pos2, r: i32) -> u8 {
    greys_near(h, plot, p, r).into_iter().max().unwrap_or(0)
}

/// Drawn in the foreground: half of it survives a hairline split over two rows.
const SHOWN: u8 = 64;

#[test]
fn an_unset_marker_draws_in_the_foreground() {
    let (plot, mut h) = dark_plot(|p| {
        p.add_x_marker(5.0, ItemColor::UNSET);
        p.add_point_marker(2.0, 0.5, ItemColor::UNSET, Symbol::Plus);
    });
    let line = at(&plot, 5.0, 0.3);
    assert!(grey_near(&mut h, &plot, line, 2) > SHOWN, "x marker");
    let point = at(&plot, 2.0, 0.5);
    assert!(grey_near(&mut h, &plot, point, 2) > SHOWN, "point marker");
}

#[test]
fn an_unset_shape_draws_in_the_foreground() {
    let (plot, mut h) = dark_plot(|p| {
        p.add_rectangle(3.0, 0.2, 7.0, 0.8, ItemColor::UNSET, false);
    });
    let edge = at(&plot, 3.0, 0.5);
    assert!(grey_near(&mut h, &plot, edge, 2) > SHOWN);
}

#[test]
fn an_unset_line_draws_in_the_foreground() {
    let (plot, mut h) = dark_plot(|p| {
        p.plot_mut().add_line(Line::new(0.0, 0.5));
    });
    let on = at(&plot, 5.0, 0.5);
    assert!(grey_near(&mut h, &plot, on, 2) > SHOWN);
}

#[test]
fn error_bars_draw_in_the_foreground() {
    let (plot, mut h) = dark_plot(|p| {
        let x: Vec<f64> = (0..=10).map(f64::from).collect();
        let y = vec![0.5; x.len()];
        let mut spec = CurveSpec::new(&x, &y, Color32::BLUE);
        spec.y_error = Some(ErrorBars::Symmetric(0.3));
        p.add_curve_spec(spec);
    });
    let bar = at(&plot, 5.0, 0.65);
    assert!(grey_near(&mut h, &plot, bar, 2) > SHOWN);
}

#[test]
fn the_crosshair_draws_in_the_foreground() {
    let (plot, mut h) = dark_plot(|p| p.set_graph_cursor(true));
    let pointer = at(&plot, 5.0, 0.5);
    h.hover_at(pointer);
    h.run();
    let on = at(&plot, 5.0, 0.8);
    assert!(grey_near(&mut h, &plot, on, 2) > SHOWN);
}

/// Drag from `from` to `to`, both on pixel centres so the outline's 1 px
/// dashes are not blended, and assert the outline's top edge is dashed in the
/// foreground: over black gaps, as on a light colour, not white ones.
fn assert_outline_in_foreground(plot: &Shared, h: &mut Harness<'_>, from: Pos2, to: Pos2) {
    let centre = |p: Pos2| Pos2::new(p.x.floor() + 0.5, p.y.floor() + 0.5);
    let (from, to) = (centre(from), centre(to));
    h.hover_at(from);
    h.run();
    h.drag_at(from);
    h.run();
    h.hover_at(to);
    h.run();
    let fg = plot.borrow().data_foreground_color().r();
    let greys = greys_near(h, plot, Pos2::new(0.5 * (from.x + to.x), from.y), 12);
    assert!(greys.iter().any(|g| g.abs_diff(fg) <= 3), "{greys:?}");
    assert!(greys.iter().all(|&g| g <= fg + 3), "white gaps: {greys:?}");
}

#[test]
fn the_box_zoom_band_draws_in_the_foreground() {
    let (plot, mut h) = dark_plot(|_| {});
    let (from, to) = (at(&plot, 3.0, 0.7), at(&plot, 7.0, 0.3));
    assert_outline_in_foreground(&plot, &mut h, from, to);
}

#[test]
fn the_draw_mode_outline_draws_in_the_foreground() {
    let (plot, mut h) = dark_plot(|p| p.set_select_draw_mode(Some(DrawMode::Rectangle)));
    let (from, to) = (at(&plot, 3.0, 0.7), at(&plot, 7.0, 0.3));
    assert_outline_in_foreground(&plot, &mut h, from, to);
}

#[test]
fn an_owner_white_data_area_keeps_unset_items_black() {
    // The owner takes over only the data area: the theme's light foreground
    // stays on the axes, and the items on white draw in silx's black.
    let (plot, mut h) = dark_plot(|p| {
        p.add_x_marker(5.0, ItemColor::UNSET);
    });
    plot.borrow_mut()
        .set_data_background_color(Some(Color32::WHITE));
    h.run();
    assert_ne!(plot.borrow().foreground_color(), Color32::BLACK);
    let line = at(&plot, 5.0, 0.3);
    let img = h.render().expect("render");
    let mut darkest = u8::MAX;
    for dx in -2..=2 {
        let [r, g, b, _] = img.get_pixel((line.x as i32 + dx) as u32, line.y as u32).0;
        darkest = darkest.min(r.max(g).max(b));
    }
    // A black hairline split over two columns still reaches half of white; the
    // foreground grey (200) on white would not.
    assert!(darkest < 160, "{darkest}");
}
