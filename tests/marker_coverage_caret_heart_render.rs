//! Carets and the heart use silx's smoothed edges (GLPlotCurve.py:675-745).
//! Needs a GPU.
mod common {
    pub mod marker_cov;
}
use common::marker_cov::assert_parity;
use rsplot::Symbol;

#[test]
fn caret_up_coverage_matches_silx() {
    assert_parity(Symbol::CaretUp, 6.0, 8.0, 0.05);
}
#[test]
fn caret_left_coverage_matches_silx() {
    assert_parity(Symbol::CaretLeft, 6.0, 8.0, 0.05);
}
#[test]
fn heart_coverage_matches_silx() {
    // The feathered edge is ~0.4 px wide, so one-sample-per-pixel rendering
    // differs from the supersampled reference by a few percent by itself.
    assert_parity(Symbol::Heart, 6.0, 8.0, 0.10);
}
