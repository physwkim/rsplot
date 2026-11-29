//! silx `ColormapAction` on a scatter: the dialog opens on the scatter's
//! colormap and an edit goes to it.

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use egui_kittest::wgpu::{WgpuTestRenderer, create_render_state, default_wgpu_setup};
use rsplot::egui;
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{Colormap, ScatterView, YAxis};
use std::cell::RefCell;
use std::rc::Rc;

fn harness() -> (Rc<RefCell<ScatterView>>, Harness<'static>) {
    harness_wide(800.0)
}

fn harness_wide(width: f32) -> (Rc<RefCell<ScatterView>>, Harness<'static>) {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let v = Rc::new(RefCell::new(ScatterView::new(&rs, 0)));
    let renderer = WgpuTestRenderer::from_render_state(rs);
    let vc = v.clone();
    let h = Harness::builder()
        .with_size(egui::vec2(width, 560.0))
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

/// silx `ScatterView`'s dialog scales over the points in the view, or in a drawn
/// rectangle (dialog/ColormapDialog.py:1518-1525, 1920-1926).
#[test]
fn visible_area_and_selection_take_the_points_inside() {
    // Wide enough for the dialog to leave the area under test free.
    let (v, mut h) = harness_wide(1600.0);
    load(&v);
    v.borrow_mut().set_colormap_dialog_open(true);
    h.run();
    // Points 10..=20: x = i, y = i / 2, value = 10 + i.
    {
        let mut v = v.borrow_mut();
        v.set_graph_x_limits(9.5, 20.5);
        v.set_graph_y_limits(0.0, 25.0, YAxis::Left);
    }
    h.run();
    h.get_by_label("Visible Area").click();
    h.run();
    let range = |v: &Rc<RefCell<ScatterView>>| {
        let cm = v.borrow().colormap().cloned().unwrap();
        (cm.vmin, cm.vmax)
    };
    assert_eq!(range(&v), (20.0, 30.0));
    v.borrow_mut().set_graph_x_limits(0.0, 50.0);
    v.borrow_mut().set_profile_mode(true);
    h.run();
    h.get_by_label("Selection").click();
    h.step();
    h.step();
    assert!(!v.borrow().profile_mode(), "one interactive mode at a time");
    // Points 30..=36, clear of the dialog window.
    let area = v.borrow().plot_bounds_in_pixels().expect("data area");
    let at = |x: f32, y: f32| {
        egui::pos2(
            area.left() + x / 50.0 * area.width(),
            area.bottom() - y / 25.0 * area.height(),
        )
    };
    let (from, to) = (at(29.5, 12.0), at(36.5, 21.0));
    h.hover_at(from);
    h.step();
    h.drag_at(from);
    h.step();
    h.hover_at(from + egui::vec2(8.0, -8.0));
    h.step();
    h.hover_at(to);
    h.step();
    h.drop_at(to);
    h.step();
    h.step();
    assert_eq!(range(&v), (40.0, 46.0));
    assert!(v.borrow().rois().is_empty());
}
