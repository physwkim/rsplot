//! silx `Scatter` has no `_getBounds` override: `PointsBase._getBounds` gives the
//! point bounds in every visualization, so reset-zoom fits the points, not the
//! extent of the grid cells / triangles drawn around them.
//! Needs a GPU (real or software).

use egui_kittest::wgpu::{create_render_state, default_wgpu_setup};
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{Colormap, ColormapName, ScatterView, ScatterVisualization, YAxis};

fn limits_after_reset(
    mode: ScatterVisualization,
    x: &[f64],
    y: &[f64],
) -> ((f64, f64), (f64, f64)) {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut s = ScatterView::new(&rs, 0);
    let v: Vec<f64> = x.iter().zip(y).map(|(x, y)| x + y).collect();
    s.set_data(x, y, &v, Colormap::autoscale(ColormapName::Viridis))
        .unwrap();
    s.set_visualization(mode);
    s.reset_zoom();
    (s.x_limits(), s.y_limits(YAxis::Left).unwrap())
}

fn grid() -> (Vec<f64>, Vec<f64>) {
    let (mut x, mut y) = (vec![], vec![]);
    for r in 0..4 {
        for c in 0..6 {
            x.push(c as f64);
            y.push(r as f64);
        }
    }
    (x, y)
}

#[test]
fn regular_grid_reset_zoom_fits_point_bounds() {
    let (x, y) = grid();
    let (xl, yl) = limits_after_reset(ScatterVisualization::RegularGrid, &x, &y);
    assert_eq!((xl, yl), ((0.0, 5.0), (0.0, 3.0)));
}

#[test]
fn irregular_grid_reset_zoom_fits_point_bounds() {
    let (mut x, y) = grid();
    for (i, v) in x.iter_mut().enumerate() {
        *v += 0.05 * ((i % 3) as f64 - 1.0);
    }
    let (xmin, xmax) = (
        x.iter().cloned().fold(f64::INFINITY, f64::min),
        x.iter().cloned().fold(f64::NEG_INFINITY, f64::max),
    );
    let (xl, yl) = limits_after_reset(ScatterVisualization::IrregularGrid, &x, &y);
    assert_eq!((xl, yl), ((xmin, xmax), (0.0, 3.0)));
}
