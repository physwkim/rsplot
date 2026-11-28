//! The ROI table lists every ROI kind, including the rsplot-only `HRange`,
//! with a non-empty kind and coordinates and no panic.

use egui_kittest::wgpu::{create_render_state, default_wgpu_setup};
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{PlotWidget, RegionOfInterestTableWidget, Roi};

#[test]
fn every_roi_kind_gets_a_sensible_row() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut plot = PlotWidget::new(&rs, 0);
    let rois = [
        Roi::Rect {
            x: (0.0, 1.0),
            y: (0.0, 1.0),
        },
        Roi::HRange { y: (1.0, 2.0) },
        Roi::VRange { x: (1.0, 2.0) },
        Roi::HLine { y: 1.0 },
        Roi::VLine { x: 1.0 },
        Roi::Point { x: 1.0, y: 2.0 },
        Roi::Line {
            start: (0.0, 0.0),
            end: (1.0, 1.0),
        },
        Roi::Polygon { vertices: vec![] },
        Roi::Polygon {
            vertices: vec![(0.0, 0.0), (1.0, 0.0), (0.0, 1.0)],
        },
        Roi::Cross { center: (1.0, 1.0) },
        Roi::Circle {
            center: (0.0, 0.0),
            radius: 1.0,
        },
        Roi::Ellipse {
            center: (0.0, 0.0),
            radii: (2.0, 1.0),
            orientation: 0.0,
        },
        Roi::Band {
            begin: (0.0, 0.0),
            end: (1.0, 1.0),
            width: 0.5,
        },
    ];
    let n = rois.len();
    for r in rois {
        plot.add_roi(r);
    }
    let rows = RegionOfInterestTableWidget::rows(&plot);
    assert_eq!(rows.len(), n);
    for (i, row) in rows.iter().enumerate() {
        assert!(!row.kind.is_empty(), "row {i}");
        if i != 7 {
            assert!(!row.coordinates.is_empty(), "row {i}: {row:?}");
        }
    }
    assert_eq!(rows[1].kind, "Vrange");
    assert_eq!(rows[1].coordinates, "Min: 1.000000; Max: 2.000000");
}
