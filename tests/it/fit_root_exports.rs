//! The fit configuration types are reachable from the crate root.

use rsplot::{BackgroundConfig, EstimationStrip, SolverOptions, YScaling, guess_yscaling};

#[test]
fn fit_configuration_types_are_exported_at_the_root() {
    assert_eq!(SolverOptions::default().sigma, None);
    assert!(BackgroundConfig::default().estimate_poly_on_strip);
    assert!(EstimationStrip::default().smoothing);
    assert_eq!(YScaling::default(), YScaling::Fixed(1.0));
    assert_eq!(guess_yscaling(&[0.0, 0.0]), 1.0);
}
