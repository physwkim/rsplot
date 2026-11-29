//! An open colormap dialog follows the colormap it edits (silx
//! `Colormap.sigChanged` and `ColormapAction._updateColormap` on an active
//! item change). Needs a GPU.

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use egui_kittest::wgpu::{WgpuTestRenderer, create_render_state, default_wgpu_setup};
use rsplot::egui;
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{Colormap, ColormapName, ImageSpec, ItemHandle, Plot2D};
use std::cell::RefCell;
use std::rc::Rc;

fn image(plot: &mut Plot2D, cmap: Colormap) -> ItemHandle {
    let data: Vec<f32> = (0..16).map(|i| i as f32).collect();
    plot.add_image_spec(ImageSpec::scalar(4, 4, &data, cmap))
}

fn harness() -> (Rc<RefCell<Plot2D>>, Harness<'static>) {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let plot = Rc::new(RefCell::new(Plot2D::new(&rs, 0)));
    image(
        &mut plot.borrow_mut(),
        Colormap::new(ColormapName::Gray, 0.0, 15.0),
    );
    plot.borrow_mut().set_colormap_dialog_open(true);
    let app = plot.clone();
    let mut h = Harness::builder()
        .with_size(egui::vec2(900.0, 700.0))
        .renderer(WgpuTestRenderer::from_render_state(rs))
        .build_ui(move |ui| {
            let mut plot = app.borrow_mut();
            plot.show_toolbar(ui);
            plot.show(ui);
        });
    h.run();
    (plot, h)
}

fn dialog_range(plot: &Rc<RefCell<Plot2D>>) -> (f64, f64) {
    let cm = plot.borrow().colormap_dialog().colormap();
    (cm.vmin, cm.vmax)
}

#[test]
fn an_outside_edit_shows_in_the_open_dialog_and_reset_undoes_it() {
    let (plot, mut h) = harness();
    assert_eq!(dialog_range(&plot), (0.0, 15.0));
    assert!(plot.borrow_mut().set_active_image_levels(2.0, 8.0));
    h.run();
    assert_eq!(dialog_range(&plot), (2.0, 8.0));
    h.get_by_label("Reset").click();
    h.run();
    assert_eq!(dialog_range(&plot), (0.0, 15.0));
}

#[test]
fn the_open_dialog_moves_to_the_new_active_image() {
    let (plot, mut h) = harness();
    let second = image(&mut plot.borrow_mut(), Colormap::viridis(3.0, 9.0));
    assert!(plot.borrow_mut().set_active_image(Some(second)));
    h.run();
    assert_eq!(dialog_range(&plot), (3.0, 9.0));
    // The new item's colormap is what Reset goes back to.
    h.get_by_label("Autoscale").click();
    h.run();
    h.get_by_label("Reset").click();
    h.run();
    assert_eq!(dialog_range(&plot), (3.0, 9.0));
    assert_eq!(
        plot.borrow().colormap_dialog().colormap().lut,
        Colormap::viridis(0.0, 1.0).lut
    );
}
