//! silx `saveGraph` reads back the whole plot frame, axes, ticks, labels and
//! title included (BackendOpenGL.py:1432-1473, `paintGL`). Needs a GPU (real or
//! software).

use egui_kittest::wgpu::{create_render_state, default_wgpu_setup};
use rsplot::egui::Color32;
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{PlotWidget, SaveFormat};

const W: usize = 320;
const H: usize = 240;

fn saved(plot: &PlotWidget, name: &str) -> Vec<u8> {
    let path = std::env::temp_dir().join(format!("rsplot_{name}_{}.png", std::process::id()));
    plot.save_graph_with_format(&path, (W as u32, H as u32), SaveFormat::Png, None)
        .unwrap();
    let png = std::fs::read(&path).unwrap();
    std::fs::remove_file(&path).unwrap();
    let (w, h, rgba) = rsplot::widget::actions::io::decode_png_to_rgba(&png).unwrap();
    assert_eq!((w as usize, h as usize), (W, H));
    rgba
}

/// Pixels darker than mid grey in `rows` x `cols`.
fn ink(rgba: &[u8], cols: std::ops::Range<usize>, rows: std::ops::Range<usize>) -> usize {
    rows.flat_map(|y| cols.clone().map(move |x| (y * W + x) * 4))
        .filter(|&i| rgba[i..i + 3].iter().all(|&c| c < 128))
        .count()
}

#[test]
fn a_saved_graph_shows_the_title_axes_and_labels() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut plot = PlotWidget::new(&rs, 0);
    plot.set_graph_grid(false);
    plot.add_curve(&[0.0, 10.0], &[0.0, 10.0], Color32::RED);

    let bare = saved(&plot, "chrome_bare");
    // Left gutter: the y tick labels.
    assert!(ink(&bare, 0..W / 10, 0..H) > 0, "no y tick labels");
    // Bottom gutter: the x tick labels.
    assert!(ink(&bare, 0..W, H - H / 10..H) > 0, "no x tick labels");
    let title_rows = 0..H / 12;
    let before = ink(&bare, W / 3..2 * W / 3, title_rows.clone());

    plot.set_graph_title("a title");
    let titled = saved(&plot, "chrome_titled");
    assert!(ink(&titled, W / 3..2 * W / 3, title_rows) > before + 20);
    // The curve is still there.
    assert!(
        titled
            .as_chunks::<4>()
            .0
            .iter()
            .any(|p| p[0] > 200 && p[1] < 60 && p[2] < 60)
    );
}

#[test]
fn saving_leaves_the_plot_and_the_application_renderer_as_they_were() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut plot = PlotWidget::new(&rs, 0);
    plot.set_keep_data_aspect_ratio(true);
    plot.add_curve(&[0.0, 10.0], &[0.0, 1.0], Color32::RED);
    let limits = plot.plot().limits;
    let first = saved(&plot, "chrome_first");
    assert_eq!(plot.plot().limits, limits);
    assert_eq!(saved(&plot, "chrome_again"), first);
}
