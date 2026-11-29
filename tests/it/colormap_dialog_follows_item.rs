//! An open colormap dialog follows the colormap it edits (silx
//! `Colormap.sigChanged` and `ColormapAction._updateColormap` on an active
//! item change). Needs a GPU.

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use egui_kittest::wgpu::{WgpuTestRenderer, create_render_state, default_wgpu_setup};
use rsplot::egui;
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{Colormap, ColormapName, ImageSpec, ItemHandle, Plot2D, YAxis};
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

/// silx `ColormapDialog.setColormapRangeFromDataBounds`
/// (dialog/ColormapDialog.py:1490-1535) reads the dialog's own item.
#[test]
fn visible_area_scales_over_the_active_image_grid() {
    let (plot, mut h) = harness();
    let data: Vec<f32> = (100..116).map(|i| i as f32).collect();
    let tall = plot.borrow_mut().add_image_spec(ImageSpec::scalar(
        2,
        8,
        &data,
        Colormap::viridis(0.0, 1.0),
    ));
    assert!(plot.borrow_mut().set_active_image(Some(tall)));
    h.run();
    {
        let mut plot = plot.borrow_mut();
        plot.set_graph_x_limits(0.0, 2.0);
        plot.set_graph_y_limits(0.0, 2.0, YAxis::Left);
    }
    h.run();
    h.get_by_label("Visible Area").click();
    h.run();
    assert_eq!(dialog_range(&plot), (100.0, 103.0));
}

/// silx `ColormapAction._updateColormap` (actions/control.py:429-442): with no
/// image, the dialog's item is the active scatter.
#[test]
fn a_lone_scatter_gives_the_dialog_its_values() {
    let (plot, mut h) = harness();
    {
        let mut plot = plot.borrow_mut();
        plot.clear();
        let scatter = plot.add_scatter(
            &[0.0, 1.0, 2.0],
            &[0.0, 1.0, 0.0],
            &[100.0, 150.0, 200.0],
            Some(&Colormap::viridis(0.0, 1.0)),
        );
        assert!(plot.set_active_scatter(Some(scatter)));
    }
    h.run();
    {
        let plot = plot.borrow();
        let (_, edges) = plot.colormap_dialog().histogram().expect("histogram");
        assert_eq!((edges[0], edges[edges.len() - 1]), (100.0, 200.0));
    }
    h.get_by_label("Autoscale").click();
    h.run();
    assert_eq!(dialog_range(&plot), (100.0, 200.0));
    // "Visible Area" takes the points inside the limits (silx
    // `setColormapRangeFromDataBounds`, dialog/ColormapDialog.py:1518-1525).
    {
        let mut plot = plot.borrow_mut();
        plot.set_graph_x_limits(0.5, 2.5);
        plot.set_graph_y_limits(-0.5, 1.5, YAxis::Left);
    }
    h.run();
    h.get_by_label("Visible Area").click();
    h.run();
    assert_eq!(dialog_range(&plot), (150.0, 200.0));
}

/// silx `Scatter.setColormap` leaves the item's data alone.
#[test]
fn a_second_dialog_edit_still_goes_to_the_scatter() {
    let (plot, mut h) = harness();
    let scatter = {
        let mut plot = plot.borrow_mut();
        plot.clear();
        let scatter = plot.add_scatter(
            &[0.0, 1.0, f64::NAN],
            &[0.0, 1.0, 0.0],
            &[100.0, 150.0, 200.0],
            Some(&Colormap::viridis(0.0, 1.0)),
        );
        assert!(plot.set_active_scatter(Some(scatter)));
        scatter
    };
    h.run();
    let default = plot.borrow().default_colormap().clone();
    for _ in 0..2 {
        h.get_by_label("Autoscale").click();
        h.run();
        let plot = plot.borrow();
        assert_eq!(
            plot.item_value_data(scatter),
            Some(vec![100.0, 150.0, 200.0])
        );
        assert_eq!(*plot.default_colormap(), default);
    }
    assert!(plot.borrow_mut().set_curve_symbol_size(scatter, 12.0));
    assert_eq!(
        plot.borrow().item_value_data(scatter),
        Some(vec![100.0, 150.0, 200.0])
    );
}
