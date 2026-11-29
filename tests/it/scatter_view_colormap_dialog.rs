//! silx `ColormapAction` on a scatter: the dialog opens on the scatter's
//! colormap and an edit goes to it.

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use egui_kittest::wgpu::{WgpuTestRenderer, create_render_state, default_wgpu_setup};
use rsplot::egui;
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{Colormap, ScatterView};
use std::cell::RefCell;
use std::rc::Rc;

fn harness() -> (Rc<RefCell<ScatterView>>, Harness<'static>) {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let v = Rc::new(RefCell::new(ScatterView::new(&rs, 0)));
    let renderer = WgpuTestRenderer::from_render_state(rs);
    let vc = v.clone();
    let h = Harness::builder()
        .with_size(egui::vec2(800.0, 560.0))
        .renderer(renderer)
        .build_ui(move |ui| {
            let mut v = vc.borrow_mut();
            v.show_toolbar(ui);
            v.show(ui);
        });
    (v, h)
}

fn load(v: &Rc<RefCell<ScatterView>>) {
    let x: Vec<f64> = (0..50).map(f64::from).collect();
    let y: Vec<f64> = x.iter().map(|x| x * 0.5).collect();
    let value: Vec<f64> = x.iter().map(|x| 10.0 + x).collect();
    v.borrow_mut()
        .set_data(&x, &y, &value, Colormap::viridis(0.0, 1.0))
        .unwrap();
}

#[test]
fn the_toolbar_colormap_button_opens_the_dialog_on_the_scatter_colormap() {
    let (v, mut h) = harness();
    load(&v);
    h.run();
    assert!(!v.borrow().colormap_dialog_open());
    h.get_by_label("Change colormap").click();
    h.run();
    assert!(v.borrow().colormap_dialog_open());
    let want = Colormap::viridis(0.0, 1.0);
    assert_eq!(v.borrow().colormap_dialog().colormap().lut, want.lut);
}

#[test]
fn a_dialog_edit_goes_to_the_scatter_colormap() {
    let (v, mut h) = harness();
    load(&v);
    v.borrow_mut().set_colormap_dialog_open(true);
    h.run();
    h.get_by_label("Autoscale").click();
    h.run();
    let cm = v.borrow().colormap().cloned().unwrap();
    assert!(cm.is_autoscale(), "the scatter colormap autoscales");
    let bar = v.borrow().colorbar_colormap().unwrap().clone();
    assert_eq!((bar.vmin, bar.vmax), (10.0, 59.0), "the colorbar follows");
}

/// silx `ScatterView` paints its `ColorBarWidget` background white
/// (`palette.setColor(QPalette.Window, Qt.white)`).
#[test]
fn the_colorbar_column_is_filled_white() {
    let (v, mut h) = harness();
    load(&v);
    h.run();
    let img = h.render().expect("render");
    let px = img.get_pixel(img.width() - 10, img.height() / 2).0;
    assert_eq!(&px[..3], &[255, 255, 255], "colorbar column fill");
}

/// silx `ColormapAction._actionTriggered` (actions/control.py:408-421) updates
/// the dialog on every open, so data set while it was closed is binned.
#[test]
fn reopening_the_dialog_bins_the_current_data() {
    let (v, mut h) = harness();
    load(&v);
    v.borrow_mut().set_colormap_dialog_open(true);
    h.run();
    v.borrow_mut().set_colormap_dialog_open(false);
    h.run();
    v.borrow_mut()
        .set_data(
            &[0.0, 1.0],
            &[0.0, 1.0],
            &[100.0, 200.0],
            Colormap::viridis(0.0, 1.0),
        )
        .unwrap();
    v.borrow_mut().set_colormap_dialog_open(true);
    h.run();
    let view = v.borrow();
    let (_, edges) = view.colormap_dialog().histogram().unwrap();
    assert_eq!((edges[0], edges[edges.len() - 1]), (100.0, 200.0));
}

#[test]
fn an_outside_colormap_change_shows_in_the_open_dialog() {
    let (v, mut h) = harness();
    load(&v);
    v.borrow_mut().set_colormap_dialog_open(true);
    h.run();
    let want = Colormap::viridis(5.0, 25.0);
    v.borrow_mut().set_colormap(want.clone());
    h.run();
    let shown = v.borrow().colormap_dialog().colormap();
    assert_eq!((shown.vmin, shown.vmax), (5.0, 25.0));
}
