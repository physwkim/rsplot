//! silx `RegionOfInterestManager.addRoi(roi, index=)` inserts at a position.

use egui_kittest::wgpu::{create_render_state, default_wgpu_setup};
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{PlotEvent, PlotWidget, Roi};

fn rect(x: f64) -> Roi {
    Roi::Rect {
        x: (x, x + 1.0),
        y: (0.0, 1.0),
    }
}

fn first_x(p: &PlotWidget) -> Vec<f64> {
    p.rois()
        .iter()
        .map(|r| match r.roi {
            Roi::Rect { x, .. } => x.0,
            _ => unreachable!(),
        })
        .collect()
}

fn plot() -> PlotWidget {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    PlotWidget::new(&rs, 0)
}

#[test]
fn add_roi_at_inserts_at_the_position_and_keeps_the_current_roi() {
    let mut p = plot();
    p.add_roi(rect(0.0));
    p.add_roi(rect(10.0));
    p.add_roi(rect(20.0));
    p.set_current_roi(Some(1));
    p.drain_events();

    assert_eq!(p.add_roi_at(1, rect(5.0)), 1);
    assert_eq!(first_x(&p), [0.0, 5.0, 10.0, 20.0]);
    // The current ROI is still the one at x=10, now at index 2.
    assert_eq!(p.current_roi(), Some(2));
    assert!(p.rois()[2].selected && !p.rois()[1].selected);
    let events = p.drain_events();
    assert!(
        events
            .iter()
            .any(|e| matches!(e, PlotEvent::RoiAdded { index: 1 })),
        "{events:?}"
    );
}

#[test]
fn add_roi_at_past_the_end_appends() {
    let mut p = plot();
    p.add_roi(rect(0.0));
    assert_eq!(p.add_roi_at(99, rect(1.0)), 1);
    assert_eq!(first_x(&p), [0.0, 1.0]);
}
