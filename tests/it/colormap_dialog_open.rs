//! silx `ColormapAction`: opening the dialog edits the active image's
//! colormap, or the plot's default colormap when there is no image.

use egui_kittest::Harness;
use egui_kittest::wgpu::{WgpuTestRenderer, create_render_state, default_wgpu_setup};
use rsplot::egui;
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{Colormap, Plot2D};
use std::cell::RefCell;
use std::rc::Rc;

fn harness() -> (Rc<RefCell<Plot2D>>, Harness<'static>) {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let p = Rc::new(RefCell::new(Plot2D::new(&rs, 0)));
    let renderer = WgpuTestRenderer::from_render_state(rs);
    let pc = p.clone();
    let h = Harness::builder()
        .with_size(egui::vec2(700.0, 520.0))
        .renderer(renderer)
        .build_ui(move |ui| {
            pc.borrow_mut().show_with_toolbar(ui);
        });
    (p, h)
}

fn gaussian() -> Vec<f32> {
    (0..96 * 128)
        .map(|i| {
            let (x, y) = ((i % 128) as f32 - 64.0, (i / 128) as f32 - 48.0);
            (-(x * x + y * y) / 800.0).exp()
        })
        .collect()
}

#[test]
fn opening_the_dialog_loads_the_plots_colormap() {
    let (p, mut h) = harness();
    p.borrow_mut()
        .set_default_colormap(Colormap::viridis(0.0, 1.0));
    p.borrow_mut()
        .try_add_default_image(128, 96, &gaussian())
        .unwrap();
    p.borrow_mut().set_colormap_dialog_open(true);
    h.run();
    let want = Colormap::viridis(0.0, 1.0);
    let got = p.borrow().colormap_dialog().colormap();
    assert_eq!(got.lut, want.lut, "dialog shows the plot's lut");
    assert_eq!((got.vmin, got.vmax), (0.0, 1.0));
    assert_eq!(p.borrow().default_colormap().lut, want.lut);
    assert_eq!(p.borrow().colorbar_colormap().unwrap().lut, want.lut);
}

/// silx `ColormapAction`: a dialog edit goes to the colormap the dialog loaded,
/// the active image's, and the plot default only when there is no image.
#[test]
fn a_dialog_edit_goes_to_the_active_images_colormap() {
    use egui_kittest::kittest::Queryable;
    let (p, mut h) = harness();
    p.borrow_mut()
        .set_default_colormap(Colormap::viridis(0.0, 1.0));
    p.borrow_mut()
        .try_add_default_image(128, 96, &gaussian())
        .unwrap();
    p.borrow_mut().set_colormap_dialog_open(true);
    h.run();
    h.get_by_label("Autoscale").click();
    h.run();
    let bar = p.borrow().colorbar_colormap().unwrap().vmin;
    assert!(
        bar > 0.0,
        "the image autoscaled to its data min, not 0: {bar}"
    );
    assert!(
        !p.borrow().default_colormap().is_autoscale(),
        "default untouched"
    );
}

#[test]
fn a_dialog_edit_without_an_image_goes_to_the_default_colormap() {
    use egui_kittest::kittest::Queryable;
    let (p, mut h) = harness();
    p.borrow_mut()
        .set_default_colormap(Colormap::viridis(0.0, 1.0));
    p.borrow_mut().set_colormap_dialog_open(true);
    h.run();
    h.get_by_label("Autoscale").click();
    h.run();
    assert!(p.borrow().default_colormap().is_autoscale());
}

/// The dialog's histogram plot shares the GPU scene store with the plot that
/// owns it, so it must not draw under that plot's id.
#[test]
fn the_image_keeps_its_gradient_while_the_dialog_is_open() {
    let (p, mut h) = harness();
    p.borrow_mut()
        .set_default_colormap(Colormap::viridis(0.0, 1.0));
    p.borrow_mut()
        .try_add_default_image(128, 96, &gaussian())
        .unwrap();
    p.borrow_mut().set_colormap_dialog_open(true);
    h.run();
    let img = h.render().expect("render");
    let mut colours = std::collections::HashSet::new();
    for y in 100..400 {
        for x in 345..615 {
            colours.insert(img.get_pixel(x, y).0);
        }
    }
    assert!(
        colours.len() > 50,
        "image area has {} colours",
        colours.len()
    );
}

/// silx `ColormapAction`: with no active image the dialog edits the active
/// scatter's colormap, not the plot default.
#[test]
fn a_dialog_edit_goes_to_the_active_scatters_colormap() {
    use egui_kittest::kittest::Queryable;
    let (p, mut h) = harness();
    p.borrow_mut()
        .set_default_colormap(Colormap::viridis(0.0, 1.0));
    let x: Vec<f64> = (0..20).map(f64::from).collect();
    let value: Vec<f64> = x.iter().map(|v| 10.0 + v).collect();
    let scatter = p
        .borrow_mut()
        .add_scatter(&x, &x, &value, Some(&Colormap::viridis(0.0, 1.0)));
    p.borrow_mut().set_active_scatter(Some(scatter));
    p.borrow_mut().set_colormap_dialog_open(true);
    h.run();
    h.get_by_label("Autoscale").click();
    h.run();
    let bar = p.borrow().colorbar_colormap().unwrap().clone();
    assert_eq!((bar.vmin, bar.vmax), (10.0, 29.0), "the scatter autoscaled");
    assert!(
        !p.borrow().default_colormap().is_autoscale(),
        "default untouched"
    );
}
