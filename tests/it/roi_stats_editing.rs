//! silx `_StatsROITable._registerROI`: while an area ROI is being edited the
//! table ignores its `sigRegionChanged`; the rows catch up when the editing
//! finishes (`_endFiltering`).

use egui_kittest::Harness;
use egui_kittest::wgpu::{WgpuTestRenderer, create_render_state, default_wgpu_setup};
use rsplot::egui;
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{Colormap, PlotWidget, Roi, RoiStatsWidget, YAxis};

type State = (PlotWidget, RoiStatsWidget);

fn counted(h: &Harness<'static, State>) -> String {
    h.state().1.row_texts(0)[3].clone()
}

fn setup() -> Harness<'static, State> {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut p = PlotWidget::new(&rs, 0);
    p.set_limits(-5.0, 15.0, -5.0, 15.0, None);
    let img = p.add_image(10, 10, &[1.0; 100], Colormap::viridis(0.0, 1.0));
    let roi = p.add_roi(Roi::Rect {
        x: (1.0, 9.0),
        y: (1.0, 9.0),
    });
    p.rois_mut()[roi].editable = true;
    let mut w = RoiStatsWidget::new();
    assert!(p.add_roi_stats_item(&mut w, img, roi));
    let mut h = Harness::builder()
        .with_size(egui::vec2(400.0, 400.0))
        .with_pixels_per_point(1.0)
        .renderer(WgpuTestRenderer::from_render_state(rs))
        .build_ui_state(
            |ui, (p, w): &mut State| {
                p.show(ui);
                p.feed_roi_stats(w);
            },
            (p, w),
        );
    h.step();
    h.step();
    h
}

#[test]
fn an_area_roi_is_not_recomputed_until_its_editing_finishes() {
    let mut h = setup();
    let before = counted(&h);
    let px =
        |h: &Harness<'static, State>, x, y| h.state().0.data_to_pixel(x, y, YAxis::Left).unwrap();
    let p0 = px(&h, 5.0, 5.0);
    let p1 = px(&h, 8.0, 8.0);
    h.drag_at(p0);
    h.step();
    for t in [0.2f32, 0.5, 0.8, 1.0] {
        h.hover_at(p0 + (p1 - p0) * t);
        h.step();
    }
    h.step();
    // The ROI has moved (x 4..12 holds fewer pixels) but is mid-edit.
    let Roi::Rect { x, .. } = h.state().0.rois()[0].roi else {
        unreachable!()
    };
    assert!(x.0 > 1.5, "{x:?}");
    assert_eq!(counted(&h), before, "no update while editing");
    h.drop_at(p1);
    h.step();
    h.step();
    assert_ne!(counted(&h), before, "recomputed once the editing finished");
}

fn sentinel(h: &mut Harness<'static, State>) {
    let mut rows = h.state().1.rows().to_vec();
    rows[0].legend = "sentinel".into();
    h.state_mut().1.set_rows(rows);
}

fn legend(h: &Harness<'static, State>) -> String {
    h.state().1.rows()[0].legend.clone()
}

fn replace_image(h: &mut Harness<'static, State>) {
    let (p, _) = h.state_mut();
    let img = p.get_items().first().copied().expect("image");
    let data = rsplot::ImageData::new(10, 10, vec![2.0; 100], Colormap::viridis(0.0, 1.0));
    assert!(p.update_image_data(img, &data));
}

#[test]
fn auto_mode_keeps_the_rows_while_nothing_changed_and_follows_a_data_change() {
    let mut h = setup();
    sentinel(&mut h);
    h.step();
    h.step();
    assert_eq!(legend(&h), "sentinel", "unchanged inputs keep the rows");
    replace_image(&mut h);
    h.step();
    h.step();
    assert_ne!(legend(&h), "sentinel", "a data change refreshes the rows");
}

#[test]
fn a_data_change_during_an_area_roi_edit_recomputes_its_rows_from_the_live_roi() {
    let mut h = setup();
    let before = counted(&h);
    let px =
        |h: &Harness<'static, State>, x, y| h.state().0.data_to_pixel(x, y, YAxis::Left).unwrap();
    let p0 = px(&h, 5.0, 5.0);
    let p1 = px(&h, 8.0, 8.0);
    h.drag_at(p0);
    h.step();
    for t in [0.2f32, 0.5, 0.8, 1.0] {
        h.hover_at(p0 + (p1 - p0) * t);
        h.step();
    }
    h.step();
    assert_eq!(counted(&h), before, "held while editing");
    replace_image(&mut h);
    h.step();
    h.step();
    assert_ne!(
        counted(&h),
        before,
        "the changed item's rows use the live ROI"
    );
    assert!(h.state().0.roi_editing().is_some(), "still editing");
}
