//! Stroke symbols use silx's 1.5/0.5 px smoothstep profile (GLPlotCurve.py:633-725),
//! not a fixed-width hard bar. Needs a GPU.
mod common {
    pub mod marker_cov;
}
use common::marker_cov::assert_parity;
use rsplot::Symbol;

// 6 pt = 8 px; plus/line/tick sizes are odd-rounded to 9 px.
#[test]
fn plus_coverage_matches_silx() {
    assert_parity(Symbol::Plus, 6.0, 9.0, 0.03);
}
#[test]
fn horizontal_line_coverage_matches_silx() {
    assert_parity(Symbol::HorizontalLine, 6.0, 9.0, 0.03);
}
#[test]
fn vertical_line_coverage_matches_silx() {
    assert_parity(Symbol::VerticalLine, 6.0, 9.0, 0.03);
}
#[test]
fn tick_left_coverage_matches_silx() {
    assert_parity(Symbol::TickLeft, 6.0, 9.0, 0.03);
}
#[test]
fn tick_up_coverage_matches_silx() {
    assert_parity(Symbol::TickUp, 6.0, 9.0, 0.03);
}
#[test]
fn cross_coverage_matches_silx() {
    assert_parity(Symbol::Cross, 6.0, 8.0, 0.10);
}
