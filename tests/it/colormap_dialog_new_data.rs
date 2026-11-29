//! silx `ColormapDialog.__itemChanged` (dialog/ColormapDialog.py:1352-1354):
//! new data in the item the open dialog edits is binned and autoscaled anew.
//! Needs a GPU.

use egui_kittest::Harness;
use egui_kittest::wgpu::{WgpuTestRenderer, create_render_state, default_wgpu_setup};
use rsplot::egui;
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{
    Colormap, ColormapName, CompareImages, ComplexImageView, ImageSpec, Plot2D, ScatterView,
};
use std::cell::RefCell;
use std::rc::Rc;

fn harness<T: 'static>(
    new: impl FnOnce(&rsplot::egui_wgpu::RenderState) -> T,
    show: fn(&mut T, &mut egui::Ui),
) -> (Rc<RefCell<T>>, Harness<'static>) {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let app = Rc::new(RefCell::new(new(&rs)));
    let app_ui = app.clone();
    let h = Harness::builder()
        .with_size(egui::vec2(900.0, 700.0))
        .renderer(WgpuTestRenderer::from_render_state(rs))
        .build_ui(move |ui| show(&mut app_ui.borrow_mut(), ui));
    (app, h)
}

/// The data range the dialog bins and the autoscaled bounds it shows.
fn shown(dialog: &rsplot::ColormapDialog) -> ((f64, f64), (f64, f64)) {
    let (_, edges) = dialog.histogram().expect("histogram");
    (
        (edges[0], edges[edges.len() - 1]),
        (dialog.vmin, dialog.vmax),
    )
}

fn ramp(from: f32) -> Vec<f32> {
    (0..16).map(|i| from + i as f32).collect()
}

#[test]
fn the_active_image_gets_new_data() {
    let (app, mut h) = harness(
        |rs| Plot2D::new(rs, 0),
        |p, ui| {
            p.show_toolbar(ui);
            p.show(ui);
        },
    );
    let cmap = Colormap::autoscale(ColormapName::Gray);
    let image = app
        .borrow_mut()
        .add_image_spec(ImageSpec::scalar(4, 4, &ramp(0.0), cmap.clone()));
    app.borrow_mut().set_colormap_dialog_open(true);
    h.run();
    assert_eq!(
        shown(app.borrow().colormap_dialog()),
        ((0.0, 15.0), (0.0, 15.0))
    );
    assert!(
        app.borrow_mut()
            .update_image_spec(image, ImageSpec::scalar(4, 4, &ramp(100.0), cmap))
    );
    h.run();
    assert_eq!(
        shown(app.borrow().colormap_dialog()),
        ((100.0, 115.0), (100.0, 115.0))
    );
}

#[test]
fn the_scatter_view_gets_new_values() {
    let (app, mut h) = harness(
        |rs| ScatterView::new(rs, 0),
        |v, ui| {
            v.show_toolbar(ui);
            v.show(ui);
        },
    );
    let at: Vec<f64> = (0..16).map(f64::from).collect();
    let load = |from: f64| {
        let values: Vec<f64> = at.iter().map(|v| from + v).collect();
        app.borrow_mut()
            .set_data(&at, &at, &values, Colormap::autoscale(ColormapName::Gray))
            .unwrap();
    };
    load(0.0);
    app.borrow_mut().set_colormap_dialog_open(true);
    h.run();
    assert_eq!(
        shown(app.borrow().colormap_dialog()),
        ((0.0, 15.0), (0.0, 15.0))
    );
    load(100.0);
    h.run();
    assert_eq!(
        shown(app.borrow().colormap_dialog()),
        ((100.0, 115.0), (100.0, 115.0))
    );
}

#[test]
fn the_compare_images_get_new_data() {
    let (app, mut h) = harness(
        |rs| CompareImages::new(rs, 0),
        |v, ui| {
            v.show_toolbar(ui);
            v.show(ui);
        },
    );
    let load = |from: f32| {
        let mut v = app.borrow_mut();
        v.set_image1((4, 4), &ramp(from)).unwrap();
        v.set_image2((4, 4), &ramp(from)).unwrap();
    };
    load(0.0);
    app.borrow_mut().colormap_mut().vmin_auto = true;
    app.borrow_mut().colormap_mut().vmax_auto = true;
    app.borrow_mut().set_colormap_dialog_open(true);
    h.run();
    assert_eq!(
        shown(app.borrow().colormap_dialog()),
        ((0.0, 15.0), (0.0, 15.0))
    );
    load(100.0);
    h.run();
    assert_eq!(
        shown(app.borrow().colormap_dialog()),
        ((100.0, 115.0), (100.0, 115.0))
    );
}

#[test]
fn the_complex_image_gets_new_data() {
    let (app, mut h) = harness(
        |rs| ComplexImageView::new(rs, 0),
        |v, ui| {
            v.show_toolbar(ui);
            v.show(ui);
        },
    );
    let load = |from: f32| {
        let data: Vec<(f32, f32)> = ramp(from).into_iter().map(|re| (re, 0.0)).collect();
        app.borrow_mut().set_data(4, 4, &data).unwrap();
    };
    load(1.0);
    app.borrow_mut().plot_mut().set_colormap_dialog_open(true);
    h.run();
    assert_eq!(
        shown(app.borrow_mut().plot_mut().colormap_dialog()).0,
        (1.0, 16.0)
    );
    load(100.0);
    h.run();
    assert_eq!(
        shown(app.borrow_mut().plot_mut().colormap_dialog()).0,
        (100.0, 115.0)
    );
}
