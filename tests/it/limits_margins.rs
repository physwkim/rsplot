//! silx `resetZoom(dataMargins=...)` and `setLimits(margins=...)` widen the
//! limits by per-side ratios of the range; log axes use log10 space.

use egui_kittest::wgpu::{create_render_state, default_wgpu_setup};
use rsplot::egui::Color32;
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{DataMargins, PlotWidget};

fn plot() -> PlotWidget {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    PlotWidget::new(&rs, 0)
}

fn margins() -> DataMargins {
    DataMargins {
        x_min: 0.1,
        x_max: 0.2,
        y_min: 0.3,
        y_max: 0.4,
    }
}

#[test]
fn reset_zoom_with_margins_overrides_the_stored_margins() {
    let mut p = plot();
    p.add_curve(&[0.0, 10.0], &[0.0, 100.0], Color32::RED);
    p.reset_zoom_with_margins(margins());
    let (x0, x1, y0, y1) = p.plot().limits;
    assert!(
        (x0 + 1.0).abs() < 1e-9 && (x1 - 12.0).abs() < 1e-9,
        "{x0} {x1}"
    );
    assert!(
        (y0 + 30.0).abs() < 1e-9 && (y1 - 140.0).abs() < 1e-9,
        "{y0} {y1}"
    );
    // The stored margins are untouched: a plain reset has none.
    p.reset_zoom();
    assert_eq!(p.plot().limits, (0.0, 10.0, 0.0, 100.0));
}

#[test]
fn set_limits_with_margins_widens_the_given_limits() {
    let mut p = plot();
    p.set_limits_with_margins(0.0, 10.0, 0.0, 100.0, None, margins());
    assert_eq!(p.plot().limits, (-1.0, 12.0, -30.0, 140.0));
}

#[test]
fn data_margins_round_trip() {
    let mut p = plot();
    p.set_data_margins(margins());
    assert_eq!(p.data_margins(), margins());
    p.add_curve(&[0.0, 10.0], &[0.0, 100.0], Color32::RED);
    p.reset_zoom();
    assert_eq!(p.plot().limits, (-1.0, 12.0, -30.0, 140.0));
}
