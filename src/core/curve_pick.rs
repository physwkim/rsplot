//! silx curve picking: `BackendOpenGL.__pickCurves` (the pick box) and
//! `GLPlotCurve2D.pick` (the vertices it picks), shared by the backend's
//! `pick_item` and the cursor snapping that goes through it.

use std::borrow::Cow;

use egui::Pos2;

use crate::core::items::points_to_px;
use crate::core::transform::{Scale, Transform};

/// Pick-box half-extent in logical pixels — silx `BackendOpenGL._PICK_OFFSET`
/// (BackendOpenGL.py:1267).
///
/// silx enlarges it per item to `max(offset, markerSize / 2, lineWidth / 2)`
/// before building the pick box (`__pickCurves`, BackendOpenGL.py:1290-1304);
/// unlike [`SNAP_THRESHOLD_DIST`](crate::widget::position_info::SNAP_THRESHOLD_DIST)
/// it is *not* scaled by the device-pixel ratio.
pub const PICK_OFFSET: f64 = 3.0;

/// Outcodes of silx's Cohen–Sutherland pick clipping (GLPlotCurve.py:1427-1447).
const PICK_TOP: u8 = 1 << 3;
const PICK_BOTTOM: u8 = 1 << 2;
const PICK_RIGHT: u8 = 1 << 1;
const PICK_LEFT: u8 = 1 << 0;

/// Pick the vertices of a polyline against a data-space box, porting
/// `GLPlotCurve2D.pick` (GLPlotCurve.py:1396-1494).
///
/// The box and the vertices are in the axes' *scaled* data space: silx
/// stores a curve log10-scaled on a log axis (BackendOpenGL `addCurve`) and
/// puts the box corners through `applyScale` (`__pickCurves`), so segment
/// crossings interpolate along the rendered segment.
///
/// Returns the sorted indices of the picked vertices:
///
/// - every finite vertex inside the box (a NaN coordinate compares false on
///   every bound so its outcode is 0, but silx's `notNaN` mask drops it,
///   :1434-1439);
/// - with `has_line`, the *lower* endpoint of every segment that crosses the
///   box with neither endpoint inside (:1441-1481) — silx tests the crossing
///   Cohen–Sutherland-style against the bound flagged in the *second*
///   endpoint's outcode only, and a segment touching a NaN vertex is never
///   tested (the NaN's outcode 0 fails the both-outside precondition).
///
/// `has_line` is silx's `lineDashPattern is not None`: solid lines map to the
/// empty tuple `()` (BackendOpenGL `_DASH_PATTERNS`, :885-893), so every
/// line-styled curve takes the segment path while a marker-only curve
/// (linestyle `' '`/`''` → `None`) tests bare vertices (:1483-1493). A curve
/// with neither a line nor markers is unpickable in silx (:1409-1416) — the
/// caller skips it before reaching here.
pub fn pick_polyline_indices(
    xs: &[f64],
    ys: &[f64],
    has_line: bool,
    x_min: f64,
    x_max: f64,
    y_min: f64,
    y_max: f64,
) -> Vec<usize> {
    let n = xs.len().min(ys.len());
    // Outcode per vertex (GLPlotCurve.py:1427-1432); NaN compares false on
    // every bound → code 0, excluded from the inside set by the finite test.
    let codes: Vec<u8> = (0..n)
        .map(|i| {
            u8::from(ys[i] > y_max) << 3
                | u8::from(ys[i] < y_min) << 2
                | u8::from(xs[i] > x_max) << 1
                | u8::from(xs[i] < x_min)
        })
        .collect();

    let mut indices: Vec<usize> = (0..n)
        .filter(|&i| codes[i] == 0 && xs[i].is_finite() && ys[i].is_finite())
        .collect();

    if has_line {
        // Segments that might cross the box with no endpoint inside
        // (GLPlotCurve.py:1441-1481).
        for i in 0..n.saturating_sub(1) {
            if codes[i] == 0 || codes[i + 1] == 0 || codes[i] & codes[i + 1] != 0 {
                continue;
            }
            let (x0, y0, x1, y1) = (xs[i], ys[i], xs[i + 1], ys[i + 1]);
            let code1 = codes[i + 1];

            // Crossing with the horizontal bound flagged in code1 (y0 == y1
            // cannot happen: both endpoints in one vertical band would share
            // an outcode bit, silx :1455-1457).
            let x = if code1 & PICK_TOP != 0 {
                Some(x0 + (x1 - x0) * (y_max - y0) / (y1 - y0))
            } else if code1 & PICK_BOTTOM != 0 {
                Some(x0 + (x1 - x0) * (y_min - y0) / (y1 - y0))
            } else {
                None
            };
            if let Some(x) = x
                && (x_min..=x_max).contains(&x)
            {
                indices.push(i);
                continue;
            }

            // Otherwise the vertical bound flagged in code1 (silx :1468-1480).
            let y = if code1 & PICK_RIGHT != 0 {
                Some(y0 + (y1 - y0) * (x_max - x0) / (x1 - x0))
            } else if code1 & PICK_LEFT != 0 {
                Some(y0 + (y1 - y0) * (x_min - x0) / (x1 - x0))
            } else {
                None
            };
            if let Some(y) = y
                && (y_min..=y_max).contains(&y)
            {
                indices.push(i);
            }
        }
        indices.sort_unstable();
    }
    indices
}

/// The indices [`pick_polyline_indices`] picks for a curve drawn with a line
/// (`has_line`) and/or a symbol of `symbol_size_pt`, under `cursor`
/// (`__pickCurves`, BackendOpenGL.py:1306-1362).
///
/// The box is `cursor ± max(PICK_OFFSET, symbol size / 2, line width / 2)`,
/// the sizes converted from points. Its corners are clipped into the data
/// area as `_mouseInPlotArea` does, to `right - 1` and `bottom - 1`. A curve
/// with neither line nor symbol picks nothing.
pub fn pick_curve_indices(
    xs: &[f64],
    ys: &[f64],
    has_line: bool,
    symbol_size_pt: Option<f32>,
    line_width_pt: f32,
    transform: &Transform,
    cursor: Pos2,
) -> Vec<usize> {
    if !has_line && symbol_size_pt.is_none() {
        return Vec::new();
    }
    let mut offset = PICK_OFFSET;
    if let Some(size) = symbol_size_pt {
        offset = offset.max(f64::from(points_to_px(size)) / 2.0);
    }
    if has_line {
        offset = offset.max(f64::from(points_to_px(line_width_pt)) / 2.0);
    }
    let area = transform.area;
    // numpy.clip order: a box wider than the area ends at its last pixel.
    let clip = |v: f64, lo: f32, hi: f32| v.max(f64::from(lo)).min(f64::from(hi) - 1.0);
    let corner = |d: f64| {
        let px = clip(f64::from(cursor.x) + d, area.left(), area.right());
        let py = clip(f64::from(cursor.y) + d, area.top(), area.bottom());
        let (x, y) = transform.pixel_to_data(Pos2::new(px as f32, py as f32));
        (transform.x.scale.apply(x), transform.y.scale.apply(y))
    };
    let ((x0, y0), (x1, y1)) = (corner(-offset), corner(offset));
    let scaled = |values: &[f64], scale: Scale| -> Vec<f64> {
        values.iter().map(|&v| scale.apply(v)).collect()
    };
    let xs: Cow<'_, [f64]> = match transform.x.scale {
        Scale::Linear => Cow::Borrowed(xs),
        scale => Cow::Owned(scaled(xs, scale)),
    };
    let ys: Cow<'_, [f64]> = match transform.y.scale {
        Scale::Linear => Cow::Borrowed(ys),
        scale => Cow::Owned(scaled(ys, scale)),
    };
    pick_polyline_indices(
        &xs,
        &ys,
        has_line,
        x0.min(x1),
        x0.max(x1),
        y0.min(y1),
        y0.max(y1),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pick_takes_vertices_inside_the_box() {
        // Marker path (:1483-1493): bare vertex-in-box test, no segments.
        let xs = [0.0, 5.0, 10.0];
        let ys = [0.0, 5.0, 10.0];
        assert_eq!(
            pick_polyline_indices(&xs, &ys, false, 4.0, 6.0, 4.0, 6.0),
            vec![1]
        );
        // Off-box cursor picks nothing even though a segment crosses the box.
        assert_eq!(
            pick_polyline_indices(&xs, &ys, false, 2.0, 3.0, 2.0, 3.0),
            Vec::<usize>::new()
        );
    }

    #[test]
    fn pick_line_adds_the_lower_endpoint_of_a_crossing_segment() {
        // Segment (0,0)-(10,10) crosses the box [2,3]×[2,3] with neither
        // endpoint inside: the LOWER index is picked (GLPlotCurve.py:1441-1481).
        let xs = [0.0, 10.0];
        let ys = [0.0, 10.0];
        assert_eq!(
            pick_polyline_indices(&xs, &ys, true, 2.0, 3.0, 2.0, 3.0),
            vec![0]
        );
        // Same geometry without a line: nothing picked.
        assert_eq!(
            pick_polyline_indices(&xs, &ys, false, 2.0, 3.0, 2.0, 3.0),
            Vec::<usize>::new()
        );
        // A near-horizontal segment crossing left→right engages the
        // vertical-bound branch (code1 & RIGHT, GLPlotCurve.py:1468-1480).
        assert_eq!(
            pick_polyline_indices(&[0.0, 10.0], &[2.5, 2.6], true, 2.0, 3.0, 2.0, 3.0),
            vec![0]
        );
    }

    #[test]
    fn pick_line_skips_a_corner_missing_segment() {
        // Both endpoints outside with disjoint single-bound outcodes (LEFT-only
        // vs TOP-only) but the segment passes OUTSIDE the box: silx's
        // bound-crossing test rejects it (x at y_max falls left of the box,
        // and code1 sets no vertical flag).
        let xs = [-10.0, 1.2];
        let ys = [1.5, 20.0];
        assert_eq!(
            pick_polyline_indices(&xs, &ys, true, 1.0, 3.0, 1.0, 3.0),
            Vec::<usize>::new()
        );
    }

    #[test]
    fn pick_excludes_nan_vertices_and_their_segments() {
        // A NaN coordinate outcodes to 0 ("inside") but the finite mask drops
        // it (silx notNaN, :1434-1439), and a segment touching a NaN vertex is
        // never crossing-tested (outcode 0 fails the both-outside gate).
        let xs = [0.0, f64::NAN, 10.0];
        let ys = [0.0, f64::NAN, 10.0];
        assert_eq!(
            pick_polyline_indices(&xs, &ys, true, 2.0, 3.0, 2.0, 3.0),
            Vec::<usize>::new()
        );
        // The finite vertex inside the box still picks.
        assert_eq!(
            pick_polyline_indices(&xs, &ys, true, -1.0, 1.0, -1.0, 1.0),
            vec![0]
        );
    }

    /// x and y over [0, 100] in a 101 × 101 px area at the origin: one data
    /// unit per pixel, y up.
    fn unit_transform() -> Transform {
        Transform::new(
            0.0,
            100.0,
            0.0,
            100.0,
            egui::Rect::from_min_size(Pos2::ZERO, egui::vec2(100.0, 100.0)),
        )
    }

    #[test]
    fn pick_box_half_extent_is_the_larger_of_3_px_and_the_sizes_in_points() {
        let t = unit_transform();
        // Vertices 3.5 px and 4.5 px right of the cursor at (50, 50).
        let xs = [53.5, 54.5];
        let ys = [50.0, 50.0];
        let cursor = Pos2::new(50.0, 50.0);
        // No symbol, thin line: 3 px, neither vertex is inside.
        assert!(pick_curve_indices(&xs, &ys, false, Some(1.0), 1.0, &t, cursor).is_empty());
        // A 6 pt symbol is 8 px: half-extent 4 px picks the nearer vertex.
        assert_eq!(
            pick_curve_indices(&xs, &ys, false, Some(6.0), 1.0, &t, cursor),
            vec![0]
        );
        // A 6 pt line is 8 px wide: the same 4 px.
        assert_eq!(
            pick_curve_indices(
                &[53.5, 54.5, 54.5],
                &[50.0, 50.0, 90.0],
                true,
                None,
                6.0,
                &t,
                cursor
            ),
            vec![0]
        );
    }

    #[test]
    fn pick_box_is_clipped_one_pixel_inside_the_right_and_bottom_edges() {
        let t = unit_transform();
        // The vertex on the right edge (x = 100 px) is outside a box clipped
        // to x <= 99, as silx `_mouseInPlotArea` clips it.
        let cursor = Pos2::new(99.0, 50.0);
        assert!(
            pick_curve_indices(&[100.0], &[50.0], false, Some(6.0), 1.0, &t, cursor).is_empty()
        );
        assert_eq!(
            pick_curve_indices(&[99.0], &[50.0], false, Some(6.0), 1.0, &t, cursor),
            vec![0]
        );
    }

    #[test]
    fn a_curve_with_neither_line_nor_symbol_picks_nothing() {
        let t = unit_transform();
        let cursor = Pos2::new(50.0, 50.0);
        assert!(pick_curve_indices(&[50.0], &[50.0], false, None, 1.0, &t, cursor).is_empty());
    }

    #[test]
    fn a_log_axis_segment_is_crossed_in_log_space() {
        // y log10 over [1, 1e4] on 100 px: 25 px per decade.
        let mut t = unit_transform();
        t.y = crate::core::transform::Axis {
            min: 1.0,
            max: 1e4,
            scale: Scale::Log10,
            inverted: false,
        };
        // Segment from (0, 1) to (100, 1e4): a straight line on screen, at
        // pixel x = 50 it passes y = 1e2. Linearly in data it would pass
        // y ≈ 5000 there, far outside the box.
        let cursor = t.data_to_pixel(50.0, 1e2);
        assert_eq!(
            pick_curve_indices(&[0.0, 100.0], &[1.0, 1e4], true, None, 1.0, &t, cursor),
            vec![0]
        );
    }
}
