//! silx curve picking: `BackendOpenGL.__pickCurves` (the pick box) and
//! `GLPlotCurve2D.pick` (the vertices it picks), shared by the backend's
//! `pick_item` and the cursor snapping that goes through it.

use std::sync::Arc;

use egui::Pos2;

use crate::core::items::{ErrorBars, points_to_px};
use crate::core::transform::{DataOffset, Scale, Transform};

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

/// The float width silx keeps a curve's data in, chosen from the source arrays
/// by `BackendOpenGL.addCurve` (`_castArrayTo`, BackendOpenGL.py:961-970).
///
/// It decides the vertices picking compares (GLPlotCurve.py:1194-1208): float64
/// data is stored as float32 offsets from its minimum, float32 data as is.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum DataPrecision {
    /// Float64 data, or integers wider than 16 bits, on either axis.
    #[default]
    F64,
    /// Floats of at most 32 bits or integers of at most 16 bits, on both axes.
    /// `log10` holds, for x and y, the host's [`Log10Store`] of the axis, which
    /// replaces rsplot's own while that axis is log10.
    F32 { log10: [Option<Log10Store>; 2] },
}

impl DataPrecision {
    /// Float32 data with no host [`Log10Store`].
    pub const fn f32() -> Self {
        Self::F32 {
            log10: [None, None],
        }
    }
}

/// One axis of a float32 curve as silx stores it on a log axis
/// (`BackendOpenGL.addCurve`, GLPlotCurve.py:1170-1192): its float32 log10,
/// a non-finite one NaN, its error-bar extents `(minus, plus)` in float32
/// log10 when the curve has error bars on the axis, and the bounds of the
/// values with the error bars. silx takes the log10 from numpy, whose SIMD
/// float32 kernel differs from the rounded f64 log10 rsplot computes by 1–2
/// ulp, so the host computes it.
#[derive(Clone, Debug, PartialEq)]
pub struct Log10Store {
    pub values: Arc<[f32]>,
    pub extents: Option<Arc<[(f32, f32)]>>,
    pub bounds: (f32, f32),
}

/// A curve's data as [`pick_curve_indices`] reads it.
#[derive(Clone, Copy, Debug)]
pub struct CurvePickData<'a> {
    pub x: &'a [f64],
    pub y: &'a [f64],
    pub x_error: Option<&'a ErrorBars>,
    pub y_error: Option<&'a ErrorBars>,
    pub precision: &'a DataPrecision,
}

/// silx `axis_scale.apply` on an array: a non-finite log10 becomes NaN
/// (axis_scale.py:42-45).
pub(crate) fn scale_array(scale: Scale, v: f64) -> f64 {
    let s = scale.apply(v);
    if scale == Scale::Log10 && !s.is_finite() {
        f64::NAN
    } else {
        s
    }
}

/// The least low and greatest high of `bounds`, ignoring NaN, and NaN when
/// all are (silx `min_max`, `numpy.nanmin` / `nanmax`).
fn nan_bounds(bounds: impl Iterator<Item = (f64, f64)>) -> (f64, f64) {
    bounds.fold((f64::NAN, f64::NAN), |(lo, hi), (l, h)| {
        (lo.min(l), hi.max(h))
    })
}

/// Per-vertex `(minus, plus)` error-bar extents in an axis' scaled space, in
/// float32 and never offset (BackendOpenGL.py:973-1021).
pub(crate) type Extents = Vec<(f32, f32)>;

/// One axis of a float64 curve scaled as `addCurve` does, with its error-bar
/// extents and its bounds (GLPlotCurve.py:1170-1192). `addCurve` casts the
/// error bars to float32 and, on a non-linear axis, turns them into float32
/// scaled extents (BackendOpenGL.py:973-1021).
fn scaled_f64(
    raw: &[f64],
    error: Option<&ErrorBars>,
    scale: Scale,
) -> (Vec<f64>, Option<Extents>, (f64, f64)) {
    let scaled: Vec<f64> = raw.iter().map(|&v| scale_array(scale, v)).collect();
    let extents = error.map(|error| {
        scaled
            .iter()
            .enumerate()
            .map(|(i, &s)| {
                let (minus, plus) = error.magnitudes(i);
                let (minus, plus) = (minus as f32, plus as f32);
                if scale == Scale::Linear {
                    return (minus, plus);
                }
                let (minus, plus) = (f64::from(minus), f64::from(plus));
                (
                    (s - scale_array(scale, raw[i] - minus)) as f32,
                    (scale_array(scale, raw[i] + plus) - s) as f32,
                )
            })
            .collect::<Extents>()
    });
    let bounds = nan_bounds(scaled.iter().enumerate().map(|(i, &s)| {
        extents.as_ref().map_or((s, s), |e| {
            let (minus, plus) = e[i];
            (s - f64::from(minus), s + f64::from(plus))
        })
    }));
    (scaled, extents, bounds)
}

/// [`scaled_f64`] for a float32 curve, whose data, scaling, extents and bounds
/// stay in float32. On a log10 axis the host's [`Log10Store`] gives the
/// values, error-bar extents and bounds; without one, or for extents it
/// lacks, the float32 log10 is the rounded f64 one, not numpy's.
fn scaled_f32(
    raw: &[f64],
    error: Option<&ErrorBars>,
    scale: Scale,
    log10: Option<&Log10Store>,
) -> (Vec<f32>, Option<Extents>, (f64, f64)) {
    let apply = |v: f32| scale_array(scale, f64::from(v)) as f32;
    let store = log10.filter(|_| scale == Scale::Log10);
    let scaled: Vec<f32> = match store {
        Some(store) => store.values.to_vec(),
        None => raw.iter().map(|&v| apply(v as f32)).collect(),
    };
    let extents = error.map(|error| match store.and_then(|s| s.extents.as_deref()) {
        Some(extents) => extents.to_vec(),
        None => scaled
            .iter()
            .enumerate()
            .map(|(i, &s)| {
                let (minus, plus) = error.magnitudes(i);
                let (minus, plus) = (minus as f32, plus as f32);
                if scale == Scale::Linear {
                    return (minus, plus);
                }
                let r = raw[i] as f32;
                (s - apply(r - minus), apply(r + plus) - s)
            })
            .collect::<Extents>(),
    });
    let bounds = match store {
        Some(store) => (f64::from(store.bounds.0), f64::from(store.bounds.1)),
        None => nan_bounds(scaled.iter().enumerate().map(|(i, &s)| {
            let (lo, hi) = extents.as_ref().map_or((s, s), |e| {
                let (minus, plus) = e[i];
                (s - minus, s + plus)
            });
            (f64::from(lo), f64::from(hi))
        })),
    };
    (scaled, extents, bounds)
}

/// A curve as silx `GLPlotCurve2D` stores it (GLPlotCurve.py:1170-1208),
/// which both its pick and its drawing read: its vertices in float32 relative
/// to `offset` — the scaled minimum for float64 data, zero for float32 data —
/// its float32 error-bar extents, and the bounds of its scaled data, error
/// bars included.
pub(crate) struct StoredCurve {
    pub(crate) xs: Vec<f32>,
    pub(crate) ys: Vec<f32>,
    pub(crate) x_errors: Option<Extents>,
    pub(crate) y_errors: Option<Extents>,
    pub(crate) offset: DataOffset,
    pub(crate) x_bounds: (f64, f64),
    pub(crate) y_bounds: (f64, f64),
}

impl StoredCurve {
    pub(crate) fn new(data: &CurvePickData<'_>, [x_scale, y_scale]: [Scale; 2]) -> Self {
        match data.precision {
            DataPrecision::F64 => {
                let (x, x_errors, x_bounds) = scaled_f64(data.x, data.x_error, x_scale);
                let (y, y_errors, y_bounds) = scaled_f64(data.y, data.y_error, y_scale);
                let offset = DataOffset::new(x_bounds.0, y_bounds.0);
                let (xs, ys) = x
                    .iter()
                    .zip(&y)
                    .map(|(&x, &y)| {
                        let [x, y] = offset.relative(x, y);
                        (x, y)
                    })
                    .unzip();
                Self {
                    xs,
                    ys,
                    x_errors,
                    y_errors,
                    offset,
                    x_bounds,
                    y_bounds,
                }
            }
            DataPrecision::F32 {
                log10: [x_log10, y_log10],
            } => {
                let (xs, x_errors, x_bounds) =
                    scaled_f32(data.x, data.x_error, x_scale, x_log10.as_ref());
                let (ys, y_errors, y_bounds) =
                    scaled_f32(data.y, data.y_error, y_scale, y_log10.as_ref());
                Self {
                    xs,
                    ys,
                    x_errors,
                    y_errors,
                    offset: DataOffset::new(0.0, 0.0),
                    x_bounds,
                    y_bounds,
                }
            }
        }
    }

    /// `GLPlotCurve2D.pick` (GLPlotCurve.py:1373-1399) for a box in scaled
    /// data space: a box clear of the data bounds picks nothing, otherwise
    /// it is shifted by `offset` onto the stored vertices.
    fn pick(&self, has_line: bool, x_min: f64, x_max: f64, y_min: f64, y_max: f64) -> Vec<usize> {
        let ((data_x_min, data_x_max), (data_y_min, data_y_max)) = (self.x_bounds, self.y_bounds);
        if data_x_min > x_max || x_min > data_x_max || data_y_min > y_max || y_min > data_y_max {
            return Vec::new();
        }
        let DataOffset { x: ox, y: oy } = self.offset;
        pick_polyline_indices(
            &self.xs,
            &self.ys,
            has_line,
            x_min - ox,
            x_max - ox,
            y_min - oy,
            y_max - oy,
        )
    }
}

/// Pick the vertices of a polyline against a box, porting `GLPlotCurve2D.pick`
/// past its box offset (GLPlotCurve.py:1401-1470).
///
/// The vertices are the curve's stored float32 ones and the box is in their
/// frame: the axes' scaled data space shifted by the curve's offset. Under
/// NumPy's promotion each vertex is widened to the float64 box for the
/// comparisons, while a segment crossing takes its coordinate differences in
/// float32, as silx's float32 scalars do.
///
/// Returns the sorted indices of the picked vertices:
///
/// - every vertex inside the box with no NaN coordinate (a NaN compares false
///   on every bound so its outcode is 0, but silx's `notNaN` mask drops it,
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
    xs: &[f32],
    ys: &[f32],
    has_line: bool,
    x_min: f64,
    x_max: f64,
    y_min: f64,
    y_max: f64,
) -> Vec<usize> {
    let n = xs.len().min(ys.len());
    // Outcode per vertex (GLPlotCurve.py:1427-1432); NaN compares false on
    // every bound → code 0, excluded from the inside set by the NaN test.
    let codes: Vec<u8> = (0..n)
        .map(|i| {
            let (x, y) = (f64::from(xs[i]), f64::from(ys[i]));
            u8::from(y > y_max) << 3
                | u8::from(y < y_min) << 2
                | u8::from(x > x_max) << 1
                | u8::from(x < x_min)
        })
        .collect();

    let mut indices: Vec<usize> = (0..n)
        .filter(|&i| codes[i] == 0 && !xs[i].is_nan() && !ys[i].is_nan())
        .collect();

    if has_line {
        // Segments that might cross the box with no endpoint inside
        // (GLPlotCurve.py:1441-1481).
        for i in 0..n.saturating_sub(1) {
            if codes[i] == 0 || codes[i + 1] == 0 || codes[i] & codes[i + 1] != 0 {
                continue;
            }
            let dx = f64::from(xs[i + 1] - xs[i]);
            let dy = f64::from(ys[i + 1] - ys[i]);
            let (x0, y0) = (f64::from(xs[i]), f64::from(ys[i]));
            let code1 = codes[i + 1];

            // Crossing with the horizontal bound flagged in code1 (y0 == y1
            // cannot happen: both endpoints in one vertical band would share
            // an outcode bit, silx :1455-1457).
            let x = if code1 & PICK_TOP != 0 {
                Some(x0 + dx * (y_max - y0) / dy)
            } else if code1 & PICK_BOTTOM != 0 {
                Some(x0 + dx * (y_min - y0) / dy)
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
                Some(y0 + dy * (x_max - x0) / dx)
            } else if code1 & PICK_LEFT != 0 {
                Some(y0 + dy * (x_min - x0) / dx)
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
/// the sizes converted from points at `dpi`. Its corners are clipped into the data
/// area as `_mouseInPlotArea` does, to `right - 1` and `bottom - 1`. The box
/// and the curve, stored as silx stores it, meet in the axes' scaled data
/// space. A curve with neither line nor symbol picks nothing.
pub fn pick_curve_indices(
    data: &CurvePickData<'_>,
    has_line: bool,
    symbol_size_pt: Option<f32>,
    line_width_pt: f32,
    transform: &Transform,
    cursor: Pos2,
    dpi: f32,
) -> Vec<usize> {
    if !has_line && symbol_size_pt.is_none() {
        return Vec::new();
    }
    let mut offset = PICK_OFFSET;
    if let Some(size) = symbol_size_pt {
        offset = offset.max(f64::from(points_to_px(size, dpi)) / 2.0);
    }
    if has_line {
        offset = offset.max(f64::from(points_to_px(line_width_pt, dpi)) / 2.0);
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
    StoredCurve::new(data, [transform.x.scale, transform.y.scale]).pick(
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
        let xs = [0.0, f32::NAN, 10.0];
        let ys = [0.0, f32::NAN, 10.0];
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

    /// Float64 data with no error bars.
    fn curve<'a>(x: &'a [f64], y: &'a [f64]) -> CurvePickData<'a> {
        CurvePickData {
            x,
            y,
            x_error: None,
            y_error: None,
            precision: &DataPrecision::F64,
        }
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
        assert!(
            pick_curve_indices(&curve(&xs, &ys), false, Some(1.0), 1.0, &t, cursor, 96.0)
                .is_empty()
        );
        // A 6 pt symbol is 8 px: half-extent 4 px picks the nearer vertex.
        assert_eq!(
            pick_curve_indices(&curve(&xs, &ys), false, Some(6.0), 1.0, &t, cursor, 96.0),
            vec![0]
        );
        // A 6 pt line is 8 px wide: the same 4 px.
        assert_eq!(
            pick_curve_indices(
                &curve(&[53.5, 54.5, 54.5], &[50.0, 50.0, 90.0]),
                true,
                None,
                6.0,
                &t,
                cursor,
                96.0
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
            pick_curve_indices(
                &curve(&[100.0], &[50.0]),
                false,
                Some(6.0),
                1.0,
                &t,
                cursor,
                96.0
            )
            .is_empty()
        );
        assert_eq!(
            pick_curve_indices(
                &curve(&[99.0], &[50.0]),
                false,
                Some(6.0),
                1.0,
                &t,
                cursor,
                96.0
            ),
            vec![0]
        );
    }

    #[test]
    fn a_vertex_past_the_box_edge_in_f64_is_inside_once_stored_as_offset_f32() {
        // Cursor (50, 50), 3 px box: x in [47, 53]. The x minimum puts the box
        // edge at offset x 2^25, where f32 steps by 2, so the vertex at 53.5
        // is stored as 2^25 and silx picks it (GLPlotCurve.py:1194-1208, :1396-1399).
        let t = unit_transform();
        let cursor = Pos2::new(50.0, 50.0);
        let min = 53.0 - 33_554_432.0;
        assert_eq!(
            pick_curve_indices(
                &curve(&[min, 53.5], &[50.0, 50.0]),
                false,
                Some(1.0),
                1.0,
                &t,
                cursor,
                96.0
            ),
            vec![1]
        );
    }

    #[test]
    fn a_vertex_inside_the_box_edge_in_f64_is_outside_once_stored_as_offset_f32() {
        // The x minimum puts the low box edge at offset x 2^25 + 1, between the
        // f32 values 2^25 and 2^25 + 4: the vertex at 47.5 is stored as 2^25,
        // below the edge, and silx leaves it out.
        let t = unit_transform();
        let cursor = Pos2::new(50.0, 50.0);
        let min = 47.0 - 33_554_433.0;
        assert!(
            pick_curve_indices(
                &curve(&[min, 47.5], &[50.0, 50.0]),
                false,
                Some(1.0),
                1.0,
                &t,
                cursor,
                96.0
            )
            .is_empty()
        );
    }

    #[test]
    fn a_box_clear_of_the_data_bounds_picks_nothing_before_the_offset() {
        // The vertex at 46.5 is left of the box [47, 53]; offset by a minimum
        // that puts the box edge at 2^25 it would round onto the edge, but
        // silx rejects the box against the float64 bounds first (:1385-1393).
        let t = unit_transform();
        let cursor = Pos2::new(50.0, 50.0);
        let min = 47.0 - 33_554_432.0;
        assert!(
            pick_curve_indices(
                &curve(&[min, 46.5], &[50.0, 50.0]),
                false,
                Some(1.0),
                1.0,
                &t,
                cursor,
                96.0
            )
            .is_empty()
        );
    }

    #[test]
    fn float32_data_is_stored_without_an_offset() {
        // The first case's vertex, as float32 data: kept as 53.5 with a zero
        // offset (GLPlotCurve.py:1205-1208), it stays past the edge at 53.
        let t = unit_transform();
        let cursor = Pos2::new(50.0, 50.0);
        let xs = [53.0 - 33_554_432.0, 53.5];
        let data = CurvePickData {
            precision: &DataPrecision::f32(),
            ..curve(&xs, &[50.0, 50.0])
        };
        assert!(pick_curve_indices(&data, false, Some(1.0), 1.0, &t, cursor, 96.0).is_empty());
    }

    #[test]
    fn error_bars_extend_the_offset_and_the_bounds() {
        // Without the error the minimum is 1 and 53.5 is stored exactly, past
        // the edge at 53. A lower x error of 2^25 - 52 at the vertex at 1 moves
        // the minimum to 53 - 2^25 (GLPlotCurve.py:1173-1180), and 53.5 then
        // rounds onto the edge as in the first case.
        let t = unit_transform();
        let cursor = Pos2::new(50.0, 50.0);
        let error = ErrorBars::Asymmetric {
            lower: vec![33_554_380.0, 0.0],
            upper: vec![0.0, 0.0],
        };
        let data = CurvePickData {
            x_error: Some(&error),
            ..curve(&[1.0, 53.5], &[50.0, 50.0])
        };
        assert_eq!(
            pick_curve_indices(&data, false, Some(1.0), 1.0, &t, cursor, 96.0),
            vec![1]
        );
        let data = CurvePickData {
            x_error: None,
            ..data
        };
        assert!(pick_curve_indices(&data, false, Some(1.0), 1.0, &t, cursor, 96.0).is_empty());
    }

    #[test]
    fn a_curve_with_neither_line_nor_symbol_picks_nothing() {
        let t = unit_transform();
        let cursor = Pos2::new(50.0, 50.0);
        assert!(
            pick_curve_indices(&curve(&[50.0], &[50.0]), false, None, 1.0, &t, cursor, 96.0)
                .is_empty()
        );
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
            pick_curve_indices(
                &curve(&[0.0, 100.0], &[1.0, 1e4]),
                true,
                None,
                1.0,
                &t,
                cursor,
                96.0
            ),
            vec![0]
        );
    }

    #[test]
    fn a_float32_curve_on_a_log_axis_is_picked_at_the_host_log10() {
        // y log10 over [1, 1e4] on 100 px. The host's store puts the vertex,
        // and its bounds, at log10 2 (y = 1e2), where its data says log10 1.
        let mut t = unit_transform();
        t.y = crate::core::transform::Axis {
            min: 1.0,
            max: 1e4,
            scale: Scale::Log10,
            inverted: false,
        };
        let precision = DataPrecision::F32 {
            log10: [
                None,
                Some(Log10Store {
                    values: Arc::from([2.0_f32]),
                    extents: None,
                    bounds: (2.0, 2.0),
                }),
            ],
        };
        let data = CurvePickData {
            precision: &precision,
            ..curve(&[50.0], &[10.0])
        };
        let pick = |t: &Transform, y: f64| {
            let cursor = t.data_to_pixel(50.0, y);
            pick_curve_indices(&data, false, Some(1.0), 1.0, t, cursor, 96.0)
        };
        assert_eq!(pick(&t, 1e2), vec![0]);
        assert!(pick(&t, 10.0).is_empty());
        // A linear axis has no use for the store: the vertex is its data.
        assert_eq!(pick(&unit_transform(), 10.0), vec![0]);
    }
}
