//! An irregular-grid scatter with one drawable point has no cell: silx draws a
//! size-7 square instead (plot/items/scatter.py:696-715). Needs a GPU (real or
//! software).

use std::cell::RefCell;
use std::rc::Rc;

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use egui_kittest::wgpu::{WgpuTestRenderer, create_render_state, default_wgpu_setup};
use rsplot::egui;
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{Colormap, ColormapName, ScatterView, ScatterVisualization, YAxis};

#[test]
fn a_lone_irregular_grid_point_is_a_square_and_can_be_picked() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut v = ScatterView::new(&rs, 0);
    let colormap = Colormap::new(ColormapName::Viridis, 0.0, 7.0);
    let [r, g, b, _] = colormap.color_at(3.5);
    // The first point has no position.
    v.set_data(&[8.0, 2.0], &[f64::NAN, 5.0], &[7.0, 3.5], colormap)
        .unwrap();
    v.set_visualization(ScatterVisualization::IrregularGrid);
    v.set_show_colorbar(false);
    v.set_graph_x_limits(0.0, 10.0);
    v.set_graph_y_limits(0.0, 10.0, YAxis::Left);
    let app = Rc::new(RefCell::new(v));
    let app_ui = app.clone();
    let mut h = Harness::builder()
        .with_size(egui::vec2(500.0, 400.0))
        .with_pixels_per_point(1.0)
        .renderer(WgpuTestRenderer::from_render_state(rs))
        .build_ui(move |ui| {
            app_ui.borrow_mut().show(ui);
        });
    h.run();

    let at = app
        .borrow()
        .data_to_pixel(2.0, 5.0, YAxis::Left)
        .expect("shown");
    let image = h.render().expect("render");
    let near = |a: u8, b: u8| a.abs_diff(b) <= 2;
    let pixels: Vec<(u32, u32)> = image
        .enumerate_pixels()
        .filter(|(_, _, c)| near(c[0], r) && near(c[1], g) && near(c[2], b))
        .map(|(x, y, _)| (x, y))
        .collect();
    assert!(!pixels.is_empty(), "nothing drawn");
    let (x0, x1) = (
        pixels.iter().map(|p| p.0).min().unwrap(),
        pixels.iter().map(|p| p.0).max().unwrap(),
    );
    let (y0, y1) = (
        pixels.iter().map(|p| p.1).min().unwrap(),
        pixels.iter().map(|p| p.1).max().unwrap(),
    );
    // 7 pt at 96 dpi: 9.33 px, so 9 or 10 pixel centres each way.
    let (w, h_px) = (x1 - x0 + 1, y1 - y0 + 1);
    assert!(
        (9..=10).contains(&w) && (9..=10).contains(&h_px),
        "{w}x{h_px}"
    );
    assert_eq!(pixels.len() as u32, w * h_px, "a filled square");
    assert!((at.x - (x0 + x1 + 1) as f32 / 2.0).abs() <= 1.0);
    assert!((at.y - (y0 + y1 + 1) as f32 / 2.0).abs() <= 1.0);

    h.hover_at(at);
    h.run();
    // silx reads the lone point's pick as data index 0
    // (items/scatter.py:810-813).
    assert!(h.query_by_label("7").is_some(), "index 0 is picked");
}
