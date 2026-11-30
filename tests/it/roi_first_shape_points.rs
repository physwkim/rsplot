//! silx `RegionOfInterest.setFirstShapePoints`: each kind turns the points of
//! its first interaction into geometry.

use rsplot::core::roi::ArcGeometry;
use rsplot::{Roi, RoiDrawKind, set_first_shape_points};

fn empty(kind: RoiDrawKind) -> Roi {
    // Start from a value the call must overwrite entirely.
    match kind {
        RoiDrawKind::Rect => Roi::Rect {
            x: (9.0, 9.0),
            y: (9.0, 9.0),
        },
        RoiDrawKind::Circle => Roi::Circle {
            center: (9.0, 9.0),
            radius: 9.0,
        },
        RoiDrawKind::Band => Roi::Band {
            begin: (9.0, 9.0),
            end: (9.0, 9.0),
            width: 9.0,
        },
        RoiDrawKind::HRange => Roi::HRange { y: (9.0, 9.0) },
        RoiDrawKind::VLine => Roi::VLine { x: 9.0 },
        RoiDrawKind::Polygon => Roi::Polygon {
            vertices: vec![(9.0, 9.0)],
        },
        _ => unreachable!(),
    }
}

#[test]
fn rect_takes_the_bounds_of_two_points_in_any_order() {
    let mut r = empty(RoiDrawKind::Rect);
    assert!(set_first_shape_points(&mut r, &[(4.0, 1.0), (2.0, 3.0)]));
    assert_eq!(
        r,
        Roi::Rect {
            x: (2.0, 4.0),
            y: (1.0, 3.0)
        }
    );
}

#[test]
fn circle_radius_is_distance_to_second_point() {
    let mut r = empty(RoiDrawKind::Circle);
    assert!(set_first_shape_points(&mut r, &[(1.0, 1.0), (4.0, 5.0)]));
    assert_eq!(
        r,
        Roi::Circle {
            center: (1.0, 1.0),
            radius: 5.0
        }
    );
}

#[test]
fn band_width_defaults_to_a_tenth_of_its_length() {
    let mut r = empty(RoiDrawKind::Band);
    assert!(set_first_shape_points(&mut r, &[(0.0, 0.0), (30.0, 40.0)]));
    assert_eq!(
        r,
        Roi::Band {
            begin: (0.0, 0.0),
            end: (30.0, 40.0),
            width: 5.0
        }
    );
}

#[test]
fn range_and_line_kinds_keep_one_coordinate() {
    let mut h = empty(RoiDrawKind::HRange);
    assert!(set_first_shape_points(&mut h, &[(7.0, 5.0), (8.0, 2.0)]));
    assert_eq!(h, Roi::HRange { y: (2.0, 5.0) });
    let mut v = empty(RoiDrawKind::VLine);
    assert!(set_first_shape_points(&mut v, &[(3.0, 8.0)]));
    assert_eq!(v, Roi::VLine { x: 3.0 });
}

#[test]
fn polygon_takes_every_point() {
    let mut r = empty(RoiDrawKind::Polygon);
    let pts = [(0.0, 0.0), (1.0, 0.0), (1.0, 1.0)];
    assert!(set_first_shape_points(&mut r, &pts));
    assert_eq!(
        r,
        Roi::Polygon {
            vertices: pts.to_vec()
        }
    );
}

#[test]
fn wrong_point_count_is_rejected_and_leaves_the_roi_alone() {
    let mut r = empty(RoiDrawKind::Circle);
    let before = r.clone();
    assert!(!set_first_shape_points(&mut r, &[(1.0, 1.0)]));
    assert!(!set_first_shape_points(&mut r, &[]));
    assert_eq!(r, before);
}

#[test]
fn arc_takes_the_default_arc_through_two_diameter_points() {
    let mut r = Roi::Arc(ArcGeometry::Circle {
        center: (9.0, 9.0),
        radius: 9.0,
        weight: 9.0,
        start_angle: 0.0,
        end_angle: 0.0,
    });
    assert!(set_first_shape_points(&mut r, &[(0.0, 0.0), (4.0, 0.0)]));
    assert_eq!(r, rsplot::arc_from_two_points((0.0, 0.0), (4.0, 0.0)));
    assert!(matches!(r, Roi::Arc(_)));
}
