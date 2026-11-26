//! silx `CompareImages.getColormap` and `sigConfigurationChanged`.

use egui_kittest::wgpu::{create_render_state, default_wgpu_setup};
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{Colormap, ColormapName, CompareImages};

#[test]
fn the_colormap_is_readable() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    let c = CompareImages::new(&rs, 0);
    assert_eq!(*c.colormap(), Colormap::autoscale(ColormapName::Gray));
}
