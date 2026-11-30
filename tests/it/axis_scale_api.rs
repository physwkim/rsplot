//! `set_x_scale` / `set_y_scale` carry the full `Scale` (silx `Axis.setScale`)
//! through the widget and the backend, and the legacy log toggles stay wrappers.
//! Needs a GPU (real or software); mirrors `tests/it/log_aspect_toggle.rs`.

use egui_kittest::wgpu::{create_render_state, default_wgpu_setup};
use rsplot::Plot1D;
use rsplot::Scale;
use rsplot::egui::Color32;
use rsplot::egui_wgpu::RendererOptions;

#[test]
fn axis_scales_round_trip_through_the_backend() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut plot = Plot1D::new(&rs, 0);
    let xs: Vec<f64> = (0..=10).map(|i| i as f64 - 5.0).collect();
    let _ = plot.add_curve(&xs, &xs, Color32::RED);

    for s in [Scale::Asinh, Scale::Log10, Scale::Linear, Scale::Asinh] {
        plot.set_y_scale(s);
        assert_eq!(plot.plot().y_scale(), s);
        assert_eq!(plot.y_scale(), s);
        plot.set_x_scale(s);
        assert_eq!(plot.plot().x_scale(), s);
        assert_eq!(plot.x_scale(), s);
    }
    // Asinh is not logarithmic: silx `_isLogarithmic` is `scale == "log"`.
    assert!(!plot.is_x_logarithmic() && !plot.is_y_logarithmic());
    // The legacy toggle leaves Asinh for Linear (silx `setLogarithmic(False)`).
    plot.set_y_log(false);
    assert_eq!(plot.y_scale(), Scale::Linear);
}

#[test]
fn asinh_axis_keeps_the_limits_unlike_the_log_refit() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut plot = Plot1D::new(&rs, 0);
    let xs: Vec<f64> = (0..=10).map(|i| i as f64 - 5.0).collect();
    let _ = plot.add_curve(&xs, &xs, Color32::RED);
    let before = plot.plot().limits;
    plot.set_y_scale(Scale::Asinh);
    assert_eq!(
        plot.plot().limits,
        before,
        "silx skips the log refit for asinh"
    );
}
