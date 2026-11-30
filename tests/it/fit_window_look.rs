//! How the fit window looks against silx's `ParametersTab` and `Parameters`
//! (gui/fit/FitWidgets.py, Parameters.py): the "Fit" tab, the table frame.

use std::{cell::RefCell, rc::Rc};

use egui_kittest::kittest::{NodeT, Queryable};
use egui_kittest::wgpu::{WgpuTestRenderer, create_render_state, default_wgpu_setup};
use rsplot::egui::accesskit::Role;
use rsplot::egui_wgpu::RendererOptions;

fn new_fit() -> rsplot::FitWidget {
    let rs = egui_kittest::wgpu::create_render_state(
        egui_kittest::wgpu::default_wgpu_setup(),
        rsplot::egui_wgpu::RendererOptions::default(),
    );
    rsplot::install(&rs);
    rsplot::FitWidget::new(&rs, 1)
}

fn open_fit_window() -> egui_kittest::Harness<'static> {
    let fit = Rc::new(RefCell::new(new_fit()));
    fit.borrow_mut().set_open(true);
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    let mut harness = egui_kittest::Harness::builder()
        .with_size(rsplot::egui::vec2(700.0, 900.0))
        .with_theme(rsplot::egui::Theme::Light)
        .renderer(WgpuTestRenderer::from_render_state(rs))
        .build_ui(move |ui| fit.borrow_mut().show(ui.ctx()));
    harness.run();
    harness
}

/// silx `ParametersTab` is a `QTabWidget`: "Fit" is a selected tab of normal
/// height, not a small highlighted label.
#[test]
fn fit_is_a_selected_tab_of_normal_height() {
    let h = open_fit_window();
    let tab = h.get_by_role_and_label(Role::Tab, "Fit");
    assert_eq!(tab.accesskit_node().is_selected(), Some(true));
    let r = tab.accesskit_node().raw_bounds().unwrap();
    assert!(r.y1 - r.y0 >= 20.0, "tab height {}", r.y1 - r.y0);
    assert!(r.x1 - r.x0 >= 30.0, "tab width {}", r.x1 - r.x0);
}

fn bounds(h: &egui_kittest::Harness<'_>, label: &str) -> rsplot::egui::accesskit::Rect {
    h.get_by_label(label).accesskit_node().raw_bounds().unwrap()
}

/// Luminance of the darkest pixel in the `[x0, x1] x [y0, y1]` box.
fn darkest(img: &rsplot::egui::ColorImage, x0: f64, x1: f64, y0: f64, y1: f64) -> u32 {
    let mut m = u32::MAX;
    for y in y0.round() as usize..=y1.round() as usize {
        for x in x0.round() as usize..=x1.round() as usize {
            let c = img.pixels[y * img.width() + x];
            m = m.min(u32::from(c.r()) + u32::from(c.g()) + u32::from(c.b()));
        }
    }
    m
}

/// silx `Parameters` is a `QTableWidget` in a scroll area with
/// `ScrollBarAsNeeded`: the empty table is shorter than its frame but wider
/// than the window, so only the horizontal bar is shown.
#[test]
fn the_parameter_table_shows_only_the_bar_of_the_axis_that_overflows() {
    let h = open_fit_window();
    let bars: Vec<_> = h
        .query_all_by_role(Role::ScrollBar)
        .map(|n| n.accesskit_node().raw_bounds().unwrap())
        .collect();
    assert_eq!(bars.len(), 1, "{bars:?}");
    assert!(
        bars[0].x1 - bars[0].x0 > bars[0].y1 - bars[0].y0,
        "{bars:?}"
    );
}

/// silx `QTableWidget` draws a grid line between rows and between columns.
#[test]
fn the_parameter_table_has_grid_lines() {
    let mut h = open_fit_window();
    let img = h.render().expect("render");
    let img = rsplot::egui::ColorImage::from_rgba_unmultiplied(
        [img.width() as usize, img.height() as usize],
        img.as_raw(),
    );
    let (r1, r2) = (bounds(&h, "Height1"), bounds(&h, "Position1"));
    let blank = darkest(&img, r1.x0 - 3.0, r1.x0 - 3.0, r1.y0, r1.y0);
    // Between two rows, left of the name text.
    let y = (r1.y1 + r2.y0) / 2.0;
    let row_line = darkest(&img, r1.x0, r1.x0, y - 1.0, y + 1.0);
    assert!(row_line + 60 < blank, "row line {row_line} vs cell {blank}");
    // Between the Height1 cell and its Estimation cell.
    let est = h
        .query_all_by_role(Role::TextInput)
        .next()
        .unwrap()
        .accesskit_node()
        .raw_bounds()
        .unwrap();
    // (the cell content starts 3 px inside the cell)
    let col_line = darkest(&img, est.x0 - 6.0, est.x0 - 3.0, r1.y0, r1.y0);
    assert!(col_line + 60 < blank, "column line {col_line} vs {blank}");
}

/// silx header sections are separated by Fusion's thin gradient line (210 to
/// 194 over a 251 to 236 section).
#[test]
fn the_parameter_headers_are_framed_cells() {
    let mut h = open_fit_window();
    let img = h.render().expect("render");
    let img = rsplot::egui::ColorImage::from_rgba_unmultiplied(
        [img.width() as usize, img.height() as usize],
        img.as_raw(),
    );
    let (a, b) = (bounds(&h, "Parameter"), bounds(&h, "Estimation"));
    let blank = darkest(&img, a.x0 - 3.0, a.x0 - 3.0, a.y0, a.y0);
    let line = darkest(&img, b.x0 - 6.0, b.x0 - 3.0, a.y0, a.y0);
    assert!(line + 25 < blank, "header edge {line} vs {blank}");
}

/// silx's table scroll bars are Fusion bars: the groove is darker than the
/// window, the handle and the end arrows lighter.
#[test]
fn the_table_scroll_bar_groove_is_darker_than_the_window() {
    let mut h = open_fit_window();
    let img = h.render().expect("render");
    let img = rsplot::egui::ColorImage::from_rgba_unmultiplied(
        [img.width() as usize, img.height() as usize],
        img.as_raw(),
    );
    let bar = h
        .query_all_by_role(Role::ScrollBar)
        .map(|n| n.accesskit_node().raw_bounds().unwrap())
        .find(|r| r.x1 - r.x0 > r.y1 - r.y0)
        .expect("horizontal bar");
    let at = |x: f64, y: f64| img.pixels[y as usize * img.width() + x as usize].r();
    let label = bounds(&h, "Function");
    let window = at(label.x0 - 3.0, label.y0);
    // Just left of the right arrow button: the far end of the groove.
    let groove = at(bar.x1 - 14.0 - 3.0, (bar.y0 + bar.y1) / 2.0);
    assert!(groove + 5 <= window, "groove {groove} vs window {window}");
}
