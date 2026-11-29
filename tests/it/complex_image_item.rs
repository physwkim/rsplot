//! silx `ImageComplexData` as a `PlotWidget` item.

use egui_kittest::wgpu::{create_render_state, default_wgpu_setup};
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{ComplexDisplayedData, ComplexMode, PlotWidget};
use std::f64::consts::PI;

fn plot() -> PlotWidget {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    PlotWidget::new(&rs, 0)
}

const DATA: [(f32, f32); 4] = [(3.0, 4.0), (0.0, 1.0), (-2.0, 0.0), (1.0, 1.0)];

#[test]
fn complex_item_follows_its_mode() {
    let mut plot = plot();
    let h = plot.add_complex_image(2, 2, &DATA).unwrap();
    assert_eq!(plot.item_bounds(h), Some((0.0, 2.0, 0.0, 2.0)));
    assert_eq!(plot.complex_mode(h), Some(ComplexMode::Absolute));
    match plot.complex_displayed_data(h).unwrap() {
        ComplexDisplayedData::Scalar(v) => assert_eq!(v[..3], [5.0, 1.0, 2.0]),
        other => panic!("{other:?}"),
    }
    assert!(plot.set_complex_mode(h, ComplexMode::AmplitudePhase));
    assert_eq!(plot.complex_mode(h), Some(ComplexMode::AmplitudePhase));
    assert!(matches!(
        plot.complex_displayed_data(h),
        Some(ComplexDisplayedData::Rgba(rgba)) if rgba.len() == 4
    ));
    assert_eq!(plot.complex_data(h), Some(((2, 2), &DATA[..])));
}

#[test]
fn complex_item_rejects_bad_length_and_other_items() {
    let mut plot = plot();
    assert!(plot.add_complex_image(3, 2, &DATA).is_err());
    let h = plot.add_complex_image(2, 2, &DATA).unwrap();
    assert!(plot.set_complex_data(h, 1, 2, &DATA[..2]).is_ok());
    assert_eq!(plot.item_bounds(h), Some((0.0, 1.0, 0.0, 2.0)));
    plot.remove(h);
    assert_eq!(plot.complex_mode(h), None);
    assert!(!plot.set_complex_mode(h, ComplexMode::Phase));
}

/// silx `ImageComplexData.getColormap(mode)` returns the live shared object:
/// editing it changes every mode that shares it and what the item displays.
#[test]
fn a_complex_colormap_is_edited_in_place_across_its_sharing_modes() {
    use rsplot::{ItemChangedType, Normalization, PlotEvent};
    let mut plot = plot();
    let h = plot.add_complex_image(2, 2, &DATA).unwrap();
    plot.drain_events();
    assert!(plot.edit_complex_colormap(h, ComplexMode::Real, |c| {
        c.normalization = Normalization::Log;
    }));
    for mode in [
        ComplexMode::Absolute,
        ComplexMode::Real,
        ComplexMode::Imaginary,
        ComplexMode::SquareAmplitude,
    ] {
        assert_eq!(
            plot.complex_colormap(h, mode).unwrap().normalization,
            Normalization::Log,
            "{mode:?}"
        );
    }
    assert_eq!(
        plot.complex_colormap(h, ComplexMode::Phase)
            .unwrap()
            .normalization,
        Normalization::Linear
    );
    // The displayed (Absolute) mode picks the edit up, and silx reports it.
    assert_eq!(
        plot.colorbar_colormap().unwrap().normalization,
        Normalization::Log
    );
    assert!(plot.drain_events().iter().any(|e| matches!(
        e,
        PlotEvent::ItemChanged {
            change: ItemChangedType::Colormap,
            ..
        }
    )));
    assert!(!plot.edit_complex_colormap(9999, ComplexMode::Real, |_| {}));
}

/// silx `ColorBarWidget._activeImageChanged` takes the item's `getColormap`:
/// in the two phase colour modes that is the hsv colormap over `[-pi, pi]`.
#[test]
fn a_phase_colour_mode_shows_the_phase_colorbar() {
    let mut plot = plot();
    let h = plot.add_complex_image(2, 2, &DATA).unwrap();
    for mode in [
        ComplexMode::AmplitudePhase,
        ComplexMode::Log10AmplitudePhase,
    ] {
        assert!(plot.set_complex_mode(h, mode));
        assert!(!plot.colorbar_is_empty(), "{mode:?}");
        let bar = plot.colorbar_colormap().expect("phase colorbar");
        assert_eq!(
            (&bar.lut, bar.vmin, bar.vmax),
            (&phase_lut(), -PI, PI),
            "{mode:?}"
        );
    }
    // Back to a scalar mode the bar follows the image again.
    assert!(plot.set_complex_mode(h, ComplexMode::Absolute));
    assert_eq!(plot.colorbar_colormap().unwrap().vmax, 5.0);
}

fn phase_lut() -> Vec<[u8; 4]> {
    rsplot::Colormap::new(rsplot::ColormapName::Hsv, 0.0, 1.0).lut
}
