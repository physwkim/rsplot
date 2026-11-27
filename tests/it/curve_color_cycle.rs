//! A curve added without a colour takes silx's `_getColorAndStyle` cycle:
//! `DEFAULT_PLOT_CURVE_COLORS`, the line style stepping once the colours run
//! out, a reset when the last curve goes, and the active-curve colour skipped.

use egui_kittest::wgpu::{create_render_state, default_wgpu_setup};
use rsplot::egui::Color32;
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{CurveStyle, LineStyle, PlotWidget};

const COLORS: [(u8, u8, u8); 10] = [
    (0x1f, 0x77, 0xb4),
    (0xff, 0x7f, 0x0e),
    (0x2c, 0xa0, 0x2c),
    (0xd6, 0x27, 0x28),
    (0x94, 0x67, 0xbd),
    (0x8c, 0x56, 0x4b),
    (0xe3, 0x77, 0xc2),
    (0x7f, 0x7f, 0x7f),
    (0xbc, 0xbd, 0x22),
    (0x17, 0xbe, 0xcf),
];

fn plot() -> PlotWidget {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    PlotWidget::new(&rs, 0)
}

fn rgb(c: (u8, u8, u8)) -> Color32 {
    Color32::from_rgb(c.0, c.1, c.2)
}

fn next(p: &mut PlotWidget) -> (Color32, LineStyle) {
    let h = p.add_curve_auto(&[0.0, 1.0], &[0.0, 1.0]);
    let d = p.curve_data(h).unwrap();
    (d.color, d.line_style.clone())
}

#[test]
fn colours_then_line_styles_cycle_like_silx() {
    let mut p = plot();
    for c in COLORS {
        assert_eq!(next(&mut p), (rgb(c), LineStyle::Solid));
    }
    // The colours ran out: first colour again, next line style ("--").
    assert_eq!(next(&mut p), (rgb(COLORS[0]), LineStyle::Dashed));
}

#[test]
fn removing_the_last_curve_restarts_the_cycle() {
    let mut p = plot();
    let a = p.add_curve_auto(&[0.0, 1.0], &[0.0, 1.0]);
    next(&mut p);
    assert!(p.remove(a));
    // One curve is left: the cycle goes on.
    assert_eq!(next(&mut p).0, rgb(COLORS[2]));
    p.clear();
    assert_eq!(next(&mut p).0, rgb(COLORS[0]));
}

#[test]
fn the_active_curve_colour_is_skipped() {
    let mut p = plot();
    p.set_active_curve_style(CurveStyle {
        color: Some(rgb(COLORS[0])),
        ..CurveStyle::default()
    });
    assert_eq!(next(&mut p).0, rgb(COLORS[1]));
}

#[test]
fn without_plot_lines_the_style_is_none() {
    let mut p = plot();
    p.set_default_plot_lines(false);
    assert_eq!(next(&mut p), (rgb(COLORS[0]), LineStyle::None));
}

#[test]
fn new_curve_takes_the_default_symbol_when_points_are_on() {
    let mut p = plot();
    p.set_default_plot_points(true);
    let h = p.add_curve(&[0.0, 1.0], &[0.0, 1.0], rgb(COLORS[0]));
    assert_eq!(
        p.curve_data(h).unwrap().symbol,
        Some(rsplot::Symbol::Circle)
    );
    p.set_default_plot_points(false);
    let h = p.add_curve(&[0.0, 1.0], &[0.0, 1.0], rgb(COLORS[0]));
    assert_eq!(p.curve_data(h).unwrap().symbol, None);
}

#[test]
fn explicit_colour_curve_takes_the_current_cycle_style() {
    let mut p = plot();
    for _ in 0..COLORS.len() {
        next(&mut p);
    }
    let h = p.add_curve(&[0.0, 1.0], &[0.0, 1.0], rgb(COLORS[0]));
    assert_eq!(p.curve_data(h).unwrap().line_style, LineStyle::Dashed);
}
