//! silx `ScatterView.setData(x, y, value, xerror, yerror)`, `getData`, `getColormap`
//! and the reset by `None` data.

use egui_kittest::wgpu::{create_render_state, default_wgpu_setup};
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{Colormap, ErrorBars, ScatterView};

fn view() -> ScatterView {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    ScatterView::new(&rs, 0)
}

fn cm() -> Colormap {
    Colormap::viridis(0.0, 1.0)
}

#[test]
fn set_data_with_errors_is_read_back_by_get_data() {
    let mut v = view();
    v.set_data_with_errors(
        &[0.0, 1.0],
        &[2.0, 3.0],
        &[0.5, 0.7],
        cm(),
        Some(ErrorBars::Symmetric(0.1)),
        Some(ErrorBars::PerPoint(vec![0.2, 0.3])),
    )
    .unwrap();
    let d = v.get_data().expect("data");
    assert_eq!(d.x, &[0.0, 1.0]);
    assert_eq!(d.y, &[2.0, 3.0]);
    assert_eq!(d.values, &[0.5, 0.7]);
    assert_eq!(d.xerror, Some(&ErrorBars::Symmetric(0.1)));
    assert_eq!(d.yerror, Some(&ErrorBars::PerPoint(vec![0.2, 0.3])));
}

#[test]
fn set_data_without_errors_clears_previous_errors() {
    let mut v = view();
    v.set_data_with_errors(
        &[0.0],
        &[0.0],
        &[0.0],
        cm(),
        Some(ErrorBars::Symmetric(1.0)),
        None,
    )
    .unwrap();
    v.set_data(&[0.0], &[0.0], &[0.0], cm()).unwrap();
    assert_eq!(v.get_data().unwrap().xerror, None);
}

#[test]
fn an_error_array_of_the_wrong_length_is_rejected() {
    let mut v = view();
    let err = v.set_data_with_errors(
        &[0.0, 1.0],
        &[0.0, 1.0],
        &[0.0, 1.0],
        cm(),
        Some(ErrorBars::PerPoint(vec![0.1])),
        None,
    );
    assert!(err.is_err());
    assert!(v.get_data().is_none());
}

#[test]
fn clear_data_resets_the_scatter() {
    let mut v = view();
    v.set_data(&[0.0, 1.0], &[0.0, 1.0], &[0.0, 1.0], cm())
        .unwrap();
    v.clear_data();
    assert!(v.get_data().is_none());
    assert_eq!(v.set_selection_mask(&[1, 0, 1]).unwrap(), 3);
}

#[test]
fn set_colormap_replaces_the_value_colormap() {
    let mut v = view();
    v.set_data(&[0.0, 1.0], &[0.0, 1.0], &[0.0, 1.0], cm())
        .unwrap();
    v.set_colormap(Colormap::viridis(0.25, 0.75));
    let c = v.colormap().unwrap();
    assert_eq!((c.vmin, c.vmax), (0.25, 0.75));
}

#[test]
fn value_histogram_bins_the_scatter_values() {
    let mut v = view();
    assert!(v.value_histogram(None).is_none());
    v.set_data(
        &[0.0, 1.0, 2.0, 3.0],
        &[0.0; 4],
        &[0.0, 1.0, 2.0, 3.0],
        cm(),
    )
    .unwrap();
    let h = v.value_histogram(Some(3)).expect("histogram");
    assert_eq!(h.counts.iter().sum::<u64>(), 4);
    assert_eq!(h.counts.len(), 3);
}

#[test]
fn the_toolbar_draws_with_the_histogram_button() {
    let mut v = view();
    v.set_data(&[0.0, 1.0], &[0.0, 1.0], &[0.0, 1.0], cm())
        .unwrap();
    let ctx = rsplot::egui::Context::default();
    let raw = rsplot::egui::RawInput {
        time: Some(0.0),
        ..Default::default()
    };
    let mut out = ctx.run_ui(raw, |ui| {
        v.show_toolbar(ui);
    });
    out.textures_delta.clear();
}

/// silx `ScatterView._SCATTER_LEGEND`: the scatter item is named `" "`.
#[test]
fn scatter_item_legend_is_a_single_space() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut v = ScatterView::new(&rs, 0);
    assert_eq!(v.item_legend(v.scatter_item()), Some(" "));
    v.clear();
    assert_eq!(v.item_legend(v.scatter_item()), Some(" "));
}

/// silx `ScatterView.setColormap` also sets the plot's default colormap.
#[test]
fn set_colormap_also_sets_the_plot_default_colormap() {
    let mut v = view();
    v.set_colormap(Colormap::viridis(2.0, 5.0));
    let d = v.default_colormap();
    assert_eq!((d.vmin, d.vmax), (2.0, 5.0));
}
