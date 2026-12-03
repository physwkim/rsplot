//! The data bounds of a plot item under the current axis scales (silx
//! `Item._getBounds` and `PlotWidget._computeDataRange`).

use crate::core::items::ErrorBars;

/// What an item's bounds are computed from.
#[derive(Clone, Copy, Debug)]
pub enum ItemGeometry<'a> {
    /// A curve or a scatter (silx `PointsBase`); a scatter has no errors.
    Points {
        x: &'a [f64],
        y: &'a [f64],
        x_error: Option<&'a ErrorBars>,
        y_error: Option<&'a ErrorBars>,
    },
    /// `edges` holds one value more than `counts`.
    Histogram {
        edges: &'a [f64],
        counts: &'a [f64],
    },
    Image {
        origin: (f64, f64),
        scale: (f64, f64),
        width: u32,
        height: u32,
    },
    XExtent {
        min: f64,
        max: f64,
    },
    YExtent {
        min: f64,
        max: f64,
    },
    /// silx `BoundingRect`.
    Rect {
        x: (f64, f64),
        y: (f64, f64),
    },
    Marker,
}

/// `(min, max)` per axis. NaN is an end the item does not set, and either end
/// may be NaN alone.
#[derive(Clone, Copy, Debug)]
pub struct ItemBounds {
    pub x: (f64, f64),
    pub y: (f64, f64),
}

/// One axis of the data range, accumulated over items.
#[derive(Clone, Copy, Debug)]
pub struct AxisExtent {
    min: f64,
    max: f64,
}

const UNSET: (f64, f64) = (f64::NAN, f64::NAN);

impl Default for AxisExtent {
    fn default() -> Self {
        Self {
            min: f64::NAN,
            max: f64::NAN,
        }
    }
}

impl AxisExtent {
    pub fn include(&mut self, (min, max): (f64, f64)) {
        // `f64::min`/`max` ignore a NaN operand.
        self.min = self.min.min(min);
        self.max = self.max.max(max);
    }

    /// `None` unless some item set the minimum and some item the maximum.
    pub fn range(&self) -> Option<(f64, f64)> {
        (!self.min.is_nan() && !self.max.is_nan()).then_some((self.min, self.max))
    }
}

/// The bounds of `item`, `x_log` and `y_log` telling whether the X axis and the
/// Y axis the item is drawn against (left, y2 or extra) are logarithmic.
/// `None` for an item that takes no part in the data range.
pub fn item_bounds(item: &ItemGeometry<'_>, x_log: bool, y_log: bool) -> Option<ItemBounds> {
    match *item {
        ItemGeometry::Points {
            x,
            y,
            x_error,
            y_error,
        } => points_bounds(x, y, x_error, y_error, x_log, y_log),
        ItemGeometry::Histogram { edges, counts } => histogram_bounds(edges, counts, x_log, y_log),
        ItemGeometry::Image {
            origin,
            scale,
            width,
            height,
        } => Some(ItemBounds {
            x: image_axis(origin.0, scale.0, width, height, x_log)?,
            y: image_axis(origin.1, scale.1, height, width, y_log)?,
        }),
        ItemGeometry::XExtent { min, max } => Some(ItemBounds {
            x: log_clamp((min, max), x_log)?,
            y: UNSET,
        }),
        ItemGeometry::YExtent { min, max } => Some(ItemBounds {
            x: UNSET,
            y: log_clamp((min, max), y_log)?,
        }),
        ItemGeometry::Rect { x, y } => Some(ItemBounds {
            x: log_clamp(x, x_log)?,
            y: log_clamp(y, y_log)?,
        }),
        ItemGeometry::Marker => None,
    }
}

/// silx `_BaseExtent._getBounds` on one axis.
fn log_clamp((min, max): (f64, f64), log: bool) -> Option<(f64, f64)> {
    if !log {
        Some((min, max))
    } else if max <= 0.0 {
        None
    } else {
        Some((if min <= 0.0 { max } else { min }, max))
    }
}

/// One image axis of `pixels` pixels. silx drops an image from any log axis;
/// rsplot draws it there, so a log axis starts at the first positive pixel edge.
fn image_axis(origin: f64, scale: f64, pixels: u32, other: u32, log: bool) -> Option<(f64, f64)> {
    if pixels == 0 || other == 0 {
        return None;
    }
    let end = origin + scale * f64::from(pixels);
    let (lo, hi) = if origin > end {
        (end, origin)
    } else {
        (origin, end)
    };
    if !log || lo > 0.0 {
        return Some((lo, hi));
    }
    if hi <= 0.0 {
        return None;
    }
    let step = scale.abs();
    // The slack keeps an edge that rounds to just above 0 from counting.
    let first = lo + ((-lo / step + 1e-6).floor() + 1.0) * step;
    Some((first.min(hi), hi))
}

/// silx `PointsBase._getBounds` (items/core.py:1714).
fn points_bounds(
    x: &[f64],
    y: &[f64],
    x_error: Option<&ErrorBars>,
    y_error: Option<&ErrorBars>,
    x_log: bool,
    y_log: bool,
) -> Option<ItemBounds> {
    if x.is_empty() {
        return None;
    }
    // A point a log axis cannot show is dropped from both coordinates.
    let shown = |i: usize| !(x_log && x[i] <= 0.0 || y_log && y[i] <= 0.0);
    let n = x.len().min(y.len());
    Some(ItemBounds {
        x: min_max_with_error(&x[..n], x_error, shown, x_log),
        y: min_max_with_error(&y[..n], y_error, shown, y_log),
    })
}

/// silx `__minMaxDataWithError` after `_logFilterError`.
fn min_max_with_error(
    values: &[f64],
    error: Option<&ErrorBars>,
    shown: impl Fn(usize) -> bool,
    log: bool,
) -> (f64, f64) {
    let mut extent = AxisExtent::default();
    for (i, &v) in values.iter().enumerate().filter(|&(i, _)| shown(i)) {
        let (mut lower, upper) = error.map_or((0.0, 0.0), |e| e.magnitudes(i));
        // A lower bar reaching 0 on a log axis is not counted.
        if log && v - lower <= 0.0 {
            lower = f64::NAN;
        }
        let low = if lower.is_nan() { v } else { v - lower };
        let high = if upper.is_nan() { v } else { v + upper };
        let keep = |end: f64| {
            if end.is_finite() && (!log || end > 0.0) {
                end
            } else {
                f64::NAN
            }
        };
        extent.include((keep(low), keep(high)));
    }
    (extent.min, extent.max)
}

/// silx `Histogram._getBounds` (items/histogram.py:201), except that a
/// non-finite count or edge is ignored.
fn histogram_bounds(edges: &[f64], counts: &[f64], x_log: bool, y_log: bool) -> Option<ItemBounds> {
    let edge_shown = |e: f64| e.is_finite() && !(x_log && e <= 0.0);
    let mut x = AxisExtent::default();
    for &e in edges.iter().filter(|&&e| edge_shown(e)) {
        x.include((e, e));
    }
    let mut y = AxisExtent::default();
    for (&count, bin) in counts.iter().zip(edges.windows(2)) {
        // A bin with an edge a log X axis cannot show is dropped.
        let clipped = x_log && (bin[0] <= 0.0 || bin[1] <= 0.0) || y_log && count <= 0.0;
        if count.is_finite() && !clipped {
            y.include((count, count));
        }
    }
    if !y_log {
        // A linear Y axis includes 0, and a histogram with no count has none.
        y.range()?;
        y.include((0.0, 0.0));
    }
    Some(ItemBounds {
        x: (x.min, x.max),
        y: (y.min, y.max),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const NAN: f64 = f64::NAN;
    const INF: f64 = f64::INFINITY;
    /// `(x_log, y_log)` in the order of the expected values below.
    const SCALES: [(bool, bool); 4] = [(false, false), (true, false), (false, true), (true, true)];

    type Quad = Option<(f64, f64, f64, f64)>;

    /// `item.getBounds()` under each of [`SCALES`].
    fn check(item: ItemGeometry<'_>, expected: [Quad; 4]) {
        for ((x_log, y_log), want) in SCALES.into_iter().zip(expected) {
            let got = item_bounds(&item, x_log, y_log).map(|b| (b.x.0, b.x.1, b.y.0, b.y.1));
            // `{:?}` so that NaN compares equal to NaN.
            assert_eq!(
                format!("{got:?}"),
                format!("{want:?}"),
                "x_log {x_log}, y_log {y_log}"
            );
        }
    }

    fn points<'a>(x: &'a [f64], y: &'a [f64]) -> ItemGeometry<'a> {
        ItemGeometry::Points {
            x,
            y,
            x_error: None,
            y_error: None,
        }
    }

    // Every expected value is silx's `getBounds()`, except where a comment
    // names rsplot's rule.

    #[test]
    fn points_bounds_follow_the_axis_scales() {
        check(
            points(&[0.0, 1.0, 2.0, 3.0], &[1.0, NAN, INF, -INF]),
            [
                Some((0.0, 3.0, 1.0, 1.0)),
                Some((1.0, 3.0, NAN, NAN)),
                Some((0.0, 2.0, 1.0, 1.0)),
                Some((1.0, 2.0, NAN, NAN)),
            ],
        );
        // silx returns None on a log axis; here every end is NaN.
        let none = Some((NAN, NAN, NAN, NAN));
        check(
            points(&[-3.0, -2.0, -1.0], &[-1.0, -2.0, -3.0]),
            [Some((-3.0, -1.0, -3.0, -1.0)), none, none, none],
        );
        check(
            points(&[-1.0, 0.0, 1.0, 2.0], &[5.0, -4.0, 0.0, 3.0]),
            [
                Some((-1.0, 2.0, -4.0, 5.0)),
                Some((1.0, 2.0, 0.0, 3.0)),
                Some((-1.0, 2.0, 3.0, 5.0)),
                Some((2.0, 2.0, 3.0, 3.0)),
            ],
        );
        check(
            points(&[-INF, 1.0, INF], &[1.0, 2.0, 3.0]),
            [
                Some((1.0, 1.0, 1.0, 3.0)),
                Some((1.0, 1.0, 2.0, 3.0)),
                Some((1.0, 1.0, 1.0, 3.0)),
                Some((1.0, 1.0, 2.0, 3.0)),
            ],
        );
        check(
            points(&[NAN, NAN], &[1.0, 2.0]),
            [Some((NAN, NAN, 1.0, 2.0)); 4],
        );
        check(points(&[], &[]), [None; 4]);
    }

    #[test]
    fn points_bounds_include_the_error_bars() {
        let x_error = ErrorBars::Asymmetric {
            lower: vec![0.5, 5.0, NAN],
            upper: vec![INF, 1.0, 1.0],
        };
        let y_error = ErrorBars::PerPoint(vec![2.0, NAN, INF]);
        check(
            ItemGeometry::Points {
                x: &[1.0, 2.0, 3.0],
                y: &[1.0, 10.0, 100.0],
                x_error: Some(&x_error),
                y_error: Some(&y_error),
            },
            [
                Some((-3.0, 4.0, -1.0, 10.0)),
                Some((0.5, 4.0, -1.0, 10.0)),
                Some((-3.0, 4.0, 1.0, 10.0)),
                Some((0.5, 4.0, 1.0, 10.0)),
            ],
        );
        let y_error = ErrorBars::PerPoint(vec![5.0, 5.0, 1.0]);
        let item = ItemGeometry::Points {
            x: &[1.0, 2.0, 3.0],
            y: &[-1.0, 2.0, 3.0],
            x_error: None,
            y_error: Some(&y_error),
        };
        let b = item_bounds(&item, false, true).unwrap();
        assert_eq!((b.x, b.y), ((2.0, 3.0), (2.0, 7.0)));
    }

    #[test]
    fn an_end_no_item_sets_stays_out_of_the_data_range() {
        let x_error = ErrorBars::Asymmetric {
            lower: vec![INF, INF],
            upper: vec![1.0, 1.0],
        };
        let one_sided = ItemGeometry::Points {
            x: &[1.0, 2.0],
            y: &[1.0, 2.0],
            x_error: Some(&x_error),
            y_error: None,
        };
        let mut x = AxisExtent::default();
        // silx: bounds (nan, 3), getDataRange x None.
        x.include(item_bounds(&one_sided, false, false).unwrap().x);
        assert_eq!(x.range(), None);
        // With a second curve over x 10..20, silx's x is (10, 20).
        x.include(
            item_bounds(&points(&[10.0, 20.0], &[1.0, 2.0]), false, false)
                .unwrap()
                .x,
        );
        assert_eq!(x.range(), Some((10.0, 20.0)));
    }

    fn histogram<'a>(edges: &'a [f64], counts: &'a [f64]) -> ItemGeometry<'a> {
        ItemGeometry::Histogram { edges, counts }
    }

    #[test]
    fn histogram_bounds_include_zero_on_a_linear_y_axis() {
        check(
            histogram(&[-4.0, -3.0, -2.0, -1.0], &[-1.0, -2.0, -3.0]),
            [
                Some((-4.0, -1.0, -3.0, 0.0)),
                None,
                Some((-4.0, -1.0, NAN, NAN)),
                Some((NAN, NAN, NAN, NAN)),
            ],
        );
        check(
            histogram(&[-2.0, -1.0, 1.0, 2.0], &[1.0, 2.0, 3.0]),
            [
                Some((-2.0, 2.0, 0.0, 3.0)),
                Some((1.0, 2.0, 0.0, 3.0)),
                Some((-2.0, 2.0, 1.0, 3.0)),
                Some((1.0, 2.0, 3.0, 3.0)),
            ],
        );
        check(
            histogram(&[0.0, 1.0, 2.0], &[0.0, 5.0]),
            [
                Some((0.0, 2.0, 0.0, 5.0)),
                Some((1.0, 2.0, 0.0, 5.0)),
                Some((0.0, 2.0, 5.0, 5.0)),
                Some((1.0, 2.0, 5.0, 5.0)),
            ],
        );
        check(
            histogram(&[1.0, 2.0, 3.0], &[NAN, NAN]),
            [
                None,
                None,
                Some((1.0, 3.0, NAN, NAN)),
                Some((1.0, 3.0, NAN, NAN)),
            ],
        );
        // rsplot ignores the inf count; silx's y reaches inf.
        check(
            histogram(&[0.0, 1.0, 2.0, 3.0, 4.0], &[1.0, NAN, -2.0, INF]),
            [
                Some((0.0, 4.0, -2.0, 1.0)),
                Some((1.0, 4.0, -2.0, 0.0)),
                Some((0.0, 4.0, 1.0, 1.0)),
                // The only finite positive count is in the clipped first bin.
                Some((1.0, 4.0, NAN, NAN)),
            ],
        );
    }

    fn image(origin: (f64, f64), scale: (f64, f64)) -> ItemGeometry<'static> {
        ItemGeometry::Image {
            origin,
            scale,
            width: 3,
            height: 2,
        }
    }

    #[test]
    fn image_bounds_start_at_the_first_positive_pixel_edge_on_a_log_axis() {
        check(
            image((1.0, 2.0), (1.0, 1.0)),
            [Some((1.0, 4.0, 2.0, 4.0)); 4],
        );
        // silx's linear bounds; the log ones are rsplot's rule.
        check(
            image((1.0, 2.0), (-1.0, -2.0)),
            [
                Some((-2.0, 1.0, -2.0, 2.0)),
                Some((1.0, 1.0, -2.0, 2.0)),
                Some((-2.0, 1.0, 2.0, 2.0)),
                Some((1.0, 1.0, 2.0, 2.0)),
            ],
        );
        check(
            image((-10.0, -10.0), (1.0, 1.0)),
            [Some((-10.0, -7.0, -10.0, -8.0)), None, None, None],
        );
        // An edge at 0 up to rounding (-0.3 + 3 * 0.1) is not the first one.
        let b = item_bounds(&image((-0.3, 1.0), (0.2, 1.0)), true, false).unwrap();
        assert!((b.x.0 - 0.1).abs() < 1e-12, "{:?}", b.x);
        let b = item_bounds(&image((-0.2, 1.0), (0.1, 1.0)), true, false).unwrap();
        assert!((b.x.0 - 0.1).abs() < 1e-12, "{:?}", b.x);
        let empty = ItemGeometry::Image {
            origin: (1.0, 1.0),
            scale: (1.0, 1.0),
            width: 0,
            height: 2,
        };
        check(empty, [None; 4]);
    }

    #[test]
    fn extent_and_rect_bounds_clamp_to_the_positive_part() {
        check(
            ItemGeometry::Rect {
                x: (-1.0, 5.0),
                y: (-3.0, 7.0),
            },
            [
                Some((-1.0, 5.0, -3.0, 7.0)),
                Some((5.0, 5.0, -3.0, 7.0)),
                Some((-1.0, 5.0, 7.0, 7.0)),
                Some((5.0, 5.0, 7.0, 7.0)),
            ],
        );
        let linear_y = Some((-5.0, -1.0, 2.0, 3.0));
        check(
            ItemGeometry::Rect {
                x: (-5.0, -1.0),
                y: (2.0, 3.0),
            },
            [linear_y, None, linear_y, None],
        );
        let linear = Some((-5.0, 0.0, NAN, NAN));
        check(
            ItemGeometry::XExtent {
                min: -5.0,
                max: 0.0,
            },
            [linear, None, linear, None],
        );
        check(
            ItemGeometry::YExtent {
                min: -1.0,
                max: 5.0,
            },
            [
                Some((NAN, NAN, -1.0, 5.0)),
                Some((NAN, NAN, -1.0, 5.0)),
                Some((NAN, NAN, 5.0, 5.0)),
                Some((NAN, NAN, 5.0, 5.0)),
            ],
        );
        check(ItemGeometry::Marker, [None; 4]);
    }
}
