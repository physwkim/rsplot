//! The fit configuration types are reachable from the crate root.

use rsplot::{
    BackgroundConfig, EstimationStrip, FitConstraintFlags, HypermetConfig, HypermetTail,
    SolverOptions, YScaling, estimate_height_position_fwhm_with, estimate_hypermet, guess_yscaling,
};

#[test]
fn fit_configuration_types_are_exported_at_the_root() {
    assert_eq!(SolverOptions::default().sigma, None);
    assert!(BackgroundConfig::default().estimate_poly_on_strip);
    assert!(EstimationStrip::default().smoothing);
    assert_eq!(YScaling::default(), YScaling::Fixed(1.0));
    assert_eq!(guess_yscaling(&[0.0, 0.0]), 1.0);
}

#[test]
fn hypermet_estimation_is_exported_at_the_root() {
    let x: Vec<f64> = (0..40).map(f64::from).collect();
    let y: Vec<f64> = x
        .iter()
        .map(|x| 100.0 * (-((x - 20.0) / 3.0).powi(2)).exp())
        .collect();
    let flags = FitConstraintFlags::default();
    let (height, position, _) = estimate_height_position_fwhm_with(&x, &y, &flags).unwrap();
    assert!(height > 50.0 && (position - 20.0).abs() < 1.0);
    assert!(estimate_hypermet(&x, &y, &flags).is_some());
    let cfg = HypermetConfig::default();
    let _: HypermetTail = cfg.short_tail;
}

#[test]
fn colormap_dialog_and_save_types_are_exported_at_the_root() {
    use rsplot::{
        ColormapError, DisplayMode, FileFilters, FilterKind, ModeChange, SaveFunc,
        cursor_color_for_colormap, supported_colormaps,
    };
    assert!(supported_colormaps().iter().any(|n| n == "viridis"));
    assert_eq!(cursor_color_for_colormap("viridis").len(), 4);
    let _: Option<(DisplayMode, FileFilters, FilterKind, ModeChange, SaveFunc)> = None;
    let _: Option<ColormapError> = None;
}
