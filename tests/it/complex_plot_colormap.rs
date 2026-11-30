//! The colormap a [`Plot2D`] edits for a complex image is the one of its mode
//! (silx `ImageComplexData.getColormap`, edited in place by `ColormapAction`).
//! Needs a GPU.

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use egui_kittest::wgpu::{WgpuTestRenderer, create_render_state, default_wgpu_setup};
use rsplot::egui;
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{Colormap, ColormapName, ComplexMode, ItemHandle, Plot2D};
use std::cell::RefCell;
use std::rc::Rc;

/// Amplitudes 1..=4, phases 0.1..=0.4.
fn data() -> Vec<(f32, f32)> {
    (1..=4)
        .map(|i| {
            let (a, p) = (i as f32, 0.1 * i as f32);
            (a * p.cos(), a * p.sin())
        })
        .collect()
}

fn plot() -> (Rc<RefCell<Plot2D>>, ItemHandle, Harness<'static>) {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut plot = Plot2D::new(&rs, 0);
    let item = plot
        .add_complex_image(2, 2, &data())
        .expect("complex image");
    assert!(plot.set_active_image(Some(item)));
    let plot = Rc::new(RefCell::new(plot));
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
    (plot, item, h)
}

fn close(got: (f64, f64), want: (f64, f64)) {
    assert!(
        (got.0 - want.0).abs() < 1e-5 && (got.1 - want.1).abs() < 1e-5,
        "{got:?} != {want:?}"
    );
}

#[test]
fn the_dialog_edits_the_phase_colormap_of_a_composite_image() {
    let (plot, item, mut h) = plot();
    assert!(
        plot.borrow_mut()
            .set_complex_mode(item, ComplexMode::AmplitudePhase)
    );
    plot.borrow_mut().set_colormap_dialog_open(true);
    h.run();
    let default = plot.borrow().default_colormap().clone();
    {
        let plot = plot.borrow();
        let phase = plot.complex_colormap(item, ComplexMode::AmplitudePhase);
        assert_eq!(
            Some(&plot.colormap_dialog().colormap().lut),
            phase.map(|cm| &cm.lut)
        );
    }
    // The histogram and "Autoscale" read the phases.
    h.get_by_label("Autoscale").click();
    h.run();
    let plot = plot.borrow();
    let cm = plot
        .complex_colormap(item, ComplexMode::AmplitudePhase)
        .expect("phase colormap");
    close((cm.vmin, cm.vmax), (0.1, 0.4));
    assert_eq!(plot.default_colormap(), &default);
}

#[test]
fn an_edit_of_a_scalar_mode_survives_a_mode_change() {
    let (plot, item, _h) = plot();
    let mut plot = plot.borrow_mut();
    assert!(plot.set_active_image_levels(2.0, 3.0));
    assert!(plot.set_complex_mode(item, ComplexMode::Phase));
    assert!(plot.set_complex_mode(item, ComplexMode::Absolute));
    let cm = plot.colorbar_colormap().expect("image colormap");
    assert_eq!(cm.lut, Colormap::new(ColormapName::Gray, 0.0, 1.0).lut);
    assert_eq!((cm.vmin, cm.vmax), (2.0, 3.0));
}

#[test]
fn autoscaling_a_composite_image_reads_the_phases() {
    let (plot, item, _h) = plot();
    let mut plot = plot.borrow_mut();
    assert!(plot.set_complex_mode(item, ComplexMode::AmplitudePhase));
    close(plot.autoscale_active_image().expect("limits"), (0.1, 0.4));
}
