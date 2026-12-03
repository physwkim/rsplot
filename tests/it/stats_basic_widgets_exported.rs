//! silx exposes `BasicGridStatsWidget` and `BasicLineStatsWidget` from
//! `silx.gui.plot.StatsWidget`; they must be reachable from the crate root.

use rsplot::{BasicGridStatsWidget, BasicLineStatsWidget, UpdateMode};

#[test]
fn basic_stats_widgets_are_exported_at_the_crate_root() {
    let grid = BasicGridStatsWidget::new("curve");
    let line = BasicLineStatsWidget::new("image");
    assert_eq!(grid.kind(), "curve");
    assert_eq!(line.kind(), "image");
    assert_eq!(grid.update_mode(), UpdateMode::Auto);
}
