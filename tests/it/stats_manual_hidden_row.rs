//! A manual-mode all-items stats table keeps the row of a curve hidden since
//! the last rebuild (silx `_plotItemChanged` returns in manual mode).

use egui_kittest::wgpu::{create_render_state, default_wgpu_setup};
use rsplot::egui::Color32;
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{PlotWidget, StatsWidget, UpdateMode};

#[test]
fn manual_all_items_stats_keep_the_row_of_a_curve_hidden_after_the_rebuild() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    let mut p = PlotWidget::new(&rs, 0);
    let x = [0.0, 1.0, 2.0];
    p.add_curve_with_legend(&x, &[0.0, 1.0, 0.0], Color32::RED, "first");
    p.add_curve_with_legend(&x, &[1.0, 0.0, 1.0], Color32::BLUE, "second");
    let mut stats = StatsWidget::new();
    stats.set_update_mode(UpdateMode::Manual);
    assert_eq!(p.feed_all_stats(&mut stats, None), 2);
    let second = p.curve_by_legend("second").unwrap();
    p.set_item_visible(second, false);
    p.feed_all_stats(&mut stats, None);
    assert_eq!(stats.rows().len(), 2);
    stats.request_update();
    p.feed_all_stats(&mut stats, None);
    assert_eq!(stats.rows().len(), 1);
}
