//! silx `Line.setSlope` / `setIntercept` / `setSlopeInterceptFromPoints`.

use rsplot::Line;

#[test]
fn setters_update_slope_and_intercept() {
    let mut line = Line::new(1.0, 0.0);
    line.set_slope(2.0);
    line.set_intercept(3.0);
    assert_eq!((line.slope(), line.intercept()), (2.0, 3.0));
}

#[test]
#[should_panic(expected = "Line intercept must be finite")]
fn set_intercept_rejects_non_finite() {
    Line::new(1.0, 0.0).set_intercept(f64::NAN);
}

#[test]
fn from_points_setter_handles_the_vertical_case() {
    let mut line = Line::new(0.0, 0.0);
    line.set_slope_intercept_from_points((0.0, 1.0), (2.0, 5.0));
    assert_eq!((line.slope(), line.intercept()), (2.0, 1.0));
    line.set_slope_intercept_from_points((4.0, 0.0), (4.0, 9.0));
    assert!(!line.slope().is_finite());
    assert_eq!(line.intercept(), 4.0);
}
