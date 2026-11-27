//! ROIStatsWidget rows are explicit (item, ROI) pairs (silx `addItem` /
//! `removeItem`), each row showing its own item's legend and kind.

use egui_kittest::wgpu::{create_render_state, default_wgpu_setup};
use rsplot::egui::Color32;
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{Colormap, PlotWidget, Roi, RoiStatsWidget};

fn plot() -> PlotWidget {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    PlotWidget::new(&rs, 0)
}

#[test]
fn rows_are_the_added_item_roi_pairs() {
    let mut p = plot();
    let img = p.add_image(2, 2, &[1.0, 2.0, 3.0, 4.0], Colormap::viridis(0.0, 4.0));
    p.set_item_legend(img, "img");
    let curve = p.add_curve(&[0.0, 1.0, 2.0], &[1.0, 2.0, 3.0], Color32::RED);
    p.set_item_legend(curve, "c");
    let rect = p.add_roi(Roi::Rect {
        x: (0.0, 2.0),
        y: (0.0, 2.0),
    });
    let span = p.add_roi(Roi::VRange { x: (0.0, 1.5) });
    let mut w = RoiStatsWidget::new();

    // Nothing is shown until a pair is added.
    p.feed_roi_stats(&mut w);
    assert!(w.rows().is_empty());

    assert!(p.add_roi_stats_item(&mut w, img, rect));
    assert!(p.add_roi_stats_item(&mut w, curve, span));
    // The same couple twice is refused (silx "already present").
    assert!(!p.add_roi_stats_item(&mut w, img, rect));
    p.feed_roi_stats(&mut w);
    assert_eq!(w.rows().len(), 2);
    assert_eq!(w.row_texts(0)[..2], ["img", "image"]);
    assert_eq!(w.row_texts(1)[..2], ["c", "curve"]);
}

#[test]
fn only_compatible_couples_are_accepted() {
    let mut p = plot();
    let img = p.add_image(2, 2, &[1.0, 2.0, 3.0, 4.0], Colormap::viridis(0.0, 4.0));
    let curve = p.add_curve(&[0.0, 1.0], &[1.0, 2.0], Color32::RED);
    let rect = p.add_roi(Roi::Rect {
        x: (0.0, 2.0),
        y: (0.0, 2.0),
    });
    let span = p.add_roi(Roi::VRange { x: (0.0, 1.5) });
    let mut w = RoiStatsWidget::new();
    // silx: a 2D region pairs with image/scatter, an x-span with curve/histogram.
    assert!(!p.add_roi_stats_item(&mut w, img, span));
    assert!(!p.add_roi_stats_item(&mut w, curve, rect));
    // Unknown item or ROI.
    assert!(!p.add_roi_stats_item(&mut w, 9999, rect));
    assert!(!p.add_roi_stats_item(&mut w, img, 9));
    assert!(w.pairs().is_empty());
}

#[test]
fn removing_a_couple_or_its_item_drops_the_row() {
    let mut p = plot();
    let a = p.add_image(2, 2, &[1.0, 2.0, 3.0, 4.0], Colormap::viridis(0.0, 4.0));
    p.set_item_legend(a, "a");
    let b = p.add_image(2, 2, &[1.0, 2.0, 3.0, 4.0], Colormap::viridis(0.0, 4.0));
    p.set_item_legend(b, "b");
    let rect = p.add_roi(Roi::Rect {
        x: (0.0, 2.0),
        y: (0.0, 2.0),
    });
    let mut w = RoiStatsWidget::new();
    assert!(p.add_roi_stats_item(&mut w, a, rect));
    assert!(p.add_roi_stats_item(&mut w, b, rect));
    p.feed_roi_stats(&mut w);
    assert_eq!(w.rows().len(), 2);

    assert!(p.remove_roi_stats_item(&mut w, a, "ROI 0"));
    assert!(!p.remove_roi_stats_item(&mut w, a, "ROI 0"));
    p.feed_roi_stats(&mut w);
    assert_eq!(w.row_texts(0)[0], "b");

    p.remove(b);
    p.feed_roi_stats(&mut w);
    assert!(w.rows().is_empty());
}

#[test]
fn toolbar_adds_a_couple_through_the_dialog_and_removes_the_selected_row() {
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable;
    let mut p = plot();
    let img = p.add_image(2, 2, &[1.0, 2.0, 3.0, 4.0], Colormap::viridis(0.0, 4.0));
    p.set_item_legend(img, "img");
    p.add_roi(Roi::Rect {
        x: (0.0, 2.0),
        y: (0.0, 2.0),
    });
    let mut h = Harness::new_ui_state(
        |ui, (p, w): &mut (PlotWidget, RoiStatsWidget)| p.show_roi_stats_widget(ui, w),
        (p, RoiStatsWidget::new()),
    );
    h.run();
    h.get_by_label("add item/roi").click();
    h.run();
    h.get_by_label("OK").click();
    h.run();
    assert_eq!(h.state().1.pairs().len(), 1);

    h.get_by_label("img").click();
    h.run();
    h.get_by_label("remove item/roi").click();
    h.run();
    assert!(h.state().1.pairs().is_empty());
}

#[test]
fn manual_update_mode_ignores_data_changes_but_not_roi_changes() {
    use rsplot::{CurveData, UpdateMode};
    let mut p = plot();
    let c = p.add_curve(&[0.0, 1.0, 2.0], &[1.0, 1.0, 1.0], Color32::RED);
    let r = p.add_roi(Roi::VRange { x: (0.0, 2.0) });
    let mut w = RoiStatsWidget::new();
    assert_eq!(w.update_mode(), UpdateMode::Auto);
    assert!(p.add_roi_stats_item(&mut w, c, r));
    p.feed_roi_stats(&mut w);
    let sum = |w: &RoiStatsWidget| w.row_texts(0)[3 + 4].clone();
    assert_eq!(w.row_texts(0)[3], "3");

    w.set_update_mode(UpdateMode::Manual);
    p.update_curve_data(
        c,
        &CurveData::new(vec![0.0, 1.0, 2.0], vec![5.0, 5.0, 5.0], Color32::RED),
    );
    p.feed_roi_stats(&mut w);
    assert_eq!(sum(&w), "3.000", "data change is not shown in manual mode");

    w.request_update();
    p.feed_roi_stats(&mut w);
    assert_eq!(sum(&w), "15.000");

    p.update_curve_data(
        c,
        &CurveData::new(vec![0.0, 1.0, 2.0], vec![1.0, 1.0, 1.0], Color32::RED),
    );
    p.rois_mut()[r].roi = Roi::VRange { x: (0.0, 1.0) };
    p.feed_roi_stats(&mut w);
    assert_eq!(
        w.row_texts(0)[3],
        "2",
        "a ROI change refreshes in manual mode"
    );
}
