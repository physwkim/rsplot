//! Data-distribution histogram of a scalar image, faithful to silx
//! `ColormapDialog.computeHistogram` (`gui/dialog/ColormapDialog.py:1227-1295`).
//!
//! Shared between the modal [`ColormapDialog`](crate::ColormapDialog) and the
//! inline `HistogramColorBar`; this is the single home for the binning logic so
//! the two never drift.

/// Index of the bin holding `t`, or `None` when `t` is outside the grid.
///
/// The grid is the `nbins` uniform bins over the half-open extent
/// `[xmin, xmax)`, `span == xmax - xmin`. `Histogramnd` rejects a coordinate
/// below `g_min`, and rejects a coordinate at or above `g_max` unless
/// `last_bin_closed` is set (`math/histogramnd/src/histogramnd_template.c:174-222`).
/// `ColormapDialog.computeHistogram` does not set it (`ColormapDialog.py:1288`),
/// so `t == xmax` is dropped rather than folded into the last bin — and a
/// degenerate extent (`span == 0`) admits no sample at all.
///
/// The arithmetic multiplies before dividing, as C does, so the bin boundaries
/// fall on the same samples.
///
/// This is the one home for `Histogramnd`'s admission rule; every caller that
/// mirrors a silx `Histogramnd(...)` without `last_bin_closed` uses it.
pub(crate) fn bin_index(t: f64, xmin: f64, xmax: f64, span: f64, nbins: usize) -> Option<usize> {
    if !t.is_finite() || t < xmin || t >= xmax {
        return None;
    }
    let idx = ((t - xmin) * nbins as f64 / span) as usize;
    (idx < nbins).then_some(idx)
}

/// How bin positions relate to the bins they describe when deriving the `N + 1`
/// bin edges from `N` positions, mirroring the silx histogram `align` parameter
/// (`Histogram.setData(align=)`, values `"left"`/`"center"`/`"right"`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum HistogramAlign {
    /// Each position is its bin's **left** edge; the trailing edge extends by the
    /// last spacing (silx `_computeEdges(x, "right")` — silx names it from where
    /// the extra edge is appended, on the right).
    Left,
    /// Each position is its bin's **center** (silx default; `_computeEdges(x,
    /// "center")`).
    #[default]
    Center,
    /// Each position is its bin's **right** edge; the leading edge extends back by
    /// the first spacing (silx `_computeEdges(x, "left")`).
    Right,
}

/// Derive the `N + 1` histogram bin edges from `N` bin positions and an
/// alignment, mirroring silx `items.histogram._computeEdges` (used by
/// `Histogram.setData(align=)`).
///
/// silx assumes uniform-ish spacing and extends the open end by one neighbour
/// gap: for `Left` (positions are left edges) the trailing edge is
/// `x[-1] + (x[-1] − x[-2])`; for `Right` (positions are right edges) the leading
/// edge is `x[0] − (x[1] − x[0])`; for `Center` it right-aligns first, then
/// shifts every edge left by half of its following gap (the last half-gap reused
/// for the final edge), placing each position at its bin centre. A lone position
/// uses a unit gap (silx `width = 1`). An empty input yields no edges.
///
/// Note the silx naming inversion this enum corrects: silx's `"right"` rule
/// appends the extra edge on the right and so treats positions as **left** edges
/// (and vice-versa); [`HistogramAlign`] names the variant after where the
/// position sits in its bin.
pub fn histogram_edges(positions: &[f64], align: HistogramAlign) -> Vec<f64> {
    if positions.is_empty() {
        return Vec::new();
    }
    let n = positions.len();
    match align {
        HistogramAlign::Left => {
            // silx `_computeEdges(x, "right")`: positions are left edges; append
            // x[-1] + last_gap.
            let width = if n > 1 {
                positions[n - 1] - positions[n - 2]
            } else {
                1.0
            };
            let mut edges = positions.to_vec();
            edges.push(positions[n - 1] + width);
            edges
        }
        HistogramAlign::Right => {
            // silx `_computeEdges(x, "left")`: positions are right edges; prepend
            // x[0] - first_gap.
            let width = if n > 1 {
                positions[1] - positions[0]
            } else {
                1.0
            };
            let mut edges = Vec::with_capacity(n + 1);
            edges.push(positions[0] - width);
            edges.extend_from_slice(positions);
            edges
        }
        HistogramAlign::Center => {
            // silx: right-align (positions as left edges), then shift each edge
            // left by half its following gap so the positions land at bin centres.
            let right = histogram_edges(positions, HistogramAlign::Left);
            let mut widths: Vec<f64> = right.windows(2).map(|w| (w[1] - w[0]) / 2.0).collect();
            if let Some(&last) = widths.last() {
                widths.push(last);
            }
            right
                .iter()
                .zip(widths.iter())
                .map(|(&edge, &width)| edge - width)
                .collect()
        }
    }
}

/// Recover the `N` bin-anchor x positions from `N + 1` bin edges and the
/// histogram alignment, mirroring silx `Histogram._revertComputeEdges`
/// (items/histogram.py:386-408) — the x axis the histogram stats context runs
/// over (`_HistogramContext`, stats.py:380-383).
///
/// [`HistogramAlign`] names the variant after where the position sits in its
/// bin (see [`histogram_edges`]'s note on silx's naming inversion), so:
/// positions are **left** edges → `edges[:-1]` (silx `"right"`), **right**
/// edges → `edges[1:]` (silx `"left"`), **centres** → the bin midpoints
/// `(edges[1:] + edges[:-1]) / 2` (silx `"center"`). Fewer than 2 edges yield
/// no anchors.
///
/// Like silx, the centre revert assumes uniform spacing ("for now we consider
/// that the spaces between xs are constant", histogram.py:400): for
/// non-uniform positions it returns the bin midpoints, not the original
/// positions — reproduced as-is for parity.
pub fn revert_compute_edges(edges: &[f64], align: HistogramAlign) -> Vec<f64> {
    if edges.len() < 2 {
        return Vec::new();
    }
    match align {
        // silx `_revertComputeEdges(x, "right")`: drop the appended trailing
        // edge -> positions are the left edges.
        HistogramAlign::Left => edges[..edges.len() - 1].to_vec(),
        // silx `_revertComputeEdges(x, "left")`: drop the prepended leading
        // edge -> positions are the right edges.
        HistogramAlign::Right => edges[1..].to_vec(),
        // silx `"center"`: bin midpoints.
        HistogramAlign::Center => edges.windows(2).map(|w| (w[0] + w[1]) / 2.0).collect(),
    }
}

/// Compute the data-distribution histogram of a flattened scalar image.
///
/// `data` is the flattened scalar image. `range` optionally fixes the histogram
/// extent `(min, max)`; when `None` the finite min/max of `data` is used. `log`
/// selects logarithmic binning (silx `scale == LOGARITHM`): the samples and the
/// range are taken to `log10` and binned uniformly in log space, but the
/// returned edges are mapped back to linear (`10**edge`) so they plot on a log
/// x-axis.
///
/// Returns `(counts, edges)` with `counts.len() + 1 == edges.len()`, or `None`
/// when there is no finite data / no valid range (silx returns `(None, None)`).
/// The bin count is `clamp(2, min(256, floor(sqrt(N))))` — silx `nbins` (the
/// integer-data 256-bin special case does not apply to scalar `f64` images).
///
/// The histogram extent is half-open, `[xmin, xmax)` — see [`bin_index`].
pub fn compute_histogram(
    data: &[f64],
    range: Option<(f64, f64)>,
    log: bool,
) -> Option<(Vec<u64>, Vec<f64>)> {
    if data.is_empty() {
        return None;
    }
    // In log mode silx transforms the samples (and the range) to log10 first,
    // bins uniformly in log space, then converts the edges back to linear.
    let xform = |v: f64| if log { v.log10() } else { v };

    // Histogram extent in the (log-)transformed space.
    let (mut xmin, mut xmax) = match range {
        Some((lo, hi)) => (xform(lo), xform(hi)),
        None => {
            let mut lo = f64::INFINITY;
            let mut hi = f64::NEG_INFINITY;
            for &v in data {
                let t = xform(v);
                if t.is_finite() {
                    lo = lo.min(t);
                    hi = hi.max(t);
                }
            }
            (lo, hi)
        }
    };
    if !xmin.is_finite() || !xmax.is_finite() {
        return None;
    }
    if xmax < xmin {
        std::mem::swap(&mut xmin, &mut xmax);
    }

    // silx bins `data.astype(float32)` (after the log10), not the f64 samples.
    // silx: nbins = max(2, min(256, int(sqrt(N)))).
    let nbins = ((data.len() as f64).sqrt().floor() as usize).clamp(2, 256);
    let span = xmax - xmin;
    let mut counts = vec![0u64; nbins];
    for &v in data {
        if let Some(idx) = bin_index(f64::from(xform(v) as f32), xmin, xmax, span, nbins) {
            counts[idx] += 1;
        }
    }

    // Edges in the transformed space, mapped back to linear when log.
    let inv = |e: f64| if log { 10f64.powf(e) } else { e };
    // `Histogramnd`: `g_min + i * (range / n_bins)`, the last edge `g_max`.
    let step = span / nbins as f64;
    let edges: Vec<f64> = (0..=nbins)
        .map(|i| {
            inv(if i == nbins {
                xmax
            } else {
                xmin + i as f64 * step
            })
        })
        .collect();

    Some((counts, edges))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `Histogramnd` writes the edges as `g_min + i * (range / n_bins)` and
    /// the last one as `g_max` (`histogramnd_template.c:112-119`); the
    /// `span * i / n` form rounds differently for some bins.
    #[test]
    fn compute_histogram_edges_follow_histogramnd_rounding() {
        let data = vec![0.5; 49]; // sqrt(49) = 7 bins
        let (lo, hi) = (0.1, 0.9);
        let (_, edges) = compute_histogram(&data, Some((lo, hi)), false).expect("histogram");
        assert_eq!(edges.len(), 8);
        let step = (hi - lo) / 7.0;
        for (i, &e) in edges.iter().enumerate().take(7) {
            assert_eq!(e, lo + i as f64 * step, "edge {i}");
        }
        assert_eq!(edges[7], hi);
    }

    /// `computeHistogram` bins `data.astype(float32)` (ColormapDialog.py:1286),
    /// so a sample that rounds up to the range maximum in float32 is dropped
    /// as being on the open upper edge.
    #[test]
    fn compute_histogram_bins_samples_rounded_to_float32() {
        let just_below = 1.0 - 1e-12; // 1.0 as f32
        let data = [0.25, 0.75, just_below, just_below];
        let (counts, _) = compute_histogram(&data, Some((0.0, 1.0)), false).expect("histogram");
        assert_eq!(counts.iter().sum::<u64>(), 2);
    }

    #[test]
    fn compute_histogram_bin_count_follows_silx_sqrt_rule() {
        // nbins = clamp(2, min(256, floor(sqrt(N)))).
        // N=100 -> floor(sqrt)=10 bins; edges has nbins+1 entries.
        let data: Vec<f64> = (0..100).map(|i| i as f64).collect();
        let (counts, edges) = compute_histogram(&data, None, false).expect("histogram");
        assert_eq!(counts.len(), 10);
        assert_eq!(edges.len(), 11);
        // Every sample below the upper edge is binned exactly once; 99.0 sits
        // *on* the open upper edge and is dropped.
        assert_eq!(counts.iter().sum::<u64>(), 99);
        // Extent spans the finite data min/max.
        assert_eq!(edges[0], 0.0);
        assert_eq!(*edges.last().unwrap(), 99.0);

        // Cap at 256 bins for large N (floor(sqrt(1_000_000)) = 1000 -> 256).
        let big = vec![0.5; 1_000_000];
        let (c, _) = compute_histogram(&big, Some((0.0, 1.0)), false).expect("histogram");
        assert_eq!(c.len(), 256);

        // Floor below 2 is lifted to 2 (N=1 -> floor(sqrt)=1 -> 2).
        let (c1, e1) = compute_histogram(&[3.0], Some((0.0, 6.0)), false).expect("histogram");
        assert_eq!(c1.len(), 2);
        assert_eq!(e1.len(), 3);
    }

    /// One case per boundary of `bin_index`, not one per user story.
    /// `nbins = 2` over `[0, 5]` gives bins `[0, 2.5)` and `[2.5, 5)`.
    #[test]
    fn bin_index_boundaries_match_histogramnd() {
        let bin = |t: f64| bin_index(t, 0.0, 5.0, 5.0, 2);

        assert_eq!(bin(-0.001), None, "below the lower edge");
        assert_eq!(bin(0.0), Some(0), "on the lower edge: closed");
        assert_eq!(bin(2.4999), Some(0), "just below the interior edge");
        assert_eq!(
            bin(2.5),
            Some(1),
            "on the interior edge: belongs to the upper bin"
        );
        assert_eq!(bin(4.9999), Some(1), "just below the upper edge");
        assert_eq!(bin(5.0), None, "on the upper edge: open, so dropped");
        assert_eq!(bin(5.001), None, "above the upper edge");
        assert_eq!(bin(f64::NAN), None, "non-finite");
        assert_eq!(bin(f64::INFINITY), None, "non-finite");

        // Degenerate extent: `t >= xmax` for every `t`, so nothing is admitted
        // and `span == 0` is never divided by.
        assert_eq!(bin_index(7.0, 7.0, 7.0, 0.0, 2), None);
    }

    #[test]
    fn compute_histogram_uses_supplied_range_and_drops_the_open_upper_edge() {
        // With an explicit range, out-of-range samples are dropped, and so are
        // samples sitting exactly on the (open) upper edge.
        let data = vec![-5.0, 0.0, 2.5, 5.0, 5.0, 10.0];
        let (counts, edges) = compute_histogram(&data, Some((0.0, 5.0)), false).expect("histogram");
        assert_eq!(edges[0], 0.0);
        assert_eq!(*edges.last().unwrap(), 5.0);
        // Admitted: 0.0, 2.5. Dropped: -5.0 (below), 5.0 twice (open upper
        // edge), 10.0 (above).
        assert_eq!(counts.iter().sum::<u64>(), 2);
    }

    #[test]
    fn compute_histogram_log_bins_uniformly_in_log_space() {
        // Decade-spaced data over [1, 1000]: log10 -> [0, 3] uniform bins, edges
        // mapped back to linear (10**edge).
        let data = vec![1.0, 10.0, 100.0, 1000.0];
        let (counts, edges) = compute_histogram(&data, None, true).expect("histogram");
        // floor(sqrt(4)) = 2 bins -> edges 10^0, 10^1.5, 10^3.
        assert_eq!(counts.len(), 2);
        assert!((edges[0] - 1.0).abs() < 1e-9, "{}", edges[0]);
        assert!((edges[1] - 10f64.powf(1.5)).abs() < 1e-6, "{}", edges[1]);
        assert!((edges[2] - 1000.0).abs() < 1e-6, "{}", edges[2]);
        // 1000.0 transforms to the open upper edge (log10 = 3) and is dropped.
        assert_eq!(counts.iter().sum::<u64>(), 3);
    }

    #[test]
    fn compute_histogram_empty_or_nonfinite_is_none() {
        assert!(compute_histogram(&[], None, false).is_none());
        assert!(compute_histogram(&[f64::NAN, f64::INFINITY], None, false).is_none());
    }

    #[test]
    fn compute_histogram_degenerate_range_admits_no_sample() {
        // All-equal data: the extent collapses, so every sample sits on the
        // open upper edge. `ColormapDialog.computeHistogram` has no guard for
        // this (`ColormapDialog.py:1264-1288`) and `Histogramnd` drops them
        // all, leaving an empty histogram over a zero-width extent.
        let data = vec![7.0; 5];
        let (counts, edges) = compute_histogram(&data, None, false).expect("histogram");
        assert_eq!(counts.iter().sum::<u64>(), 0);
        assert_eq!(edges[0], 7.0);
        assert_eq!(*edges.last().unwrap(), 7.0);
    }
}

#[cfg(test)]
mod edge_tests {
    use super::*;

    /// Reference values from silx `items.histogram._computeEdges` and
    /// `Histogram._revertComputeEdges`. silx names the rule after where the extra
    /// edge goes, so silx "right" is `HistogramAlign::Left` and vice versa.
    #[test]
    fn edges_and_revert_match_silx() {
        type Case = (
            &'static [f64],
            HistogramAlign,
            &'static [f64],
            &'static [f64],
        );
        let cases: [Case; 9] = [
            (
                &[0.0, 1.0, 3.0],
                HistogramAlign::Right,
                &[-1.0, 0.0, 1.0, 3.0],
                &[0.0, 1.0, 3.0],
            ),
            (
                &[0.0, 1.0, 3.0],
                HistogramAlign::Left,
                &[0.0, 1.0, 3.0, 5.0],
                &[0.0, 1.0, 3.0],
            ),
            (
                &[0.0, 1.0, 3.0],
                HistogramAlign::Center,
                &[-0.5, 0.0, 2.0, 4.0],
                &[-0.25, 1.0, 3.0],
            ),
            (&[5.0], HistogramAlign::Right, &[4.0, 5.0], &[5.0]),
            (&[5.0], HistogramAlign::Left, &[5.0, 6.0], &[5.0]),
            (&[5.0], HistogramAlign::Center, &[4.5, 5.5], &[5.0]),
            (
                &[1.0, 2.0, 4.0, 7.0],
                HistogramAlign::Right,
                &[0.0, 1.0, 2.0, 4.0, 7.0],
                &[1.0, 2.0, 4.0, 7.0],
            ),
            (
                &[1.0, 2.0, 4.0, 7.0],
                HistogramAlign::Left,
                &[1.0, 2.0, 4.0, 7.0, 10.0],
                &[1.0, 2.0, 4.0, 7.0],
            ),
            (
                &[1.0, 2.0, 4.0, 7.0],
                HistogramAlign::Center,
                &[0.5, 1.0, 2.5, 5.5, 8.5],
                &[0.75, 1.75, 4.0, 7.0],
            ),
        ];
        for (x, align, edges, reverted) in cases {
            assert_eq!(histogram_edges(x, align), edges, "{x:?} {align:?}");
            assert_eq!(
                revert_compute_edges(edges, align),
                reverted,
                "{x:?} {align:?}"
            );
        }
        assert!(histogram_edges(&[], HistogramAlign::Center).is_empty());
        assert!(revert_compute_edges(&[1.0], HistogramAlign::Center).is_empty());
    }
}
