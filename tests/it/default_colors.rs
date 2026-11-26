//! silx `PlotWidget.setDefaultColors` / `getDefaultColors` (:3146): the colour
//! list the curve cycle draws from; setting it restarts the cycle, `None`
//! restores `DEFAULT_PLOT_CURVE_COLORS`.

use egui_kittest::wgpu::{create_render_state, default_wgpu_setup};
use rsplot::PlotWidget;
use rsplot::egui::Color32;
use rsplot::egui_wgpu::RendererOptions;

fn plot() -> PlotWidget {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    PlotWidget::new(&rs, 0)
}

fn next(p: &mut PlotWidget) -> Color32 {
    let h = p.add_curve_auto(&[0.0, 1.0], &[0.0, 1.0]);
    p.curve_data(h).unwrap().color
}

const A: Color32 = Color32::from_rgb(1, 2, 3);
const B: Color32 = Color32::from_rgb(4, 5, 6);

#[test]
fn custom_list_cycles_and_setting_restarts_the_cycle() {
    let mut p = plot();
    let first_default = next(&mut p);
    let second_default = next(&mut p);
    assert_ne!(first_default, second_default);

    assert!(p.set_default_colors(Some(vec![A, B])));
    assert_eq!(p.default_colors(), vec![A, B]);
    assert_eq!(next(&mut p), A);
    assert_eq!(next(&mut p), B);
    assert_eq!(next(&mut p), A);

    // Setting again restarts from the first colour.
    assert!(p.set_default_colors(Some(vec![A, B])));
    assert_eq!(next(&mut p), A);
}

#[test]
fn none_restores_the_silx_defaults_and_empty_is_refused() {
    let mut p = plot();
    let defaults = p.default_colors();
    assert_eq!(defaults.len(), 10);
    assert!(p.set_default_colors(Some(vec![A])));
    assert!(!p.set_default_colors(Some(vec![])));
    assert_eq!(p.default_colors(), vec![A]);
    assert!(p.set_default_colors(None));
    assert_eq!(p.default_colors(), defaults);
    assert_eq!(next(&mut p), defaults[0]);
}

#[test]
fn shorter_list_wraps_a_stale_index() {
    // silx `_getColorAndStyle`: an index past a shortened list restarts at 0.
    let mut p = plot();
    for _ in 0..5 {
        next(&mut p);
    }
    p.set_default_colors(Some(vec![A, B]));
    assert_eq!(next(&mut p), A);
}
