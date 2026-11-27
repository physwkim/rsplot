//! silx writes framebuffer alpha with `glBlendFuncSeparate(SRC_ALPHA,
//! ONE_MINUS_SRC_ALPHA, ONE, ONE)` (BackendOpenGL.py:352), so alpha adds up.
//! Two half-alpha strokes over a transparent target read back alpha 1, not
//! 0.75. Needs a GPU (real or software).

use egui_kittest::wgpu::{create_render_state, default_wgpu_setup};
use rsplot::egui::Color32;
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{CurveSpec, PlotWidget, SaveFormat, YAxis};

#[test]
fn overlapping_half_alpha_strokes_add_their_alpha() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut plot = PlotWidget::new(&rs, 0);
    plot.set_background_colors(Color32::TRANSPARENT, Color32::TRANSPARENT);
    for _ in 0..2 {
        let mut spec = CurveSpec::new(&[0.0, 10.0], &[5.0, 5.0], Color32::RED);
        spec.line_width = 8.0;
        spec.alpha = 0.5;
        plot.add_curve_spec(spec);
    }
    plot.set_auto_reset_zoom(false);
    plot.set_graph_x_limits(0.0, 10.0);
    plot.set_graph_y_limits(0.0, 10.0, YAxis::Left);
    let path = std::env::temp_dir().join(format!("rsplot_fb_alpha_{}.png", std::process::id()));
    plot.save_graph_with_format(&path, (40, 40), SaveFormat::Png, None)
        .unwrap();
    let mut reader =
        png::Decoder::new(std::io::BufReader::new(std::fs::File::open(&path).unwrap()))
            .read_info()
            .unwrap();
    let mut px = vec![0; reader.output_buffer_size().unwrap()];
    reader.next_frame(&mut px).unwrap();
    std::fs::remove_file(&path).unwrap();
    let i = (20 * 40 + 20) * 4;
    assert!(px[i + 3] >= 250, "alpha = {}", px[i + 3]);
}
