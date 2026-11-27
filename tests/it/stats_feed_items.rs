//! silx `StatsWidget` item selection: active-only mode lists the active
//! curve, scatter and image (`getSelectedItems` over `_ACTIVE_ITEM_KINDS`);
//! all-items mode lists the visible items (`getItems`). Needs a GPU.

use egui_kittest::wgpu::{create_render_state, default_wgpu_setup};
use rsplot::egui::Color32;
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{Colormap, PlotWidget, StatsWidget};

fn plot() -> PlotWidget {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    PlotWidget::new(&rs, 0)
}

fn labels(s: &StatsWidget) -> Vec<String> {
    s.rows().iter().map(|(l, _)| l.clone()).collect()
}

#[test]
fn active_only_mode_lists_the_active_curve_and_image() {
    let mut p = plot();
    let c = p.add_curve(&[0.0, 1.0], &[1.0, 2.0], Color32::RED);
    let i = p.add_image(2, 2, &[0.0, 1.0, 2.0, 3.0], Colormap::viridis(0.0, 3.0));
    p.set_active_curve(Some(c));
    p.set_active_image(Some(i));
    let mut s = StatsWidget::default();
    assert!(p.feed_active_stats(&mut s, None));
    assert_eq!(labels(&s).len(), 2, "{:?}", labels(&s));
}

#[test]
fn all_items_mode_skips_invisible_items() {
    let mut p = plot();
    let a = p.add_curve(&[0.0, 1.0], &[1.0, 2.0], Color32::RED);
    p.add_curve(&[0.0, 1.0], &[3.0, 4.0], Color32::BLUE);
    p.set_item_visible(a, false);
    let mut s = StatsWidget::default();
    assert_eq!(p.feed_all_stats(&mut s, None), 1);
}
