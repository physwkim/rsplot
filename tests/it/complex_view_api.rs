//! silx `ComplexImageView` API: supported modes, change signals, empty data.

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use egui_kittest::wgpu::WgpuTestRenderer;
use rsplot::egui;
use rsplot::{ComplexImageView, ComplexMode, ComplexViewEvent};
use std::cell::RefCell;
use std::rc::Rc;

fn view() -> (rsplot::egui_wgpu::RenderState, ComplexImageView) {
    let rs = crate::gpu::render_state();
    rsplot::install(&rs);
    let v = ComplexImageView::new(&rs, 0);
    (rs, v)
}

/// `ImageComplexData._SUPPORTED_COMPLEX_MODES` has seven modes; the scalar
/// `log10(|z|)` is a 3D-only mode of rsplot.
#[test]
fn the_view_supports_the_seven_silx_modes_only() {
    assert_eq!(ComplexImageView::supported_complex_modes().len(), 7);
    assert!(!ComplexImageView::supported_complex_modes().contains(&ComplexMode::Log10Amplitude));
    let (_rs, mut v) = view();
    v.set_mode(ComplexMode::Log10Amplitude);
    assert_eq!(v.mode(), ComplexMode::Absolute);
    assert!(v.drain_events().is_empty());
}

/// `setComplexMode` emits VISUALIZATION_MODE then DATA (the value of `getData`
/// changed); `_setAmplitudeRangeInfo` emits VISUALIZATION_MODE alone.
#[test]
fn a_mode_change_reports_the_mode_then_the_data() {
    let (_rs, mut v) = view();
    v.set_mode(ComplexMode::Phase);
    assert_eq!(
        v.drain_events(),
        vec![
            ComplexViewEvent::VisualizationModeChanged(ComplexMode::Phase),
            ComplexViewEvent::DataChanged
        ]
    );
    v.set_amplitude_range_info(Some(3.0), 2.0);
    assert_eq!(
        v.drain_events(),
        vec![ComplexViewEvent::VisualizationModeChanged(
            ComplexMode::Phase
        )]
    );
}

/// `setData(None)` stores an empty array and the backend draws nothing.
#[test]
fn empty_data_removes_the_displayed_image() {
    let (rs, mut v) = view();
    v.set_data(2, 2, &[(1.0, 0.0); 4]).unwrap();
    let v = Rc::new(RefCell::new(v));
    let app = v.clone();
    let mut h = Harness::builder()
        .with_accessibility_check(false)
        .with_size(egui::vec2(400.0, 300.0))
        .with_pixels_per_point(1.0)
        .renderer(WgpuTestRenderer::from_render_state(rs.clone()))
        .build_ui(move |ui| {
            app.borrow_mut().show(ui);
        });
    h.step();
    h.step();
    assert_eq!(v.borrow().plot().get_all_images().len(), 1);
    v.borrow_mut().set_data(0, 0, &[]).unwrap();
    h.step();
    h.step();
    assert!(v.borrow().plot().get_all_images().is_empty());
}

/// silx `ColormapAction._actionTriggered` (actions/control.py:408-421) updates
/// the dialog on every open, so data set while it was closed is binned.
#[test]
fn reopening_the_colormap_dialog_bins_the_current_data() {
    let (rs, mut v) = view();
    v.set_data(2, 1, &[(1.0, 0.0), (7.0, 0.0)]).unwrap();
    v.set_mode(ComplexMode::Real);
    v.plot_mut().set_colormap_dialog_open(true);
    let v = Rc::new(RefCell::new(v));
    let app = v.clone();
    let mut h = Harness::builder()
        .with_accessibility_check(false)
        .with_size(egui::vec2(700.0, 600.0))
        .with_pixels_per_point(1.0)
        .renderer(WgpuTestRenderer::from_render_state(rs.clone()))
        .build_ui(move |ui| {
            let mut v = app.borrow_mut();
            v.show_toolbar(ui);
            v.show(ui);
        });
    h.step();
    h.step();
    v.borrow_mut().plot_mut().set_colormap_dialog_open(false);
    h.run();
    v.borrow_mut()
        .set_data(2, 1, &[(100.0, 0.0), (200.0, 0.0)])
        .unwrap();
    v.borrow_mut().plot_mut().set_colormap_dialog_open(true);
    h.run();
    let view = v.borrow();
    let (_, edges) = view.plot().colormap_dialog().histogram().unwrap();
    assert_eq!((edges[0], edges[edges.len() - 1]), (100.0, 200.0));
}

/// silx `ComplexImageView` is a `Plot2D` whose active image is the complex
/// item, so the toolbar's `ColormapAction` dialog edits that item's colormap
/// for the displayed mode, in place: the modes sharing it follow, the plot's
/// default colormap does not.
#[test]
fn the_colormap_dialog_edits_the_displayed_modes_shared_colormap() {
    use rsplot::Normalization;
    let (rs, mut v) = view();
    v.set_data(2, 2, &[(1.0, 2.0), (3.0, 4.0), (5.0, 6.0), (7.0, 8.0)])
        .unwrap();
    v.set_mode(ComplexMode::Real);
    v.plot_mut().set_colormap_dialog_open(true);
    let default_before = v.plot().default_colormap().clone();
    let v = Rc::new(RefCell::new(v));
    let app = v.clone();
    let mut h = Harness::builder()
        .with_accessibility_check(false)
        .with_size(egui::vec2(700.0, 600.0))
        .with_pixels_per_point(1.0)
        .renderer(WgpuTestRenderer::from_render_state(rs.clone()))
        .build_ui(move |ui| {
            let mut v = app.borrow_mut();
            v.show_toolbar(ui);
            v.show(ui);
        });
    h.step();
    h.step();
    h.get_by_label("Linear").click();
    h.run();
    h.get_by_label("Logarithmic").click();
    h.run();
    let v = v.borrow();
    for mode in [
        ComplexMode::Real,
        ComplexMode::Imaginary,
        ComplexMode::Absolute,
    ] {
        assert_eq!(
            v.colormap_for_mode(mode).normalization,
            Normalization::Log,
            "{mode:?}"
        );
    }
    assert_eq!(
        v.colormap_for_mode(ComplexMode::Phase).normalization,
        Normalization::Linear
    );
    assert_eq!(*v.plot().default_colormap(), default_before);
}

/// silx `ComplexImageView` inserts its "Complex" toolbar before the profile
/// toolbar of its `Plot2D`: the mode button sits in the plot's own toolbar
/// row, after the output buttons and before the profile tool.
#[test]
fn the_mode_button_sits_in_the_plot_toolbar_before_the_profile_tools() {
    let (rs, v) = view();
    let v = Rc::new(RefCell::new(v));
    let app = v.clone();
    let mut h = Harness::builder()
        .with_accessibility_check(false)
        .with_size(egui::vec2(1100.0, 600.0))
        .with_pixels_per_point(1.0)
        .renderer(WgpuTestRenderer::from_render_state(rs.clone()))
        .build_ui(move |ui| {
            let mut v = app.borrow_mut();
            v.show_toolbar(ui);
            v.show(ui);
        });
    h.step();
    h.step();
    let x = |label: &str| h.get_by_label(label).rect();
    let output = x("Open print dialog");
    let mode = x("Display the amplitude");
    let profile = x("Profile tool");
    assert!(output.max.x < mode.min.x, "{output:?} {mode:?}");
    assert!(mode.max.x < profile.min.x, "{mode:?} {profile:?}");
    assert!((mode.center().y - profile.center().y).abs() < 2.0);
}

/// The view's colorbar in a phase colour mode (silx `ColorBar.py:219-246`).
#[test]
fn a_phase_colour_mode_shows_the_phase_colorbar() {
    let (rs, mut v) = view();
    v.set_data(2, 2, &[(1.0, 0.0), (0.0, 1.0), (-1.0, 0.0), (0.0, -1.0)])
        .unwrap();
    let v = Rc::new(RefCell::new(v));
    let app = v.clone();
    let mut h = Harness::builder()
        .with_accessibility_check(false)
        .with_size(egui::vec2(400.0, 300.0))
        .with_pixels_per_point(1.0)
        .renderer(WgpuTestRenderer::from_render_state(rs.clone()))
        .build_ui(move |ui| {
            app.borrow_mut().show(ui);
        });
    h.step();
    v.borrow_mut().set_mode(ComplexMode::AmplitudePhase);
    h.step();
    h.step();
    {
        let v = v.borrow();
        let bar = v.plot().colorbar_colormap().expect("phase colorbar");
        let pi = std::f64::consts::PI;
        assert_eq!((bar.vmin, bar.vmax), (-pi, pi));
    }
    v.borrow_mut().set_mode(ComplexMode::Absolute);
    h.step();
    h.step();
    assert_eq!(v.borrow().plot().colorbar_colormap().unwrap().vmax, 1.0);
}
