//! `ComplexField3D` complex modes against silx `plot3d.items.mixins.ComplexMixIn`:
//! default ABSOLUTE; only REAL, IMAGINARY, ABSOLUTE, PHASE and SQUARE_AMPLITUDE
//! are supported (silx `setComplexMode` asserts the mode is in
//! `supportedComplexModes()`); `setComplexMode` returns whether the mode changed.

use rsplot::{ComplexField3D, ComplexMode};

fn field() -> ComplexField3D {
    let n = 2 * 2 * 2;
    ComplexField3D::new().with_data(&vec![1.0; n], &vec![2.0; n], 2, 2, 2)
}

#[test]
fn default_mode_is_absolute() {
    assert_eq!(field().complex_mode(), ComplexMode::Absolute);
}

#[test]
fn supported_modes_are_the_five_silx_modes() {
    assert_eq!(
        ComplexField3D::SUPPORTED_MODES,
        [
            ComplexMode::Real,
            ComplexMode::Imaginary,
            ComplexMode::Absolute,
            ComplexMode::Phase,
            ComplexMode::SquareAmplitude,
        ]
    );
}

#[test]
fn set_complex_mode_reports_change_and_refuses_unsupported_modes() {
    let mut f = field();
    assert!(!f.set_complex_mode(ComplexMode::Absolute), "unchanged");
    assert!(f.set_complex_mode(ComplexMode::Phase));
    for m in [
        ComplexMode::Log10Amplitude,
        ComplexMode::AmplitudePhase,
        ComplexMode::Log10AmplitudePhase,
    ] {
        assert!(!f.set_complex_mode(m), "{m:?}");
        assert_eq!(f.complex_mode(), ComplexMode::Phase, "{m:?} must not stick");
    }
}

#[test]
fn cut_plane_mode_refuses_unsupported_modes() {
    let mut f = field();
    assert!(f.set_cut_plane_mode(Some(ComplexMode::Phase)));
    assert!(!f.set_cut_plane_mode(Some(ComplexMode::AmplitudePhase)));
    assert_eq!(f.cut_plane_mode(), Some(ComplexMode::Phase));
    assert!(f.set_cut_plane_mode(None));
}
