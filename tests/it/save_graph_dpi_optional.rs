//! silx `PlotWidget.saveGraph(dpi=None)`: the resolution is optional.
//! Needs a GPU (real or software).

use egui_kittest::wgpu::{create_render_state, default_wgpu_setup};
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{PlotWidget, SaveFormat};

#[test]
fn save_graph_with_format_takes_no_dpi() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut p = PlotWidget::new(&rs, 0);
    p.add_curve(&[0.0, 1.0], &[0.0, 1.0], rsplot::egui::Color32::RED);
    let path = std::env::temp_dir().join(format!("rsplot_dpi_none_{}.png", std::process::id()));
    p.save_graph_with_format(&path, (16, 16), SaveFormat::Png, None)
        .unwrap();
    assert!(std::fs::metadata(&path).unwrap().len() > 0);
    std::fs::remove_file(&path).unwrap();
}
