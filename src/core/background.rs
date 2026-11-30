//! Background estimation theories.
//!
//! Ported from silx `silx.math.fit.bgtheories` and the strip/snip filters in
//! `silx.math.fit.filters` (C sources `strip.c` / `snip1d.c`). A background is a
//! low-curvature signal subtracted from the data before fitting peaks. silx
//! exposes these as a separate set of fit theories; here they are pure functions
//! plus a [`Background`] selector that mirrors silx's `THEORY` dict.
//!
//! The whole module is CPU-only and unit-tested headlessly.

/// silx `CONFIG["StripWidth"]` default (operator half-distance, in samples).
pub const DEFAULT_STRIP_WIDTH: usize = 2;
/// silx `CONFIG["StripIterations"]` default.
pub const DEFAULT_STRIP_ITERATIONS: usize = 5000;
/// silx `CONFIG["StripThresholdFactor"]` default.
pub const DEFAULT_STRIP_THRESHOLD_FACTOR: f64 = 1.0;
/// silx `CONFIG["SnipWidth"]` default.
pub const DEFAULT_SNIP_WIDTH: usize = 16;
/// silx `CONFIG["SmoothingWidth"]` default (Savitzky-Golay operator size, in
/// samples).
pub const DEFAULT_SMOOTHING_WIDTH: usize = 5;

/// The strip background filter (silx `filters.strip`, C `strip.c`).
///
/// Iterative peak stripping: at each iteration, every channel `i` (away from the
/// `width`-wide borders) whose value exceeds `factor *` the average of its
/// neighbours `width` samples away, `0.5*(y[i-width] + y[i+width])`, is replaced
/// by that average. Each iteration reads a frozen snapshot of the previous
/// iteration (Jacobi update), exactly like the C `memcpy(input, output)` at the
/// end of each pass. Channels listed in `anchors` (and the channels strictly
/// within `width` of them) are never modified. The first/last `width` channels
/// are left untouched. Returns a copy of `y` unchanged when it is shorter than
/// `2*width + 1` (the C function's `-1` early return).
pub fn strip_background(
    y: &[f64],
    width: usize,
    niterations: usize,
    factor: f64,
    anchors: &[usize],
) -> Vec<f64> {
    let len = y.len();
    let deltai = width.max(1); // C: `if (deltai <= 0) deltai = 1;`
    let mut out = y.to_vec();
    if len < 2 * deltai + 1 {
        return out;
    }
    let mut cur = y.to_vec();
    let near_anchor = |i: usize| -> bool {
        anchors.iter().any(|&a| {
            let (i, a, d) = (i as isize, a as isize, deltai as isize);
            i > a - d && i < a + d
        })
    };
    for _ in 0..niterations {
        for i in deltai..(len - deltai) {
            // Skipped/below-threshold channels keep their value: `out[i]` already
            // equals `cur[i]` (the two buffers are synced at the end of each pass).
            if near_anchor(i) {
                continue;
            }
            let t_mean = 0.5 * (cur[i - deltai] + cur[i + deltai]);
            if cur[i] > t_mean * factor {
                out[i] = t_mean;
            }
        }
        cur.copy_from_slice(&out);
    }
    out
}

/// Simple 3-sample smoothing pass (silx C `smooth1d`, smoothnd.c:53-72),
/// in place over `data`:
/// `ys_i = 0.25·(y_{i−1} + 2·y_i + y_{i+1})` with `0.75/0.25` end weights.
/// The C loop carries the pre-update left neighbour in `prev_sample`, so each
/// output reads original (not already-smoothed) neighbours. Slices shorter
/// than 3 are returned untouched (the C `size < 3` early return) — which makes
/// the edge treatment of [`savitsky_golay`] a no-op for `npoints = 5`.
fn smooth1d_inplace(data: &mut [f64]) {
    let size = data.len();
    if size < 3 {
        return;
    }
    let mut prev = data[0];
    for i in 0..size - 1 {
        let next = 0.25 * (prev + 2.0 * data[i] + data[i + 1]);
        prev = data[i];
        data[i] = next;
    }
    data[size - 1] = 0.25 * prev + 0.75 * data[size - 1];
}

/// Savitzky-Golay smoothing (silx `filters.savitsky_golay`, C `SavitskyGolay`,
/// smoothnd.c:93-149).
///
/// Quadratic/cubic Savitzky-Golay convolution of width `npoints` (promoted to
/// the next odd value when even): coefficients
/// `3·(3m² + 3m − 1 − 5i²)` for offsets `i = −m..m`, `m = npoints/2`,
/// normalised by `(2m−1)(2m+1)(2m+3)`. Before the convolution, the first `m`
/// and last `m` samples (window ending one short of the final sample, as in
/// the C pointer arithmetic) get `npoints/3 + 1` rounds of `smooth1d_inplace`.
/// A smoothed value is only written where the convolution sum is positive
/// (`dhelp > 0`), so non-positive regions keep their original samples. Returns
/// the input unchanged when `npoints` (after promotion) is below 3, above 101,
/// or longer than the data — the C error path, which still copies the input to
/// the output buffer.
pub fn savitsky_golay(y: &[f64], npoints: usize) -> Vec<f64> {
    let len = y.len();
    let mut output = y.to_vec();
    let npoints = if npoints.is_multiple_of(2) {
        npoints + 1
    } else {
        npoints
    };
    if !(3..=101).contains(&npoints) || len < npoints {
        return output;
    }
    let m = npoints / 2;
    let mi = m as i64;
    let den = ((2 * mi - 1) * (2 * mi + 1) * (2 * mi + 3)) as f64;
    let mut coeff = vec![0.0_f64; npoints];
    for i in 0..=m {
        // 3m² + 3m − 1 − 5i² goes negative near the window ends (e.g. m=2,
        // i=2), so compute in signed arithmetic.
        let ii = i as i64;
        let c = (3 * (3 * mi * mi + 3 * mi - 1 - 5 * ii * ii)) as f64;
        coeff[m + i] = c;
        coeff[m - i] = c;
    }

    // Simple smoothing at both ends (C: npoints/3 + 1 rounds of smooth1d over
    // m samples; the tail window is [len−m−1, len−2]).
    let rounds = npoints / 3 + 1;
    for _ in 0..rounds {
        smooth1d_inplace(&mut output[..m]);
    }
    for _ in 0..rounds {
        smooth1d_inplace(&mut output[len - m - 1..len - 1]);
    }

    // The actual SG convolution in the middle, reading a frozen snapshot taken
    // after the edge smoothing.
    let data = output.clone();
    for i in m..len - m {
        let mut dhelp = 0.0;
        for (j, &c) in coeff.iter().enumerate() {
            dhelp += c * data[i + j - m];
        }
        if dhelp > 0.0 {
            output[i] = dhelp / den;
        }
    }
    output
}

/// Strip-background settings of a theory estimation (silx
/// `FitTheories.strip_bg`, fittheories.py:236-251): `StripBackgroundFlag`,
/// `SmoothingFlag`/`SmoothingWidth`, `StripWidth`, `StripIterations`,
/// `StripThresholdFactor`. `Default` is silx `fittheories.DEFAULT_CONFIG`
/// (smoothing on); a `FitManager` pushes its own `SmoothingFlag = False`
/// into it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EstimationStrip {
    /// `StripBackgroundFlag`: subtract a strip background before seeding.
    pub enabled: bool,
    /// `SmoothingFlag`: Savitzky-Golay smoothing before the strip.
    pub smoothing: bool,
    /// `SmoothingWidth`.
    pub smoothing_width: usize,
    /// `StripWidth`.
    pub width: usize,
    /// `StripIterations`.
    pub iterations: usize,
    /// `StripThresholdFactor`.
    pub threshold_factor: f64,
}

impl Default for EstimationStrip {
    fn default() -> Self {
        Self {
            enabled: true,
            smoothing: true,
            smoothing_width: DEFAULT_SMOOTHING_WIDTH,
            width: DEFAULT_STRIP_WIDTH,
            iterations: DEFAULT_STRIP_ITERATIONS,
            threshold_factor: DEFAULT_STRIP_THRESHOLD_FACTOR,
        }
    }
}

/// The estimation-time strip background (`FitTheories.strip_bg`):
/// `strip(savitsky_golay(y, SmoothingWidth), w, niterations, factor)` with no
/// anchors, or zeros when `StripBackgroundFlag` is off.
pub fn estimation_strip_bg(y: &[f64], cfg: &EstimationStrip) -> Vec<f64> {
    if !cfg.enabled {
        return vec![0.0; y.len()];
    }
    let smoothed;
    let y = if cfg.smoothing {
        smoothed = savitsky_golay(y, cfg.smoothing_width);
        &smoothed[..]
    } else {
        y
    };
    strip_background(y, cfg.width, cfg.iterations, cfg.threshold_factor, &[])
}

/// The C sources' `MIN(x, y)`, `(x < y) ? x : y`: a comparison with a NaN is
/// false, so `y` wins whichever operand is the NaN.
fn c_min(x: f64, y: f64) -> f64 {
    if x < y { x } else { y }
}

/// The SNIP background filter in 1D (silx `filters.snip1d`, C `snip1d.c`).
///
/// For decreasing window `p` from `snip_width` down to `1`, every channel `i`
/// (away from the `p`-wide borders) is replaced by
/// `min(y[i], 0.5*(y[i-p] + y[i+p]))`, using a scratch buffer so the whole pass
/// reads the previous values. On finite data each step only lowers a channel;
/// the `min` is the C `MIN` (`c_min`), which decides what a NaN does. silx's
/// `snip1d` wrapper applies the filter to the raw data (no log-log-square
/// transform), so neither is applied here.
pub fn snip_background(y: &[f64], snip_width: usize) -> Vec<f64> {
    let n = y.len();
    let mut data = y.to_vec();
    if n == 0 || snip_width == 0 {
        return data;
    }
    let mut w = vec![0.0; n];
    for p in (1..=snip_width).rev() {
        if 2 * p >= n {
            continue;
        }
        for i in p..(n - p) {
            w[i] = c_min(data[i], 0.5 * (data[i - p] + data[i + p]));
        }
        data[p..(n - p)].copy_from_slice(&w[p..(n - p)]);
    }
    data
}

/// The SNIP background *theory* (silx `bgtheories.snip_bg`), as distinct
/// from the raw [`snip_background`] filter above.
///
/// silx's Snip theory does not run [`snip_background`] over the whole array: it
/// snips each inter-anchor segment independently (`bgtheories.py:229-243`).
/// `anchors` are sample indices in silx's order; with none, the implicit
/// anchors are `[0, len-1]`, so `background[0:n-1] = snip1d(y[0:n-1], w)` for
/// the body and `background[n-1:] = snip1d(y[n-1:], w)` — a length-1 identity —
/// for the tail. Because [`snip_background`]'s descending-`p` passes never touch
/// the first or last sample of *their* sub-array, index `n-2` (the last sample
/// of the body segment) stays raw just like index `n-1`. So a peak abutting the
/// right edge is absorbed into the background exactly as in silx, whereas a
/// single snip over the whole array would strip `n-2`.
///
/// Smoothing, when configured, is applied by the caller before this filter.
pub fn snip_background_theory(y: &[f64], snip_width: usize, anchors: &[usize]) -> Vec<f64> {
    let n = y.len();
    let mut bg = vec![0.0; n];
    if n == 0 {
        return bg;
    }
    let default = [0, n - 1];
    let anchors = if anchors.is_empty() {
        &default
    } else {
        anchors
    };
    let mut previous = 0;
    for &anchor in anchors {
        if anchor > previous && anchor < n {
            bg[previous..anchor]
                .copy_from_slice(&snip_background(&y[previous..anchor], snip_width));
            previous = anchor;
        }
    }
    if previous < n {
        bg[previous..].copy_from_slice(&snip_background(&y[previous..], snip_width));
    }
    bg
}

/// Least-squares polynomial fit (silx uses `numpy.polyfit`).
///
/// Returns `degree + 1` coefficients highest-power-first (the `numpy.polyfit` /
/// `numpy.poly1d` convention). As numpy does, the Vandermonde columns are
/// scaled to unit norm and solved by SVD, dropping singular values below
/// `len(x) * eps` of the largest, so ill-conditioned and underdetermined data
/// get the minimum-norm solution. `None` when the lengths differ, the data is
/// empty, or a column is zero or not finite.
pub fn polyfit(x: &[f64], y: &[f64], degree: usize) -> Option<Vec<f64>> {
    let n = x.len();
    if n != y.len() || n == 0 {
        return None;
    }
    // Vandermonde columns, highest power first: x^degree, …, x^1, x^0.
    let mut columns = vec![vec![1.0; n]; degree + 1];
    for k in (0..degree).rev() {
        columns[k] = columns[k + 1].iter().zip(x).map(|(p, x)| p * x).collect();
    }
    let mut scale = Vec::with_capacity(columns.len());
    for column in &mut columns {
        let norm = dot(column, column).sqrt();
        if !(norm.is_finite() && norm > 0.0) {
            return None;
        }
        column.iter_mut().for_each(|v| *v /= norm);
        scale.push(norm);
    }
    let coeffs = lstsq(columns, y, n as f64 * f64::EPSILON);
    Some(coeffs.iter().zip(scale).map(|(c, s)| c / s).collect())
}

fn dot(a: &[f64], b: &[f64]) -> f64 {
    a.iter().zip(b).map(|(a, b)| a * b).sum()
}

/// The minimum-norm least-squares solution of `columns · c = y`
/// (`numpy.linalg.lstsq`), by a one-sided Jacobi SVD; singular values at most
/// `rcond` times the largest count as zero.
fn lstsq(mut columns: Vec<Vec<f64>>, y: &[f64], rcond: f64) -> Vec<f64> {
    let m = columns.len();
    // The accumulated rotations: the right singular vectors, one per column.
    let mut v: Vec<Vec<f64>> = (0..m)
        .map(|i| (0..m).map(|j| f64::from(u8::from(i == j))).collect())
        .collect();
    let rotate = |set: &mut [Vec<f64>], p: usize, q: usize, c: f64, s: f64| {
        let (head, tail) = set.split_at_mut(q);
        for (a, b) in head[p].iter_mut().zip(&mut tail[0]) {
            (*a, *b) = (c * *a - s * *b, s * *a + c * *b);
        }
    };
    // Convergence is quadratic; the bound only stops a rounding cycle.
    for _sweep in 0..60 {
        let mut rotated = false;
        for p in 0..m {
            for q in p + 1..m {
                let alpha = dot(&columns[p], &columns[p]);
                let beta = dot(&columns[q], &columns[q]);
                let gamma = dot(&columns[p], &columns[q]);
                if gamma.abs() <= f64::EPSILON * (alpha * beta).sqrt() {
                    continue;
                }
                let zeta = (beta - alpha) / (2.0 * gamma);
                let t = zeta.signum() / (zeta.abs() + zeta.hypot(1.0));
                let c = 1.0 / t.hypot(1.0);
                rotate(&mut columns, p, q, c, c * t);
                rotate(&mut v, p, q, c, c * t);
                rotated = true;
            }
        }
        if !rotated {
            break;
        }
    }
    // Now column j is u_j·σ_j.
    let squares: Vec<f64> = columns.iter().map(|c| dot(c, c)).collect();
    let largest = squares.iter().copied().fold(0.0, f64::max);
    let mut solution = vec![0.0; m];
    for ((column, vj), &square) in columns.iter().zip(&v).zip(&squares) {
        if square.sqrt() > rcond * largest.sqrt() {
            let weight = dot(column, y) / square;
            for (s, v) in solution.iter_mut().zip(vj) {
                *s += weight * v;
            }
        }
    }
    solution
}

/// Evaluate a polynomial given coefficients highest-power-first (`numpy.poly1d`).
///
/// `poly_eval(&[a, b, c], x) = a*x^2 + b*x + c` via Horner's method. Empty
/// coefficients evaluate to zero everywhere.
pub fn poly_eval(coeffs: &[f64], x: &[f64]) -> Vec<f64> {
    x.iter()
        .map(|&xi| coeffs.iter().fold(0.0, |acc, &c| acc * xi + c))
        .collect()
}

/// Which background the silx `BackgroundParamWidget` has selected; it only
/// decides which inputs are enabled, both curves are always computed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum BackgroundAlgorithm {
    #[default]
    Strip,
    Snip,
}

/// The parameters of silx `BackgroundParamWidget.getParameters`, with the
/// widget's initial values as `Default`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BackgroundParams {
    pub algorithm: BackgroundAlgorithm,
    pub strip_width: usize,
    pub strip_iterations: usize,
    /// silx fixes this to 1.0.
    pub strip_threshold: f64,
    pub snip_width: usize,
    /// Savitzky-Golay pre-smoothing (`SmoothingFlag`).
    pub smoothing: bool,
    pub smoothing_width: usize,
    /// `AnchorsFlag`.
    pub anchors_enabled: bool,
    /// X coordinates of points that stay fixed (`AnchorsList`, 0 = unused).
    pub anchors: [u32; 4],
}

impl Default for BackgroundParams {
    fn default() -> Self {
        Self {
            algorithm: BackgroundAlgorithm::Strip,
            strip_width: 1,
            strip_iterations: 0,
            strip_threshold: DEFAULT_STRIP_THRESHOLD_FACTOR,
            snip_width: 0,
            smoothing: false,
            smoothing_width: 3,
            anchors_enabled: false,
            anchors: [0; 4],
        }
    }
}

/// The two curves silx `BackgroundWidget` previews.
#[derive(Clone, Debug, PartialEq)]
pub struct BackgroundCurves {
    pub strip: Vec<f64>,
    pub snip: Vec<f64>,
}

/// Strip and SNIP backgrounds of `y(x)` exactly as silx
/// `BackgroundWidget._update` computes them.
pub fn compute_backgrounds(x: &[f64], y: &[f64], p: &BackgroundParams) -> BackgroundCurves {
    let n = y.len();
    let ysmooth = if p.smoothing {
        let mut s = savitsky_golay(y, p.smoothing_width);
        if n >= 3 {
            let old = s.clone();
            for i in 1..n - 1 {
                s[i] = 0.25 * old[i - 1] + 0.5 * old[i] + 0.25 * old[i + 1];
            }
            s[0] = 0.5 * (s[0] + s[1]);
            s[n - 1] = 0.5 * (s[n - 1] + s[n - 2]);
        }
        s
    } else {
        y.to_vec()
    };

    let mut anchors: Vec<usize> = Vec::new();
    if p.anchors_enabled && !x.is_empty() {
        for &channel in &p.anchors {
            let channel = f64::from(channel);
            if channel <= x[0] {
                continue;
            }
            if let Some(i) = x.iter().position(|&v| v >= channel)
                && i > 0
            {
                anchors.push(i);
            }
        }
    }

    let mut strip = strip_background(
        &ysmooth,
        p.strip_width,
        p.strip_iterations,
        p.strip_threshold,
        &anchors,
    );
    if p.strip_iterations >= 1000 {
        strip = strip_background(&strip, 1, 50 * p.strip_width, p.strip_threshold, &anchors);
    }

    if anchors.is_empty() {
        anchors = vec![0, n.saturating_sub(1)];
    }
    anchors.sort_unstable();
    let mut snip = vec![0.0; n];
    let mut last = 0;
    for &a in &anchors {
        if a > last && a < n {
            snip[last..a].copy_from_slice(&snip_background(&ysmooth[last..a], p.snip_width));
            last = a;
        }
    }
    if last < n {
        snip[last..].copy_from_slice(&snip_background(&ysmooth[last..], p.snip_width));
    }
    BackgroundCurves { strip, snip }
}

/// A selectable background theory (silx `bgtheories.THEORY`).
///
/// The filter settings (strip width, iterations, ...) are not part of the
/// theory: as in silx they live in the [`BackgroundConfig`] the theory is
/// evaluated with (see [`BackgroundSetup`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Background {
    /// No background (silx "No Background"): zero everywhere.
    None,
    /// Constant background (silx "Constant"): `min(y)`.
    Constant,
    /// Linear background (silx "Linear"): a least-squares line fitted to the
    /// strip background of the data.
    Linear,
    /// Strip filter background (silx "Strip"): see [`strip_background`].
    Strip,
    /// SNIP filter background (silx "Snip" theory): see
    /// [`snip_background_theory`] (the anchor segment split, not the raw
    /// [`snip_background`] filter).
    Snip,
    /// Polynomial background (silx "Internal" poly theories): a least-squares
    /// polynomial of `degree`, fitted to the strip background of the data when
    /// [`BackgroundConfig::estimate_poly_on_strip`] is set.
    Polynomial {
        /// Polynomial degree (silx ships 2–5).
        degree: usize,
    },
}

/// silx `bgtheories.CONFIG`: the settings every background theory is
/// estimated and evaluated with.
#[derive(Debug, Clone, PartialEq)]
pub struct BackgroundConfig {
    /// `SmoothingFlag`: Savitzky-Golay smooth the data before Strip / Snip.
    pub smoothing: bool,
    /// `SmoothingWidth`: Savitzky-Golay operator size, in samples.
    pub smoothing_width: usize,
    /// `AnchorsFlag` + `AnchorsList`: x positions whose channels the Strip /
    /// Snip filters leave alone; `None` is `AnchorsFlag = False`.
    pub anchors: Option<Vec<f64>>,
    /// `StripWidth`.
    pub strip_width: usize,
    /// `StripIterations`.
    pub strip_iterations: usize,
    /// `StripThresholdFactor`.
    pub strip_threshold_factor: f64,
    /// `SnipWidth`.
    pub snip_width: usize,
    /// `EstimatePolyOnStrip`: fit polynomials to the strip background rather
    /// than to the raw data.
    pub estimate_poly_on_strip: bool,
}

impl Default for BackgroundConfig {
    fn default() -> Self {
        Self {
            smoothing: false,
            smoothing_width: DEFAULT_SMOOTHING_WIDTH,
            anchors: None,
            strip_width: DEFAULT_STRIP_WIDTH,
            strip_iterations: DEFAULT_STRIP_ITERATIONS,
            strip_threshold_factor: DEFAULT_STRIP_THRESHOLD_FACTOR,
            snip_width: DEFAULT_SNIP_WIDTH,
            estimate_poly_on_strip: true,
        }
    }
}

impl BackgroundConfig {
    /// silx `_convert_anchors_to_indices`: the first index with `x >= anchor`
    /// for each anchor above `x[0]`; empty when there is no usable anchor.
    fn anchor_indices(&self, x: &[f64]) -> Vec<usize> {
        let (Some(anchors), Some(&first)) = (&self.anchors, x.first()) else {
            return Vec::new();
        };
        anchors
            .iter()
            .filter(|&&a| a > first)
            .filter_map(|&a| x.iter().position(|&v| v >= a))
            .collect()
    }

    /// silx `bgtheories.strip_bg`: optionally smoothed, anchored strip filter.
    fn strip(&self, x: &[f64], y: &[f64], width: usize, niterations: usize) -> Vec<f64> {
        let y = self.smoothed(y);
        strip_background(
            &y,
            width,
            niterations,
            self.strip_threshold_factor,
            &self.anchor_indices(x),
        )
    }

    fn smoothed(&self, y: &[f64]) -> Vec<f64> {
        if self.smoothing {
            savitsky_golay(y, self.smoothing_width)
        } else {
            y.to_vec()
        }
    }
}

/// A [`Background`] theory together with the [`BackgroundConfig`] it runs with.
#[derive(Debug, Clone, Copy)]
pub struct BackgroundSetup<'a> {
    /// The theory.
    pub theory: Background,
    /// The settings it is estimated and evaluated with.
    pub config: &'a BackgroundConfig,
}

impl Background {
    /// Pair the theory with `config`.
    pub fn with(self, config: &BackgroundConfig) -> BackgroundSetup<'_> {
        BackgroundSetup {
            theory: self,
            config,
        }
    }

    /// Display name (silx theory name).
    pub fn name(self) -> &'static str {
        match self {
            Background::None => "No Background",
            Background::Constant => "Constant",
            Background::Linear => "Linear",
            Background::Strip => "Strip",
            Background::Snip => "Snip",
            Background::Polynomial { .. } => "Polynomial",
        }
    }

    /// Names of the background theory's fit parameters (silx
    /// `FitTheory.parameters`); they come first in a combined fit vector.
    pub fn param_names(self) -> Vec<String> {
        let names: Vec<&str> = match self {
            Background::None => vec![],
            Background::Constant => vec!["Constant"],
            Background::Linear => vec!["Constant", "Slope"],
            Background::Strip => vec!["StripWidth", "StripIterations"],
            Background::Snip => vec!["SnipWidth"],
            Background::Polynomial { degree } => {
                return (0..=degree)
                    .map(|i| ((b'a' + i as u8) as char).to_string())
                    .collect();
            }
        };
        names.into_iter().map(str::to_string).collect()
    }

    /// Strip and Snip parameters are filter settings, held FIXED by silx's
    /// estimators (`estimate_strip` / `estimate_snip`); the others are fitted.
    pub fn params_are_fixed(self) -> bool {
        matches!(self, Background::Strip | Background::Snip)
    }
}

impl BackgroundSetup<'_> {
    /// Compute the background curve sampled at `x` for the data `y`: the
    /// theory evaluated at its own estimate.
    ///
    /// `x` is used by the `Linear` / `Polynomial` theories (which fit a curve
    /// in `x`) and to place the anchors; Constant ignores it. Falls back to
    /// zeros when a polynomial fit is not solvable (e.g. mismatched lengths).
    pub fn compute(&self, x: &[f64], y: &[f64]) -> Vec<f64> {
        self.eval_params(x, y, &self.estimate_params(x, y))
    }

    /// silx background `estimate`: the initial parameter vector for the data.
    ///
    /// `Constant` is `min(y)`; `Linear` is the least-squares line through the
    /// strip background, `[Constant, Slope]` (`estimate_linear`); a polynomial
    /// is `polyfit` of the strip background (or of `y` when
    /// `estimate_poly_on_strip` is off), highest power first; Strip and Snip
    /// return their configured filter settings.
    pub fn estimate_params(&self, x: &[f64], y: &[f64]) -> Vec<f64> {
        let cfg = self.config;
        match self.theory {
            Background::None => vec![],
            // Python `min`: only a smaller value replaces the one held.
            Background::Constant => {
                let min = y.iter().copied().reduce(|m, v| if v < m { v } else { m });
                vec![min.unwrap_or(f64::INFINITY)]
            }
            Background::Linear => {
                let bg = cfg.strip(x, y, cfg.strip_width, cfg.strip_iterations);
                let n = bg.len() as f64;
                let sy: f64 = bg.iter().sum();
                let sx: f64 = x.iter().sum();
                let sxx: f64 = x.iter().map(|v| v * v).sum();
                let sxy: f64 = x.iter().zip(&bg).map(|(a, b)| a * b).sum();
                let deno = n * sxx - sx * sx;
                if deno != 0.0 {
                    vec![(sxx * sy - sx * sxy) / deno, (n * sxy - sx * sy) / deno]
                } else {
                    vec![0.0, 0.0]
                }
            }
            Background::Strip => vec![cfg.strip_width as f64, cfg.strip_iterations as f64],
            Background::Snip => vec![cfg.snip_width as f64],
            Background::Polynomial { degree } => {
                let target = if cfg.estimate_poly_on_strip {
                    cfg.strip(x, y, cfg.strip_width, cfg.strip_iterations)
                } else {
                    y.to_vec()
                };
                polyfit(x, &target, degree).unwrap_or_else(|| vec![0.0; degree + 1])
            }
        }
    }

    /// silx background `function(x, y0, *params)`: the curve at `x` for the
    /// given parameters. Strip and Snip depend only on the data `y` (their
    /// parameters are the fixed filter settings).
    pub fn eval_params(&self, x: &[f64], y: &[f64], params: &[f64]) -> Vec<f64> {
        let cfg = self.config;
        match self.theory {
            Background::None => vec![0.0; x.len()],
            Background::Constant => vec![params[0]; x.len()],
            Background::Linear => x.iter().map(|&xi| params[0] + params[1] * xi).collect(),
            Background::Strip => cfg.strip(x, y, params[0] as usize, params[1] as usize),
            Background::Snip => {
                snip_background_theory(&cfg.smoothed(y), params[0] as usize, &cfg.anchor_indices(x))
            }
            Background::Polynomial { .. } => poly_eval(params, x),
        }
    }

    /// Subtract the background from `y`, returning `y - background(x, y)`.
    pub fn subtract(&self, x: &[f64], y: &[f64]) -> Vec<f64> {
        let bg = self.compute(x, y);
        y.iter().zip(bg).map(|(&yi, bi)| yi - bi).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn linspace(a: f64, b: f64, n: usize) -> Vec<f64> {
        (0..n)
            .map(|i| a + (b - a) * (i as f64) / ((n - 1) as f64))
            .collect()
    }

    /// The R2-29 Savitzky-Golay fixture: `sin(0.3·i)·10 + 0.05·i² − 3·[i==7]`
    /// over 16 samples, and its goldens from silx's own C `SavitskyGolay`
    /// (smoothnd.c compiled directly and driven over this array).
    fn sg_fixture() -> Vec<f64> {
        (0..16)
            .map(|i| {
                (0.3 * i as f64).sin() * 10.0 + 0.05 * (i * i) as f64
                    - if i == 7 { 3.0 } else { 0.0 }
            })
            .collect()
    }

    #[test]
    fn savitsky_golay_matches_the_silx_c_filter_npoints_5() {
        // npoints=5 (the strip_bg default): m=2, so the edge treatment is a
        // no-op (smooth1d returns for size < 3) and the first/last 2 samples
        // pass through.
        let golden = [
            0.0,
            3.0052020666133954,
            5.842562910079942,
            8.277911598919477,
            10.114016258114743,
            11.47527044159569,
            10.50324433268838,
            9.619046962762674,
            8.921440604327952,
            8.578018631368701,
            6.410234902381666,
            4.473621946741542,
            2.7778221477491485,
            1.577042325941772,
            1.0842422758641188,
            1.47469882334903,
        ];
        let y = sg_fixture();
        let out = savitsky_golay(&y, 5);
        for (i, (&o, &g)) in out.iter().zip(golden.iter()).enumerate() {
            assert!((o - g).abs() < 1e-12, "sample {i}: {o} vs {g}");
        }
        // Even npoints promotes to the next odd (C `npoints += 1`).
        assert_eq!(savitsky_golay(&y, 4), out);
    }

    #[test]
    fn savitsky_golay_matches_the_silx_c_filter_npoints_7() {
        // npoints=7: m=3, so the edge smoothing is ACTIVE (3 rounds of
        // smooth1d over 3-sample windows at each end) — this golden pins the
        // edge-treatment path, including the tail window stopping one short
        // of the final sample.
        let golden = [
            1.7168850198513144,
            2.9513963262258147,
            4.18334545448662,
            7.6106484513528425,
            10.142406433141652,
            10.921332659109693,
            10.648691788332117,
            10.053160403608413,
            9.074848608117552,
            7.938604770945253,
            6.583306858301657,
            4.30283019002851,
            2.707708907459852,
            1.8067381200117714,
            1.4557179806722114,
            1.47469882334903,
        ];
        let y = sg_fixture();
        let out = savitsky_golay(&y, 7);
        for (i, (&o, &g)) in out.iter().zip(golden.iter()).enumerate() {
            assert!((o - g).abs() < 1e-12, "sample {i}: {o} vs {g}");
        }
    }

    #[test]
    fn savitsky_golay_positive_sum_guard_keeps_negative_data() {
        // The C filter only writes a smoothed value where the convolution sum
        // is positive — an all-negative curve passes through unchanged
        // (verified against the compiled C filter).
        let y = vec![-1.0, -2.0, -3.0, -2.5, -1.5, -2.0, -3.0, -2.0, -1.0, -2.0];
        assert_eq!(savitsky_golay(&y, 5), y);
    }

    #[test]
    fn savitsky_golay_short_or_invalid_width_returns_the_input() {
        // len < npoints and npoints < 3 are the C error paths: the output is
        // the unsmoothed copy.
        let y = vec![1.0, 2.0, 3.0];
        assert_eq!(savitsky_golay(&y, 5), y);
        let y2 = sg_fixture();
        assert_eq!(savitsky_golay(&y2, 1), y2);
        assert_eq!(savitsky_golay(&y2, 103), y2);
    }

    #[test]
    fn estimation_strip_bg_recovers_a_flat_baseline_under_a_peak() {
        // A gaussian on a constant baseline: the default strip background
        // (savitsky_golay(5) then strip(w=2, n=5000, factor=1)) erodes the
        // peak down to the baseline, so y − bg isolates the peak.
        let x = linspace(0.0, 40.0, 81);
        let y: Vec<f64> = x
            .iter()
            .map(|&xi| 100.0 + 10.0 * (-((xi - 20.0) / 2.0).powi(2)).exp())
            .collect();
        let bg = estimation_strip_bg(&y, &EstimationStrip::default());
        // At the peak centre the background is the baseline, not the peak.
        assert!((bg[40] - 100.0).abs() < 1.0, "bg at peak {}", bg[40]);
        // Away from the peak the background tracks the data.
        assert!((bg[5] - y[5]).abs() < 0.5);
    }

    #[test]
    fn strip_removes_a_spike_and_keeps_flat_regions() {
        let mut y = vec![1.0; 41];
        y[20] = 11.0;
        let bg = strip_background(&y, 1, 100, 1.0, &[]);
        // Spike clipped to the neighbour average (1.0); flat regions unchanged.
        assert!(
            (bg[20] - 1.0).abs() < 1e-9,
            "spike not stripped: {}",
            bg[20]
        );
        assert!((bg[5] - 1.0).abs() < 1e-12);
    }

    #[test]
    fn strip_leaves_the_borders_untouched() {
        let mut y = vec![1.0; 21];
        y[0] = 7.0;
        y[20] = 9.0;
        let bg = strip_background(&y, 2, 50, 1.0, &[]);
        // The first/last `width` channels are never modified.
        assert_eq!(bg[0], 7.0);
        assert_eq!(bg[20], 9.0);
    }

    #[test]
    fn strip_anchor_preserves_the_anchored_channel() {
        let mut y = vec![1.0; 41];
        y[20] = 11.0;
        // Anchoring index 20 keeps it (it is within `width` of the anchor).
        let bg = strip_background(&y, 1, 100, 1.0, &[20]);
        assert!((bg[20] - 11.0).abs() < 1e-12, "anchor not preserved");
    }

    #[test]
    fn strip_too_short_returns_input_copy() {
        let y = vec![3.0, 9.0, 3.0];
        // len 3 < 2*width+1 = 5 → unchanged.
        assert_eq!(strip_background(&y, 2, 10, 1.0, &[]), y);
    }

    #[test]
    fn strip_preserves_a_linear_ramp() {
        // A pure ramp has y[i] == mean(y[i-w], y[i+w]); never strictly greater,
        // so the strip leaves it untouched.
        let y: Vec<f64> = (0..30).map(|i| 2.0 + 0.5 * i as f64).collect();
        let bg = strip_background(&y, 2, 100, 1.0, &[]);
        for (a, b) in bg.iter().zip(&y) {
            assert!((a - b).abs() < 1e-9);
        }
    }

    #[test]
    fn snip_clips_a_spike_and_never_exceeds_input() {
        let mut y = vec![1.0; 41];
        y[20] = 11.0;
        let bg = snip_background(&y, 8);
        assert!(bg.iter().zip(&y).all(|(&b, &yi)| b <= yi + 1e-9));
        assert!((bg[20] - 1.0).abs() < 1e-9, "spike not snipped: {}", bg[20]);
    }

    #[test]
    fn snip_theory_leaves_last_two_samples_raw_like_silx_anchors() {
        // R2-43: silx `bgtheories.estimate_snip` with default anchors [0, n-1]
        // snips y[0:n-1] and leaves y[n-1:] identity; because snip1d never touches
        // the last sample of its sub-array, index n-2 (last of the body segment)
        // and n-1 (the identity tail) both stay raw. A right-edge peak at n-2 is
        // therefore absorbed into the background, whereas a whole-array snip strips
        // it.
        let y = vec![1.0, 1.0, 1.0, 1.0, 100.0, 1.0]; // n=6, peak at index 4 = n-2
        let n = y.len();
        let theory = snip_background_theory(&y, 2, &[]);
        assert_eq!(theory[n - 2], 100.0, "n-2 peak must stay raw in background");
        assert_eq!(theory[n - 1], 1.0, "n-1 identity tail must stay raw");
        // The interior is still snipped down.
        assert!(theory[2] <= 1.0 + 1e-9);
        // A single snip over the whole array strips the n-2 peak — the divergence.
        let full = snip_background(&y, 2);
        assert_eq!(full[n - 2], 1.0, "whole-array snip strips the n-2 peak");
    }

    /// silx `filters.snip1d`: `[5, 9, nan, 5, 7, 5]` at width 1 gives
    /// `[5, nan, 7, nan, 5, 5]`, `[5, 9, nan, 5, 7, 5, 6, 8]` at width 2
    /// `[5, 5.5, 6, nan, 5, nan, 6, 8]`.
    #[test]
    fn snip_takes_the_c_min_of_a_nan() {
        let same = |got: Vec<f64>, want: &[f64]| {
            let eq = |(g, w): (&f64, &f64)| g.to_bits() == w.to_bits() || g.is_nan() && w.is_nan();
            assert!(
                got.len() == want.len() && got.iter().zip(want).all(eq),
                "{got:?} != {want:?}"
            );
        };
        let n = f64::NAN;
        same(
            snip_background(&[5.0, 9.0, n, 5.0, 7.0, 5.0], 1),
            &[5.0, n, 7.0, n, 5.0, 5.0],
        );
        same(
            snip_background(&[5.0, 9.0, n, 5.0, 7.0, 5.0, 6.0, 8.0], 2),
            &[5.0, 5.5, 6.0, n, 5.0, n, 6.0, 8.0],
        );
    }

    #[test]
    fn snip_theory_short_arrays_are_identity() {
        // ≤1-sample arrays are entirely the identity tail.
        assert_eq!(snip_background_theory(&[], 4, &[]), Vec::<f64>::new());
        assert_eq!(snip_background_theory(&[7.0], 4, &[]), vec![7.0]);
    }

    #[test]
    fn polyfit_recovers_known_quadratic() {
        let x = linspace(-3.0, 3.0, 13);
        let y: Vec<f64> = x.iter().map(|&xi| 2.0 + 3.0 * xi + xi * xi).collect();
        let c = polyfit(&x, &y, 2).unwrap();
        assert!((c[0] - 1.0).abs() < 1e-6, "x^2 coeff {}", c[0]);
        assert!((c[1] - 3.0).abs() < 1e-6, "x^1 coeff {}", c[1]);
        assert!((c[2] - 2.0).abs() < 1e-6, "x^0 coeff {}", c[2]);
        for (a, b) in poly_eval(&c, &x).iter().zip(&y) {
            assert!((a - b).abs() < 1e-6);
        }
    }

    #[test]
    fn polyfit_takes_the_minimum_norm_solution_for_too_few_points() {
        // numpy.polyfit([1, 2], [1, 2], 2)
        let c = polyfit(&[1.0, 2.0], &[1.0, 2.0], 2).unwrap();
        for (a, b) in c.iter().zip([
            0.214_285_714_285_714_36,
            0.357_142_857_142_857_2,
            0.428_571_428_571_428_6,
        ]) {
            assert!((a - b).abs() < 1e-12, "{c:?}");
        }
        assert!(polyfit(&[1.0, 2.0], &[1.0], 1).is_none());
        assert!(polyfit(&[], &[], 1).is_none());
    }

    #[test]
    fn polyfit_stays_conditioned_on_large_abscissae() {
        // A quintic over x = 8000..8100, where numpy.polyfit drops the
        // smallest singular values and leaves a residual of 0.0172.
        let x = linspace(8000.0, 8100.0, 200);
        let y: Vec<f64> = x
            .iter()
            .map(|&v| {
                let t = (v - 8050.0) / 100.0;
                3.0 + t + t * t - 2.0 * t.powi(3) + t.powi(4) + t.powi(5)
            })
            .collect();
        for (degree, numpy) in [(3, 0.070_836_272), (5, 0.017_229_463)] {
            let c = polyfit(&x, &y, degree).unwrap();
            let residual: f64 = poly_eval(&c, &x)
                .iter()
                .zip(&y)
                .map(|(a, b)| (a - b).powi(2))
                .sum::<f64>()
                .sqrt();
            assert!((residual - numpy).abs() < 1e-5, "{degree}: {residual}");
        }
    }

    #[test]
    fn poly_eval_uses_horner_highest_first() {
        // a*x^2 + b*x + c with [1, 3, 2] at x=2 = 4 + 6 + 2 = 12.
        assert_eq!(poly_eval(&[1.0, 3.0, 2.0], &[2.0]), vec![12.0]);
        // Empty coefficients → zero.
        assert_eq!(poly_eval(&[], &[5.0, -1.0]), vec![0.0, 0.0]);
    }

    #[test]
    fn background_none_and_constant() {
        let cfg = BackgroundConfig::default();
        let x = vec![0.0, 1.0, 2.0, 3.0];
        let y = vec![4.0, 2.0, 9.0, 3.0];
        assert_eq!(Background::None.with(&cfg).compute(&x, &y), vec![0.0; 4]);
        assert_eq!(
            Background::Constant.with(&cfg).compute(&x, &y),
            vec![2.0; 4]
        );
    }

    /// Python's `min` keeps a leading NaN and passes over a later one.
    #[test]
    fn the_constant_background_takes_nan_as_python_min_does() {
        let cfg = BackgroundConfig::default();
        let min = |y: &[f64]| Background::Constant.with(&cfg).estimate_params(&[], y)[0];
        assert!(min(&[f64::NAN, 1.0]).is_nan());
        assert_eq!(min(&[3.0, f64::NAN, 1.0]), 1.0);
    }

    #[test]
    fn background_linear_recovers_trend_under_a_peak() {
        let cfg = BackgroundConfig::default();
        let x = linspace(0.0, 40.0, 41);
        let mut y: Vec<f64> = x.iter().map(|&xi| 1.0 + 0.1 * xi).collect();
        y[20] += 10.0; // a peak on top of the linear background
        let bg = Background::Linear.with(&cfg).compute(&x, &y);
        assert!(
            (bg[10] - (1.0 + 0.1 * 10.0)).abs() < 0.2,
            "bg[10] {}",
            bg[10]
        );
        assert!(
            (bg[30] - (1.0 + 0.1 * 30.0)).abs() < 0.2,
            "bg[30] {}",
            bg[30]
        );
        // Subtraction leaves the peak in the residual.
        let resid = Background::Linear.with(&cfg).subtract(&x, &y);
        assert!(resid[20] > 5.0, "peak not retained: {}", resid[20]);
    }

    #[test]
    fn background_config_defaults_are_silx_bgtheories_config() {
        let c = BackgroundConfig::default();
        assert!(!c.smoothing && c.anchors.is_none() && c.estimate_poly_on_strip);
        assert_eq!(
            (
                c.smoothing_width,
                c.strip_width,
                c.strip_iterations,
                c.snip_width
            ),
            (5, 2, 5000, 16)
        );
        assert_eq!(c.strip_threshold_factor, 1.0);
        assert_eq!(Background::Strip.name(), "Strip");
        assert_eq!(Background::Snip.name(), "Snip");
    }

    /// silx `bgtheories.THEORY[...]` estimate + function on the 201-point curve
    /// (`3 + 0.4x + gaussian + noise`), sampled at indices 0, 3, 10, 25, 40, 60, -1.
    #[test]
    fn background_config_matches_silx_bgtheories() {
        let n = 201;
        let x: Vec<f64> = (0..n).map(|i| 10.0 * i as f64 / (n - 1) as f64).collect();
        let y: Vec<f64> = x
            .iter()
            .enumerate()
            .map(|(i, &xv)| {
                let noise = (((i * 7919) % 101) as f64 - 50.0) / 200.0;
                let z = (xv - 5.0) / (0.8 / 2.35482);
                3.0 + 0.4 * xv + 20.0 * (-0.5 * z * z).exp() + noise
            })
            .collect();
        let at = [0usize, 3, 10, 25, 40, 60, n - 1];
        let check = |label: &str,
                     theory: Background,
                     cfg: &BackgroundConfig,
                     params: &[f64],
                     curve: [f64; 7]| {
            let setup = theory.with(cfg);
            let p = setup.estimate_params(&x, &y);
            assert_eq!(p.len(), params.len(), "{label} params");
            for (g, w) in p.iter().zip(params) {
                assert!(
                    (g - w).abs() <= 1e-6 * w.abs().max(1.0),
                    "{label} param {g} vs {w}"
                );
            }
            let c = setup.compute(&x, &y);
            for (k, &i) in at.iter().enumerate() {
                assert!(
                    (c[i] - curve[k]).abs() <= 1e-6 * curve[k].abs().max(1.0),
                    "{label}[{i}] {} vs {}",
                    c[i],
                    curve[k]
                );
            }
        };
        let base = BackgroundConfig::default();
        check(
            "strip smoothing + anchors",
            Background::Strip,
            &BackgroundConfig {
                smoothing: true,
                smoothing_width: 7,
                strip_width: 3,
                strip_iterations: 300,
                strip_threshold_factor: 1.1,
                anchors: Some(vec![x[20], x[45], x[0]]),
                ..base.clone()
            },
            &[3.0, 300.0],
            [
                2.880078125,
                3.014732142857142,
                3.148333333333333,
                3.4933333333333336,
                3.8142857142857145,
                4.27428616350001,
                6.845,
            ],
        );
        check(
            "snip smoothing + anchors",
            Background::Snip,
            &BackgroundConfig {
                smoothing: true,
                snip_width: 6,
                anchors: Some(vec![x[20], x[45]]),
                ..base.clone()
            },
            &[6.0],
            [
                2.75,
                2.8875357142857143,
                3.103544642857143,
                3.429607142857143,
                3.6988571428571433,
                4.121168698488532,
                6.845,
            ],
        );
        check(
            "linear on a smoothed, anchored, re-thresholded strip",
            Background::Linear,
            &BackgroundConfig {
                smoothing: true,
                strip_width: 3,
                strip_iterations: 200,
                strip_threshold_factor: 0.9,
                anchors: Some(vec![x[30]]),
                ..base.clone()
            },
            &[4.054893034988399, 0.4612367965078911],
            [
                4.054893034988399,
                4.124078554464583,
                4.285511433242344,
                4.6314390306232625,
                4.977366628004181,
                5.438603424512072,
                8.66726100006731,
            ],
        );
        check(
            "polynomial on raw data",
            Background::Polynomial { degree: 2 },
            &BackgroundConfig {
                estimate_poly_on_strip: false,
                ..base.clone()
            },
            &[-0.24849221310415384, 2.8862952653698963, 0.5667302656835261],
            [
                0.5667302656835261,
                0.9940834806941672,
                1.9477548450924358,
                3.786330264420656,
                5.345351944006704,
                6.9891861438558305,
                4.580461608967104,
            ],
        );
        check(
            "polynomial on a smoothed strip",
            Background::Polynomial { degree: 3 },
            &BackgroundConfig {
                smoothing: true,
                strip_width: 3,
                strip_iterations: 100,
                ..base
            },
            &[
                0.000346464862223656,
                -0.02697007332130816,
                0.6435249733797391,
                2.64465724989914,
            ],
            [
                2.64465724989914,
                2.7405803385752816,
                2.9597205263664605,
                3.4075994162433005,
                3.8265986222711748,
                4.341856061426623,
                6.729364513789371,
            ],
        );
    }

    #[test]
    fn background_strip_subtract_isolates_a_peak() {
        let mut y = vec![5.0; 51];
        y[25] = 25.0;
        let resid = Background::Strip
            .with(&BackgroundConfig::default())
            .subtract(&[], &y);
        // The flat background is removed; the peak survives.
        assert!(resid[25] > 15.0, "peak residual {}", resid[25]);
        assert!(resid[5].abs() < 1e-6, "flat residual {}", resid[5]);
    }

    fn demo_curve() -> (Vec<f64>, Vec<f64>) {
        let x: Vec<f64> = (0..60).map(f64::from).collect();
        let y = x
            .iter()
            .map(|&v| 50.0 * (-(v - 30.0).powi(2) / 20.0).exp() + 10.0 + 0.3 * v + 2.0 * v.sin())
            .collect();
        (x, y)
    }

    fn assert_samples(label: &str, got: &[f64], want: [f64; 8]) {
        for (k, &i) in [0usize, 5, 10, 20, 30, 40, 50, 59].iter().enumerate() {
            assert!(
                (got[i] - want[k]).abs() < 1e-5,
                "{label}[{i}] {} vs {}",
                got[i],
                want[k]
            );
        }
    }

    // Expected values: silx BackgroundWidget._update on the same curve.
    #[test]
    fn compute_backgrounds_strip_matches_silx_widget() {
        let (x, y) = demo_curve();
        let p = BackgroundParams {
            strip_width: 2,
            strip_iterations: 500,
            ..Default::default()
        };
        let b = compute_backgrounds(&x, &y, &p);
        assert_samples(
            "strip",
            &b.strip,
            [
                10.0, 9.582151, 11.442561, 14.369063, 17.294622, 20.21938, 23.586846, 28.973476,
            ],
        );
        assert_samples(
            "snip",
            &b.snip,
            [
                10.0, 9.582151, 11.911958, 18.162788, 67.023937, 23.827124, 24.47525, 28.973476,
            ],
        );
    }

    #[test]
    fn compute_backgrounds_smoothing_and_final_strip_pass_match_silx() {
        let (x, y) = demo_curve();
        let p = BackgroundParams {
            strip_width: 2,
            strip_iterations: 1500,
            smoothing: true,
            smoothing_width: 5,
            ..Default::default()
        };
        let b = compute_backgrounds(&x, &y, &p);
        assert_samples(
            "strip",
            &b.strip,
            [
                10.781589, 10.129983, 11.58109, 14.57138, 17.571457, 20.571533, 23.571609, 28.9435,
            ],
        );
        assert_samples(
            "snip",
            &b.snip,
            [
                10.781589, 10.129983, 12.222756, 17.708606, 66.264267, 23.468824, 24.625144,
                28.9435,
            ],
        );
    }

    #[test]
    fn compute_backgrounds_anchors_split_snip_and_pin_strip() {
        let (x, y) = demo_curve();
        let p = BackgroundParams {
            algorithm: BackgroundAlgorithm::Snip,
            snip_width: 8,
            strip_width: 2,
            strip_iterations: 500,
            anchors_enabled: true,
            anchors: [10, 40, 0, 0],
            ..Default::default()
        };
        let b = compute_backgrounds(&x, &y, &p);
        assert_samples(
            "strip",
            &b.strip,
            [
                10.0, 9.582151, 11.911958, 14.834607, 19.330865, 23.827124, 23.586846, 28.973476,
            ],
        );
        assert_samples(
            "snip",
            &b.snip,
            [
                10.0, 9.582151, 11.911958, 15.122428, 21.240263, 23.827124, 23.254994, 28.973476,
            ],
        );
    }

    #[test]
    fn background_params_default_is_the_widget_initial_state() {
        let p = BackgroundParams::default();
        assert_eq!(p.algorithm, BackgroundAlgorithm::Strip);
        assert_eq!((p.strip_width, p.strip_iterations, p.snip_width), (1, 0, 0));
        assert_eq!((p.smoothing, p.smoothing_width), (false, 3));
        assert!(!p.anchors_enabled);
        assert_eq!(p.anchors, [0; 4]);
        assert_eq!(p.strip_threshold, 1.0);
    }
}
