//! Filled symbols are anti-aliased like silx's `alphaSymbol` (GLPlotCurve.py:612-632):
//! the edge ramps over one pixel instead of a hard discard. Needs a GPU.
mod common {
    pub mod marker_cov;
}
use common::marker_cov::assert_parity;
use rsplot::Symbol;

#[test]
fn circle_coverage_matches_silx() {
    assert_parity(Symbol::Circle, 6.0, 8.0, 0.03);
}

#[test]
fn diamond_coverage_matches_silx() {
    assert_parity(Symbol::Diamond, 6.0, 8.0, 0.03);
}
