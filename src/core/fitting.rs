//! Basic curve fitting utilities.
//!
//! Provides traits and simple implementations for curve fitting (Linear, Gaussian estimation).
//!
//! Additionally provides an iterative Levenberg-Marquardt least-squares solver
//! ([`leastsq`]) ported from silx `silx/math/fit/leastsq.py`, together with the
//! peak models (Gaussian/Lorentzian/PseudoVoigt) from
//! `silx/math/fit/functions/src/funs.c` and their initial-parameter estimators
//! mirroring `silx/math/fit/fittheories.py`.

/// Result of a curve fit.
#[derive(Debug, Clone)]
pub struct FitResult {
    /// The fitted y values for the input x values.
    pub y_fit: Vec<f64>,
    /// The parameters of the fit function.
    pub parameters: Vec<f64>,
    /// Names of the parameters.
    pub param_names: Vec<String>,
}

/// A function that can be fitted to data.
pub trait FitFunction {
    /// Name of the function.
    fn name(&self) -> &str;

    /// Fit the function to the given data.
    fn fit(&self, x: &[f64], y: &[f64]) -> Option<FitResult> {
        self.fit_weighted(x, y, None)
    }

    /// Fit with per-sample uncertainties `sigma` (silx `leastsq(sigma=)`: the
    /// weights are `1/sigma²`, a zero sigma weighs as 1); `None` weighs every
    /// sample as 1. `sigma` must have one entry per sample.
    fn fit_weighted(&self, x: &[f64], y: &[f64], sigma: Option<&[f64]>) -> Option<FitResult>;
}

/// The least-squares weights `1/sigma²` of silx `leastsq` (`sigma == 0` → 1),
/// or `None` when `sigma` does not have `n` entries.
fn leastsq_weights(sigma: Option<&[f64]>, n: usize) -> Option<Vec<f64>> {
    match sigma {
        None => Some(vec![1.0; n]),
        Some(s) if s.len() == n => Some(
            s.iter()
                .map(|&v| {
                    let w = 1.0 / (v + f64::from(u8::from(v == 0.0)));
                    w * w
                })
                .collect(),
        ),
        Some(_) => None,
    }
}

/// Simple linear fit: y = m*x + c
pub struct LinearFit;

impl FitFunction for LinearFit {
    fn name(&self) -> &str {
        "Linear"
    }

    fn fit_weighted(&self, x: &[f64], y: &[f64], sigma: Option<&[f64]>) -> Option<FitResult> {
        if x.len() != y.len() || x.len() < 2 {
            return None;
        }
        // Weighted normal equations: the minimum silx's `leastsq` reaches for
        // a linear model, in closed form.
        let w = leastsq_weights(sigma, x.len())?;
        let n: f64 = w.iter().sum();
        let sum_x: f64 = x.iter().zip(&w).map(|(&xi, &wi)| wi * xi).sum();
        let sum_y: f64 = y.iter().zip(&w).map(|(&yi, &wi)| wi * yi).sum();
        let sum_xy: f64 = (0..x.len()).map(|i| w[i] * x[i] * y[i]).sum();
        let sum_xx: f64 = x.iter().zip(&w).map(|(&xi, &wi)| wi * xi * xi).sum();

        let denominator = n * sum_xx - sum_x * sum_x;
        if denominator.abs() < 1e-12 {
            return None;
        }

        let m = (n * sum_xy - sum_x * sum_y) / denominator;
        let c = (sum_y - m * sum_x) / n;

        let y_fit = x.iter().map(|&xi| m * xi + c).collect();

        Some(FitResult {
            y_fit,
            parameters: vec![m, c],
            param_names: vec!["Slope (m)".to_string(), "Intercept (c)".to_string()],
        })
    }
}

/// Gaussian estimation: y = A * exp(-(x - mu)^2 / (2 * sigma^2)) + bg
/// Note: This is a direct analytical estimation based on moments/peak, not an iterative L-M fit.
pub struct GaussianEstimateFit;

impl FitFunction for GaussianEstimateFit {
    fn name(&self) -> &str {
        "Gaussian (Estimate)"
    }

    fn fit_weighted(&self, x: &[f64], y: &[f64], sigma: Option<&[f64]>) -> Option<FitResult> {
        if x.len() != y.len() || x.len() < 3 {
            return None;
        }
        if sigma.is_some_and(|s| s.len() != x.len()) {
            return None;
        }

        let bg = y.iter().copied().fold(f64::INFINITY, f64::min);
        let mut max_y = f64::NEG_INFINITY;
        let mut max_idx = 0;
        for (i, &yi) in y.iter().enumerate() {
            if yi > max_y {
                max_y = yi;
                max_idx = i;
            }
        }

        let a = max_y - bg;
        let mu = x[max_idx];

        // Estimate FWHM by finding first points below half max
        let half_max = bg + a / 2.0;
        let mut left_idx = max_idx;
        while left_idx > 0 && y[left_idx] > half_max {
            left_idx -= 1;
        }
        let mut right_idx = max_idx;
        while right_idx < y.len() - 1 && y[right_idx] > half_max {
            right_idx += 1;
        }

        let fwhm = x[right_idx] - x[left_idx];
        let sigma_est = if fwhm > 0.0 {
            fwhm / 2.355
        } else {
            (x.last().unwrap() - x.first().unwrap()) / 4.0
        };

        let model = |xs: &[f64], p: &[f64]| -> Vec<f64> {
            xs.iter()
                .map(|&xi| {
                    let z = (xi - p[1]) / p[2];
                    p[0] * (-0.5 * z * z).exp() + p[3]
                })
                .collect()
        };
        let mut params = vec![a, mu, sigma_est, bg];
        if sigma.is_some() {
            // Weighted: the moment estimate seeds the weighted `leastsq`
            // refinement silx's Gaussian fit performs (FitManager.runfit).
            params = leastsq(
                model,
                x,
                y,
                &params,
                SolverOptions {
                    max_iter: DEFAULT_MAX_ITER,
                    deltachi: DEFAULT_DELTACHI,
                    sigma,
                    left_derivative: true,
                },
            )
            .ok()?
            .parameters;
        }
        let y_fit = model(x, &params);

        Some(FitResult {
            y_fit,
            parameters: params,
            param_names: vec![
                "Amplitude (A)".to_string(),
                "Center (mu)".to_string(),
                "Sigma".to_string(),
                "Background".to_string(),
            ],
        })
    }
}

// ---------------------------------------------------------------------------
// Iterative Levenberg-Marquardt least-squares core.
//
// Ported from silx `silx/math/fit/leastsq.py` (leastsq / chisq_alpha_beta),
// itself a refactor of PyMca Gefit. We port the *unconstrained* path: silx's
// CFREE branch where `n_free == nparameters`, `noigno == range(n)`, and
// `derivfactor == 1`. Constraints (positivity/quoted/factor/...) are DEFERRED.
// ---------------------------------------------------------------------------

/// `LOG2`, matching the C constant in `funs.c`
/// (`#define LOG2 0.69314718055994529`, i.e. `ln(2)`). Used to convert FWHM to
/// sigma: `sigma = fwhm / (2 * sqrt(2 * LOG2))`.
pub const LOG2: f64 = std::f64::consts::LN_2;

/// `2 * sqrt(2 * LOG2)`: the FWHM/sigma conversion factor for a Gaussian.
/// silx computes `inv_two_sqrt_two_log2 = 1 / (2*sqrt(2*LOG2))` and uses
/// `sigma = fwhm * inv_two_sqrt_two_log2`.
pub fn fwhm_to_sigma_factor() -> f64 {
    2.0 * (2.0 * LOG2).sqrt()
}

/// Outputs of a successful [`leastsq`] run.
///
/// Mirrors the silx `leastsq` return tuple (`fittedpar`, `cov`, `ddict`) with
/// the unconstrained-only subset of `ddict` we need: `chisq`, `reduced_chisq`,
/// `niter`, `nfev`.
#[derive(Debug, Clone)]
pub struct LeastSqResult {
    /// Optimal parameter values minimising the weighted sum of squared
    /// residuals (silx `fittedpar`).
    pub parameters: Vec<f64>,
    /// Estimated covariance matrix of the parameters, row-major
    /// `n_param x n_param` (silx `cov0 = inv(alpha0)`). Standard errors are the
    /// square roots of the diagonal: `perr[i] = sqrt(cov[i][i])`.
    pub covariance: Vec<Vec<f64>>,
    /// Per-parameter uncertainties propagated through the applied constraints
    /// (silx `ddict["uncertainties"]` via `_get_sigma_parameters`). For an
    /// unconstrained fit this equals [`LeastSqResult::std_errors`]; with
    /// constraints it additionally carries the QUOTED `B·cos` factor and ties
    /// FACTOR/DELTA/SUM uncertainties to their reference parameter.
    pub uncertainties: Vec<f64>,
    /// The chi-square `sum( weight * (model - y)^2 )` at the optimum
    /// (silx `chisq0`).
    pub chisq: f64,
    /// `chisq / (M - n_free)` over `M` data points and `n_free` fitted
    /// parameters (silx `reduced_chisq`): infinite or NaN when `M == n_free`,
    /// negative when `M < n_free`.
    pub reduced_chisq: f64,
    /// Number of iterations performed (silx `niter`).
    pub niter: usize,
    /// Number of model function evaluations (silx `nfev`).
    pub nfev: usize,
}

impl LeastSqResult {
    /// Per-parameter standard error: `sqrt(abs(cov[i][i]))`.
    ///
    /// Mirrors the silx docstring note "To compute one standard deviation
    /// errors use `perr = np.sqrt(np.diag(pcov))`"; `abs` guards a tiny
    /// negative diagonal from round-off, matching silx `sqrt(abs(diag(cov0)))`.
    pub fn std_errors(&self) -> Vec<f64> {
        (0..self.parameters.len())
            .map(|i| self.covariance[i][i].abs().sqrt())
            .collect()
    }
}

/// Why a [`leastsq`] call could not run / converge to a covariance.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FitError {
    /// `xdata` and `ydata` have different lengths.
    LengthMismatch,
    /// There are no free parameters (silx `raise ValueError("No free
    /// parameters to fit")`).
    NoFreeParameters,
    /// Fewer data points than free parameters: the problem is under-determined.
    NotEnoughData,
    /// A non-finite value (NaN/inf) was found in inputs while `check_finite`
    /// is on (silx `asarray_chkfinite`).
    NonFinite,
    /// The curvature matrix `alpha0` is singular and cannot be inverted, so no
    /// covariance is available (silx `LinAlgError` from `inv(alpha0)`).
    SingularMatrix,
    /// A QUOTED constraint has equal min/max (`B == 0`), so the `sin/arcsin`
    /// reparametrisation is undefined (silx `raise ValueError("Invalid
    /// parameter limits")`).
    InvalidConstraint,
    /// A FACTOR/DELTA/SUM constraint references a parameter index outside the
    /// parameter vector.
    BadConstraintReference,
}

impl FitError {
    /// Whether silx raises this as `numpy.linalg.LinAlgError`, the one error
    /// `FitManager.estimate` / `runfit` catch to set the "Estimate failed" /
    /// "Fit failed" state before re-raising.
    pub fn is_lin_alg_error(&self) -> bool {
        matches!(self, FitError::SingularMatrix)
    }
}

/// The text of the exception silx shows in its "Estimate Error" / "Fit Error"
/// box (`"Error on Fit: %s" % e`). The first four are silx's own messages;
/// the length, point-count and constraint-index failures are rsplot's input
/// checks, which silx meets as numpy errors of its own.
impl std::fmt::Display for FitError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            FitError::SingularMatrix => "Singular matrix",
            FitError::NoFreeParameters => "No free parameters to fit",
            FitError::InvalidConstraint => "Invalid parameter limits",
            FitError::NonFinite => "array must not contain infs or NaNs",
            FitError::LengthMismatch => "x and y must have the same length",
            FitError::NotEnoughData => "Not enough data points for the free parameters",
            FitError::BadConstraintReference => "Constraint refers to a missing parameter",
        })
    }
}

impl std::error::Error for FitError {}

/// A per-parameter fit constraint for [`leastsq_constrained`].
///
/// Faithful to silx `silx.math.fit.leastsq` constraint codes (`CFREE`=0 …
/// `CIGNORED`=7). The constraint set has one entry per parameter; a parameter
/// is either *fitted* (Free/Positive/Quoted), *held* (Fixed/Ignored), or
/// *derived* from another parameter (Factor/Delta/Sum).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Constraint {
    /// `CFREE` — varied with no restriction.
    Free,
    /// `CPOSITIVE` — varied but kept positive (silx takes `abs(value)` rather
    /// than the commented-out square reparametrisation).
    Positive,
    /// `CQUOTED` — confined to `[min, max]` via silx's `A + B·sin(arcsin(...) +
    /// Δ)` reparametrisation (`A = (max+min)/2`, `B = (max−min)/2`). A start
    /// value outside `[min, max]` is held fixed at its start (silx warning
    /// path).
    Quoted {
        /// Lower bound (silx `min(constraints[i][1], constraints[i][2])`).
        min: f64,
        /// Upper bound (silx `max(...)`).
        max: f64,
    },
    /// `CFIXED` — held at its starting value; not fitted, gets 100 %
    /// uncertainty in the covariance.
    Fixed,
    /// `CFACTOR` — `value = factor · params[reference]` (silx `CFACTOR`).
    Factor {
        /// Index of the parameter this one is tied to.
        reference: usize,
        /// Multiplicative factor.
        factor: f64,
    },
    /// `CDELTA` — `value = delta + params[reference]` (silx `CDELTA`).
    Delta {
        /// Index of the parameter this one is tied to.
        reference: usize,
        /// Additive offset.
        delta: f64,
    },
    /// `CSUM` — `value = sum − params[reference]` (silx `CSUM`).
    Sum {
        /// Index of the parameter this one is tied to.
        reference: usize,
        /// Constant the pair sums to.
        sum: f64,
    },
    /// `CIGNORED` — set to 0 and stripped from the model call (silx `CIGNORED`;
    /// the model must accept the reduced parameter count).
    Ignored,
}

/// Apply the dependent-parameter relations to a full parameter vector (silx
/// `_get_parameters`). Free parameters pass through, Positive is `abs`, Quoted
/// passes through (its bounding is done at the step site), Factor/Delta/Sum are
/// recomputed from their reference, Ignored becomes 0. Two passes so that the
/// independent values are set before the dependent ones read them.
fn get_parameters(params: &[f64], constraints: &[Constraint]) -> Vec<f64> {
    let mut out: Vec<f64> = params
        .iter()
        .zip(constraints)
        .map(|(&p, c)| match c {
            Constraint::Positive => p.abs(),
            _ => p,
        })
        .collect();
    for (i, c) in constraints.iter().enumerate() {
        match *c {
            Constraint::Factor { reference, factor } => out[i] = factor * out[reference],
            Constraint::Delta { reference, delta } => out[i] = delta + out[reference],
            Constraint::Sum { reference, sum } => out[i] = sum - out[reference],
            Constraint::Ignored => out[i] = 0.0,
            _ => {}
        }
    }
    out
}

/// Propagate free-parameter sigmas back onto the full parameter vector through
/// the constraints (silx `_get_sigma_parameters`). `sigma0` holds one entry per
/// free parameter, in free-parameter order.
fn get_sigma_parameters(
    parameters: &[f64],
    sigma0: &[f64],
    constraints: &[Constraint],
) -> Vec<f64> {
    let mut sigma_par = vec![0.0_f64; parameters.len()];
    let mut n_free = 0usize;
    for (i, c) in constraints.iter().enumerate() {
        match *c {
            Constraint::Free | Constraint::Positive => {
                sigma_par[i] = sigma0[n_free];
                n_free += 1;
            }
            Constraint::Quoted { min, max } => {
                let pmax = min.max(max);
                let pmin = min.min(max);
                let b = 0.5 * (pmax - pmin);
                if b > 0.0 && parameters[i] < pmax && parameters[i] > pmin {
                    sigma_par[i] = (b * parameters[i].cos() * sigma0[n_free]).abs();
                    n_free += 1;
                } else {
                    sigma_par[i] = parameters[i];
                }
            }
            Constraint::Fixed => sigma_par[i] = parameters[i],
            _ => {}
        }
    }
    for (i, c) in constraints.iter().enumerate() {
        match *c {
            // CFACTOR scales the reference sigma by the tie factor
            // (leastsq.py:875-876); only CDELTA/CSUM copy it unscaled.
            Constraint::Factor { reference, factor } => {
                sigma_par[i] = factor * sigma_par[reference]
            }
            Constraint::Delta { reference, .. } | Constraint::Sum { reference, .. } => {
                sigma_par[i] = sigma_par[reference]
            }
            _ => {}
        }
    }
    sigma_par
}

/// Invert a square row-major matrix via Gauss-Jordan elimination with partial
/// pivoting. Returns `None` if the matrix is singular.
///
/// This stands in for numpy's `numpy.linalg.inv` used by silx `leastsq` (for
/// `inv(alpha)` in the LM step and `inv(alpha0)` for the covariance).
pub fn invert_matrix(m: &[Vec<f64>]) -> Option<Vec<Vec<f64>>> {
    let n = m.len();
    if n == 0 {
        return Some(Vec::new());
    }
    // Augment [ m | I ].
    let mut a: Vec<Vec<f64>> = Vec::with_capacity(n);
    for (i, row) in m.iter().enumerate() {
        if row.len() != n {
            return None;
        }
        let mut aug = row.clone();
        aug.extend((0..n).map(|j| if i == j { 1.0 } else { 0.0 }));
        a.push(aug);
    }
    for col in 0..n {
        // Partial pivot: largest magnitude in this column at/below the diagonal.
        let mut pivot = col;
        let mut best = a[col][col].abs();
        for (r, row) in a.iter().enumerate().skip(col + 1) {
            let v = row[col].abs();
            if v > best {
                best = v;
                pivot = r;
            }
        }
        if best == 0.0 {
            return None; // singular
        }
        a.swap(col, pivot);
        let pivot_val = a[col][col];
        for v in a[col].iter_mut() {
            *v /= pivot_val;
        }
        let pivot_row = a[col].clone();
        for (r, row) in a.iter_mut().enumerate() {
            if r == col {
                continue;
            }
            let factor = row[col];
            if factor != 0.0 {
                for (cell, &pv) in row.iter_mut().zip(pivot_row.iter()) {
                    *cell -= factor * pv;
                }
            }
        }
    }
    // Extract the right half.
    let inv = a
        .into_iter()
        .map(|row| row[n..].to_vec())
        .collect::<Vec<_>>();
    Some(inv)
}

/// Default `deltachi` (relative chi-square decrement, in percent) that stops
/// the LM iteration when an accepted step improves chi-square by less than
/// this. silx default is `0.001` (i.e. 0.1 %).
pub const DEFAULT_DELTACHI: f64 = 0.001;

/// Default maximum number of iterations (silx `max_iter=100`).
pub const DEFAULT_MAX_ITER: usize = 100;

/// Solver controls shared by the fit entry points: the iteration cap, the
/// relative chi-square stop threshold and the per-sample uncertainties (silx
/// `leastsq(..., sigma=)`; `None` weighs every sample as 1, a zero sigma as 1).
#[derive(Clone, Copy, Debug)]
pub struct SolverOptions<'a> {
    pub max_iter: usize,
    pub deltachi: f64,
    pub sigma: Option<&'a [f64]>,
    /// Central-difference Jacobian (silx `left_derivative=True`, what every
    /// FitManager fit uses) instead of the forward difference (silx default).
    pub left_derivative: bool,
}

impl Default for SolverOptions<'_> {
    fn default() -> Self {
        Self {
            max_iter: DEFAULT_MAX_ITER,
            deltachi: DEFAULT_DELTACHI,
            sigma: None,
            left_derivative: false,
        }
    }
}

impl<'a> SolverOptions<'a> {
    /// The defaults weighted by `sigma`.
    pub fn weighted(sigma: Option<&'a [f64]>) -> Self {
        Self {
            sigma,
            ..Self::default()
        }
    }
}

/// Default peak-search sensitivity used by the FitManager theory estimators
/// (silx `fittheories.DEFAULT_CONFIG["Sensitivity"] = 2.5`, fittheories.py:107;
/// `estimate_height_position_fwhm` passes
/// `search_sens = float(self.config["Sensitivity"])` into its peak search,
/// fittheories.py:338/:356).
///
/// Distinct from
/// [`DEFAULT_PEAK_SENSITIVITY`](crate::core::peaks::DEFAULT_PEAK_SENSITIVITY)
/// (3.5) — the standalone `silx.math.fit.peak_search` pyx default, which the
/// FitManager estimation path does not use.
pub const DEFAULT_FIT_SENSITIVITY: f64 = 2.5;

/// One parameter's row of the numerical Jacobian at `value`: central under
/// `left_derivative`, else forward against `base`; `eval` is the model with
/// that parameter replaced.
///
/// The step is silx's `(value + (value == 0)) * sqrt(epsfcn)`. When it moves
/// no sample of the model beyond rounding and `|value| < 1`, the zero
/// parameter's step is used instead: silx keeps the lost step, and its `inv`
/// raises on a coefficient that `polyfit` leaves at rounding size.
fn derivative_row(
    value: f64,
    base: &[f64],
    sqrt_epsfcn: f64,
    left_derivative: bool,
    mut eval: impl FnMut(f64) -> Vec<f64>,
) -> Vec<f64> {
    let rounding = 8.0 * f64::EPSILON * base.iter().fold(0.0_f64, |m, v| m.max(v.abs()));
    let mut probe = |delta: f64| {
        let f1 = eval(value + delta);
        let (f2, span) = if left_derivative {
            (eval(value - delta), 2.0 * delta)
        } else {
            (base.to_vec(), delta)
        };
        let lost = f1.iter().zip(&f2).all(|(a, b)| (a - b).abs() <= rounding);
        let row = f1.iter().zip(&f2).map(|(a, b)| (a - b) / span).collect();
        (lost, row)
    };
    let delta = (value + if value == 0.0 { 1.0 } else { 0.0 }) * sqrt_epsfcn;
    match probe(delta) {
        (true, _) if value != 0.0 && value.abs() < 1.0 => probe(sqrt_epsfcn).1,
        (_, row) => row,
    }
}

/// Run an iterative Levenberg-Marquardt least-squares fit.
///
/// `model(x, params) -> y_hat` is evaluated over the whole `x` array. `p0` is
/// the initial parameter guess. `sigma` is the optional per-point uncertainty
/// used as weight (`weight = 1/sigma^2`); when `None`, every weight is 1, as in
/// silx (`sigma = numpy.ones(...)`).
///
/// Faithful to silx `leastsq` (unconstrained path): numerical derivatives
/// (`derivative_row`) with `epsfcn = f64::EPSILON`, accept-if-chi-square-decreases with `flambda`
/// damping (start 0.001, `*10` on rejection up to 1000, `/10` on acceptance),
/// and the two-stop convergence test (`lastdeltachi < deltachi` or
/// `absdeltachi < sqrt(epsfcn)`), with the silx rule that the first iteration
/// always proceeds regardless of those limits.
///
/// `left_derivative` selects the Jacobian mode, mirroring silx's keyword
/// (leastsq.py:725-733): `false` is the forward difference
/// `(f(p+δ) − f(p))/δ` (silx default, used by the estimation micro-fits);
/// `true` is the central difference `(f(p+δ) − f(p−δ))/(2δ)` that every
/// FitManager/FitWidget fit uses (fitmanager.py:897).
pub fn leastsq<F>(
    model: F,
    xdata: &[f64],
    ydata: &[f64],
    p0: &[f64],
    opts: SolverOptions<'_>,
) -> Result<LeastSqResult, FitError>
where
    F: Fn(&[f64], &[f64]) -> Vec<f64>,
{
    let SolverOptions {
        max_iter,
        deltachi,
        sigma,
        left_derivative,
    } = opts;
    if xdata.len() != ydata.len() {
        return Err(FitError::LengthMismatch);
    }
    let n_param = p0.len();
    if n_param == 0 {
        return Err(FitError::NoFreeParameters);
    }
    let m = ydata.len();
    if m < n_param {
        return Err(FitError::NotEnoughData);
    }
    // check_finite: silx asarray_chkfinite on xdata/ydata/sigma.
    if xdata.iter().chain(ydata.iter()).any(|v| !v.is_finite()) {
        return Err(FitError::NonFinite);
    }
    // weight0 = (1/sigma)^2 ; sigma==0 → divisor 1 (silx `sigma + (sigma==0)`).
    let weight0: Vec<f64> = match sigma {
        Some(s) => {
            if s.len() != m {
                return Err(FitError::LengthMismatch);
            }
            if s.iter().any(|v| !v.is_finite()) {
                return Err(FitError::NonFinite);
            }
            s.iter()
                .map(|&sv| {
                    let denom = if sv == 0.0 { 1.0 } else { sv };
                    let w = 1.0 / denom;
                    w * w
                })
                .collect()
        }
        None => vec![1.0; m],
    };

    let epsfcn = f64::EPSILON;
    let sqrt_epsfcn = epsfcn.sqrt();

    let mut fittedpar = p0.to_vec();
    let mut flambda = 0.001_f64;
    let mut iiter = max_iter as i64;
    let mut last_evaluation: Option<Vec<f64>> = None;
    let mut iteration_counter: usize = 0;
    let mut nfev: usize = 0;

    // Outputs of the most recent chisq_alpha_beta, captured for covariance.
    let mut chisq0: f64;
    let mut alpha0: Vec<Vec<f64>> = vec![vec![0.0; n_param]; n_param];

    loop {
        if iiter <= 0 {
            break;
        }
        iteration_counter += 1;

        // --- chisq_alpha_beta (unconstrained) ---
        // yfit at current parameters (reuse last_evaluation if available).
        let yfit0 = match &last_evaluation {
            Some(ev) => ev.clone(),
            None => {
                let ev = model(xdata, &fittedpar);
                nfev += 1;
                ev
            }
        };
        // Numerical derivatives (silx leastsq.py:725-733).
        let mut deriv: Vec<Vec<f64>> = Vec::with_capacity(n_param);
        for i in 0..n_param {
            let mut pwork = fittedpar.clone();
            let row = derivative_row(fittedpar[i], &yfit0, sqrt_epsfcn, left_derivative, |v| {
                pwork[i] = v;
                nfev += 1;
                model(xdata, &pwork)
            });
            deriv.push(row);
        }
        // deltay = y - yfit ; help0 = weight * deltay
        let deltay: Vec<f64> = ydata
            .iter()
            .zip(yfit0.iter())
            .map(|(&y, &f)| y - f)
            .collect();
        let help0: Vec<f64> = weight0
            .iter()
            .zip(deltay.iter())
            .map(|(&w, &d)| w * d)
            .collect();
        // beta[i] = sum_j help0[j]*deriv[i][j]
        let mut beta = vec![0.0_f64; n_param];
        for i in 0..n_param {
            let mut s = 0.0;
            for j in 0..m {
                s += help0[j] * deriv[i][j];
            }
            beta[i] = s;
        }
        // alpha[i][k] = sum_j deriv[i][j]*weight[j]*deriv[k][j]
        let mut alpha = vec![vec![0.0_f64; n_param]; n_param];
        for i in 0..n_param {
            for k in 0..n_param {
                let mut s = 0.0;
                for j in 0..m {
                    s += deriv[i][j] * weight0[j] * deriv[k][j];
                }
                alpha[i][k] = s;
            }
        }
        // chisq = sum(help0 * deltay)
        chisq0 = help0.iter().zip(deltay.iter()).map(|(&h, &d)| h * d).sum();
        alpha0 = alpha.clone();

        // --- LM inner loop: pick a step that decreases chisq. Every λ attempt
        // (accepted or rejected) consumes one unit of the `max_iter` budget:
        // silx decrements `iiter` inside the damping loop (leastsq.py:470), so
        // rejected-λ retries are not free. Decrementing at the top of each pass
        // counts identically — the inner loop never tests `iiter`, and the
        // outer test is `<= 0` either way. ---
        loop {
            iiter -= 1;
            // alpha' = alpha0 * (1 + flambda*I): only the diagonal is scaled.
            let mut alpha_lm = alpha0.clone();
            for (d, row) in alpha_lm.iter_mut().enumerate() {
                row[d] *= 1.0 + flambda;
            }
            let inv_alpha = match invert_matrix(&alpha_lm) {
                Some(inv) => inv,
                None => {
                    // Treat as a rejected step: damp harder.
                    flambda *= 10.0;
                    if flambda > 1000.0 {
                        iiter = 0;
                        break;
                    }
                    continue;
                }
            };
            // deltapar = beta · inv_alpha  (row-vector times matrix)
            // numpy: numpy.dot(beta, inv(alpha)) → sum_i beta[i]*inv[i][k]
            let mut deltapar = vec![0.0_f64; n_param];
            for (k, dp) in deltapar.iter_mut().enumerate() {
                let mut s = 0.0;
                for (i, &b) in beta.iter().enumerate() {
                    s += b * inv_alpha[i][k];
                }
                *dp = s;
            }
            let newpar: Vec<f64> = fittedpar
                .iter()
                .zip(deltapar.iter())
                .map(|(&p, &d)| p + d)
                .collect();
            let yfit = model(xdata, &newpar);
            nfev += 1;
            let chisq: f64 = weight0
                .iter()
                .zip(ydata.iter().zip(yfit.iter()))
                .map(|(&w, (&y, &f))| {
                    let r = y - f;
                    w * r * r
                })
                .sum();
            let absdeltachi = chisq0 - chisq;
            if absdeltachi < 0.0 {
                // Step worsened chi-square: reject, damp harder (silx flambda *= 10).
                flambda *= 10.0;
                if flambda > 1000.0 {
                    iiter = 0;
                    break;
                }
            } else {
                // Step improved chi-square: accept it.
                fittedpar = newpar;
                let lastdeltachi =
                    100.0 * (absdeltachi / (chisq + if chisq == 0.0 { 1.0 } else { 0.0 }));
                // silx convergence test: after the first iteration (which is
                // always allowed to proceed), stop when either the relative
                // chi-square decrement falls below `deltachi` OR the absolute
                // decrement falls below `sqrt(epsfcn)`. Both branches stop the
                // loop, so they are combined here.
                if iteration_counter >= 2 && (lastdeltachi < deltachi || absdeltachi < sqrt_epsfcn)
                {
                    iiter = 0;
                }
                // silx sets `chisq0 = chisq` here, but it is recomputed from
                // scratch at the top of every outer iteration via the
                // chisq_alpha_beta block, so persisting it has no effect.
                flambda /= 10.0;
                last_evaluation = Some(yfit);
                break;
            }
        }
    }

    // Covariance is inv(alpha0) (silx cov0).
    let covariance = invert_matrix(&alpha0).ok_or(FitError::SingularMatrix)?;
    let chisq_final = {
        // Recompute at the final parameters for a definite chisq value.
        // Not counted: silx reports chisq0 without a further model call.
        let yfit = model(xdata, &fittedpar);
        weight0
            .iter()
            .zip(ydata.iter().zip(yfit.iter()))
            .map(|(&w, (&y, &f))| {
                let r = y - f;
                w * r * r
            })
            .sum::<f64>()
    };
    let reduced_chisq = chisq_final / (m as f64 - n_param as f64);

    // silx: constraints is None => uncertainties = sigma0 = sqrt(abs(diag(cov0))).
    let uncertainties: Vec<f64> = (0..n_param)
        .map(|i| covariance[i][i].abs().sqrt())
        .collect();

    Ok(LeastSqResult {
        parameters: fittedpar,
        covariance,
        uncertainties,
        chisq: chisq_final,
        reduced_chisq,
        niter: iteration_counter,
        nfev,
    })
}

/// Gather elements of `v` at the given indices (numpy `take`).
fn take(v: &[f64], indices: &[usize]) -> Vec<f64> {
    indices.iter().map(|&i| v[i]).collect()
}

/// Output of one constrained `chisq_alpha_beta` evaluation.
struct CabOut {
    /// `sum(weight * (y - yfit)^2)` at the current parameters.
    chisq: f64,
    /// Curvature matrix over the free parameters (`n_free x n_free`).
    alpha: Vec<Vec<f64>>,
    /// Gradient vector over the free parameters (`n_free`).
    beta: Vec<f64>,
    /// Number of free parameters this evaluation fitted.
    n_free: usize,
    /// Full-parameter index of each free parameter (silx `free_index`).
    free_index: Vec<usize>,
    /// Full-parameter indices passed to the model (silx `noigno`).
    noigno: Vec<usize>,
    /// Current values of the free parameters (silx `fitparam`).
    fitparam: Vec<f64>,
}

/// The data, weights and Jacobian mode shared by every curvature evaluation of
/// one constrained fit.
#[derive(Clone, Copy)]
struct ConstrainedProblem<'a> {
    xdata: &'a [f64],
    ydata: &'a [f64],
    weight0: &'a [f64],
    sqrt_epsfcn: f64,
    left_derivative: bool,
}

/// One constrained curvature/gradient evaluation (silx `chisq_alpha_beta` with
/// a non-None `constraints`). Builds the free-parameter set, the numerical
/// Jacobian (forward, or central under `left_derivative`) scaled by each
/// parameter's `derivfactor`, and the normal-equation matrices restricted to
/// the free parameters.
fn chisq_alpha_beta_constrained<F>(
    model: &F,
    parameters: &[f64],
    problem: &ConstrainedProblem<'_>,
    constraints: &[Constraint],
    last_evaluation: Option<&[f64]>,
    nfev: &mut usize,
) -> CabOut
where
    F: Fn(&[f64], &[f64]) -> Vec<f64>,
{
    let ConstrainedProblem {
        xdata,
        ydata,
        weight0,
        sqrt_epsfcn,
        left_derivative,
    } = *problem;
    let m = ydata.len();

    // Classify parameters into the free set (silx: CFREE/CPOSITIVE always free,
    // CQUOTED free only when in bounds; others held/derived/ignored).
    let mut fitparam: Vec<f64> = Vec::new();
    let mut free_index: Vec<usize> = Vec::new();
    let mut noigno: Vec<usize> = Vec::new();
    let mut derivfactor: Vec<f64> = Vec::new();
    for (i, c) in constraints.iter().enumerate() {
        if !matches!(c, Constraint::Ignored) {
            noigno.push(i);
        }
        match *c {
            Constraint::Free => {
                fitparam.push(parameters[i]);
                derivfactor.push(1.0);
                free_index.push(i);
            }
            Constraint::Positive => {
                fitparam.push(parameters[i].abs());
                derivfactor.push(1.0);
                free_index.push(i);
            }
            Constraint::Quoted { min, max } => {
                let pmax = min.max(max);
                let pmin = min.min(max);
                if (pmax - pmin) > 0.0 && parameters[i] <= pmax && parameters[i] >= pmin {
                    let a = 0.5 * (pmax + pmin);
                    let b = 0.5 * (pmax - pmin);
                    fitparam.push(parameters[i]);
                    derivfactor.push(b * ((parameters[i] - a) / b).asin().cos());
                    free_index.push(i);
                }
                // Out of bounds: kept at its start value (not fitted).
            }
            _ => {}
        }
    }
    let n_free = fitparam.len();

    // pwork is the full parameter vector with the free values substituted in.
    let mut pwork = parameters.to_vec();
    for (i, &fi) in free_index.iter().enumerate() {
        pwork[fi] = fitparam[i];
    }

    // Base evaluation (silx f2 / yfit). We use one constraint-expanded base for
    // both the derivative reference and the residual, so the forward difference
    // is self-consistent; this matches silx's `model(*parameters)` exactly when
    // nothing is ignored and the start is in-domain (the practical case).
    let yfit: Vec<f64> = match last_evaluation {
        Some(ev) => ev.to_vec(),
        None => {
            let base_in = take(&get_parameters(&pwork, constraints), &noigno);
            let ev = model(xdata, &base_in);
            *nfev += 1;
            ev
        }
    };

    // Numerical derivatives for each free parameter (both perturbed vectors
    // constraint-expanded, silx leastsq.py:726-731), scaled by derivfactor
    // (CQUOTED `B·cos`, else 1).
    let mut deriv: Vec<Vec<f64>> = Vec::with_capacity(n_free);
    for i in 0..n_free {
        let fi = free_index[i];
        let mut row = derivative_row(fitparam[i], &yfit, sqrt_epsfcn, left_derivative, |v| {
            pwork[fi] = v;
            *nfev += 1;
            model(xdata, &take(&get_parameters(&pwork, constraints), &noigno))
        });
        for d in &mut row {
            *d *= derivfactor[i];
        }
        deriv.push(row);
        pwork[fi] = fitparam[i]; // restore
    }

    let deltay: Vec<f64> = ydata
        .iter()
        .zip(yfit.iter())
        .map(|(&y, &f)| y - f)
        .collect();
    let help0: Vec<f64> = weight0
        .iter()
        .zip(deltay.iter())
        .map(|(&w, &d)| w * d)
        .collect();
    let mut beta = vec![0.0_f64; n_free];
    for (i, b) in beta.iter_mut().enumerate() {
        let mut s = 0.0;
        for j in 0..m {
            s += help0[j] * deriv[i][j];
        }
        *b = s;
    }
    let mut alpha = vec![vec![0.0_f64; n_free]; n_free];
    for i in 0..n_free {
        for k in 0..n_free {
            let mut s = 0.0;
            for j in 0..m {
                s += deriv[i][j] * weight0[j] * deriv[k][j];
            }
            alpha[i][k] = s;
        }
    }
    let chisq = help0.iter().zip(deltay.iter()).map(|(&h, &d)| h * d).sum();

    CabOut {
        chisq,
        alpha,
        beta,
        n_free,
        free_index,
        noigno,
        fitparam,
    }
}

/// Run a constrained Levenberg-Marquardt least-squares fit (silx `leastsq` with
/// a non-`None` `constraints`).
///
/// `constraints` has one entry per parameter in `p0`. Free / Positive /
/// in-bounds Quoted parameters are varied; Fixed parameters are held at their
/// start (and receive 100 % uncertainty); Factor / Delta / Sum parameters are
/// derived from another parameter each step; Ignored parameters are set to 0 and
/// dropped from the model call (the model must accept the reduced count). When
/// every entry is [`Constraint::Free`] this matches an unconstrained fit except
/// that the covariance is recomputed at the final parameters (silx's second
/// `chisq_alpha_beta` pass).
///
/// The non-finite check, weighting, LM damping, convergence test and the
/// `left_derivative` Jacobian-mode flag match [`leastsq`]; only the per-step
/// parameter handling differs. In central mode both perturbed vectors pass
/// through the full constraint expansion, as in silx (leastsq.py:726-731).
pub fn leastsq_constrained<F>(
    model: F,
    xdata: &[f64],
    ydata: &[f64],
    p0: &[f64],
    constraints: &[Constraint],
    opts: SolverOptions<'_>,
) -> Result<LeastSqResult, FitError>
where
    F: Fn(&[f64], &[f64]) -> Vec<f64>,
{
    let SolverOptions {
        max_iter,
        deltachi,
        sigma,
        left_derivative,
    } = opts;
    if xdata.len() != ydata.len() {
        return Err(FitError::LengthMismatch);
    }
    let n_param = p0.len();
    if n_param == 0 {
        return Err(FitError::NoFreeParameters);
    }
    if constraints.len() != n_param {
        return Err(FitError::BadConstraintReference);
    }
    let m = ydata.len();
    if m < 1 {
        return Err(FitError::NotEnoughData);
    }
    if xdata.iter().chain(ydata.iter()).any(|v| !v.is_finite()) {
        return Err(FitError::NonFinite);
    }
    // Validate Factor/Delta/Sum references and reject equal-bound Quoted.
    for c in constraints {
        match *c {
            Constraint::Factor { reference, .. }
            | Constraint::Delta { reference, .. }
            | Constraint::Sum { reference, .. } => {
                if reference >= n_param {
                    return Err(FitError::BadConstraintReference);
                }
            }
            Constraint::Quoted { min, max } if (min.max(max) - min.min(max)) == 0.0 => {
                return Err(FitError::InvalidConstraint);
            }
            _ => {}
        }
    }

    let weight0: Vec<f64> = match sigma {
        Some(s) => {
            if s.len() != m {
                return Err(FitError::LengthMismatch);
            }
            if s.iter().any(|v| !v.is_finite()) {
                return Err(FitError::NonFinite);
            }
            s.iter()
                .map(|&sv| {
                    let denom = if sv == 0.0 { 1.0 } else { sv };
                    let w = 1.0 / denom;
                    w * w
                })
                .collect()
        }
        None => vec![1.0; m],
    };

    let epsfcn = f64::EPSILON;
    let sqrt_epsfcn = epsfcn.sqrt();
    let problem = ConstrainedProblem {
        xdata,
        ydata,
        weight0: &weight0,
        sqrt_epsfcn,
        left_derivative,
    };

    // Count the initial free set so `alpha0` is sized even if no iteration runs
    // (max_iter == 0); also enforces silx's "No free parameters to fit".
    let n_free_initial = constraints
        .iter()
        .enumerate()
        .filter(|(i, c)| match **c {
            Constraint::Free | Constraint::Positive => true,
            Constraint::Quoted { min, max } => {
                let (pmax, pmin) = (min.max(max), min.min(max));
                (pmax - pmin) > 0.0 && p0[*i] <= pmax && p0[*i] >= pmin
            }
            _ => false,
        })
        .count();
    if n_free_initial == 0 {
        return Err(FitError::NoFreeParameters);
    }

    let mut fittedpar = p0.to_vec();
    let mut flambda = 0.001_f64;
    let mut iiter = max_iter as i64;
    let mut last_evaluation: Option<Vec<f64>> = None;
    let mut iteration_counter: usize = 0;
    let mut nfev: usize = 0;

    let mut alpha0: Vec<Vec<f64>> = vec![vec![0.0; n_free_initial]; n_free_initial];
    let mut n_free_final = n_free_initial;

    loop {
        if iiter <= 0 {
            break;
        }
        iteration_counter += 1;

        let cab = chisq_alpha_beta_constrained(
            &model,
            &fittedpar,
            &problem,
            constraints,
            last_evaluation.as_deref(),
            &mut nfev,
        );
        let chisq0 = cab.chisq;
        alpha0 = cab.alpha.clone();
        n_free_final = cab.n_free;
        let beta = &cab.beta;
        let free_index = &cab.free_index;
        let noigno = &cab.noigno;
        let fitparam = &cab.fitparam;
        if cab.n_free == 0 {
            return Err(FitError::NoFreeParameters);
        }

        // Every λ attempt consumes one unit of the `max_iter` budget — silx
        // decrements `iiter` inside the damping loop (leastsq.py:470); see the
        // unconstrained engine for the placement rationale.
        loop {
            iiter -= 1;
            let mut alpha_lm = alpha0.clone();
            for (d, row) in alpha_lm.iter_mut().enumerate() {
                row[d] *= 1.0 + flambda;
            }
            let inv_alpha = match invert_matrix(&alpha_lm) {
                Some(inv) => inv,
                None => {
                    flambda *= 10.0;
                    if flambda > 1000.0 {
                        iiter = 0;
                        break;
                    }
                    continue;
                }
            };
            // deltapar = beta · inv_alpha (free-parameter space).
            let mut deltapar = vec![0.0_f64; cab.n_free];
            for (k, dp) in deltapar.iter_mut().enumerate() {
                let mut s = 0.0;
                for (i, &b) in beta.iter().enumerate() {
                    s += b * inv_alpha[i][k];
                }
                *dp = s;
            }
            // Rebuild the full parameter vector: Fixed/derived entries come from
            // the original p0 template, free entries take the LM step (Quoted via
            // the sin reparametrisation), then get_parameters applies the
            // dependent relations.
            let mut newpar = p0.to_vec();
            for (i, &fi) in free_index.iter().enumerate() {
                let pv = match constraints[fi] {
                    Constraint::Quoted { min, max } => {
                        let pmax = min.max(max);
                        let pmin = min.min(max);
                        let a = 0.5 * (pmax + pmin);
                        let b = 0.5 * (pmax - pmin);
                        a + b * (((fitparam[i] - a) / b).asin() + deltapar[i]).sin()
                    }
                    // Free and Positive both step additively; Positive's abs is
                    // applied by get_parameters below.
                    _ => fitparam[i] + deltapar[i],
                };
                newpar[fi] = pv;
            }
            let newpar = get_parameters(&newpar, constraints);
            let workpar = take(&newpar, noigno);
            let yfit = model(xdata, &workpar);
            nfev += 1;
            let chisq: f64 = weight0
                .iter()
                .zip(ydata.iter().zip(yfit.iter()))
                .map(|(&w, (&y, &f))| {
                    let r = y - f;
                    w * r * r
                })
                .sum();
            let absdeltachi = chisq0 - chisq;
            if absdeltachi < 0.0 {
                flambda *= 10.0;
                if flambda > 1000.0 {
                    iiter = 0;
                    break;
                }
            } else {
                fittedpar = newpar;
                let lastdeltachi =
                    100.0 * (absdeltachi / (chisq + if chisq == 0.0 { 1.0 } else { 0.0 }));
                if iteration_counter >= 2 && (lastdeltachi < deltachi || absdeltachi < sqrt_epsfcn)
                {
                    iiter = 0;
                }
                flambda /= 10.0;
                last_evaluation = Some(yfit);
                break;
            }
        }
    }

    // cov0 = inv(alpha0): the free-space covariance (silx).
    let cov0 = invert_matrix(&alpha0).ok_or(FitError::SingularMatrix)?;

    // Second pass: every non-fixed/ignored parameter becomes Free, recompute the
    // curvature at the final parameters and invert for the reported covariance;
    // fixed/ignored parameters get a zero row/col and a 100 % diagonal.
    let new_constraints: Vec<Constraint> = constraints
        .iter()
        .map(|c| match c {
            Constraint::Fixed | Constraint::Ignored => *c,
            _ => Constraint::Free,
        })
        .collect();
    let cab2 = chisq_alpha_beta_constrained(
        &model,
        &fittedpar,
        // The covariance pass inherits the Jacobian mode (silx leastsq.py:496).
        &problem,
        &new_constraints,
        last_evaluation.as_deref(),
        &mut nfev,
    );
    let mut covariance = vec![vec![0.0_f64; n_param]; n_param];
    if let Some(cov_free) = invert_matrix(&cab2.alpha) {
        for (r, &pr) in cab2.free_index.iter().enumerate() {
            for (cc, &pc) in cab2.free_index.iter().enumerate() {
                covariance[pr][pc] = cov_free[r][cc];
            }
        }
    }
    for (idx, c) in constraints.iter().enumerate() {
        if matches!(c, Constraint::Fixed | Constraint::Ignored) {
            covariance[idx][idx] = fittedpar[idx] * fittedpar[idx];
        }
    }

    // Uncertainties: sigma0 = sqrt(abs(diag(cov0))) over the free parameters,
    // propagated through the constraints (silx _get_sigma_parameters).
    let sigma0: Vec<f64> = (0..n_free_final).map(|i| cov0[i][i].abs().sqrt()).collect();
    let uncertainties = get_sigma_parameters(&fittedpar, &sigma0, constraints);

    // Final chi-square at the converged parameters.
    let workpar = take(&get_parameters(&fittedpar, constraints), &cab2.noigno);
    let yfit_final = model(xdata, &workpar);
    nfev += 1;
    let chisq_final: f64 = weight0
        .iter()
        .zip(ydata.iter().zip(yfit_final.iter()))
        .map(|(&w, (&y, &f))| {
            let r = y - f;
            w * r * r
        })
        .sum();
    let reduced_chisq = chisq_final / (m as f64 - n_free_final as f64);

    Ok(LeastSqResult {
        parameters: fittedpar,
        covariance,
        uncertainties,
        chisq: chisq_final,
        reduced_chisq,
        niter: iteration_counter,
        nfev,
    })
}

// ---------------------------------------------------------------------------
// Peak models (CPU). Each evaluates a single peak: y(x) = peak(x; params...).
//
// The peak formulas are ported byte-for-byte from
// `silx/math/fit/functions/src/funs.c` (single-peak case of the sum_* loops).
// As in silx, the models carry no background parameter; a background theory
// supplies it (see `fit_peak_with_background`).
// ---------------------------------------------------------------------------

/// Evaluate a sum of Gaussians (height parameterisation) (no background term).
///
/// `params` is a flat list of `(height, centroid, fwhm)` triples, one per peak;
/// a trailing partial triple is ignored. Mirrors C `sum_gauss`:
/// `sigma = fwhm / (2*sqrt(2*LOG2))`, `y = sum height*exp(-0.5*((x-c)/sigma)^2)`,
/// with the C guard `(x-c)/sigma <= 20` skipping far-tail terms.
pub fn gaussian_model(x: &[f64], params: &[f64]) -> Vec<f64> {
    let inv = 1.0 / fwhm_to_sigma_factor();
    let mut y = vec![0.0_f64; x.len()];
    for triple in params.as_chunks::<3>().0 {
        let (height, centroid, fwhm) = (triple[0], triple[1], triple[2]);
        let sigma = fwhm * inv;
        for (yi, &xi) in y.iter_mut().zip(x.iter()) {
            let dhelp = (xi - centroid) / sigma;
            if dhelp <= 20.0 {
                *yi += height * (-0.5 * dhelp * dhelp).exp();
            }
        }
    }
    y
}

/// Evaluate a Gaussian peak (area parameterisation) (no background term).
///
/// `params = [area, centroid, fwhm]`. Mirrors C `sum_agauss`:
/// `sigma = fwhm/(2*sqrt(2*LOG2))`, `height = area/(sigma*sqrt(2*pi))`,
/// with the C guard `(x-c)/sigma <= 35`.
pub fn gaussian_area_model(x: &[f64], params: &[f64]) -> Vec<f64> {
    let (area, centroid, fwhm) = (params[0], params[1], params[2]);
    let sigma = fwhm / fwhm_to_sigma_factor();
    let sqrt2pi = (2.0 * std::f64::consts::PI).sqrt();
    x.iter()
        .map(|&xi| {
            let mut y = 0.0;
            let height = area / (sigma * sqrt2pi);
            let dhelp = (xi - centroid) / sigma;
            if dhelp <= 35.0 {
                y += height * (-0.5 * dhelp * dhelp).exp();
            }
            y
        })
        .collect()
}

/// Evaluate a Lorentzian peak (height parameterisation) (no background term).
///
/// `params = [height, centroid, fwhm]`. Mirrors C `sum_lorentz`:
/// `dhelp = (x-c)/(0.5*fwhm)`, `y = height/(1 + dhelp^2)`.
pub fn lorentzian_model(x: &[f64], params: &[f64]) -> Vec<f64> {
    let (height, centroid, fwhm) = (params[0], params[1], params[2]);
    x.iter()
        .map(|&xi| {
            let mut y = 0.0;
            let dhelp = (xi - centroid) / (0.5 * fwhm);
            y += height / (1.0 + dhelp * dhelp);
            y
        })
        .collect()
}

/// Evaluate a pseudo-Voigt peak (height parameterisation) (no background term).
///
/// `params = [height, centroid, fwhm, eta]`. Mirrors C
/// `sum_pvoigt`: `PV = eta*L + (1-eta)*G` where `L = height/(1+((x-c)/(0.5*fwhm))^2)`
/// and `G = height*exp(-0.5*((x-c)/sigma)^2)` with `sigma = fwhm/(2*sqrt(2*LOG2))`,
/// C guard `(x-c)/sigma <= 35` on the Gaussian term.
pub fn pseudo_voigt_model(x: &[f64], params: &[f64]) -> Vec<f64> {
    let (height, centroid, fwhm, eta) = (params[0], params[1], params[2], params[3]);
    let sigma = fwhm / fwhm_to_sigma_factor();
    x.iter()
        .map(|&xi| {
            let mut y = 0.0;
            // Lorentzian term.
            let dl = (xi - centroid) / (0.5 * fwhm);
            y += eta * height / (1.0 + dl * dl);
            // Gaussian term.
            let dg = (xi - centroid) / sigma;
            if dg <= 35.0 {
                y += (1.0 - eta) * height * (-0.5 * dg * dg).exp();
            }
            y
        })
        .collect()
}

/// Evaluate a Lorentzian peak (area parameterisation) (no background term).
///
/// `params = [area, centroid, fwhm]`. Mirrors C `sum_alorentz`:
/// `dhelp = (x-c)/(0.5*fwhm)`, `y = area/(0.5*pi*fwhm*(1 + dhelp^2))`.
pub fn lorentzian_area_model(x: &[f64], params: &[f64]) -> Vec<f64> {
    let (area, centroid, fwhm) = (params[0], params[1], params[2]);
    x.iter()
        .map(|&xi| {
            let mut y = 0.0;
            let dhelp = (xi - centroid) / (0.5 * fwhm);
            y += area / (0.5 * std::f64::consts::PI * fwhm * (1.0 + dhelp * dhelp));
            y
        })
        .collect()
}

/// Evaluate an asymmetric (split) Gaussian peak (no background term).
///
/// `params = [height, centroid, fwhm1, fwhm2]`. Mirrors C
/// `sum_splitgauss`: `sigma_i = fwhm_i/(2*sqrt(2*LOG2))`; the low side
/// (`x <= centroid`) uses `fwhm1`, the high side (`x > centroid`) uses `fwhm2`;
/// C guard `(x-c)/sigma <= 20`.
pub fn split_gaussian_model(x: &[f64], params: &[f64]) -> Vec<f64> {
    let (height, centroid, fwhm1, fwhm2) = (params[0], params[1], params[2], params[3]);
    let sigma1 = fwhm1 / fwhm_to_sigma_factor();
    let sigma2 = fwhm2 / fwhm_to_sigma_factor();
    x.iter()
        .map(|&xi| {
            let mut y = 0.0;
            let diff = xi - centroid;
            let sigma = if diff > 0.0 { sigma2 } else { sigma1 };
            let dhelp = diff / sigma;
            if dhelp <= 20.0 {
                y += height * (-0.5 * dhelp * dhelp).exp();
            }
            y
        })
        .collect()
}

/// Evaluate an asymmetric (split) Lorentzian peak (no background term).
///
/// `params = [height, centroid, fwhm1, fwhm2]`. Mirrors C
/// `sum_splitlorentz`: `dhelp = (x-c)/(0.5*fwhm)` with `fwhm1` for
/// `x <= centroid` and `fwhm2` for `x > centroid`; `y = height/(1 + dhelp^2)`.
pub fn split_lorentzian_model(x: &[f64], params: &[f64]) -> Vec<f64> {
    let (height, centroid, fwhm1, fwhm2) = (params[0], params[1], params[2], params[3]);
    x.iter()
        .map(|&xi| {
            let mut y = 0.0;
            let diff = xi - centroid;
            let fwhm = if diff > 0.0 { fwhm2 } else { fwhm1 };
            let dhelp = diff / (0.5 * fwhm);
            y += height / (1.0 + dhelp * dhelp);
            y
        })
        .collect()
}

/// Evaluate a pseudo-Voigt peak (area parameterisation) (no background term).
///
/// `params = [area, centroid, fwhm, eta]`. Mirrors C `sum_apvoigt`:
/// `sigma = fwhm/(2*sqrt(2*LOG2))`, `height = area/(sigma*sqrt(2*pi))`; the
/// Lorentzian term is `eta * area/(0.5*pi*fwhm*(1+((x-c)/(0.5*fwhm))^2))` and the
/// Gaussian term `(1-eta)*height*exp(-0.5*((x-c)/sigma)^2)` (C guard
/// `(x-c)/sigma <= 35`).
pub fn pseudo_voigt_area_model(x: &[f64], params: &[f64]) -> Vec<f64> {
    let (area, centroid, fwhm, eta) = (params[0], params[1], params[2], params[3]);
    let sigma = fwhm / fwhm_to_sigma_factor();
    let half_pi = 0.5 * std::f64::consts::PI;
    let sqrt2pi = (2.0 * std::f64::consts::PI).sqrt();
    x.iter()
        .map(|&xi| {
            let mut y = 0.0;
            // Lorentzian term (area-normalised).
            let dl = (xi - centroid) / (0.5 * fwhm);
            y += eta * (area / (half_pi * fwhm * (1.0 + dl * dl)));
            // Gaussian term (area-normalised height).
            let height = area / (sigma * sqrt2pi);
            let dg = (xi - centroid) / sigma;
            if dg <= 35.0 {
                y += (1.0 - eta) * height * (-0.5 * dg * dg).exp();
            }
            y
        })
        .collect()
}

/// Evaluate an asymmetric (split) pseudo-Voigt peak (no background term).
///
/// `params = [height, centroid, fwhm1, fwhm2, eta]`. Mirrors C
/// `sum_splitpvoigt`: the low side (`x <= centroid`) uses `fwhm1`/`sigma1`, the
/// high side (`x > centroid`) `fwhm2`/`sigma2`; per side `PV = eta*L + (1-eta)*G`
/// with `L = height/(1+((x-c)/(0.5*fwhm))^2)` and the Gaussian C guard
/// `(x-c)/sigma <= 35`.
pub fn split_pseudo_voigt_model(x: &[f64], params: &[f64]) -> Vec<f64> {
    let (height, centroid, fwhm1, fwhm2, eta) =
        (params[0], params[1], params[2], params[3], params[4]);
    let sigma1 = fwhm1 / fwhm_to_sigma_factor();
    let sigma2 = fwhm2 / fwhm_to_sigma_factor();
    x.iter()
        .map(|&xi| {
            let mut y = 0.0;
            let diff = xi - centroid;
            let (fwhm, sigma) = if diff > 0.0 {
                (fwhm2, sigma2)
            } else {
                (fwhm1, sigma1)
            };
            let dl = diff / (0.5 * fwhm);
            y += eta * height / (1.0 + dl * dl);
            let dg = diff / sigma;
            if dg <= 35.0 {
                y += (1.0 - eta) * height * (-0.5 * dg * dg).exp();
            }
            y
        })
        .collect()
}

/// Evaluate a split pseudo-Voigt peak with a per-side eta (no background term).
///
/// `params = [height, centroid, fwhm1, fwhm2, eta1, eta2]`. Mirrors C
/// `sum_splitpvoigt2`: the low side (`x <= centroid`) uses `fwhm1`/`eta1`, the
/// high side `fwhm2`/`eta2`. C writes the Lorentzian argument as
/// `2*(x-c)/fwhm` (identical to `(x-c)/(0.5*fwhm)`); the Gaussian C guard is
/// `(x-c)/sigma <= 35`.
pub fn split_pseudo_voigt2_model(x: &[f64], params: &[f64]) -> Vec<f64> {
    let (height, centroid, fwhm1, fwhm2, eta1, eta2) = (
        params[0], params[1], params[2], params[3], params[4], params[5],
    );
    let sigma1 = fwhm1 / fwhm_to_sigma_factor();
    let sigma2 = fwhm2 / fwhm_to_sigma_factor();
    x.iter()
        .map(|&xi| {
            let mut y = 0.0;
            let diff = xi - centroid;
            let (fwhm, sigma, eta) = if diff > 0.0 {
                (fwhm2, sigma2, eta2)
            } else {
                (fwhm1, sigma1, eta1)
            };
            let dl = (2.0 * diff) / fwhm;
            y += eta * height / (1.0 + dl * dl);
            let dg = diff / sigma;
            if dg <= 35.0 {
                y += (1.0 - eta) * height * (-0.5 * dg * dg).exp();
            }
            y
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Step / slit models (non-peak fit theories).
//
// Ported from `silx/math/fit/functions/src/funs.c` (`sum_stepdown`,
// `sum_stepup`, `sum_slit`) and the pure-Python `atan_stepup`
// (`silx/math/fit/functions/functions.pyx`). As with the peak models above,
// there is no background parameter.
//
// `erf`/`erfc` are not in Rust's std. silx calls the C library `erf`/`erfc`
// at full double precision (funs.c; the `_WIN32` `myerfc` fallback is the
// lower-precision NR form). The hypermet tails are `erfc(w)·exp(z)` products
// where `erfc(w)` can be 1e-16 and far below, so `erfc` needs RELATIVE
// accuracy into the deep tail — `1 - erf(x)` collapses to exactly 0 for
// `x >= ~5.9`, zeroing the tails and their LM gradients. The `sunpro_erf`
// module below vendors the fdlibm implementation (via rust-lang/libm 0.2.16,
// the musl port of FreeBSD msun `s_erf.c`) — the same code behind the libm
// `erf`/`erfc` silx links — accurate to <1 ulp over the full range, exact at
// `erf(0) = 0` / `erfc(0) = 1`, with `erfc` underflowing only past x ≈ 27.2
// exactly as libm does.
// ---------------------------------------------------------------------------

/// fdlibm `erf`/`erfc`, vendored verbatim from rust-lang/libm 0.2.16
/// `src/math/erf.rs` (the musl port of FreeBSD msun `s_erf.c`), with the
/// crate-internal float helpers inlined (`get_high_word`, `with_set_low_word`)
/// and `exp`/`fabs` mapped to `f64::exp`/`f64::abs`.
///
/// > ====================================================
/// > Copyright (C) 1993 by Sun Microsystems, Inc. All rights reserved.
/// >
/// > Developed at SunPro, a Sun Microsystems, Inc. business.
/// > Permission to use, copy, modify, and distribute this
/// > software is freely granted, provided that this notice
/// > is preserved.
/// > ====================================================
// The fdlibm decimal constants carry more digits than f64 resolves; they are
// kept verbatim from the reference (trimming them invites transcription
// error), so the excessive-precision lint is expected here.
#[allow(clippy::excessive_precision)]
mod sunpro_erf {
    const ERX: f64 = 8.45062911510467529297e-01;
    // Coefficients for approximation to erf on [0, 0.84375].
    const EFX8: f64 = 1.02703333676410069053e+00;
    const PP0: f64 = 1.28379167095512558561e-01;
    const PP1: f64 = -3.25042107247001499370e-01;
    const PP2: f64 = -2.84817495755985104766e-02;
    const PP3: f64 = -5.77027029648944159157e-03;
    const PP4: f64 = -2.37630166566501626084e-05;
    const QQ1: f64 = 3.97917223959155352819e-01;
    const QQ2: f64 = 6.50222499887672944485e-02;
    const QQ3: f64 = 5.08130628187576562776e-03;
    const QQ4: f64 = 1.32494738004321644526e-04;
    const QQ5: f64 = -3.96022827877536812320e-06;
    // Coefficients for approximation to erf in [0.84375, 1.25].
    const PA0: f64 = -2.36211856075265944077e-03;
    const PA1: f64 = 4.14856118683748331666e-01;
    const PA2: f64 = -3.72207876035701323847e-01;
    const PA3: f64 = 3.18346619901161753674e-01;
    const PA4: f64 = -1.10894694282396677476e-01;
    const PA5: f64 = 3.54783043256182359371e-02;
    const PA6: f64 = -2.16637559486879084300e-03;
    const QA1: f64 = 1.06420880400844228286e-01;
    const QA2: f64 = 5.40397917702171048937e-01;
    const QA3: f64 = 7.18286544141962662868e-02;
    const QA4: f64 = 1.26171219808761642112e-01;
    const QA5: f64 = 1.36370839120290507362e-02;
    const QA6: f64 = 1.19844998467991074170e-02;
    // Coefficients for approximation to erfc in [1.25, 1/0.35].
    const RA0: f64 = -9.86494403484714822705e-03;
    const RA1: f64 = -6.93858572707181764372e-01;
    const RA2: f64 = -1.05586262253232909814e+01;
    const RA3: f64 = -6.23753324503260060396e+01;
    const RA4: f64 = -1.62396669462573470355e+02;
    const RA5: f64 = -1.84605092906711035994e+02;
    const RA6: f64 = -8.12874355063065934246e+01;
    const RA7: f64 = -9.81432934416914548592e+00;
    const SA1: f64 = 1.96512716674392571292e+01;
    const SA2: f64 = 1.37657754143519042600e+02;
    const SA3: f64 = 4.34565877475229228821e+02;
    const SA4: f64 = 6.45387271733267880336e+02;
    const SA5: f64 = 4.29008140027567833386e+02;
    const SA6: f64 = 1.08635005541779435134e+02;
    const SA7: f64 = 6.57024977031928170135e+00;
    const SA8: f64 = -6.04244152148580987438e-02;
    // Coefficients for approximation to erfc in [1/0.35, 28].
    const RB0: f64 = -9.86494292470009928597e-03;
    const RB1: f64 = -7.99283237680523006574e-01;
    const RB2: f64 = -1.77579549177547519889e+01;
    const RB3: f64 = -1.60636384855821916062e+02;
    const RB4: f64 = -6.37566443368389627722e+02;
    const RB5: f64 = -1.02509513161107724954e+03;
    const RB6: f64 = -4.83519191608651397019e+02;
    const SB1: f64 = 3.03380607434824582924e+01;
    const SB2: f64 = 3.25792512996573918826e+02;
    const SB3: f64 = 1.53672958608443695994e+03;
    const SB4: f64 = 3.19985821950859553908e+03;
    const SB5: f64 = 2.55305040643316442583e+03;
    const SB6: f64 = 4.74528541206955367215e+02;
    const SB7: f64 = -2.24409524465858183362e+01;

    /// Top 32 bits of the IEEE-754 representation (libm `get_high_word`).
    fn get_high_word(x: f64) -> u32 {
        (x.to_bits() >> 32) as u32
    }

    /// `x` with its low 32 mantissa bits cleared (libm `with_set_low_word(x, 0)`).
    fn clear_low_word(x: f64) -> f64 {
        f64::from_bits(x.to_bits() & 0xffff_ffff_0000_0000)
    }

    fn erfc1(x: f64) -> f64 {
        let s = x.abs() - 1.0;
        let p = PA0 + s * (PA1 + s * (PA2 + s * (PA3 + s * (PA4 + s * (PA5 + s * PA6)))));
        let q = 1.0 + s * (QA1 + s * (QA2 + s * (QA3 + s * (QA4 + s * (QA5 + s * QA6)))));
        1.0 - ERX - p / q
    }

    fn erfc2(ix: u32, mut x: f64) -> f64 {
        if ix < 0x3ff40000 {
            /* |x| < 1.25 */
            return erfc1(x);
        }
        x = x.abs();
        let s = 1.0 / (x * x);
        let (r, big_s) = if ix < 0x4006db6d {
            /* |x| < 1/.35 ~ 2.85714 */
            (
                RA0 + s
                    * (RA1 + s * (RA2 + s * (RA3 + s * (RA4 + s * (RA5 + s * (RA6 + s * RA7)))))),
                1.0 + s
                    * (SA1
                        + s * (SA2
                            + s * (SA3 + s * (SA4 + s * (SA5 + s * (SA6 + s * (SA7 + s * SA8))))))),
            )
        } else {
            /* |x| > 1/.35 */
            (
                RB0 + s * (RB1 + s * (RB2 + s * (RB3 + s * (RB4 + s * (RB5 + s * RB6))))),
                1.0 + s
                    * (SB1 + s * (SB2 + s * (SB3 + s * (SB4 + s * (SB5 + s * (SB6 + s * SB7)))))),
            )
        };
        let z = clear_low_word(x);
        (-z * z - 0.5625).exp() * ((z - x) * (z + x) + r / big_s).exp() / x
    }

    /// Error function, `< 1` ulp over the full range.
    pub fn erf(x: f64) -> f64 {
        let mut ix = get_high_word(x);
        let sign = (ix >> 31) as usize;
        ix &= 0x7fffffff;
        if ix >= 0x7ff00000 {
            /* erf(nan)=nan, erf(+-inf)=+-1 */
            return 1.0 - 2.0 * (sign as f64) + 1.0 / x;
        }
        if ix < 0x3feb0000 {
            /* |x| < 0.84375 */
            if ix < 0x3e300000 {
                /* |x| < 2**-28: avoid underflow */
                return 0.125 * (8.0 * x + EFX8 * x);
            }
            let z = x * x;
            let r = PP0 + z * (PP1 + z * (PP2 + z * (PP3 + z * PP4)));
            let s = 1.0 + z * (QQ1 + z * (QQ2 + z * (QQ3 + z * (QQ4 + z * QQ5))));
            let y = r / s;
            return x + x * y;
        }
        let y = if ix < 0x40180000 {
            /* 0.84375 <= |x| < 6 */
            1.0 - erfc2(ix, x)
        } else {
            let x1p_1022 = f64::from_bits(0x0010000000000000);
            1.0 - x1p_1022
        };
        if sign != 0 { -y } else { y }
    }

    /// Complementary error function, computed directly (not `1 - erf(x)`) so
    /// large arguments keep relative precision instead of cancelling to 0.
    pub fn erfc(x: f64) -> f64 {
        let mut ix = get_high_word(x);
        let sign = (ix >> 31) as usize;
        ix &= 0x7fffffff;
        if ix >= 0x7ff00000 {
            /* erfc(nan)=nan, erfc(+-inf)=0,2 */
            return 2.0 * (sign as f64) + 1.0 / x;
        }
        if ix < 0x3feb0000 {
            /* |x| < 0.84375 */
            if ix < 0x3c700000 {
                /* |x| < 2**-56 */
                return 1.0 - x;
            }
            let z = x * x;
            let r = PP0 + z * (PP1 + z * (PP2 + z * (PP3 + z * PP4)));
            let s = 1.0 + z * (QQ1 + z * (QQ2 + z * (QQ3 + z * (QQ4 + z * QQ5))));
            let y = r / s;
            if sign != 0 || ix < 0x3fd00000 {
                /* x < 1/4 */
                return 1.0 - (x + x * y);
            }
            return 0.5 - (x - 0.5 + x * y);
        }
        if ix < 0x403c0000 {
            /* 0.84375 <= |x| < 28 */
            if sign != 0 {
                return 2.0 - erfc2(ix, x);
            } else {
                return erfc2(ix, x);
            }
        }
        let x1p_1022 = f64::from_bits(0x0010000000000000);
        if sign != 0 {
            2.0 - x1p_1022
        } else {
            x1p_1022 * x1p_1022
        }
    }
}

pub use sunpro_erf::{erf, erfc};

/// The C `sum_step*` edge scale: `denom = fwhm * sqrt(2) / (2*sqrt(2*LOG2))`,
/// i.e. `sigma * sqrt(2)`. The erf argument is `(x - centre) / denom`.
fn step_denom(fwhm: f64) -> f64 {
    fwhm * std::f64::consts::SQRT_2 / fwhm_to_sigma_factor()
}

/// Evaluate a step-down (descending error-function edge) (no background term).
///
/// `params = [height, centroid, fwhm]`. Mirrors C `sum_stepdown`:
/// `y = height * 0.5 * erfc((x - centroid) / denom)` where `denom`
/// is `step_denom`. `fwhm` is the full-width at half maximum of the step's
/// derivative (its sharpness).
pub fn stepdown_model(x: &[f64], params: &[f64]) -> Vec<f64> {
    let (height, centroid, fwhm) = (params[0], params[1], params[2]);
    let denom = step_denom(fwhm);
    x.iter()
        .map(|&xi| {
            let mut y = 0.0;
            y += height * 0.5 * erfc((xi - centroid) / denom);
            y
        })
        .collect()
}

/// Evaluate a step-up (ascending error-function edge) (no background term).
///
/// `params = [height, centroid, fwhm]`. Mirrors C `sum_stepup`:
/// `y = height * 0.5 * (1 + erf((x - centroid) / denom))`.
pub fn stepup_model(x: &[f64], params: &[f64]) -> Vec<f64> {
    let (height, centroid, fwhm) = (params[0], params[1], params[2]);
    let denom = step_denom(fwhm);
    x.iter()
        .map(|&xi| {
            let mut y = 0.0;
            y += height * 0.5 * (1.0 + erf((xi - centroid) / denom));
            y
        })
        .collect()
}

/// Evaluate a slit (a rising then falling pair of edges) (no background term).
///
/// `params = [height, position, fwhm, beamfwhm]`. Mirrors C
/// `sum_slit`: with `c1 = position - 0.5*fwhm`, `c2 = position + 0.5*fwhm` and
/// `denom = step_denom(beamfwhm)`,
/// `y = height * 0.25 * (1 + erf((x-c1)/denom)) * erfc((x-c2)/denom)`.
/// `fwhm` is the slit width; `beamfwhm` is the sharpness of its two edges.
pub fn slit_model(x: &[f64], params: &[f64]) -> Vec<f64> {
    let (height, position, fwhm, beamfwhm) = (params[0], params[1], params[2], params[3]);
    let denom = step_denom(beamfwhm);
    let c1 = position - 0.5 * fwhm;
    let c2 = position + 0.5 * fwhm;
    x.iter()
        .map(|&xi| {
            let mut y = 0.0;
            y += height * 0.25 * (1.0 + erf((xi - c1) / denom)) * erfc((xi - c2) / denom);
            y
        })
        .collect()
}

/// Evaluate an arctan step-up (no background term).
///
/// `params = [height, position, width]`. Mirrors Python
/// `atan_stepup`: `y = height * (0.5 + atan((x - position)/width)/pi)`.
/// A lower `width` yields a sharper step.
pub fn atan_stepup_model(x: &[f64], params: &[f64]) -> Vec<f64> {
    let (height, position, width) = (params[0], params[1], params[2]);
    x.iter()
        .map(|&xi| {
            let mut y = 0.0;
            y += height * (0.5 + ((xi - position) / width).atan() / std::f64::consts::PI);
            y
        })
        .collect()
}

/// Evaluate a Hypermet peak (Gaussian + short tail + long tail + step).
///
/// `params = [area, position, fwhm, st_area_r, st_slope_r, lt_area_r,
/// lt_slope_r, step_height_r]`. Mirrors C `sum_ahypermet` with all
/// four terms active (`tail_flags = 15`, silx's default `HypermetTails`). With
/// `sigma = fwhm / (2*sqrt(2*LOG2))`, `height = area / (sigma*sqrt(2*pi))` and
/// `sigma_sqrt2 = sigma*sqrt(2)`, each sample is the sum of:
///
/// - Gaussian: `height * exp(-0.5*((x-pos)/sigma)^2)`;
/// - short tail (only when `|st_slope_r| > 1e-11`, the C `fabs(slope) > epsilon`
///   guard that also avoids the `1/slope` division):
///   `(area*c1/st_slope_r) * exp(0.5*(sigma/st_slope_r)^2 + (x-pos)/st_slope_r)`
///   with `c1 = st_area_r * 0.5 * erfc((x-pos)/sigma_sqrt2 + 0.5*sigma_sqrt2/st_slope_r)`;
/// - long tail: identical to the short tail with the `lt_*` ratios;
/// - step: `step_height_r * height * 0.5 * erfc((x-pos)/sigma_sqrt2)`.
///
/// Returns zeros when `sigma == 0`: C `sum_ahypermet` returns before touching
/// `y`, which it zero-filled.
pub fn hypermet_model(x: &[f64], params: &[f64]) -> Vec<f64> {
    let area = params[0];
    let position = params[1];
    let fwhm = params[2];
    let st_area_r = params[3];
    let st_slope_r = params[4];
    let lt_area_r = params[5];
    let lt_slope_r = params[6];
    let step_height_r = params[7];

    let sigma = fwhm / fwhm_to_sigma_factor();
    if sigma == 0.0 {
        return vec![0.0; x.len()];
    }
    let sqrt2pi = (2.0 * std::f64::consts::PI).sqrt();
    let height = area / (sigma * sqrt2pi);
    let sigma_sqrt2 = sigma * std::f64::consts::SQRT_2;
    const EPSILON: f64 = 1e-11;

    x.iter()
        .map(|&xi| {
            let dx = xi - position;
            let c2 = 0.5 * dx * dx / (sigma * sigma);
            let mut y = (-c2).exp() * height;
            // Short-tail term.
            if st_slope_r.abs() > EPSILON {
                let c1 = st_area_r * 0.5 * erfc(dx / sigma_sqrt2 + 0.5 * sigma_sqrt2 / st_slope_r);
                y += (area * c1 / st_slope_r)
                    * (0.5 * (sigma / st_slope_r).powi(2) + dx / st_slope_r).exp();
            }
            // Long-tail term.
            if lt_slope_r.abs() > EPSILON {
                let c1 = lt_area_r * 0.5 * erfc(dx / sigma_sqrt2 + 0.5 * sigma_sqrt2 / lt_slope_r);
                y += (area * c1 / lt_slope_r)
                    * (0.5 * (sigma / lt_slope_r).powi(2) + dx / lt_slope_r).exp();
            }
            // Step term (`area / (sigma*sqrt2pi)` == `height`).
            y += step_height_r * height * 0.5 * erfc(dx / sigma_sqrt2);
            y
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Initial-parameter estimators.
//
// silx `estimate_height_position_fwhm` runs a peak search + strip background +
// a 4-iteration constrained micro-fit. The strip/snip background estimator and
// multi-peak search are DEFERRED; we port the single-peak analytical seed:
// background = min(y), height = max(y) - background, centroid = x[argmax],
// fwhm from the half-maximum crossing (the same shape silx ends up with for a
// single dominant peak). Area/eta conversions follow `estimate_agauss` /
// `estimate_pvoigt`.
// ---------------------------------------------------------------------------

/// Single-peak seed `(height, centroid, fwhm)` from silx's
/// `estimate_height_position_fwhm` (fittheories.py:315-455) with the default
/// config: [`estimate_multi_gaussian`] finds the peaks, and the largest one
/// seeds the model. Returns `None` if there are fewer than 3
/// points, the lengths differ, or no peak is found.
pub fn estimate_height_position_fwhm(x: &[f64], y: &[f64]) -> Option<(f64, f64, f64)> {
    estimate_height_position_fwhm_with(x, y, &FitConstraintFlags::default())
}

/// [`estimate_height_position_fwhm`] under the given `FitConfig` switches.
pub fn estimate_height_position_fwhm_with(
    x: &[f64],
    y: &[f64],
    flags: &FitConstraintFlags,
) -> Option<(f64, f64, f64)> {
    if x.len() != y.len() || x.len() < 3 {
        return None;
    }
    let search_fwhm = crate::core::peaks::guess_fwhm(y);
    let (seeds, _) =
        estimate_multi_gaussian(x, y, search_fwhm, DEFAULT_FIT_SENSITIVITY, flags).ok()?;
    largest_peak(&seeds)
}

/// The `(height, centroid, fwhm)` triple with the greatest height in a flat
/// multi-peak parameter vector (first one on ties, silx `index_largest_peak`).
fn largest_peak(seeds: &[f64]) -> Option<(f64, f64, f64)> {
    let mut best: Option<&[f64; 3]> = None;
    for peak in seeds.as_chunks::<3>().0 {
        if best.is_none_or(|b| peak[0] > b[0]) {
            best = Some(peak);
        }
    }
    best.map(|p| (p[0], p[1], p[2]))
}

/// Seed for [`gaussian_model`]: `[height, centroid, fwhm]`.
pub fn estimate_gaussian(x: &[f64], y: &[f64], flags: &FitConstraintFlags) -> Option<Vec<f64>> {
    PeakModel::Gaussian.estimate(x, y, flags)
}

/// Seed for [`gaussian_area_model`]: `[area, centroid, fwhm]`.
///
/// Area conversion mirrors silx `estimate_agauss`:
/// `area = sqrt(2*pi) * height * fwhm / (2*sqrt(2*ln2))`.
pub fn estimate_gaussian_area(
    x: &[f64],
    y: &[f64],
    flags: &FitConstraintFlags,
) -> Option<Vec<f64>> {
    PeakModel::GaussianArea.estimate(x, y, flags)
}

/// Seed for [`lorentzian_model`]: `[height, centroid, fwhm]`.
///
/// Same height/position/fwhm seed as Gaussian (silx `estimate_lorentz` reuses
/// `estimate_height_position_fwhm` without converting height).
pub fn estimate_lorentzian(x: &[f64], y: &[f64], flags: &FitConstraintFlags) -> Option<Vec<f64>> {
    PeakModel::Lorentzian.estimate(x, y, flags)
}

/// Seed for [`pseudo_voigt_model`]: `[height, centroid, fwhm, eta]`.
///
/// Eta seeds to 0.5, mirroring silx `estimate_pvoigt` (`newpar.append(0.5)`).
pub fn estimate_pseudo_voigt(x: &[f64], y: &[f64], flags: &FitConstraintFlags) -> Option<Vec<f64>> {
    PeakModel::PseudoVoigt.estimate(x, y, flags)
}

/// Seed for [`lorentzian_area_model`]: `[area, centroid, fwhm]`.
///
/// Area conversion mirrors silx `estimate_alorentz`: `area = height * fwhm * 0.5 * pi`.
pub fn estimate_lorentzian_area(
    x: &[f64],
    y: &[f64],
    flags: &FitConstraintFlags,
) -> Option<Vec<f64>> {
    PeakModel::LorentzianArea.estimate(x, y, flags)
}

/// Seed for [`split_gaussian_model`]: `[height, centroid, fwhm1, fwhm2]`.
///
/// Mirrors silx `estimate_splitgauss`: the second FWHM seeds equal to the first.
pub fn estimate_split_gaussian(
    x: &[f64],
    y: &[f64],
    flags: &FitConstraintFlags,
) -> Option<Vec<f64>> {
    PeakModel::SplitGaussian.estimate(x, y, flags)
}

/// Seed for [`split_lorentzian_model`]: `[height, centroid, fwhm1, fwhm2]`.
///
/// silx's "Split Lorentz" theory reuses `estimate_splitgauss` (fittheories
/// `THEORY`), so the seed matches [`estimate_split_gaussian`]: `fwhm2 = fwhm1`.
pub fn estimate_split_lorentzian(
    x: &[f64],
    y: &[f64],
    flags: &FitConstraintFlags,
) -> Option<Vec<f64>> {
    PeakModel::SplitLorentzian.estimate(x, y, flags)
}

/// Seed for [`pseudo_voigt_area_model`]: `[area, centroid, fwhm, eta]`.
///
/// Mirrors silx `estimate_apvoigt`, which estimates the pseudo-Voigt height seed
/// then converts it to an area assuming the area is split half/half between the
/// Lorentzian and Gaussian contributions:
/// `area = 0.5*(h*fwhm*0.5*pi) + 0.5*(h*fwhm/(2*sqrt(2*ln2)))*sqrt(2*pi)`.
/// Eta seeds to 0.5.
pub fn estimate_pseudo_voigt_area(
    x: &[f64],
    y: &[f64],
    flags: &FitConstraintFlags,
) -> Option<Vec<f64>> {
    PeakModel::AreaPseudoVoigt.estimate(x, y, flags)
}

/// Seed for [`split_pseudo_voigt_model`]:
/// `[height, centroid, fwhm1, fwhm2, eta]`.
///
/// Mirrors silx `estimate_splitpvoigt`: `fwhm2 = fwhm1` and `eta = 0.5`.
pub fn estimate_split_pseudo_voigt(
    x: &[f64],
    y: &[f64],
    flags: &FitConstraintFlags,
) -> Option<Vec<f64>> {
    PeakModel::SplitPseudoVoigt.estimate(x, y, flags)
}

/// Seed for [`split_pseudo_voigt2_model`]:
/// `[height, centroid, fwhm1, fwhm2, eta1, eta2]`.
///
/// Mirrors silx `estimate_splitpvoigt2`: `fwhm2 = fwhm1`, `eta1 = eta2 = 0.5`.
pub fn estimate_split_pseudo_voigt2(
    x: &[f64],
    y: &[f64],
    flags: &FitConstraintFlags,
) -> Option<Vec<f64>> {
    PeakModel::SplitPseudoVoigt2.estimate(x, y, flags)
}

/// `numpy.convolve(y, kernel, mode="valid")`: the kernel is applied reversed,
/// and the output length is `y.len() - kernel.len() + 1` (empty when `y` is
/// shorter than `kernel`).
fn convolve_valid(y: &[f64], kernel: &[f64]) -> Vec<f64> {
    let (n, m) = (y.len(), kernel.len());
    if n < m || m == 0 {
        return Vec::new();
    }
    (0..=n - m)
        .map(|k| (0..m).map(|j| y[k + j] * kernel[m - 1 - j]).sum())
        .collect()
}

/// Shared step-edge seed used by [`estimate_stepup`] / [`estimate_stepdown`].
///
/// silx convolves `y` with an edge-detecting kernel, rescales the derivative
/// so its peak has the data's amplitude (`y_deriv *= max(y) / max(y_deriv)`
/// when `max(y_deriv) > 0`, fittheories.py:1133-1134 / :1001-1002), then takes
/// the dominant peak of that derivative as the step centre and width. The
/// height rule differs per variant, and `use_deriv_height` selects it:
///
/// - `estimate_stepup` (fittheories.py:1150-1157) replaces the height with the
///   fitted derivative-peak height whenever it exceeds the data amplitude
///   `max(y) - min(y)` — after the rescale that fitted height is ≈ `max(y)`,
///   which wins whenever `min(y) > 0`.
/// - `estimate_stepdown` (fittheories.py:1019-1026) always keeps the data
///   amplitude (its largest-peak loop writes `data_amplitude` back even when
///   a larger derivative peak is found).
///
/// Every peak of the derivative is considered, as in silx's largest-peak loop.
fn estimate_step(
    x: &[f64],
    y: &[f64],
    kernel: &[f64],
    use_deriv_height: bool,
    flags: &FitConstraintFlags,
) -> Option<Vec<f64>> {
    if x.len() != y.len() || x.len() < 3 {
        return None;
    }
    let min_y = y.iter().copied().fold(f64::INFINITY, f64::min);
    let max_y = y.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let data_amplitude = max_y - min_y;

    let cutoff = kernel.len() / 2;
    let mut y_deriv = convolve_valid(y, kernel);
    // silx: make the derivative's peak have the same amplitude as the step
    // (fittheories.py:1133-1134).
    let max_deriv = y_deriv.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    if max_deriv > 0.0 {
        let scale = max_y / max_deriv;
        for v in &mut y_deriv {
            *v *= scale;
        }
    }
    let deriv_peaks = if y_deriv.len() >= 3 && x.len() > 2 * cutoff {
        estimate_multi_gaussian(
            &x[cutoff..x.len() - cutoff],
            &y_deriv,
            crate::core::peaks::guess_fwhm(&y_deriv),
            DEFAULT_FIT_SENSITIVITY,
            flags,
        )
        .ok()
        .map(|(seeds, _)| seeds)
        .filter(|seeds| !seeds.is_empty())
    } else {
        None
    };
    // silx's largest-peak loop: start from peak 0, then move to any later peak
    // whose fitted height exceeds the current `largest[0]` — the data
    // amplitude for stepdown (which writes it back), the previous winner's
    // fitted height for stepup.
    let (height, center, fwhm) = match deriv_peaks {
        Some(seeds) => {
            let peaks = seeds.as_chunks::<3>().0;
            let mut largest = (data_amplitude, peaks[0][1], peaks[0][2]);
            for p in peaks {
                if p[0] > largest.0 {
                    largest = (
                        if use_deriv_height {
                            p[0]
                        } else {
                            data_amplitude
                        },
                        p[1],
                        p[2],
                    );
                }
            }
            largest
        }
        None => {
            let (c, f) = step_fallback(x);
            (data_amplitude, c, f)
        }
    };
    Some(vec![height, center, fwhm])
}

/// silx no-peak fallback: centre at the middle of `x`, `fwhm = FwhmPoints * dx`
/// with the silx default `FwhmPoints = 8`.
fn step_fallback(x: &[f64]) -> (f64, f64) {
    let center = x[x.len() / 2];
    let dx = if x.len() > 1 { x[1] - x[0] } else { 1.0 };
    (center, 8.0 * dx)
}

/// Seed for [`stepup_model`]: `[height, centroid, fwhm, background]`.
///
/// Mirrors silx `estimate_stepup` (edge kernel `[0.25, 0.75, 0, -0.75, -0.25]`;
/// the seeded height is the fitted derivative-peak height — ≈ `max(y)` after
/// the rescale — whenever that exceeds `max(y) - min(y)`,
/// fittheories.py:1150-1157).
pub fn estimate_stepup(x: &[f64], y: &[f64], flags: &FitConstraintFlags) -> Option<Vec<f64>> {
    estimate_step(x, y, &[0.25, 0.75, 0.0, -0.75, -0.25], true, flags)
}

/// Seed for [`stepdown_model`]: `[height, centroid, fwhm, background]`.
///
/// Mirrors silx `estimate_stepdown` (edge kernel `[-0.25, -0.75, 0, 0.75,
/// 0.25]`; the seeded height is always the data amplitude `max(y) - min(y)`,
/// fittheories.py:1019-1026).
pub fn estimate_stepdown(x: &[f64], y: &[f64], flags: &FitConstraintFlags) -> Option<Vec<f64>> {
    estimate_step(x, y, &[-0.25, -0.75, 0.0, 0.75, 0.25], false, flags)
}

/// Seed for [`atan_stepup_model`]: `[height, position, width, background]`.
///
/// silx uses `estimate_stepup` for the arctan step (fittheories.py:1466 — the
/// same edge detection and height rule; the step fwhm seeds the arctan
/// `width`).
pub fn estimate_atan_stepup(x: &[f64], y: &[f64], flags: &FitConstraintFlags) -> Option<Vec<f64>> {
    estimate_stepup(x, y, flags)
}

/// Seed for [`slit_model`]: `[height, position, fwhm, beamfwhm, background]`.
///
/// Mirrors silx `estimate_slit`: seed the up- and down-edges to size the beam
/// sharpness, then take the slit centre/width from the half-maximum crossings
/// of the strip-background-subtracted data.
///
/// `beamfwhm` seeds as silx's exact expression `0.5 * (largestup[2] +
/// largestdown[1])` (fittheories.py:1076) — the up-step **FWHM** averaged
/// with the down-step **centre position**. silx's docstring says "average of
/// FWHM for up- and down-step" (fittheories.py:1065), but the code indexes
/// the down-step centre; the quirk is reproduced deliberately for parity.
/// It is then clamped in silx's order: `min` against `edge_distance / 10`,
/// then `max` against `range * 3 / len(x)` (fittheories.py:1077-1078).
pub fn estimate_slit(x: &[f64], y: &[f64], flags: &FitConstraintFlags) -> Option<Vec<f64>> {
    let up = estimate_stepup(x, y, flags)?; // [h, center_up, fwhm_up]
    let down = estimate_stepdown(x, y, flags)?; // [h, center_down, fwhm_down]
    let (center_up, fwhm_up) = (up[1], up[2]);
    let center_down = down[1];
    let edge_distance = (center_down - center_up).abs();

    // silx subtracts the estimation strip background, `y - self.strip_bg(y)`
    // (fittheories.py:1080).
    let strip = crate::core::background::estimation_strip_bg(y, &flags.strip);
    let y_minus_bg: Vec<f64> = y.iter().zip(&strip).map(|(&yi, &b)| yi - b).collect();
    let height = y_minus_bg.iter().copied().fold(f64::NEG_INFINITY, f64::max);

    // Slit centre/width from the half-maximum crossings of (y - background).
    let threshold = 0.5 * height;
    let first = y_minus_bg.iter().position(|&v| v >= threshold)?;
    let last = y_minus_bg.iter().rposition(|&v| v >= threshold)?;
    let position = (x[first] + x[last]) / 2.0;
    let fwhm = x[last] - x[first];

    // Beam sharpness: silx's exact `0.5 * (largestup[2] + largestdown[1])` —
    // the up FWHM averaged with the down CENTRE (fittheories.py:1076, index
    // quirk reproduced), then clamped in silx's order (:1077-1078).
    let mut beamfwhm = 0.5 * (fwhm_up + center_down);
    beamfwhm = beamfwhm.min(edge_distance / 10.0);
    let xmin = x.iter().copied().fold(f64::INFINITY, f64::min);
    let xmax = x.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    beamfwhm = beamfwhm.max((xmax - xmin) * 3.0 / x.len() as f64);

    Some(vec![height, position, fwhm, beamfwhm])
}

/// The input checks every estimator makes before it seeds anything.
fn check_estimate_input(x: &[f64], y: &[f64]) -> Result<(), FitError> {
    if x.len() != y.len() {
        return Err(FitError::LengthMismatch);
    }
    if x.len() < 3 {
        return Err(FitError::NotEnoughData);
    }
    Ok(())
}

/// Seed and constraints for [`hypermet_model`]: one `[area, position, fwhm,
/// st_area_r, st_slope_r, lt_area_r, lt_slope_r, step_height_r]` group per
/// peak found with the default search ([`estimate_hypermet_peaks`]).
pub fn estimate_hypermet(
    x: &[f64],
    y: &[f64],
    flags: &FitConstraintFlags,
) -> Result<(Vec<f64>, Vec<Constraint>), FitError> {
    let search_fwhm = crate::core::peaks::guess_fwhm(y);
    estimate_hypermet_peaks(x, y, search_fwhm, DEFAULT_FIT_SENSITIVITY, flags)
}

/// silx `estimate_ahypermet` (fittheories.py:823-980) for every peak of
/// [`estimate_multi_gaussian`].
///
/// A tail whose Gaussian area (height for the step), times `Yscaling`, is
/// under its threshold — or whose `HypermetTails` bit is clear — is seeded 0
/// and [`Constraint::Fixed`]; otherwise it is seeded at its `Initial*` ratio
/// and [`Constraint::Quoted`] to `[Min*, Max*]`. Area and FWHM are positive
/// under their switches. As in silx these constraints ignore
/// `NoConstraintsFlag`, every peak but the main (highest) one has its tail
/// ratios tied to the main peak's under `SameSlopeRatio`/`SameAreaRatio`, and
/// the quoted position window is `delta` FWHMs of the *last* peak around each
/// peak's seed (silx reuses its loop variable). `Yscaling` takes its fixed
/// value; automatic scaling counts as 1.
pub fn estimate_hypermet_peaks(
    x: &[f64],
    y: &[f64],
    search_fwhm: f64,
    sensitivity: f64,
    flags: &FitConstraintFlags,
) -> Result<(Vec<f64>, Vec<Constraint>), FitError> {
    check_estimate_input(x, y)?;
    let (seeds, seed_cons) = estimate_multi_gaussian(x, y, search_fwhm, sensitivity, flags)?;
    let npeaks = seeds.len() / 3;
    if npeaks == 0 {
        return Ok((Vec::new(), Vec::new()));
    }
    let cfg = &flags.hypermet;
    let yscaling = match flags.yscaling {
        crate::core::peaks::YScaling::Fixed(v) if v != 0.0 => v,
        _ => 1.0,
    };
    // The peak whose FWHM stays free under SameFwhm, else the highest one.
    let mut main_peak = 0;
    if !flags.no_constraints && flags.same_fwhm {
        for i in 0..npeaks {
            if !matches!(seed_cons[3 * i + 2], Constraint::Factor { .. }) {
                main_peak = i;
            }
        }
    }
    for i in 0..npeaks {
        if seeds[3 * i] > seeds[3 * main_peak] {
            main_peak = i;
        }
    }
    let enabled = |bit: u8| cfg.tails == 0 || cfg.tails & bit != 0;
    let (g_term, st_term, lt_term, step_term) = (enabled(1), enabled(2), enabled(4), enabled(8));
    let mut p = Vec::with_capacity(8 * npeaks);
    let mut c = vec![Constraint::Free; 8 * npeaks];
    for i in 0..npeaks {
        let (height, position, fwhm) = (seeds[3 * i], seeds[3 * i + 1], seeds[3 * i + 2]);
        let area = height * fwhm / fwhm_to_sigma_factor() * (2.0 * std::f64::consts::PI).sqrt();
        p.extend([area, position, fwhm]);
        let cons = &mut c[8 * i..8 * i + 8];
        if !g_term {
            cons[..3].fill(Constraint::Fixed);
        }
        let mut tail = |range: std::ops::Range<usize>, below: bool, t: &HypermetTail| {
            let slope = range.len() == 2;
            if below {
                p.extend(std::iter::repeat_n(0.0, range.len()));
                cons[range].fill(Constraint::Fixed);
            } else {
                p.push(t.initial_area_ratio);
                cons[range.start] = Constraint::Quoted {
                    min: t.min_area_ratio,
                    max: t.max_area_ratio,
                };
                if slope {
                    p.push(t.initial_slope_ratio);
                    cons[range.start + 1] = Constraint::Quoted {
                        min: t.min_slope_ratio,
                        max: t.max_slope_ratio,
                    };
                }
            }
        };
        tail(
            3..5,
            area * yscaling < cfg.short_tail.min_gauss || !st_term,
            &cfg.short_tail,
        );
        tail(
            5..7,
            area * yscaling < cfg.long_tail.min_gauss || !lt_term,
            &cfg.long_tail,
        );
        tail(
            7..8,
            height * yscaling < cfg.step_tail.min_gauss || !step_term,
            &cfg.step_tail,
        );
    }
    let tie = |reference: usize| Constraint::Factor {
        reference,
        factor: 1.0,
    };
    if g_term {
        let last_fwhm = seeds[3 * npeaks - 1];
        for i in 0..npeaks {
            if flags.positive_height_area {
                c[8 * i] = Constraint::Positive;
            }
            if flags.positive_fwhm {
                c[8 * i + 2] = Constraint::Positive;
            }
            if flags.same_fwhm && i != main_peak {
                c[8 * i + 2] = tie(8 * main_peak + 2);
            }
            if cfg.quoted_position {
                let delta = cfg.delta_position_fwhm_units * last_fwhm;
                c[8 * i + 1] = Constraint::Quoted {
                    min: p[8 * i + 1] - delta,
                    max: p[8 * i + 1] + delta,
                };
            }
        }
    }
    for i in (0..npeaks).filter(|&i| i != main_peak) {
        if cfg.same_slope_ratio {
            c[8 * i + 4] = tie(8 * main_peak + 4);
            c[8 * i + 6] = tie(8 * main_peak + 6);
        }
        if cfg.same_area_ratio {
            c[8 * i + 3] = tie(8 * main_peak + 3);
            c[8 * i + 5] = tie(8 * main_peak + 5);
        }
    }
    Ok((p, c))
}

/// Seed for [`hypermet_model`] ([`estimate_hypermet`]).
pub fn estimate_ahypermet(x: &[f64], y: &[f64], flags: &FitConstraintFlags) -> Option<Vec<f64>> {
    PeakModel::Hypermet.estimate(x, y, flags)
}

// ---------------------------------------------------------------------------
// Iterative fit models exposed through the FitFunction trait, and fit range.
// ---------------------------------------------------------------------------

/// Which fit model (peak, step, or slit) an [`IterativeFit`] fits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PeakModel {
    /// Gaussian, height parameterisation: `[height, centroid, fwhm]`.
    Gaussian,
    /// Gaussian, area parameterisation: `[area, centroid, fwhm]`.
    GaussianArea,
    /// Asymmetric (split) Gaussian: `[height, centroid, fwhm1, fwhm2]`.
    SplitGaussian,
    /// Lorentzian, height parameterisation: `[height, centroid, fwhm]`.
    Lorentzian,
    /// Lorentzian, area parameterisation: `[area, centroid, fwhm]`.
    LorentzianArea,
    /// Asymmetric (split) Lorentzian: `[height, centroid, fwhm1, fwhm2]`.
    SplitLorentzian,
    /// Pseudo-Voigt: `[height, centroid, fwhm, eta]`.
    PseudoVoigt,
    /// Pseudo-Voigt, area parameterisation: `[area, centroid, fwhm, eta]`.
    AreaPseudoVoigt,
    /// Asymmetric (split) pseudo-Voigt: `[height, centroid, fwhm1, fwhm2, eta]`.
    SplitPseudoVoigt,
    /// Asymmetric split pseudo-Voigt with per-side eta:
    /// `[height, centroid, fwhm1, fwhm2, eta1, eta2]`.
    SplitPseudoVoigt2,
    /// Step down (descending erf edge): `[height, centroid, fwhm]`.
    StepDown,
    /// Step up (ascending erf edge): `[height, centroid, fwhm]`.
    StepUp,
    /// Slit (rising then falling edges): `[height, position, fwhm, beamfwhm]`.
    Slit,
    /// Arctan step up: `[height, position, width]`.
    AtanStepUp,
    /// Hypermet (Gaussian + short tail + long tail + step): `[area, position,
    /// fwhm, st_area_r, st_slope_r, lt_area_r, lt_slope_r, step_height_r]`.
    Hypermet,
    /// Degree-2 polynomial: 3 coefficients highest-power-first (`a*x^2+b*x+c`).
    Polynomial2,
    /// Degree-3 polynomial: 4 coefficients highest-power-first.
    Polynomial3,
    /// Degree-4 polynomial: 5 coefficients highest-power-first.
    Polynomial4,
    /// Degree-5 polynomial: 6 coefficients highest-power-first.
    Polynomial5,
}

impl PeakModel {
    /// Polynomial degree for the `PolynomialN` variants, else `None`.
    fn poly_degree(self) -> Option<usize> {
        match self {
            PeakModel::Polynomial2 => Some(2),
            PeakModel::Polynomial3 => Some(3),
            PeakModel::Polynomial4 => Some(4),
            PeakModel::Polynomial5 => Some(5),
            _ => None,
        }
    }

    /// Whether the model is a sum of peaks, one parameter group per peak
    /// found by the peak search (silx's peak theories: everything but the
    /// step, slit, atan and polynomial ones).
    pub fn is_multi_peak(self) -> bool {
        !matches!(
            self,
            PeakModel::StepDown
                | PeakModel::StepUp
                | PeakModel::Slit
                | PeakModel::AtanStepUp
                | PeakModel::Polynomial2
                | PeakModel::Polynomial3
                | PeakModel::Polynomial4
                | PeakModel::Polynomial5
        )
    }

    /// The per-parameter constraints silx's estimators return for one
    /// parameter group of this model under `flags` (fittheories.py:420-452
    /// and the per-theory conversions): height/area `Positive`, centre
    /// `Quoted` to the data's x range, every FWHM `Positive`, eta
    /// `Quoted(0, 1)`; tails and polynomial coefficients stay `Free`.
    /// `NoConstraintsFlag` frees all but eta, which silx quotes regardless.
    /// [`Self::estimate_peaks`] gives the constraints of every found peak.
    pub fn estimate_constraints(
        self,
        flags: &FitConstraintFlags,
        x: &[f64],
        y: &[f64],
    ) -> Vec<Constraint> {
        if self == PeakModel::Hypermet
            && let Ok((_, c)) = estimate_hypermet(x, y, flags)
        {
            return c;
        }
        let xmin = x.iter().copied().fold(f64::INFINITY, f64::min);
        let xmax = x.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        let on = !flags.no_constraints;
        self.param_names()
            .iter()
            .map(|name| match name.as_str() {
                "Height" | "Area" | "G_Area" if on && flags.positive_height_area => {
                    Constraint::Positive
                }
                "Position" if on && flags.quoted_position && xmin <= xmax => Constraint::Quoted {
                    min: xmin,
                    max: xmax,
                },
                "FWHM" | "LowFWHM" | "HighFWHM" | "BeamFWHM" if on && flags.positive_fwhm => {
                    Constraint::Positive
                }
                "Eta" | "LowEta" | "HighEta" if flags.quoted_eta => {
                    Constraint::Quoted { min: 0.0, max: 1.0 }
                }
                _ => Constraint::Free,
            })
            .collect()
    }

    /// Initial parameters and constraints for this model (silx `estimate_*`).
    ///
    /// A multi-peak model runs the peak search once
    /// ([`estimate_multi_gaussian`]) and expands each found `(height,
    /// position, fwhm)` into the model's own parameter group, so the result
    /// holds one group per peak. Height/area is `Positive`, the centre
    /// `Quoted` to the data's x range, every FWHM `Positive` or tied to the
    /// largest peak's under `SameFwhmFlag`, eta `Quoted(0, 1)` under
    /// `QuotedEtaFlag` (even with `NoConstraintsFlag`, fittheories.py:620),
    /// and everything else `Free`. The other models give their single group.
    pub fn estimate_peaks(
        self,
        x: &[f64],
        y: &[f64],
        search_fwhm: f64,
        sensitivity: f64,
        flags: &FitConstraintFlags,
    ) -> Result<(Vec<f64>, Vec<Constraint>), FitError> {
        if self == PeakModel::Hypermet {
            return estimate_hypermet_peaks(x, y, search_fwhm, sensitivity, flags);
        }
        if !self.is_multi_peak() {
            let p = self.estimate_single(x, y, flags)?;
            let cons = self.estimate_constraints(flags, x, y);
            return Ok((p, cons));
        }
        check_estimate_input(x, y)?;
        let (triples, tcons) = estimate_multi_gaussian(x, y, search_fwhm, sensitivity, flags)?;
        let names = self.param_names();
        let g = names.len();
        let peaks = triples.len() / 3;
        let mut params = Vec::with_capacity(g * peaks);
        let mut cons = Vec::with_capacity(g * peaks);
        for k in 0..peaks {
            let (h, c, f) = (triples[3 * k], triples[3 * k + 1], triples[3 * k + 2]);
            params.extend(self.peak_group(h, c, f));
            for (j, name) in names.iter().enumerate() {
                cons.push(match name.as_str() {
                    "Height" | "Area" => tcons[3 * k],
                    "Position" => tcons[3 * k + 1],
                    "FWHM" | "LowFWHM" | "HighFWHM" => match tcons[3 * k + 2] {
                        // The tie points at the same parameter of the
                        // largest peak, whose group is `g` long.
                        Constraint::Factor { reference, factor } => Constraint::Factor {
                            reference: g * ((reference - 2) / 3) + j,
                            factor,
                        },
                        other => other,
                    },
                    "Eta" | "LowEta" | "HighEta" if flags.quoted_eta => {
                        Constraint::Quoted { min: 0.0, max: 1.0 }
                    }
                    _ => Constraint::Free,
                });
            }
        }
        Ok((params, cons))
    }

    /// One peak's parameter group from the searched `(height, position,
    /// fwhm)`: silx `estimate_agauss`/`alorentz`/`apvoigt` convert the height
    /// to an area, the split models start both widths equal, eta starts 0.5.
    fn peak_group(self, h: f64, c: f64, f: f64) -> Vec<f64> {
        let pi = std::f64::consts::PI;
        match self {
            PeakModel::GaussianArea => {
                vec![(2.0 * pi).sqrt() * h * f / fwhm_to_sigma_factor(), c, f]
            }
            PeakModel::LorentzianArea => vec![h * f * 0.5 * pi, c, f],
            PeakModel::AreaPseudoVoigt => {
                let lorentz = h * f * 0.5 * pi;
                let gauss = (h * f / fwhm_to_sigma_factor()) * (2.0 * pi).sqrt();
                vec![0.5 * lorentz + 0.5 * gauss, c, f, 0.5]
            }
            PeakModel::PseudoVoigt => vec![h, c, f, 0.5],
            PeakModel::SplitGaussian | PeakModel::SplitLorentzian => vec![h, c, f, f],
            PeakModel::SplitPseudoVoigt => vec![h, c, f, f, 0.5],
            PeakModel::SplitPseudoVoigt2 => vec![h, c, f, f, 0.5, 0.5],
            _ => vec![h, c, f],
        }
    }

    /// Display name for this model.
    pub fn name(self) -> &'static str {
        match self {
            PeakModel::Gaussian => "Gaussians",
            PeakModel::GaussianArea => "Area Gaussians",
            PeakModel::SplitGaussian => "Split Gaussian",
            PeakModel::Lorentzian => "Lorentz",
            PeakModel::LorentzianArea => "Area Lorentz",
            PeakModel::SplitLorentzian => "Split Lorentz",
            PeakModel::PseudoVoigt => "Pseudo-Voigt Line",
            PeakModel::AreaPseudoVoigt => "Area Pseudo-Voigt",
            PeakModel::SplitPseudoVoigt => "Split Pseudo-Voigt",
            PeakModel::SplitPseudoVoigt2 => "Split Pseudo-Voigt 2",
            PeakModel::StepDown => "Step Down",
            PeakModel::StepUp => "Step Up",
            PeakModel::Slit => "Slit",
            PeakModel::AtanStepUp => "Atan",
            PeakModel::Hypermet => "Hypermet",
            PeakModel::Polynomial2 => "Degree 2 Polynomial",
            PeakModel::Polynomial3 => "Degree 3 Polynomial",
            PeakModel::Polynomial4 => "Degree 4 Polynomial",
            PeakModel::Polynomial5 => "Degree 5 Polynomial",
        }
    }

    /// Parameter names for this model, in parameter-vector order.
    pub fn param_names(self) -> Vec<String> {
        let owned = |s: &str| s.to_string();
        match self {
            PeakModel::Gaussian => vec![owned("Height"), owned("Position"), owned("FWHM")],
            PeakModel::GaussianArea => vec![owned("Area"), owned("Position"), owned("FWHM")],
            PeakModel::SplitGaussian | PeakModel::SplitLorentzian => vec![
                owned("Height"),
                owned("Position"),
                owned("LowFWHM"),
                owned("HighFWHM"),
            ],
            PeakModel::Lorentzian => vec![owned("Height"), owned("Position"), owned("FWHM")],
            PeakModel::LorentzianArea => vec![owned("Area"), owned("Position"), owned("FWHM")],
            PeakModel::PseudoVoigt => vec![
                owned("Height"),
                owned("Position"),
                owned("FWHM"),
                owned("Eta"),
            ],
            PeakModel::AreaPseudoVoigt => {
                vec![
                    owned("Area"),
                    owned("Position"),
                    owned("FWHM"),
                    owned("Eta"),
                ]
            }
            PeakModel::SplitPseudoVoigt => vec![
                owned("Height"),
                owned("Position"),
                owned("LowFWHM"),
                owned("HighFWHM"),
                owned("Eta"),
            ],
            PeakModel::SplitPseudoVoigt2 => vec![
                owned("Height"),
                owned("Position"),
                owned("LowFWHM"),
                owned("HighFWHM"),
                owned("LowEta"),
                owned("HighEta"),
            ],
            PeakModel::StepDown | PeakModel::StepUp => {
                vec![owned("Height"), owned("Position"), owned("FWHM")]
            }
            PeakModel::Slit => vec![
                owned("Height"),
                owned("Position"),
                owned("FWHM"),
                owned("BeamFWHM"),
            ],
            PeakModel::AtanStepUp => vec![owned("Height"), owned("Position"), owned("Width")],
            PeakModel::Hypermet => vec![
                owned("G_Area"),
                owned("Position"),
                owned("FWHM"),
                owned("ST_Area"),
                owned("ST_Slope"),
                owned("LT_Area"),
                owned("LT_Slope"),
                owned("Step_H"),
            ],
            PeakModel::Polynomial2
            | PeakModel::Polynomial3
            | PeakModel::Polynomial4
            | PeakModel::Polynomial5 => {
                // Highest-power-first coefficient labels a, b, c, … (numpy
                // `poly1d` order): `degree + 1` of them. The polynomial absorbs
                // the baseline, so there is no trailing background parameter.
                let degree = self.poly_degree().expect("polynomial variant");
                (0..=degree)
                    .map(|i| ((b'a' + i as u8) as char).to_string())
                    .collect()
            }
        }
    }

    /// Whether `n` parameters make a whole number of groups (at least one)
    /// for this model.
    pub(crate) fn fits_parameter_count(self, n: usize) -> bool {
        let g = self.param_names().len();
        n >= g && (!self.is_multi_peak() || n.is_multiple_of(g))
    }

    /// Parameter names for a vector of `n` parameters: a multi-peak model's
    /// group names repeat per peak with the 1-based peak number appended
    /// (silx `Height1`, `Position1`, ..., `Height2`, ...).
    pub fn param_names_for(self, n: usize) -> Vec<String> {
        let group = self.param_names();
        if !self.is_multi_peak() {
            return group;
        }
        (0..n / group.len())
            .flat_map(|k| group.iter().map(move |name| format!("{name}{}", k + 1)))
            .collect()
    }

    /// Evaluate this model over `x` with the given parameter vector: the sum
    /// of one kernel per peak group for a multi-peak model.
    pub fn eval(self, x: &[f64], params: &[f64]) -> Vec<f64> {
        if !self.is_multi_peak() {
            return self.eval_group(x, params);
        }
        let mut y = vec![0.0; x.len()];
        for group in params.chunks_exact(self.param_names().len()) {
            for (acc, v) in y.iter_mut().zip(self.eval_group(x, group)) {
                *acc += v;
            }
        }
        y
    }

    /// The kernel of one parameter group.
    fn eval_group(self, x: &[f64], params: &[f64]) -> Vec<f64> {
        match self {
            PeakModel::Gaussian => gaussian_model(x, params),
            PeakModel::GaussianArea => gaussian_area_model(x, params),
            PeakModel::SplitGaussian => split_gaussian_model(x, params),
            PeakModel::Lorentzian => lorentzian_model(x, params),
            PeakModel::LorentzianArea => lorentzian_area_model(x, params),
            PeakModel::SplitLorentzian => split_lorentzian_model(x, params),
            PeakModel::PseudoVoigt => pseudo_voigt_model(x, params),
            PeakModel::AreaPseudoVoigt => pseudo_voigt_area_model(x, params),
            PeakModel::SplitPseudoVoigt => split_pseudo_voigt_model(x, params),
            PeakModel::SplitPseudoVoigt2 => split_pseudo_voigt2_model(x, params),
            PeakModel::StepDown => stepdown_model(x, params),
            PeakModel::StepUp => stepup_model(x, params),
            PeakModel::Slit => slit_model(x, params),
            PeakModel::AtanStepUp => atan_stepup_model(x, params),
            PeakModel::Hypermet => hypermet_model(x, params),
            // silx `poly` theory: `numpy.poly1d(params)(x)`, coefficients
            // highest-power-first.
            PeakModel::Polynomial2
            | PeakModel::Polynomial3
            | PeakModel::Polynomial4
            | PeakModel::Polynomial5 => crate::core::background::poly_eval(params, x),
        }
    }

    /// Estimate an initial parameter vector for this model from the data,
    /// with the default peak search ([`Self::estimate_peaks`]).
    pub fn estimate(self, x: &[f64], y: &[f64], flags: &FitConstraintFlags) -> Option<Vec<f64>> {
        let search_fwhm = crate::core::peaks::guess_fwhm(y);
        self.estimate_peaks(x, y, search_fwhm, DEFAULT_FIT_SENSITIVITY, flags)
            .ok()
            .map(|(p, _)| p)
    }

    /// The step, slit and polynomial estimators (one group, no peak search).
    fn estimate_single(
        self,
        x: &[f64],
        y: &[f64],
        flags: &FitConstraintFlags,
    ) -> Result<Vec<f64>, FitError> {
        check_estimate_input(x, y)?;
        let seed = match self {
            PeakModel::StepDown => estimate_stepdown(x, y, flags),
            PeakModel::StepUp => estimate_stepup(x, y, flags),
            PeakModel::Slit => estimate_slit(x, y, flags),
            PeakModel::AtanStepUp => estimate_atan_stepup(x, y, flags),
            // silx `estimate_poly`: `numpy.polyfit(x, y, degree)`, coefficients
            // highest-power-first (exact least-squares; the LM then confirms it).
            PeakModel::Polynomial2
            | PeakModel::Polynomial3
            | PeakModel::Polynomial4
            | PeakModel::Polynomial5 => {
                let degree = self.poly_degree().expect("polynomial variant");
                crate::core::background::polyfit(x, y, degree)
            }
            _ => unreachable!("multi-peak models estimate through estimate_peaks"),
        };
        // Past the input check, only a zero or non-finite polyfit column, or no
        // slit sample at half height, leaves no seed.
        seed.ok_or(FitError::SingularMatrix)
    }
}

/// Outcome of an iterative peak fit: the [`FitResult`] plus the solver
/// diagnostics needed for a results table (errors + reduced chi-square).
#[derive(Debug, Clone)]
pub struct IterativeFitResult {
    /// The fitted curve and parameters (compatible with the simple fitters).
    pub fit: FitResult,
    /// Full solver output (covariance, chi-square, iteration counts).
    pub solver: LeastSqResult,
}

impl IterativeFitResult {
    /// Per-parameter standard errors (`sqrt(diag(covariance))`).
    pub fn std_errors(&self) -> Vec<f64> {
        self.solver.std_errors()
    }

    /// Per-parameter uncertainties propagated through the fit constraints —
    /// what silx's FitWidget shows in its sigma column (fitmanager.py:904-909,
    /// `infodict["uncertainties"]`). Identical to [`Self::std_errors`] for an
    /// unconstrained fit; diverges under QUOTED/FIXED/FACTOR/DELTA/SUM.
    pub fn uncertainties(&self) -> &[f64] {
        &self.solver.uncertainties
    }

    /// [`LeastSqResult::reduced_chisq`].
    pub fn reduced_chisq(&self) -> f64 {
        self.solver.reduced_chisq
    }
}

/// An iterative (Levenberg-Marquardt) peak fitter for one [`PeakModel`].
///
/// Estimates initial parameters with [`PeakModel::estimate`], then refines them
/// with [`leastsq`]. The [`FitFunction`] impl returns the refined [`FitResult`];
/// use [`IterativeFit::fit_full`] to also obtain the covariance / chi-square.
pub struct IterativeFit {
    /// The peak model fitted by this instance.
    pub model: PeakModel,
    /// Maximum LM iterations (defaults to [`DEFAULT_MAX_ITER`]).
    pub max_iter: usize,
    /// Relative chi-square stop threshold (defaults to [`DEFAULT_DELTACHI`]).
    pub deltachi: f64,
    /// Per-sample uncertainties of the data passed to the fit (silx
    /// `sigmay`): the least-squares weights are `1/sigma²`, a zero sigma
    /// weighs as 1. `None` weighs every sample as 1.
    pub sigma: Option<Vec<f64>>,
    /// Estimation switches the seed is computed under (silx `FitConfig`).
    pub flags: FitConstraintFlags,
}

impl IterativeFit {
    /// Create an iterative fitter for `model` with silx default iteration
    /// controls.
    pub fn new(model: PeakModel) -> Self {
        Self {
            model,
            max_iter: DEFAULT_MAX_ITER,
            deltachi: DEFAULT_DELTACHI,
            sigma: None,
            flags: FitConstraintFlags::default(),
        }
    }

    /// Seed the fit under the estimation switches `flags`.
    pub fn with_flags(mut self, flags: FitConstraintFlags) -> Self {
        self.flags = flags;
        self
    }

    /// Weight the fit by the per-sample uncertainties `sigma` (silx `sigmay`).
    pub fn with_sigma(mut self, sigma: Vec<f64>) -> Self {
        self.sigma = Some(sigma);
        self
    }

    /// Fit and return the full solver diagnostics (covariance, chi-square).
    pub fn fit_full(&self, x: &[f64], y: &[f64]) -> Option<IterativeFitResult> {
        self.fit_full_weighted(x, y, self.sigma.as_deref())
    }

    fn fit_full_weighted(
        &self,
        x: &[f64],
        y: &[f64],
        sigma: Option<&[f64]>,
    ) -> Option<IterativeFitResult> {
        let p0 = self.model.estimate(x, y, &self.flags)?;
        let model = self.model;
        let solver = leastsq(
            |xx, pp| model.eval(xx, pp),
            x,
            y,
            &p0,
            // Widget-path fits use the central-difference Jacobian, as every
            // FitManager.runfit does (fitmanager.py:897, left_derivative=True).
            SolverOptions {
                max_iter: self.max_iter,
                deltachi: self.deltachi,
                sigma,
                left_derivative: true,
            },
        )
        .ok()?;
        let y_fit = self.model.eval(x, &solver.parameters);
        let fit = FitResult {
            y_fit,
            parameters: solver.parameters.clone(),
            param_names: self.model.param_names_for(solver.parameters.len()),
        };
        Some(IterativeFitResult { fit, solver })
    }
}

impl FitFunction for IterativeFit {
    fn name(&self) -> &str {
        self.model.name()
    }

    /// Fits with the model's own [`IterativeFit::sigma`], if any.
    fn fit(&self, x: &[f64], y: &[f64]) -> Option<FitResult> {
        self.fit_full(x, y).map(|r| r.fit)
    }

    fn fit_weighted(&self, x: &[f64], y: &[f64], sigma: Option<&[f64]>) -> Option<FitResult> {
        self.fit_full_weighted(x, y, sigma).map(|r| r.fit)
    }
}

/// Fit `model` to only the data points whose `x` falls within `[xmin, xmax]`
/// (inclusive), mirroring silx `FitWidget` xmin/xmax range restriction.
///
/// Points outside the range are dropped before fitting, so they cannot
/// influence the fitted parameters; the model's `sigma`, when set, is aligned
/// with `xs` and restricted the same way. `xmin`/`xmax` may be given in any order.
/// Returns `None` if fewer than 3 points remain in range.
pub fn fit_in_range(
    xs: &[f64],
    ys: &[f64],
    xmin: f64,
    xmax: f64,
    model: &IterativeFit,
) -> Option<IterativeFitResult> {
    if xs.len() != ys.len() {
        return None;
    }
    let (lo, hi) = if xmin <= xmax {
        (xmin, xmax)
    } else {
        (xmax, xmin)
    };
    if model.sigma.as_ref().is_some_and(|s| s.len() != xs.len()) {
        return None;
    }
    let mut xr = Vec::new();
    let mut yr = Vec::new();
    let mut sr = Vec::new();
    for (i, (&xi, &yi)) in xs.iter().zip(ys.iter()).enumerate() {
        if xi >= lo && xi <= hi {
            xr.push(xi);
            yr.push(yi);
            if let Some(s) = &model.sigma {
                sr.push(s[i]);
            }
        }
    }
    if xr.len() < 3 {
        return None;
    }
    model.fit_full_weighted(&xr, &yr, model.sigma.is_some().then_some(sr.as_slice()))
}

// ---------------------------------------------------------------------------
// Multi-peak (simultaneous) Gaussian fitting.
//
// Ports silx `fittheories.estimate_height_position_fwhm` + `functions.sum_gauss`
// (C `sum_gauss`): locate N peaks with `peak_search`, seed one (height, centre,
// FWHM) triple per peak, and fit them all at once with the constrained solver.
// This composes `peak_search` and `leastsq_constrained` into the multi-peak fit
// that `IterativeFit` (single peak) does not provide.
// ---------------------------------------------------------------------------

/// Sum of `N` Gaussians (silx `functions.sum_gauss` / C `sum_gauss`).
///
/// `params` is a flat vector of `(height, centroid, fwhm)` triples — one per
/// peak, with **no** background term. `y(x) = Σ_k height_k · exp(-0.5·((x −
/// centroid_k)/sigma_k)²)`, `sigma = fwhm / (2·√(2·ln2))`, with the C far-tail
/// guard skipping terms where `(x − centroid)/sigma > 20`. A trailing partial
/// triple (length not a multiple of 3) is ignored, as silx requires a multiple
/// of 3.
pub fn multi_gaussian_model(x: &[f64], params: &[f64]) -> Vec<f64> {
    gaussian_model(x, params)
}

/// One hypermet tail's seeds and bounds (`Initial*`/`Min*`/`Max*` keys of
/// silx `DEFAULT_CONFIG`, fittheories.py:112-134).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HypermetTail {
    /// Gaussian area (height for the step) in counts, scaled by `Yscaling`,
    /// below which the tail is zeroed and fixed.
    pub min_gauss: f64,
    pub initial_area_ratio: f64,
    pub min_area_ratio: f64,
    pub max_area_ratio: f64,
    /// Slope ratio; unused by the step tail.
    pub initial_slope_ratio: f64,
    pub min_slope_ratio: f64,
    pub max_slope_ratio: f64,
}

/// The hypermet keys of silx's fit configuration.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HypermetConfig {
    /// `HypermetTails` bit mask: 1 gaussian, 2 short tail, 4 long tail, 8 step
    /// (0 enables all four).
    pub tails: u8,
    pub short_tail: HypermetTail,
    pub long_tail: HypermetTail,
    /// The step tail reuses [`HypermetTail`]: `min_gauss` is the height
    /// threshold and the area-ratio fields hold its height ratio.
    pub step_tail: HypermetTail,
    /// `HypermetQuotedPositionFlag`: position within `delta` FWHMs of its seed.
    pub quoted_position: bool,
    /// `DeltaPositionFwhmUnits`.
    pub delta_position_fwhm_units: f64,
    /// `SameSlopeRatioFlag`: every other peak's tail slope ratios follow the
    /// main peak's.
    pub same_slope_ratio: bool,
    /// `SameAreaRatioFlag`: every other peak's tail area ratios follow the
    /// main peak's.
    pub same_area_ratio: bool,
}

impl Default for HypermetConfig {
    fn default() -> Self {
        Self {
            tails: 15,
            short_tail: HypermetTail {
                min_gauss: 50000.0,
                initial_area_ratio: 0.050,
                min_area_ratio: 0.0010,
                max_area_ratio: 0.100,
                initial_slope_ratio: 0.70,
                min_slope_ratio: 0.50,
                max_slope_ratio: 2.00,
            },
            long_tail: HypermetTail {
                min_gauss: 1000.0,
                initial_area_ratio: 0.050,
                min_area_ratio: 0.010,
                max_area_ratio: 0.300,
                initial_slope_ratio: 20.0,
                min_slope_ratio: 5.0,
                max_slope_ratio: 50.0,
            },
            step_tail: HypermetTail {
                min_gauss: 5000.0,
                initial_area_ratio: 0.002,
                min_area_ratio: 0.0001,
                max_area_ratio: 0.0100,
                initial_slope_ratio: 0.0,
                min_slope_ratio: 0.0,
                max_slope_ratio: 0.0,
            },
            quoted_position: true,
            delta_position_fwhm_units: 0.5,
            same_slope_ratio: true,
            same_area_ratio: true,
        }
    }
}

/// Constraint switches of silx's fit configuration (`FitTheories.config`,
/// fittheories.py:95-108) that shape the multi-peak Gaussian estimate.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FitConstraintFlags {
    /// `NoConstraintsFlag`: every parameter is left free.
    pub no_constraints: bool,
    /// `PositiveHeightAreaFlag`: peak heights kept positive.
    pub positive_height_area: bool,
    /// `PositiveFwhmFlag`: peak FWHMs kept positive.
    pub positive_fwhm: bool,
    /// `SameFwhmFlag`: every peak's FWHM is tied to the largest peak's.
    pub same_fwhm: bool,
    /// `QuotedPositionFlag`: peak centres confined to the data x range.
    pub quoted_position: bool,
    /// `ForcePeakPresence`: seed the global maximum when the search finds none.
    pub force_peak_presence: bool,
    /// `QuotedEtaFlag`: pseudo-Voigt eta kept within `[0, 1]` (applies even
    /// with `no_constraints`, fittheories.py:620).
    pub quoted_eta: bool,
    /// Strip background subtracted before seeding (`StripBackgroundFlag`,
    /// `SmoothingFlag`, `StripWidth`, ...).
    pub strip: crate::core::background::EstimationStrip,
    /// `AutoScaling` / `Yscaling` applied to the array before the peak search.
    pub yscaling: crate::core::peaks::YScaling,
    /// Hypermet tail thresholds, bounds and position window.
    pub hypermet: HypermetConfig,
}

impl Default for FitConstraintFlags {
    fn default() -> Self {
        Self {
            no_constraints: false,
            positive_height_area: true,
            positive_fwhm: true,
            same_fwhm: false,
            quoted_position: false,
            force_peak_presence: true,
            quoted_eta: false,
            strip: Default::default(),
            yscaling: Default::default(),
            hypermet: Default::default(),
        }
    }
}

/// Estimate initial parameters and fit constraints for a multi-peak Gaussian fit
/// (silx `estimate_height_position_fwhm`, default config).
///
/// Locates peaks with the edge-padded
/// [`padded_peak_search`](crate::core::peaks::padded_peak_search) — the search
/// silx's theory estimators use (`FitTheories.peak_search`,
/// fittheories.py:280-313; `search_fwhm` floored at 3, `sensitivity` floored
/// at 1; falls back to the global maximum when none are found, silx
/// `ForcePeakPresence`). Seeds each
/// peak as `(y[peak] − bg[peak], x[peak], 5·|xspan|/n)`, refines the seeds with
/// a quick 4-iteration constrained fit (height/FWHM positive, centre quoted to
/// ±½ of the `search_fwhm`-sample x-width) against `y − bg`, and returns the
/// refined seeds together with the final per-parameter constraints (height &
/// FWHM `Positive`, centre `Free` — silx default
/// `PositiveHeightAreaFlag`/`PositiveFwhmFlag` on, `QuotedPositionFlag` off).
///
/// `bg` is the default strip background
/// ([`estimation_strip_bg`](crate::core::background::estimation_strip_bg)):
/// silx `DEFAULT_CONFIG` has `StripBackgroundFlag: True` and
/// `SmoothingFlag: True` (fittheories.py:142-147), so every theory estimation
/// computes `bg = self.strip_bg(y)` (:332), seeds heights `y[peak] − bg[peak]`
/// (:374/:378), picks the `ForcePeakPresence` fallback from `y − bg`
/// (:361-364), and refines against `yw = y − bg` (:386-387). The peak SEARCH
/// itself runs on raw `y` (:356), and the final fit does too — the strip
/// affects estimation only. Returns `None` for empty or length-mismatched
/// input, or when no peak can be seeded.
pub fn estimate_multi_gaussian(
    x: &[f64],
    y: &[f64],
    search_fwhm: f64,
    sensitivity: f64,
    flags: &FitConstraintFlags,
) -> Result<(Vec<f64>, Vec<Constraint>), FitError> {
    let npoints = y.len();
    if npoints == 0 {
        return Err(FitError::NotEnoughData);
    }
    if x.len() != npoints {
        return Err(FitError::LengthMismatch);
    }
    let search_fwhm = search_fwhm.max(3.0);
    let search_sens = sensitivity.max(1.0);

    // Default strip background (fittheories.py:332): seeds, the forced-peak
    // pick, and the quick refine are all baseline-corrected; the peak search
    // and the caller's final fit see raw `y`.
    let bg = crate::core::background::estimation_strip_bg(y, &flags.strip);

    let found = crate::core::peaks::padded_peak_search(y, search_fwhm, search_sens, flags.yscaling);
    let peaks: Vec<usize> = if found.is_empty() {
        if !flags.force_peak_presence {
            // silx returns no parameters (an empty table), not an error.
            return Ok((Vec::new(), Vec::new()));
        }
        // silx ForcePeakPresence: the (first) global maximum of `y − bg`
        // (fittheories.py:361-364).
        let delta: Vec<f64> = y.iter().zip(bg.iter()).map(|(&a, &b)| a - b).collect();
        let maxv = delta.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        vec![
            delta
                .iter()
                .position(|&v| v == maxv)
                .ok_or(FitError::NonFinite)?,
        ]
    } else {
        found.iter().map(|p| p.index).collect()
    };

    // silx seeds FWHM as 5 sampling intervals (in x units).
    let sig = 5.0 * (x[npoints - 1] - x[0]).abs() / npoints as f64;
    let mut param: Vec<f64> = Vec::with_capacity(peaks.len() * 3);
    let mut index_largest = 0usize;
    let mut height_largest = f64::NEG_INFINITY;
    for (k, &pi) in peaks.iter().enumerate() {
        // Baseline-corrected seed height (fittheories.py:374/:378).
        let height = y[pi] - bg[pi];
        // silx zeroes a near-zero position only for the first peak.
        let pos = if k == 0 && x[pi].abs() < 1.0e-16 {
            0.0
        } else {
            x[pi]
        };
        param.push(height);
        param.push(pos);
        param.push(sig);
        if height > height_largest {
            height_largest = height;
            index_largest = k;
        }
    }

    // Preliminary constraints for the quick refine: height & FWHM positive,
    // centre quoted around its seed.
    let sf = search_fwhm as usize;
    let (fwhmx, use_fwhmx) = if x.len() > sf {
        ((x[sf] - x[0]).abs(), true)
    } else {
        (0.0, false)
    };
    let xmin = x.iter().copied().fold(f64::INFINITY, f64::min);
    let xmax = x.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let mut prelim: Vec<Constraint> = Vec::with_capacity(param.len());
    for k in 0..peaks.len() {
        let pos = param[3 * k + 1];
        prelim.push(Constraint::Positive);
        if use_fwhmx && fwhmx > 0.0 {
            prelim.push(Constraint::Quoted {
                min: pos - 0.5 * fwhmx,
                max: pos + 0.5 * fwhmx,
            });
        } else if xmax > xmin {
            prelim.push(Constraint::Quoted {
                min: xmin,
                max: xmax,
            });
        } else {
            prelim.push(Constraint::Free);
        }
        prelim.push(Constraint::Positive);
    }

    // Quick 4-iteration refine against the background-subtracted signal
    // `yw = y − bg` (fittheories.py:386-387); fall back to the raw seeds.
    // Forward Jacobian: the estimation micro-fit calls leastsq with silx's
    // default derivative mode (fittheories.py:411-419), unlike the runfit path.
    let yw: Vec<f64> = y.iter().zip(bg.iter()).map(|(&a, &b)| a - b).collect();
    let refined = leastsq_constrained(
        multi_gaussian_model,
        x,
        &yw,
        &param,
        &prelim,
        SolverOptions {
            max_iter: 4,
            deltachi: DEFAULT_DELTACHI,
            sigma: None,
            left_derivative: false,
        },
    );
    let fittedpar = match refined {
        Ok(r) => r.parameters,
        // silx lets the LinAlgError of the refine's `inv` escape.
        Err(FitError::SingularMatrix) => return Err(FitError::SingularMatrix),
        Err(_) => param,
    };

    // Final constraints from the config flags (fittheories.py:420-452).
    let mut cons: Vec<Constraint> = Vec::with_capacity(fittedpar.len());
    for k in 0..peaks.len() {
        let on = !flags.no_constraints;
        cons.push(if on && flags.positive_height_area {
            Constraint::Positive
        } else {
            Constraint::Free
        });
        cons.push(if on && flags.quoted_position {
            Constraint::Quoted {
                min: xmin,
                max: xmax,
            }
        } else {
            Constraint::Free
        });
        cons.push(if on && flags.same_fwhm && k != index_largest {
            Constraint::Factor {
                reference: 3 * index_largest + 2,
                factor: 1.0,
            }
        } else if on && flags.positive_fwhm {
            Constraint::Positive
        } else {
            Constraint::Free
        });
    }

    Ok((fittedpar, cons))
}

/// Fit a sum of Gaussians to `(x, y)`, discovering the peaks automatically
/// (silx `FitManager` multi-peak Gaussian fit).
///
/// Seeds the peaks with [`estimate_multi_gaussian`] then runs the full
/// constrained Levenberg-Marquardt fit ([`leastsq_constrained`]) over all peaks
/// simultaneously. The returned [`LeastSqResult::parameters`] is the flat
/// `(height, centroid, fwhm)` triple vector accepted by [`multi_gaussian_model`].
/// Returns `None` when no peak can be seeded or the solver fails. Background is
/// the caller's responsibility (see [`crate::core::background`]).
pub fn fit_multi_gaussian(
    x: &[f64],
    y: &[f64],
    search_fwhm: f64,
    sensitivity: f64,
    flags: &FitConstraintFlags,
    opts: SolverOptions<'_>,
) -> Option<LeastSqResult> {
    fit_multi_gaussian_full(x, y, search_fwhm, sensitivity, flags, opts).map(|r| r.solver)
}

/// Run the multi-peak Gaussian fit ([`fit_multi_gaussian`]) and package it as an
/// [`IterativeFitResult`] for display.
///
/// The fitted curve is [`multi_gaussian_model`] evaluated over the located
/// peaks; the parameter vector is the flat `(height, centre, fwhm)` triples;
/// the per-peak names are `Height i` / `Center i` / `FWHM i` (1-based); and the
/// solver covariance / chi-square come straight from the constrained solve.
/// Returns `None` when no peak is seeded or the solver fails.
pub fn fit_multi_gaussian_full(
    x: &[f64],
    y: &[f64],
    search_fwhm: f64,
    sensitivity: f64,
    flags: &FitConstraintFlags,
    opts: SolverOptions<'_>,
) -> Option<IterativeFitResult> {
    let (seeds, cons) = estimate_multi_gaussian(x, y, search_fwhm, sensitivity, flags).ok()?;
    fit_multi_gaussian_from(x, y, &seeds, &cons, opts)
}

/// [`fit_multi_gaussian_full`] from explicit `(height, centre, fwhm)` triples
/// `p0` under per-parameter `constraints` (silx `runfit` on the parameter
/// table). The single owner of the multi-peak constrained fit. `None` on a
/// length mismatch or solver failure.
pub fn fit_multi_gaussian_from(
    x: &[f64],
    y: &[f64],
    p0: &[f64],
    constraints: &[Constraint],
    opts: SolverOptions<'_>,
) -> Option<IterativeFitResult> {
    fit_peak_from(PeakModel::Gaussian, x, y, p0, constraints, opts).ok()
}

/// Fit a single [`PeakModel`] from explicit initial parameters `p0` under
/// per-parameter [`Constraint`]s (silx FitWidget parameter table → editable
/// values + constraint codes feeding `leastsq_constrained`).
///
/// `p0` and `constraints` must each have exactly one entry per model parameter
/// (the order of [`PeakModel::param_names`]). Returns `None` on a length
/// mismatch or solver failure. This is the single owner of the
/// constrained-fit-from-`p0` path; [`fit_peak_constrained`] estimates `p0` and
/// delegates here.
pub fn fit_peak_from(
    model: PeakModel,
    x: &[f64],
    y: &[f64],
    p0: &[f64],
    constraints: &[Constraint],
    opts: SolverOptions<'_>,
) -> Result<IterativeFitResult, FitError> {
    if constraints.len() != p0.len() || !model.fits_parameter_count(p0.len()) {
        return Err(FitError::LengthMismatch);
    }
    let solver = leastsq_constrained(
        |xx, pp| model.eval(xx, pp),
        x,
        y,
        p0,
        constraints,
        // FitWidget parameter-table fits run through FitManager.runfit:
        // central-difference Jacobian (fitmanager.py:897).
        SolverOptions {
            left_derivative: true,
            ..opts
        },
    )?;
    let y_fit = model.eval(x, &solver.parameters);
    let fit = FitResult {
        y_fit,
        parameters: solver.parameters.clone(),
        param_names: model.param_names_for(solver.parameters.len()),
    };
    Ok(IterativeFitResult { fit, solver })
}

/// Fit a single [`PeakModel`] under per-parameter [`Constraint`]s, with the
/// initial parameters estimated from the data ([`PeakModel::estimate`]).
///
/// `constraints` must have exactly one entry per model parameter. Returns `None`
/// on estimate/solver failure or a constraint-count mismatch. Delegates to
/// [`fit_peak_from`] once the estimate is in hand.
pub fn fit_peak_constrained(
    model: PeakModel,
    x: &[f64],
    y: &[f64],
    constraints: &[Constraint],
    flags: &FitConstraintFlags,
    opts: SolverOptions<'_>,
) -> Option<IterativeFitResult> {
    let p0 = model.estimate(x, y, flags)?;
    fit_peak_from(model, x, y, &p0, constraints, opts).ok()
}

/// Outcome of a fit over a [`Background`] theory ([`fit_peak_with_background`],
/// [`fit_multi_gaussian_with_background`]).
///
/// [`Background`]: crate::core::background::Background
#[derive(Debug, Clone)]
pub struct BackgroundPeakFit {
    /// The combined fit. Its parameter vector (and names, covariance and
    /// uncertainties) is the background theory's parameters followed by the
    /// peak parameters, as in silx `FitManager`.
    pub peak: IterativeFitResult,
    /// The background curve at the fitted background parameters, length
    /// `x.len()`.
    pub background: Vec<f64>,
    /// The total curve to display, `background[i] + peak(x[i])`.
    pub total: Vec<f64>,
}

/// Shift the parameter references of `constraint` by `offset` (silx adds the
/// number of background parameters to every `cons1` of FACTOR/DELTA/SUM).
fn shift_constraint_reference(constraint: Constraint, offset: usize) -> Constraint {
    match constraint {
        Constraint::Factor { reference, factor } => Constraint::Factor {
            reference: reference + offset,
            factor,
        },
        Constraint::Delta { reference, delta } => Constraint::Delta {
            reference: reference + offset,
            delta,
        },
        Constraint::Sum { reference, sum } => Constraint::Sum {
            reference: reference + offset,
            sum,
        },
        other => other,
    }
}

/// The rows of silx's parameter table: one name, start value and constraint
/// per fit parameter.
#[derive(Debug, Clone, PartialEq)]
pub struct FitSeed {
    /// Parameter names.
    pub names: Vec<String>,
    /// Start values.
    pub p0: Vec<f64>,
    /// Constraints; a tie's `reference` is a row of this table.
    pub constraints: Vec<Constraint>,
}

impl FitSeed {
    /// silx `FitManager.estimate`: put the rows of `background`, estimated from
    /// `y`, ahead of this function seed. Strip and Snip rows are FIXED, the
    /// others FREE.
    pub fn over_background(
        self,
        background: crate::core::background::BackgroundSetup<'_>,
        x: &[f64],
        y: &[f64],
    ) -> FitSeed {
        let mut p0 = background.estimate_params(x, y);
        let nb = p0.len();
        let code = if background.theory.params_are_fixed() {
            Constraint::Fixed
        } else {
            Constraint::Free
        };
        let mut constraints = vec![code; nb];
        constraints.extend(
            self.constraints
                .into_iter()
                .map(|c| shift_constraint_reference(c, nb)),
        );
        p0.extend(self.p0);
        let mut names = background.theory.param_names();
        names.extend(self.names);
        FitSeed {
            names,
            p0,
            constraints,
        }
    }
}

/// silx `FitManager.runfit` for one background theory: fit
/// `background(x, y, bg_params) + peak_eval(x, peak_params)` in ONE
/// constrained `leastsq` over `table`, the background's rows first.
/// `peak_eval` must be the background-free model.
fn fit_over_background<F>(
    background: crate::core::background::BackgroundSetup<'_>,
    x: &[f64],
    y: &[f64],
    table: FitSeed,
    peak_eval: F,
    opts: SolverOptions<'_>,
) -> Result<BackgroundPeakFit, FitError>
where
    F: Fn(&[f64], &[f64]) -> Vec<f64>,
{
    let FitSeed {
        names,
        p0,
        constraints,
    } = table;
    let nb = background.theory.param_names().len();
    if x.is_empty() {
        return Err(FitError::NotEnoughData);
    }
    if x.len() != y.len() || p0.len() != constraints.len() || p0.len() < nb {
        return Err(FitError::LengthMismatch);
    }
    // The Strip / Snip filters are slow and the solver mostly moves the other
    // rows: keep the curve of the last background parameters.
    let last: std::cell::RefCell<Option<(Vec<f64>, Vec<f64>)>> = Default::default();
    let bg_curve = |p: &[f64]| match &mut *last.borrow_mut() {
        Some((params, curve)) if params == p => curve.clone(),
        slot => {
            let curve = background.eval_params(x, y, p);
            *slot = Some((p.to_vec(), curve.clone()));
            curve
        }
    };

    let solver = leastsq_constrained(
        |xx, pp| {
            let mut out = bg_curve(&pp[..nb]);
            for (o, v) in out.iter_mut().zip(peak_eval(xx, &pp[nb..])) {
                *o += v;
            }
            out
        },
        x,
        y,
        &p0,
        &constraints,
        // FitManager.runfit: central-difference Jacobian.
        SolverOptions {
            left_derivative: true,
            ..opts
        },
    )?;
    let bg = bg_curve(&solver.parameters[..nb]);
    let peak = peak_eval(x, &solver.parameters[nb..]);
    let total: Vec<f64> = bg.iter().zip(&peak).map(|(&b, &p)| b + p).collect();
    let fit = FitResult {
        y_fit: total.clone(),
        parameters: solver.parameters.clone(),
        param_names: names,
    };
    Ok(BackgroundPeakFit {
        peak: IterativeFitResult { fit, solver },
        background: bg,
        total,
    })
}

/// Fit `model` over a [`Background`] theory, mirroring silx `FitManager` with
/// `fitfunction = background + theory`.
///
/// The peak is seeded from the data itself, as silx `estimate_fun` does, and
/// the background parameters ([`FitSeed::over_background`]) are fitted together
/// with the peak parameters in one `leastsq`. The combined parameter vector is
/// [`Background::param_names`] followed by the model's names;
/// [`Background::None`] adds no parameter.
///
/// `flags` choose the peak's estimate constraints ([`PeakModel::estimate_constraints`]).
///
/// Returns `None` on length mismatch, empty input, or when the fit fails.
///
/// [`Background`]: crate::core::background::Background
/// [`Background::param_names`]: crate::core::background::Background::param_names
/// [`Background::None`]: crate::core::background::Background::None
pub fn fit_peak_with_background(
    model: PeakModel,
    background: crate::core::background::BackgroundSetup<'_>,
    x: &[f64],
    y: &[f64],
    flags: &FitConstraintFlags,
    opts: SolverOptions<'_>,
) -> Option<BackgroundPeakFit> {
    if x.is_empty() || x.len() != y.len() {
        return None;
    }
    let p0 = model.estimate(x, y, flags)?;
    // The peak's estimate constraints (silx applies the `FitConfig` switches
    // with a background theory too); the background parameters stay free.
    let constraints = model.estimate_constraints(flags, x, y);
    let table = FitSeed {
        names: model.param_names_for(p0.len()),
        p0,
        constraints,
    }
    .over_background(background, x, y);
    fit_peak_from_with_background(model, background, x, y, &table.p0, &table.constraints, opts).ok()
}

/// [`fit_peak_with_background`] from the parameter table (silx `runfit`): `p0`
/// and `constraints` hold the background's parameters and then the model's, and
/// a tie's `reference` indexes that whole vector ([`FitSeed::over_background`]).
/// Fails on a length mismatch or in the solver.
pub fn fit_peak_from_with_background(
    model: PeakModel,
    background: crate::core::background::BackgroundSetup<'_>,
    x: &[f64],
    y: &[f64],
    p0: &[f64],
    constraints: &[Constraint],
    opts: SolverOptions<'_>,
) -> Result<BackgroundPeakFit, FitError> {
    let nb = background.theory.param_names().len();
    let peaks = p0.len().checked_sub(nb).ok_or(FitError::LengthMismatch)?;
    let mut names = background.theory.param_names();
    names.extend(model.param_names_for(peaks));
    fit_over_background(
        background,
        x,
        y,
        FitSeed {
            names,
            p0: p0.to_vec(),
            constraints: constraints.to_vec(),
        },
        move |xx, pp| model.eval(xx, pp),
        opts,
    )
}

/// [`fit_multi_gaussian_full`] over a [`Background`] theory (silx "Gaussians"
/// theory with a background selected): the peaks are located and seeded on the
/// raw data, then the background parameters and every peak are refined in one
/// `leastsq`.
///
/// [`Background`]: crate::core::background::Background
pub fn fit_multi_gaussian_with_background(
    background: crate::core::background::BackgroundSetup<'_>,
    x: &[f64],
    y: &[f64],
    search_fwhm: f64,
    sensitivity: f64,
    flags: &FitConstraintFlags,
    opts: SolverOptions<'_>,
) -> Option<BackgroundPeakFit> {
    let (seeds, cons) = estimate_multi_gaussian(x, y, search_fwhm, sensitivity, flags).ok()?;
    let table = FitSeed {
        names: PeakModel::Gaussian.param_names_for(seeds.len()),
        p0: seeds,
        constraints: cons,
    }
    .over_background(background, x, y);
    fit_multi_gaussian_from_with_background(background, x, y, &table.p0, &table.constraints, opts)
}

/// [`fit_multi_gaussian_with_background`] from the parameter table (silx
/// `runfit`): the background's parameters, then the triples, as in
/// [`fit_peak_from_with_background`].
pub fn fit_multi_gaussian_from_with_background(
    background: crate::core::background::BackgroundSetup<'_>,
    x: &[f64],
    y: &[f64],
    p0: &[f64],
    constraints: &[Constraint],
    opts: SolverOptions<'_>,
) -> Option<BackgroundPeakFit> {
    fit_peak_from_with_background(PeakModel::Gaussian, background, x, y, p0, constraints, opts).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Synthetic noiseless Gaussian sampled on a grid.
    fn synth_gaussian(xs: &[f64], height: f64, center: f64, fwhm: f64, bg: f64) -> Vec<f64> {
        gaussian_model(xs, &[height, center, fwhm])
            .into_iter()
            .map(|v| v + bg)
            .collect()
    }

    fn linspace(a: f64, b: f64, n: usize) -> Vec<f64> {
        (0..n)
            .map(|i| a + (b - a) * (i as f64) / ((n - 1) as f64))
            .collect()
    }

    /// silx `runfit` fits what the background rows of the table hold: an
    /// edited row moves the background, a FIXED one stays.
    #[test]
    fn the_background_fit_starts_from_the_table_rows() {
        use crate::core::background::{Background, BackgroundConfig};
        let x = linspace(0.0, 100.0, 101);
        let y = synth_gaussian(&x, 10.0, 50.0, 12.0, 3.0);
        let config = BackgroundConfig::default();
        let fit = |theory: Background, p0: &[f64], constraints: &[Constraint]| {
            fit_peak_from_with_background(
                PeakModel::Gaussian,
                theory.with(&config),
                &x,
                &y,
                p0,
                constraints,
                SolverOptions::default(),
            )
            .expect("fit")
        };
        let peak = [10.0, 50.0, 12.0];
        let free = [Constraint::Free; 3];

        let table = [&[1.0], &peak[..]].concat();
        let held = fit(
            Background::Constant,
            &table,
            &[&[Constraint::Fixed], &free[..]].concat(),
        );
        assert_eq!(held.background, vec![1.0; x.len()]);

        let strip = |width: f64| {
            let table = [&[width, 100.0], &peak[..]].concat();
            let codes = [&[Constraint::Fixed; 2], &free[..]].concat();
            fit(Background::Strip, &table, &codes).background
        };
        assert_ne!(strip(1.0), strip(8.0));
    }

    /// With a zero width the C `sum_*` loops divide by zero and keep whatever
    /// IEEE gives; silx does not special-case it (NaN where 0/0, else the
    /// limit of the formula).
    /// silx `sum_gauss` takes any number of (height, centroid, fwhm) triples.
    #[test]
    fn gaussian_model_sums_every_triple_like_sum_gauss() {
        let xs: Vec<f64> = (0..50).map(|i| i as f64 * 0.2).collect();
        let a = gaussian_model(&xs, &[3.0, 2.0, 1.5]);
        let b = gaussian_model(&xs, &[1.0, 6.0, 0.7]);
        let both = gaussian_model(&xs, &[3.0, 2.0, 1.5, 1.0, 6.0, 0.7]);
        for i in 0..xs.len() {
            assert_eq!(both[i], a[i] + b[i], "x = {}", xs[i]);
        }
    }

    #[test]
    fn zero_width_models_return_what_the_c_formulas_give() {
        let x = [-1.0, 0.0, 1.0];
        let lor = lorentzian_model(&x, &[3.0, 0.0, 0.0]);
        assert_eq!((lor[0], lor[2]), (0.0, 0.0));
        assert!(lor[1].is_nan());
        let up = stepup_model(&x, &[2.0, 0.0, 0.0]);
        assert_eq!((up[0], up[2]), (0.0, 2.0));
        assert!(up[1].is_nan());
        let down = stepdown_model(&x, &[2.0, 0.0, 0.0]);
        assert_eq!((down[0], down[2]), (2.0, 0.0));
        let atan = atan_stepup_model(&x, &[2.0, 0.0, 0.0]);
        assert_eq!((atan[0], atan[2]), (0.0, 2.0));
        let ga = gaussian_area_model(&x, &[1.0, 0.0, 0.0]);
        assert!(ga[0].is_nan());
        assert_eq!(ga[2], 0.0);
        let pv = pseudo_voigt_model(&x, &[1.0, 0.0, 0.0, 0.5]);
        assert!(pv[1].is_nan());
        let multi = multi_gaussian_model(&x, &[1.0, 0.0, 0.0]);
        assert_eq!(multi, vec![0.0; 3]);
    }

    #[test]
    fn invert_identity() {
        let id = vec![vec![1.0, 0.0], vec![0.0, 1.0]];
        let inv = invert_matrix(&id).unwrap();
        assert_eq!(inv, id);
    }

    #[test]
    fn invert_known_2x2() {
        // [[4,7],[2,6]] inverse = [[0.6,-0.7],[-0.2,0.4]]
        let m = vec![vec![4.0, 7.0], vec![2.0, 6.0]];
        let inv = invert_matrix(&m).unwrap();
        let expected = [[0.6, -0.7], [-0.2, 0.4]];
        for i in 0..2 {
            for j in 0..2 {
                assert!((inv[i][j] - expected[i][j]).abs() < 1e-12);
            }
        }
    }

    #[test]
    fn invert_singular_returns_none() {
        let m = vec![vec![1.0, 2.0], vec![2.0, 4.0]];
        assert!(invert_matrix(&m).is_none());
    }

    #[test]
    fn lm_budget_counts_lambda_attempts_like_silx() {
        // R2-28 goldens from silx leastsq itself (leastsq.py run directly with
        // numpy: model a*exp(b*x), y = exp(x), x = linspace(0, 3, 16),
        // p0 = [1, 3], no sigma, deltachi default): the overshooting seed makes
        // iteration 5 reject three λ steps, and silx charges every attempt to
        // the max_iter budget (iiter -= 1 inside the damping loop,
        // leastsq.py:470). max_iter=8 therefore stops after FIVE outer
        // iterations, not eight.
        let xs = linspace(0.0, 3.0, 16);
        let ys: Vec<f64> = xs.iter().map(|&x| x.exp()).collect();
        let expo = |x: &[f64], p: &[f64]| {
            x.iter()
                .map(|&xi| p[0] * (p[1] * xi).exp())
                .collect::<Vec<_>>()
        };

        let r8 = leastsq(
            expo,
            &xs,
            &ys,
            &[1.0, 3.0],
            SolverOptions {
                max_iter: 8,
                deltachi: DEFAULT_DELTACHI,
                sigma: None,
                left_derivative: false,
            },
        )
        .unwrap();
        assert_eq!(r8.niter, 5, "rejected-λ attempts must consume the budget");
        // Parameters match silx to summation-order noise (numpy accumulates
        // chisq/alpha/beta pairwise, Rust sequentially; ~1e-7 relative after
        // five iterations of this trajectory).
        assert!(
            (r8.parameters[0] - 0.156_263_258_615_617_27).abs() < 1e-6,
            "a {}",
            r8.parameters[0]
        );
        assert!(
            (r8.parameters[1] - 1.609_532_248_302_758).abs() < 1e-6,
            "b {}",
            r8.parameters[1]
        );

        // With budget to spare the same fit converges on silx's schedule.
        let r100 = leastsq(
            expo,
            &xs,
            &ys,
            &[1.0, 3.0],
            SolverOptions {
                max_iter: 100,
                deltachi: DEFAULT_DELTACHI,
                sigma: None,
                left_derivative: false,
            },
        )
        .unwrap();
        assert_eq!(
            r100.niter, 15,
            "converged trajectory length must match silx"
        );
        assert!((r100.parameters[0] - 1.0).abs() < 1e-6);
        assert!((r100.parameters[1] - 1.0).abs() < 1e-6);
    }

    #[test]
    fn central_jacobian_probes_both_sides_and_forward_does_not() {
        // R2-27: `left_derivative` must switch the Jacobian from forward
        // (f(p+δ) − f(p))/δ to central (f(p+δ) − f(p−δ))/(2δ), silx
        // leastsq.py:725-733. Converged fits barely discriminate the modes
        // (both Jacobians are accurate to O(δ) on smooth models), so assert
        // the semantic directly: record every parameter vector the model
        // receives and check for the −δ probe. p0 = 1.0 ⇒
        // δ = (p + (p==0))·sqrt(ε) = sqrt(ε), and the probe values are the
        // exact f64 expressions the engine computes, so `==` is valid.
        use std::cell::RefCell;
        let calls: RefCell<Vec<Vec<f64>>> = RefCell::new(Vec::new());
        let model = |x: &[f64], p: &[f64]| {
            calls.borrow_mut().push(p.to_vec());
            x.iter().map(|&xi| p[0] * xi + p[1]).collect::<Vec<_>>()
        };
        let xs = linspace(-5.0, 5.0, 21);
        let ys: Vec<f64> = xs.iter().map(|&x| 2.5 * x - 1.0).collect();
        let d = f64::EPSILON.sqrt();

        leastsq(
            model,
            &xs,
            &ys,
            &[1.0, 1.0],
            SolverOptions {
                max_iter: 1,
                deltachi: DEFAULT_DELTACHI,
                sigma: None,
                left_derivative: false,
            },
        )
        .unwrap();
        let fwd = calls.borrow().clone();
        assert!(
            fwd.iter().any(|p| p[0] == 1.0 + d),
            "forward mode probes +δ"
        );
        assert!(
            !fwd.iter().any(|p| p[0] == 1.0 - d || p[1] == 1.0 - d),
            "forward mode must not probe −δ"
        );

        calls.borrow_mut().clear();
        leastsq(
            model,
            &xs,
            &ys,
            &[1.0, 1.0],
            SolverOptions {
                max_iter: 1,
                deltachi: DEFAULT_DELTACHI,
                sigma: None,
                left_derivative: true,
            },
        )
        .unwrap();
        let cen = calls.borrow().clone();
        assert!(
            cen.iter().any(|p| p[0] == 1.0 + d),
            "central mode probes +δ for parameter 0"
        );
        assert!(
            cen.iter().any(|p| p[0] == 1.0 - d),
            "central mode probes −δ for parameter 0"
        );
        assert!(
            cen.iter().any(|p| p[1] == 1.0 - d),
            "central mode probes −δ for every parameter"
        );
    }

    #[test]
    fn central_jacobian_tracks_silx_central_trajectory() {
        // R2-27 golden from silx leastsq run directly with
        // left_derivative=True on the R2-28 fixture (model a·exp(b·x),
        // y = exp(x), x = linspace(0, 3, 16), p0 = [1, 3], max_iter=5):
        // niter 5, params [0.15626324076563153, 1.6095323213968356]. The
        // attempt accounting must be identical to forward mode; parameters
        // match to summation-order noise (~1e-7, see the budget test).
        let xs = linspace(0.0, 3.0, 16);
        let ys: Vec<f64> = xs.iter().map(|&x| x.exp()).collect();
        let expo = |x: &[f64], p: &[f64]| {
            x.iter()
                .map(|&xi| p[0] * (p[1] * xi).exp())
                .collect::<Vec<_>>()
        };
        let r5 = leastsq(
            expo,
            &xs,
            &ys,
            &[1.0, 3.0],
            SolverOptions {
                max_iter: 5,
                deltachi: DEFAULT_DELTACHI,
                sigma: None,
                left_derivative: true,
            },
        )
        .unwrap();
        assert_eq!(r5.niter, 5);
        assert!(
            (r5.parameters[0] - 0.156_263_240_765_631_53).abs() < 1e-6,
            "a {}",
            r5.parameters[0]
        );
        assert!(
            (r5.parameters[1] - 1.609_532_321_396_835_6).abs() < 1e-6,
            "b {}",
            r5.parameters[1]
        );
    }

    #[test]
    fn central_jacobian_expands_constraints_on_the_minus_probe() {
        // R2-27, constrained engine: in central mode BOTH perturbed vectors
        // pass through the `_get_parameters` constraint expansion before the
        // model call (silx leastsq.py:726-731). With p1 Factor-tied to p0,
        // the −δ probe must arrive as [1−δ, 2·(1−δ)], not with a stale p1.
        use std::cell::RefCell;
        let calls: RefCell<Vec<Vec<f64>>> = RefCell::new(Vec::new());
        let model = |x: &[f64], p: &[f64]| {
            calls.borrow_mut().push(p.to_vec());
            x.iter().map(|&xi| p[0] * xi + p[1]).collect::<Vec<_>>()
        };
        let xs = linspace(-5.0, 5.0, 21);
        let ys: Vec<f64> = xs.iter().map(|&x| 2.5 * x + 5.0).collect();
        let cons = [
            Constraint::Free,
            Constraint::Factor {
                reference: 0,
                factor: 2.0,
            },
        ];
        let d = f64::EPSILON.sqrt();

        leastsq_constrained(
            model,
            &xs,
            &ys,
            &[1.0, 2.0],
            &cons,
            SolverOptions {
                max_iter: 1,
                deltachi: DEFAULT_DELTACHI,
                sigma: None,
                left_derivative: true,
            },
        )
        .unwrap();
        let cen = calls.borrow().clone();
        assert!(
            cen.iter()
                .any(|p| p[0] == 1.0 + d && p[1] == 2.0 * (1.0 + d)),
            "+δ probe arrives constraint-expanded"
        );
        assert!(
            cen.iter()
                .any(|p| p[0] == 1.0 - d && p[1] == 2.0 * (1.0 - d)),
            "−δ probe arrives constraint-expanded"
        );
    }

    #[test]
    fn leastsq_recovers_noiseless_line_exactly() {
        // Model: y = a*x + b, params [a, b]. Noiseless data with a=2.5, b=-1.0.
        let xs = linspace(-5.0, 5.0, 21);
        let (a_true, b_true) = (2.5, -1.0);
        let ys: Vec<f64> = xs.iter().map(|&x| a_true * x + b_true).collect();
        let model = |x: &[f64], p: &[f64]| x.iter().map(|&xi| p[0] * xi + p[1]).collect::<Vec<_>>();
        let res = leastsq(
            model,
            &xs,
            &ys,
            &[0.0, 0.0],
            SolverOptions {
                max_iter: DEFAULT_MAX_ITER,
                deltachi: DEFAULT_DELTACHI,
                sigma: None,
                left_derivative: false,
            },
        )
        .unwrap();
        assert!(
            (res.parameters[0] - a_true).abs() < 1e-6,
            "slope {} vs {}",
            res.parameters[0],
            a_true
        );
        assert!(
            (res.parameters[1] - b_true).abs() < 1e-6,
            "intercept {} vs {}",
            res.parameters[1],
            b_true
        );
        // Noiseless → chisq essentially zero.
        assert!(res.chisq < 1e-12, "chisq {}", res.chisq);
    }

    #[test]
    fn polynomial_fit_of_exactly_linear_data_succeeds() {
        // polyfit leaves a quadratic coefficient of rounding size, whose
        // relative derivative step the model value cannot resolve.
        for (n, slope, offset) in [
            (10, 1.0, 0.0),
            (100, 2.0, 1.0),
            (4, 1.0, 0.0),
            (10, 0.0, 5.0),
        ] {
            let x: Vec<f64> = (0..n).map(f64::from).collect();
            let y: Vec<f64> = x.iter().map(|&v| slope * v + offset).collect();
            for model in [
                PeakModel::Polynomial2,
                PeakModel::Polynomial3,
                PeakModel::Polynomial4,
                PeakModel::Polynomial5,
            ] {
                if (n as usize) <= model.poly_degree().unwrap() {
                    continue;
                }
                let fit = IterativeFit::new(model).fit_full(&x, &y);
                let fit = fit.unwrap_or_else(|| panic!("{model:?} n={n} {slope}x+{offset}"));
                // The parameter-table fit runs the constrained solver.
                let p = &fit.fit.parameters;
                let seed = model.estimate(&x, &y, &FitConstraintFlags::default());
                let free = vec![Constraint::Free; p.len()];
                let table = fit_peak_from(
                    model,
                    &x,
                    &y,
                    &seed.unwrap(),
                    &free,
                    SolverOptions::default(),
                )
                .unwrap_or_else(|e| panic!("{model:?} n={n} {slope}x+{offset}: {e}"));
                for fitted in [&fit.fit.y_fit, &table.fit.y_fit] {
                    for (a, b) in fitted.iter().zip(&y) {
                        assert!((a - b).abs() < 1e-6, "{model:?}: {a} vs {b}");
                    }
                }
            }
        }
    }

    #[test]
    fn leastsq_converges_on_noisy_gaussian() {
        // Synthetic gaussian + small deterministic "noise" so the test is
        // reproducible. height=10, center=2, fwhm=1.5.
        let xs = linspace(-3.0, 7.0, 101);
        let clean = synth_gaussian(&xs, 10.0, 2.0, 1.5, 0.0);
        // Deterministic pseudo-noise: small sinusoidal perturbation.
        let ys: Vec<f64> = clean
            .iter()
            .enumerate()
            .map(|(i, &c)| c + 0.05 * ((i as f64) * 0.7).sin())
            .collect();
        let fit = IterativeFit::new(PeakModel::Gaussian)
            .fit_full(&xs, &ys)
            .expect("fit should succeed");
        let p = &fit.fit.parameters;
        assert!((p[0] - 10.0).abs() < 0.2, "height {}", p[0]);
        assert!((p[1] - 2.0).abs() < 0.05, "center {}", p[1]);
        assert!((p[2] - 1.5).abs() < 0.1, "fwhm {}", p[2]);
        // Reduced chi-square (sigma=1) is on the order of the perturbation
        // variance, not enormous.
        let rc = fit.reduced_chisq();
        assert!(rc < 0.01, "reduced chisq {}", rc);
    }

    #[test]
    fn gaussian_model_recovers_own_peak() {
        let xs = linspace(0.0, 20.0, 201);
        let ys = synth_gaussian(&xs, 5.0, 8.0, 2.0, 0.0);
        let fit = IterativeFit::new(PeakModel::Gaussian)
            .fit_full(&xs, &ys)
            .unwrap();
        let p = &fit.fit.parameters;
        assert!((p[0] - 5.0).abs() < 1e-3, "height {}", p[0]);
        assert!((p[1] - 8.0).abs() < 1e-3, "center {}", p[1]);
        assert!((p[2] - 2.0).abs() < 1e-3, "fwhm {}", p[2]);
        // Noiseless fit → reduced chisq near 0.
        assert!(fit.reduced_chisq() < 1e-6);
    }

    #[test]
    fn gaussian_area_model_recovers_own_peak() {
        // Build data from the area model with a known area.
        let xs = linspace(0.0, 20.0, 201);
        let area = 12.0;
        let ys = gaussian_area_model(&xs, &[area, 9.0, 2.5]);
        let fit = IterativeFit::new(PeakModel::GaussianArea)
            .fit_full(&xs, &ys)
            .unwrap();
        let p = &fit.fit.parameters;
        assert!((p[0] - area).abs() < 1e-2, "area {}", p[0]);
        assert!((p[1] - 9.0).abs() < 1e-3, "center {}", p[1]);
        assert!((p[2] - 2.5).abs() < 1e-3, "fwhm {}", p[2]);
        assert!(fit.reduced_chisq() < 1e-6);
    }

    #[test]
    fn lorentzian_model_recovers_own_peak() {
        let xs = linspace(0.0, 20.0, 201);
        let ys = lorentzian_model(&xs, &[7.0, 11.0, 3.0]);
        let fit = IterativeFit::new(PeakModel::Lorentzian)
            .fit_full(&xs, &ys)
            .unwrap();
        let p = &fit.fit.parameters;
        assert!((p[0] - 7.0).abs() < 1e-2, "height {}", p[0]);
        assert!((p[1] - 11.0).abs() < 1e-3, "center {}", p[1]);
        assert!((p[2] - 3.0).abs() < 1e-2, "fwhm {}", p[2]);
        assert!(fit.reduced_chisq() < 1e-6);
    }

    #[test]
    fn pseudo_voigt_model_recovers_own_peak() {
        let xs = linspace(0.0, 20.0, 301);
        let ys = pseudo_voigt_model(&xs, &[6.0, 10.0, 2.0, 0.4]);
        let fit = IterativeFit::new(PeakModel::PseudoVoigt)
            .fit_full(&xs, &ys)
            .unwrap();
        let p = &fit.fit.parameters;
        assert!((p[0] - 6.0).abs() < 5e-2, "height {}", p[0]);
        assert!((p[1] - 10.0).abs() < 1e-2, "center {}", p[1]);
        assert!((p[2] - 2.0).abs() < 5e-2, "fwhm {}", p[2]);
        assert!((p[3] - 0.4).abs() < 5e-2, "eta {}", p[3]);
        assert!(fit.reduced_chisq() < 1e-4);
    }

    #[test]
    fn lorentzian_area_model_recovers_own_peak() {
        // Build data from the area model with a known area; fit recovers it.
        let xs = linspace(0.0, 20.0, 201);
        let area = 9.0;
        let ys = lorentzian_area_model(&xs, &[area, 11.0, 3.0]);
        let fit = IterativeFit::new(PeakModel::LorentzianArea)
            .fit_full(&xs, &ys)
            .unwrap();
        let p = &fit.fit.parameters;
        assert!((p[0] - area).abs() < 5e-2, "area {}", p[0]);
        assert!((p[1] - 11.0).abs() < 1e-3, "center {}", p[1]);
        assert!((p[2] - 3.0).abs() < 1e-2, "fwhm {}", p[2]);
        assert!(fit.reduced_chisq() < 1e-6);
    }

    #[test]
    fn lorentzian_area_peak_value_matches_area_conversion() {
        // At the centroid, sum_alorentz reaches area / (0.5*pi*fwhm); silx's
        // estimate_alorentz converts a height seed via area = height*fwhm*0.5*pi,
        // so feeding that area back yields exactly the original height at the peak.
        let height = 4.0;
        let fwhm = 2.5;
        let area = height * fwhm * 0.5 * std::f64::consts::PI;
        let peak = lorentzian_area_model(&[7.0], &[area, 7.0, fwhm])[0];
        assert!(
            (peak - height).abs() < 1e-12,
            "peak {peak} vs height {height}"
        );
    }

    #[test]
    fn split_gaussian_model_recovers_asymmetric_peak() {
        let xs = linspace(0.0, 20.0, 401);
        let ys = split_gaussian_model(&xs, &[5.0, 10.0, 2.0, 4.0]);
        let fit = IterativeFit::new(PeakModel::SplitGaussian)
            .fit_full(&xs, &ys)
            .unwrap();
        let p = &fit.fit.parameters;
        assert!((p[0] - 5.0).abs() < 5e-2, "height {}", p[0]);
        assert!((p[1] - 10.0).abs() < 1e-2, "center {}", p[1]);
        assert!((p[2] - 2.0).abs() < 5e-2, "fwhm1 {}", p[2]);
        assert!((p[3] - 4.0).abs() < 5e-2, "fwhm2 {}", p[3]);
        assert!(fit.reduced_chisq() < 1e-4);
    }

    #[test]
    fn split_lorentzian_model_recovers_asymmetric_peak() {
        let xs = linspace(0.0, 20.0, 401);
        let ys = split_lorentzian_model(&xs, &[6.0, 9.0, 2.0, 5.0]);
        let fit = IterativeFit::new(PeakModel::SplitLorentzian)
            .fit_full(&xs, &ys)
            .unwrap();
        let p = &fit.fit.parameters;
        assert!((p[0] - 6.0).abs() < 5e-2, "height {}", p[0]);
        assert!((p[1] - 9.0).abs() < 1e-2, "center {}", p[1]);
        assert!((p[2] - 2.0).abs() < 5e-2, "fwhm1 {}", p[2]);
        assert!((p[3] - 5.0).abs() < 5e-2, "fwhm2 {}", p[3]);
        assert!(fit.reduced_chisq() < 1e-4);
    }

    #[test]
    fn split_models_reduce_to_symmetric_when_fwhms_equal() {
        // fwhm1 == fwhm2 collapses the split models onto the symmetric ones.
        let xs = linspace(0.0, 20.0, 101);
        let sg = split_gaussian_model(&xs, &[5.0, 10.0, 3.0, 3.0, 0.0]);
        let g = gaussian_model(&xs, &[5.0, 10.0, 3.0]);
        for (a, b) in sg.iter().zip(&g) {
            assert!((a - b).abs() < 1e-12, "split gauss {a} vs gauss {b}");
        }
        let sl = split_lorentzian_model(&xs, &[5.0, 10.0, 3.0, 3.0, 0.0]);
        let l = lorentzian_model(&xs, &[5.0, 10.0, 3.0, 0.0]);
        for (a, b) in sl.iter().zip(&l) {
            assert!((a - b).abs() < 1e-12, "split lorentz {a} vs lorentz {b}");
        }
    }

    #[test]
    fn background_free_gaussian_fit_follows_the_silx_iteration_path() {
        // silx FitManager, "Gaussians" + "No Background" (ref22.py): the
        // peak model has no background parameter, so p0 has three entries and
        // the solver takes 3 iterations / 22 evaluations.
        let xs = linspace(0.0, 100.0, 201);
        let ys: Vec<f64> = gaussian_model(&xs, &[10.0, 40.0, 8.0])
            .iter()
            .zip(&xs)
            .map(|(g, x)| g + 0.3 * (x * 1.7).sin())
            .collect();
        let p0 = PeakModel::Gaussian
            .estimate(&xs, &ys, &FitConstraintFlags::default())
            .unwrap();
        for (g, w) in p0
            .iter()
            .zip([10.204036363319716, 40.0000647754542, 8.354409743406048])
        {
            assert!((g - w).abs() < 1e-6 * w, "p0 {p0:?}");
        }
        let fit = IterativeFit::new(PeakModel::Gaussian)
            .fit_full(&xs, &ys)
            .unwrap();
        assert_eq!(fit.fit.parameters.len(), 3);
        assert_eq!(fit.solver.niter, 3);
        assert_eq!(fit.solver.nfev, 22);
        for (g, w) in fit.fit.parameters.iter().zip([
            9.999999262604003,
            40.000000041887105,
            8.000001144886582,
        ]) {
            assert!((g - w).abs() < 1e-6 * w, "{:?}", fit.fit.parameters);
        }
        assert!((fit.reduced_chisq() - 0.04541693728990367).abs() < 1e-8);
    }

    #[test]
    fn pseudo_voigt_area_model_recovers_own_peak() {
        let xs = linspace(0.0, 20.0, 401);
        let area = 10.0;
        let ys = pseudo_voigt_area_model(&xs, &[area, 10.0, 2.5, 0.4]);
        let fit = IterativeFit::new(PeakModel::AreaPseudoVoigt)
            .fit_full(&xs, &ys)
            .unwrap();
        let p = &fit.fit.parameters;
        assert!((p[0] - area).abs() < 1e-1, "area {}", p[0]);
        assert!((p[1] - 10.0).abs() < 1e-2, "center {}", p[1]);
        assert!((p[2] - 2.5).abs() < 5e-2, "fwhm {}", p[2]);
        assert!((p[3] - 0.4).abs() < 5e-2, "eta {}", p[3]);
        assert!(fit.reduced_chisq() < 1e-4);
    }

    #[test]
    fn split_pseudo_voigt_model_recovers_asymmetric_peak() {
        let xs = linspace(0.0, 20.0, 501);
        let ys = split_pseudo_voigt_model(&xs, &[5.0, 10.0, 2.0, 4.0, 0.4]);
        let fit = IterativeFit::new(PeakModel::SplitPseudoVoigt)
            .fit_full(&xs, &ys)
            .unwrap();
        let p = &fit.fit.parameters;
        assert!((p[1] - 10.0).abs() < 2e-2, "center {}", p[1]);
        assert!((p[2] - 2.0).abs() < 1e-1, "fwhm1 {}", p[2]);
        assert!((p[3] - 4.0).abs() < 1e-1, "fwhm2 {}", p[3]);
        assert!(fit.reduced_chisq() < 1e-4);
    }

    #[test]
    fn split_pseudo_voigt2_model_recovers_per_side_eta() {
        let xs = linspace(0.0, 20.0, 501);
        let ys = split_pseudo_voigt2_model(&xs, &[5.0, 10.0, 2.5, 4.0, 0.2, 0.7]);
        let fit = IterativeFit::new(PeakModel::SplitPseudoVoigt2)
            .fit_full(&xs, &ys)
            .unwrap();
        let p = &fit.fit.parameters;
        assert!((p[1] - 10.0).abs() < 2e-2, "center {}", p[1]);
        assert!((p[2] - 2.5).abs() < 1e-1, "fwhm1 {}", p[2]);
        assert!((p[3] - 4.0).abs() < 1e-1, "fwhm2 {}", p[3]);
        assert!(fit.reduced_chisq() < 1e-4);
    }

    #[test]
    fn split_pseudo_voigt_reduces_to_pseudo_voigt_when_symmetric() {
        let xs = linspace(0.0, 20.0, 101);
        let spv = split_pseudo_voigt_model(&xs, &[5.0, 10.0, 3.0, 3.0, 0.4]);
        let pv = pseudo_voigt_model(&xs, &[5.0, 10.0, 3.0, 0.4]);
        for (a, b) in spv.iter().zip(&pv) {
            assert!((a - b).abs() < 1e-12, "split pvoigt {a} vs pvoigt {b}");
        }
    }

    #[test]
    fn split_pseudo_voigt2_reduces_to_pseudo_voigt_when_symmetric() {
        // fwhm1==fwhm2 and eta1==eta2 collapses splitpvoigt2 onto the symmetric
        // pseudo-Voigt (the C arg 2*(x-c)/fwhm == (x-c)/(0.5*fwhm)).
        let xs = linspace(0.0, 20.0, 101);
        let spv2 = split_pseudo_voigt2_model(&xs, &[5.0, 10.0, 3.0, 3.0, 0.4, 0.4, 0.0]);
        let pv = pseudo_voigt_model(&xs, &[5.0, 10.0, 3.0, 0.4, 0.0]);
        for (a, b) in spv2.iter().zip(&pv) {
            assert!((a - b).abs() < 1e-12, "split pvoigt2 {a} vs pvoigt {b}");
        }
    }

    #[test]
    fn polynomial_models_recover_their_coefficients() {
        let xs = linspace(-3.0, 3.0, 81);
        // Degree 2 (well-conditioned): exact coefficient recovery.
        let q = [1.5, -2.0, 0.7];
        let ys = PeakModel::Polynomial2.eval(&xs, &q);
        let fit = IterativeFit::new(PeakModel::Polynomial2)
            .fit_full(&xs, &ys)
            .unwrap();
        for (got, want) in fit.fit.parameters.iter().zip(&q) {
            assert!((got - want).abs() < 1e-6, "deg2 coef {got} vs {want}");
        }
        assert!(fit.reduced_chisq() < 1e-9);

        // Degree 3: exact coefficient recovery.
        let c3 = [0.4, -0.5, 0.6, -0.7];
        let ys3 = PeakModel::Polynomial3.eval(&xs, &c3);
        let fit3 = IterativeFit::new(PeakModel::Polynomial3)
            .fit_full(&xs, &ys3)
            .unwrap();
        for (got, want) in fit3.fit.parameters.iter().zip(&c3) {
            assert!((got - want).abs() < 1e-5, "deg3 coef {got} vs {want}");
        }

        // Degree 5: assert curve reproduction (the normal-equations polyfit
        // minimises the residual even where high-degree conditioning blurs the
        // individual coefficients).
        let c5 = [0.05, -0.1, 0.2, -0.3, 0.4, -0.5];
        let ys5 = PeakModel::Polynomial5.eval(&xs, &c5);
        let fit5 = IterativeFit::new(PeakModel::Polynomial5)
            .fit_full(&xs, &ys5)
            .unwrap();
        assert!(
            fit5.reduced_chisq() < 1e-6,
            "deg5 chisq {}",
            fit5.reduced_chisq()
        );
    }

    #[test]
    fn polynomial_param_names_match_degree() {
        assert_eq!(PeakModel::Polynomial2.param_names(), ["a", "b", "c"]);
        assert_eq!(PeakModel::Polynomial3.param_names(), ["a", "b", "c", "d"]);
        assert_eq!(
            PeakModel::Polynomial4.param_names(),
            ["a", "b", "c", "d", "e"]
        );
        assert_eq!(
            PeakModel::Polynomial5.param_names(),
            ["a", "b", "c", "d", "e", "f"]
        );
    }

    #[test]
    fn hypermet_model_reduces_to_area_gaussian_when_tails_zero() {
        // All tail ratios zero ⇒ Hypermet collapses onto the area Gaussian + bg.
        // The st/lt slope ratios are also zero, so the `|slope| > epsilon` guard
        // skips the short/long-tail terms entirely (no 1/slope division).
        let xs = linspace(0.0, 20.0, 201);
        let h = hypermet_model(&xs, &[12.0, 10.0, 2.5, 0.0, 0.0, 0.0, 0.0, 0.0, 0.4]);
        let g = gaussian_area_model(&xs, &[12.0, 10.0, 2.5, 0.4]);
        for (a, b) in h.iter().zip(&g) {
            assert!((a - b).abs() < 1e-12, "hypermet {a} vs area-gauss {b}");
        }
    }

    #[test]
    fn hypermet_tails_contribute_beyond_the_gaussian() {
        // With the silx Initial tail ratios active, the curve must differ
        // measurably from the tails-off (pure area-Gaussian) curve — proving the
        // short/long-tail and step terms are wired in.
        let xs = linspace(0.0, 20.0, 201);
        let area = 12.0;
        let tailed = hypermet_model(&xs, &[area, 10.0, 2.5, 0.05, 0.70, 0.05, 20.0, 0.002, 0.0]);
        let plain = hypermet_model(&xs, &[area, 10.0, 2.5, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]);
        let max_diff = tailed
            .iter()
            .zip(&plain)
            .map(|(a, b)| (a - b).abs())
            .fold(0.0_f64, f64::max);
        let peak = plain.iter().cloned().fold(0.0_f64, f64::max);
        assert!(
            max_diff > 0.01 * peak,
            "tail contribution {max_diff} (peak {peak})"
        );
    }

    #[test]
    fn hypermet_model_recovers_own_curve() {
        // Generate from the model with the silx Initial tail ratios + a known
        // area/center/fwhm/bg, then fit via the estimator→LM path. Hypermet
        // parameters are strongly correlated (a broad long tail is nearly
        // collinear with the constant background), so the meaningful invariant is
        // curve reproduction (reduced chi-square → 0) plus the well-determined
        // centre, not individual parameter recovery. The area is above silx's
        // tail thresholds so the tails are seeded active.
        let xs = linspace(0.0, 20.0, 401);
        let truth = [60000.0, 10.0, 2.5, 0.05, 0.70, 0.05, 20.0, 0.002, 0.3];
        let ys = hypermet_model(&xs, &truth);
        let fit = IterativeFit::new(PeakModel::Hypermet)
            .fit_full(&xs, &ys)
            .unwrap();
        let p = &fit.fit.parameters;
        assert!((p[1] - 10.0).abs() < 5e-2, "center {}", p[1]);
        assert!(fit.reduced_chisq() < 1e-4, "chisq {}", fit.reduced_chisq());
    }

    #[test]
    fn estimate_ahypermet_seeds_silx_initial_tail_ratios() {
        let xs = linspace(0.0, 20.0, 201);
        // Area large enough that every silx count threshold is passed.
        let ys = hypermet_model(&xs, &[60000.0, 10.0, 2.5, 0.05, 0.70, 0.05, 20.0, 0.002]);
        let seed = estimate_ahypermet(&xs, &ys, &FitConstraintFlags::default()).unwrap();
        assert_eq!(seed.len(), 8, "8 seed params");
        assert!((seed[1] - 10.0).abs() < 0.2, "center seed {}", seed[1]);
        assert_eq!(seed[3], 0.05, "ST area ratio seed");
        assert_eq!(seed[4], 0.70, "ST slope ratio seed");
        assert_eq!(seed[5], 0.05, "LT area ratio seed");
        assert_eq!(seed[6], 20.0, "LT slope ratio seed");
        assert_eq!(seed[7], 0.002, "step height ratio seed");
    }

    #[test]
    fn pseudo_voigt_eta_limits_match_gauss_and_lorentz() {
        // eta=0 → pure Gaussian; eta=1 → pure Lorentzian (same height/center/fwhm).
        let xs = linspace(0.0, 10.0, 51);
        let g = gaussian_model(&xs, &[3.0, 5.0, 2.0]);
        let pv_g = pseudo_voigt_model(&xs, &[3.0, 5.0, 2.0, 0.0, 0.0]);
        for (a, b) in g.iter().zip(pv_g.iter()) {
            assert!((a - b).abs() < 1e-12);
        }
        let l = lorentzian_model(&xs, &[3.0, 5.0, 2.0, 0.0]);
        let pv_l = pseudo_voigt_model(&xs, &[3.0, 5.0, 2.0, 1.0, 0.0]);
        for (a, b) in l.iter().zip(pv_l.iter()) {
            assert!((a - b).abs() < 1e-12);
        }
    }

    #[test]
    fn fit_in_range_ignores_outside_points() {
        // A clean gaussian inside [4, 12]; outside the range we plant a wildly
        // different curve. If out-of-range points were used, the fit would be
        // pulled away from the true peak.
        let xs = linspace(0.0, 20.0, 201);
        let in_range: Vec<f64> = xs
            .iter()
            .map(|&x| {
                if (4.0..=12.0).contains(&x) {
                    // true gaussian
                    let sigma = 2.0 / fwhm_to_sigma_factor();
                    let d = (x - 8.0) / sigma;
                    5.0 * (-0.5 * d * d).exp()
                } else {
                    // garbage outside the range
                    100.0 + 50.0 * x
                }
            })
            .collect();
        let fitter = IterativeFit::new(PeakModel::Gaussian);
        let res = fit_in_range(&xs, &in_range, 4.0, 12.0, &fitter).unwrap();
        let p = &res.fit.parameters;
        assert!((p[1] - 8.0).abs() < 0.05, "center pulled to {}", p[1]);
        assert!((p[2] - 2.0).abs() < 0.1, "fwhm {}", p[2]);
        assert!((p[0] - 5.0).abs() < 0.2, "height {}", p[0]);
    }

    #[test]
    fn fit_in_range_reversed_bounds_equivalent() {
        let xs = linspace(0.0, 20.0, 201);
        let ys = synth_gaussian(&xs, 4.0, 10.0, 2.0, 0.3);
        let fitter = IterativeFit::new(PeakModel::Gaussian);
        let a = fit_in_range(&xs, &ys, 6.0, 14.0, &fitter).unwrap();
        let b = fit_in_range(&xs, &ys, 14.0, 6.0, &fitter).unwrap();
        for (pa, pb) in a.fit.parameters.iter().zip(b.fit.parameters.iter()) {
            assert!((pa - pb).abs() < 1e-12);
        }
    }

    #[test]
    fn std_errors_from_covariance_diagonal() {
        // Construct a LeastSqResult with a known covariance and verify the
        // error extraction (sqrt of the diagonal).
        let res = LeastSqResult {
            parameters: vec![1.0, 2.0, 3.0],
            covariance: vec![
                vec![4.0, 0.1, 0.0],
                vec![0.1, 9.0, 0.2],
                vec![0.0, 0.2, 16.0],
            ],
            uncertainties: vec![2.0, 3.0, 4.0],
            chisq: 0.0,
            reduced_chisq: 0.0,
            niter: 1,
            nfev: 1,
        };
        let errs = res.std_errors();
        assert!((errs[0] - 2.0).abs() < 1e-12);
        assert!((errs[1] - 3.0).abs() < 1e-12);
        assert!((errs[2] - 4.0).abs() < 1e-12);
    }

    /// silx divides chisq by `len(yfit) - n_free` as it stands
    /// (leastsq.py:521).
    #[test]
    fn reduced_chisq_without_spare_points_is_infinite() {
        let line = |x: &[f64], p: &[f64]| x.iter().map(|&x| p[0] + p[1] * x).collect();
        let slope = Constraint::Quoted { min: 0.0, max: 1.0 };
        let r = leastsq_constrained(
            line,
            &[0.0, 1.0],
            &[2.0, 5.0],
            &[0.0, 0.5],
            &[Constraint::Free, slope],
            SolverOptions::default(),
        )
        .expect("fit");
        assert!(r.chisq > 1.0, "{}", r.chisq);
        assert_eq!(r.reduced_chisq, f64::INFINITY);
    }

    #[test]
    fn std_errors_guard_negative_diagonal() {
        // A tiny negative diagonal (round-off) must not produce NaN; abs first.
        let res = LeastSqResult {
            parameters: vec![1.0],
            covariance: vec![vec![-1e-15]],
            uncertainties: vec![0.0],
            chisq: 0.0,
            reduced_chisq: 0.0,
            niter: 0,
            nfev: 0,
        };
        let e = res.std_errors();
        assert!(e[0].is_finite() && e[0] >= 0.0);
    }

    #[test]
    fn leastsq_length_mismatch_errors() {
        let r = leastsq(
            |x: &[f64], _p: &[f64]| x.to_vec(),
            &[1.0, 2.0, 3.0],
            &[1.0, 2.0],
            &[0.0],
            SolverOptions {
                max_iter: 10,
                ..SolverOptions::default()
            },
        );
        assert_eq!(r.unwrap_err(), FitError::LengthMismatch);
    }

    #[test]
    fn leastsq_rejects_nonfinite() {
        let r = leastsq(
            |x: &[f64], p: &[f64]| x.iter().map(|&xi| p[0] * xi).collect::<Vec<_>>(),
            &[1.0, f64::NAN, 3.0],
            &[1.0, 2.0, 3.0],
            &[1.0],
            SolverOptions {
                max_iter: 10,
                ..SolverOptions::default()
            },
        );
        assert_eq!(r.unwrap_err(), FitError::NonFinite);
    }

    #[test]
    fn estimate_seeds_are_close() {
        let xs = linspace(0.0, 20.0, 201);
        let ys = synth_gaussian(&xs, 5.0, 8.0, 2.0, 0.5);
        let (h, c, f) = estimate_height_position_fwhm(&xs, &ys).unwrap();
        assert!((h - 5.0).abs() < 0.5, "height seed {}", h);
        assert!((c - 8.0).abs() < 0.2, "center seed {}", c);
        assert!((f - 2.0).abs() < 0.5, "fwhm seed {}", f);
    }

    // --- Constrained leastsq (silx constraint codes) -----------------------

    // Straight line y = p[0]*x + p[1].
    fn line(x: &[f64], p: &[f64]) -> Vec<f64> {
        x.iter().map(|&xi| p[0] * xi + p[1]).collect()
    }
    // Constant y = p[0].
    fn constant(x: &[f64], p: &[f64]) -> Vec<f64> {
        vec![p[0]; x.len()]
    }

    #[test]
    fn constrained_all_free_matches_unconstrained() {
        let xs = linspace(-5.0, 5.0, 21);
        let ys: Vec<f64> = xs.iter().map(|&x| 2.5 * x - 1.0).collect();
        let free = leastsq_constrained(
            line,
            &xs,
            &ys,
            &[0.0, 0.0],
            &[Constraint::Free, Constraint::Free],
            SolverOptions {
                max_iter: DEFAULT_MAX_ITER,
                deltachi: DEFAULT_DELTACHI,
                sigma: None,
                left_derivative: false,
            },
        )
        .unwrap();
        let plain = leastsq(
            line,
            &xs,
            &ys,
            &[0.0, 0.0],
            SolverOptions {
                max_iter: DEFAULT_MAX_ITER,
                deltachi: DEFAULT_DELTACHI,
                sigma: None,
                left_derivative: false,
            },
        )
        .unwrap();
        assert!((free.parameters[0] - plain.parameters[0]).abs() < 1e-6);
        assert!((free.parameters[1] - plain.parameters[1]).abs() < 1e-6);
        assert!((free.parameters[0] - 2.5).abs() < 1e-6);
        assert!((free.parameters[1] + 1.0).abs() < 1e-6);
    }

    #[test]
    fn constrained_fixed_holds_parameter() {
        let xs = linspace(-5.0, 5.0, 21);
        let ys: Vec<f64> = xs.iter().map(|&x| 2.5 * x - 1.0).collect();
        // b fixed at its true value -1.0; only a is fitted and must recover 2.5.
        let res = leastsq_constrained(
            line,
            &xs,
            &ys,
            &[0.0, -1.0],
            &[Constraint::Free, Constraint::Fixed],
            SolverOptions {
                max_iter: DEFAULT_MAX_ITER,
                deltachi: DEFAULT_DELTACHI,
                sigma: None,
                left_derivative: false,
            },
        )
        .unwrap();
        assert_eq!(res.parameters[1], -1.0, "fixed b must not move");
        assert!(
            (res.parameters[0] - 2.5).abs() < 1e-6,
            "a {}",
            res.parameters[0]
        );
    }

    #[test]
    fn constrained_fixed_gets_full_uncertainty() {
        let xs = linspace(-5.0, 5.0, 21);
        let ys: Vec<f64> = xs.iter().map(|&x| 2.5 * x - 1.0).collect();
        let res = leastsq_constrained(
            line,
            &xs,
            &ys,
            &[0.0, -1.0],
            &[Constraint::Free, Constraint::Fixed],
            SolverOptions {
                max_iter: DEFAULT_MAX_ITER,
                deltachi: DEFAULT_DELTACHI,
                sigma: None,
                left_derivative: false,
            },
        )
        .unwrap();
        // silx: fixed parameter gets covariance diag = value^2 and uncertainty = value.
        assert_eq!(res.uncertainties[1], res.parameters[1]);
        assert!((res.covariance[1][1] - res.parameters[1] * res.parameters[1]).abs() < 1e-12);
    }

    #[test]
    fn constrained_positive_enforces_and_recovers() {
        let xs = linspace(0.0, 10.0, 21);
        // Negative target: the abs reparametrisation keeps the parameter
        // non-negative, so it can never reach -3 and the residual stays large.
        let neg: Vec<f64> = vec![-3.0; xs.len()];
        let r_neg = leastsq_constrained(
            constant,
            &xs,
            &neg,
            &[1.0],
            &[Constraint::Positive],
            SolverOptions {
                max_iter: DEFAULT_MAX_ITER,
                deltachi: DEFAULT_DELTACHI,
                sigma: None,
                left_derivative: false,
            },
        )
        .unwrap();
        assert!(
            r_neg.parameters[0] >= 0.0,
            "positive violated: {}",
            r_neg.parameters[0]
        );
        assert!(
            r_neg.chisq > 1.0,
            "constraint should prevent fitting the negative target, chisq {}",
            r_neg.chisq
        );
        // Positive target: behaves like a normal fit, recovering 4.
        let pos: Vec<f64> = vec![4.0; xs.len()];
        let r_pos = leastsq_constrained(
            constant,
            &xs,
            &pos,
            &[1.0],
            &[Constraint::Positive],
            SolverOptions {
                max_iter: DEFAULT_MAX_ITER,
                deltachi: DEFAULT_DELTACHI,
                sigma: None,
                left_derivative: false,
            },
        )
        .unwrap();
        assert!(
            (r_pos.parameters[0] - 4.0).abs() < 0.1,
            "recover {}",
            r_pos.parameters[0]
        );
    }

    #[test]
    fn constrained_quoted_clamps_to_bounds() {
        let xs = linspace(0.0, 10.0, 21);
        // Target 10 is above the [0,5] bound: the fit saturates near 5.
        let high: Vec<f64> = vec![10.0; xs.len()];
        let r_hi = leastsq_constrained(
            constant,
            &xs,
            &high,
            &[2.5],
            &[Constraint::Quoted { min: 0.0, max: 5.0 }],
            SolverOptions {
                max_iter: DEFAULT_MAX_ITER,
                deltachi: DEFAULT_DELTACHI,
                sigma: None,
                left_derivative: false,
            },
        )
        .unwrap();
        assert!(
            (0.0..=5.0).contains(&r_hi.parameters[0]),
            "out of bounds: {}",
            r_hi.parameters[0]
        );
        assert!(
            r_hi.parameters[0] > 4.5,
            "did not saturate near 5: {}",
            r_hi.parameters[0]
        );
        // Target 3 is inside the bound and is recovered.
        let mid: Vec<f64> = vec![3.0; xs.len()];
        let r_mid = leastsq_constrained(
            constant,
            &xs,
            &mid,
            &[2.5],
            &[Constraint::Quoted { min: 0.0, max: 5.0 }],
            SolverOptions {
                max_iter: DEFAULT_MAX_ITER,
                deltachi: DEFAULT_DELTACHI,
                sigma: None,
                left_derivative: false,
            },
        )
        .unwrap();
        assert!(
            (r_mid.parameters[0] - 3.0).abs() < 0.05,
            "recover {}",
            r_mid.parameters[0]
        );
    }

    #[test]
    fn constrained_factor_ties_parameters() {
        let xs = linspace(-5.0, 5.0, 21);
        // y = a*x + b with b = 2*a; true a = 3 => b = 6.
        let ys: Vec<f64> = xs.iter().map(|&x| 3.0 * x + 6.0).collect();
        let res = leastsq_constrained(
            line,
            &xs,
            &ys,
            &[1.0, 0.0],
            &[
                Constraint::Free,
                Constraint::Factor {
                    reference: 0,
                    factor: 2.0,
                },
            ],
            SolverOptions {
                max_iter: DEFAULT_MAX_ITER,
                deltachi: DEFAULT_DELTACHI,
                sigma: None,
                left_derivative: false,
            },
        )
        .unwrap();
        assert!(
            (res.parameters[0] - 3.0).abs() < 1e-4,
            "a {}",
            res.parameters[0]
        );
        assert!(
            (res.parameters[1] - 6.0).abs() < 1e-4,
            "b {}",
            res.parameters[1]
        );
        assert!(
            (res.parameters[1] - 2.0 * res.parameters[0]).abs() < 1e-9,
            "tie broken"
        );
    }

    #[test]
    fn factor_tied_sigma_scales_by_the_factor() {
        // R2-31: silx CFACTOR scales the reference sigma by the tie factor
        // (leastsq.py:875-876); CDELTA and CSUM copy it unscaled (:877-880).
        let sigmas = get_sigma_parameters(
            &[3.0, 0.0, 0.0, 0.0],
            &[0.5],
            &[
                Constraint::Free,
                Constraint::Factor {
                    reference: 0,
                    factor: 2.0,
                },
                Constraint::Delta {
                    reference: 0,
                    delta: 5.0,
                },
                Constraint::Sum {
                    reference: 0,
                    sum: 9.0,
                },
            ],
        );
        assert_eq!(sigmas[0], 0.5);
        assert_eq!(sigmas[1], 1.0, "FACTOR sigma must be factor * reference");
        assert_eq!(sigmas[2], 0.5, "DELTA sigma copies the reference unscaled");
        assert_eq!(sigmas[3], 0.5, "SUM sigma copies the reference unscaled");
    }

    #[test]
    fn constrained_delta_ties_parameters() {
        let xs = linspace(-5.0, 5.0, 21);
        // b = a + 5; true a = 2 => b = 7.
        let ys: Vec<f64> = xs.iter().map(|&x| 2.0 * x + 7.0).collect();
        let res = leastsq_constrained(
            line,
            &xs,
            &ys,
            &[0.0, 0.0],
            &[
                Constraint::Free,
                Constraint::Delta {
                    reference: 0,
                    delta: 5.0,
                },
            ],
            SolverOptions {
                max_iter: DEFAULT_MAX_ITER,
                deltachi: DEFAULT_DELTACHI,
                sigma: None,
                left_derivative: false,
            },
        )
        .unwrap();
        assert!(
            (res.parameters[0] - 2.0).abs() < 1e-4,
            "a {}",
            res.parameters[0]
        );
        assert!(
            (res.parameters[1] - res.parameters[0] - 5.0).abs() < 1e-9,
            "tie broken"
        );
    }

    #[test]
    fn constrained_sum_ties_parameters() {
        let xs = linspace(-5.0, 5.0, 21);
        // b = 10 - a; true a = 4 => b = 6.
        let ys: Vec<f64> = xs.iter().map(|&x| 4.0 * x + 6.0).collect();
        let res = leastsq_constrained(
            line,
            &xs,
            &ys,
            &[0.0, 0.0],
            &[
                Constraint::Free,
                Constraint::Sum {
                    reference: 0,
                    sum: 10.0,
                },
            ],
            SolverOptions {
                max_iter: DEFAULT_MAX_ITER,
                deltachi: DEFAULT_DELTACHI,
                sigma: None,
                left_derivative: false,
            },
        )
        .unwrap();
        assert!(
            (res.parameters[0] - 4.0).abs() < 1e-4,
            "a {}",
            res.parameters[0]
        );
        assert!(
            (res.parameters[0] + res.parameters[1] - 10.0).abs() < 1e-9,
            "tie broken"
        );
    }

    #[test]
    fn constrained_rejects_bad_spec() {
        let xs = linspace(0.0, 4.0, 5);
        let ys = vec![1.0; 5];
        // constraints length mismatch.
        assert_eq!(
            leastsq_constrained(
                constant,
                &xs,
                &ys,
                &[1.0],
                &[],
                SolverOptions {
                    max_iter: 10,
                    deltachi: DEFAULT_DELTACHI,
                    sigma: None,
                    left_derivative: false
                }
            )
            .unwrap_err(),
            FitError::BadConstraintReference
        );
        // equal Quoted bounds (B == 0).
        assert_eq!(
            leastsq_constrained(
                constant,
                &xs,
                &ys,
                &[1.0],
                &[Constraint::Quoted { min: 5.0, max: 5.0 }],
                SolverOptions {
                    max_iter: 10,
                    deltachi: DEFAULT_DELTACHI,
                    sigma: None,
                    left_derivative: false
                }
            )
            .unwrap_err(),
            FitError::InvalidConstraint
        );
        // Factor referencing a non-existent parameter.
        assert_eq!(
            leastsq_constrained(
                line,
                &xs,
                &ys,
                &[1.0, 0.0],
                &[
                    Constraint::Free,
                    Constraint::Factor {
                        reference: 9,
                        factor: 2.0
                    }
                ],
                SolverOptions {
                    max_iter: 10,
                    deltachi: DEFAULT_DELTACHI,
                    sigma: None,
                    left_derivative: false
                }
            )
            .unwrap_err(),
            FitError::BadConstraintReference
        );
        // No free parameters at all.
        assert_eq!(
            leastsq_constrained(
                line,
                &xs,
                &ys,
                &[1.0, 2.0],
                &[Constraint::Fixed, Constraint::Fixed],
                SolverOptions {
                    max_iter: 10,
                    deltachi: DEFAULT_DELTACHI,
                    sigma: None,
                    left_derivative: false
                }
            )
            .unwrap_err(),
            FitError::NoFreeParameters
        );
    }

    // --- Multi-peak (simultaneous) Gaussian fit ----------------------------

    fn grid(n: usize) -> Vec<f64> {
        (0..n).map(|i| i as f64).collect()
    }

    /// Find the fitted triple whose centre is nearest `target`.
    fn nearest_peak(params: &[f64], target: f64) -> [f64; 3] {
        params
            .as_chunks::<3>()
            .0
            .iter()
            .min_by(|a, b| {
                (a[1] - target)
                    .abs()
                    .partial_cmp(&(b[1] - target).abs())
                    .unwrap()
            })
            .map(|t| [t[0], t[1], t[2]])
            .unwrap()
    }

    #[test]
    fn multi_gaussian_model_is_sum_of_single_gaussians() {
        let xs = grid(100);
        // Two peaks; compare against two single gaussian_model calls (bg = 0).
        let a = gaussian_model(&xs, &[100.0, 30.0, 8.0]);
        let b = gaussian_model(&xs, &[60.0, 70.0, 5.0]);
        let sum = multi_gaussian_model(&xs, &[100.0, 30.0, 8.0, 60.0, 70.0, 5.0]);
        for i in 0..xs.len() {
            assert!((sum[i] - (a[i] + b[i])).abs() < 1e-9, "mismatch at {i}");
        }
    }

    #[test]
    fn fit_multi_gaussian_recovers_two_peaks() {
        let xs = grid(100);
        let mut ys = gaussian_model(&xs, &[100.0, 30.0, 8.0]);
        for (yi, g) in ys.iter_mut().zip(gaussian_model(&xs, &[80.0, 70.0, 6.0])) {
            *yi += g;
        }
        let res = fit_multi_gaussian(
            &xs,
            &ys,
            8.0,
            DEFAULT_FIT_SENSITIVITY,
            &FitConstraintFlags::default(),
            SolverOptions::default(),
        )
        .expect("multi-peak fit should succeed");
        assert!(res.parameters.len() >= 6, "expected >=2 peaks");
        let p1 = nearest_peak(&res.parameters, 30.0);
        let p2 = nearest_peak(&res.parameters, 70.0);
        assert!((p1[1] - 30.0).abs() < 1.0, "centre1 {}", p1[1]);
        assert!((p1[0] - 100.0).abs() < 5.0, "height1 {}", p1[0]);
        assert!((p1[2] - 8.0).abs() < 1.0, "fwhm1 {}", p1[2]);
        assert!((p2[1] - 70.0).abs() < 1.0, "centre2 {}", p2[1]);
        assert!((p2[0] - 80.0).abs() < 5.0, "height2 {}", p2[0]);
        assert!((p2[2] - 6.0).abs() < 1.0, "fwhm2 {}", p2[2]);
    }

    #[test]
    fn fit_multi_gaussian_full_packages_names_errors_and_curve() {
        let xs = grid(100);
        let mut ys = gaussian_model(&xs, &[100.0, 30.0, 8.0]);
        for (yi, g) in ys.iter_mut().zip(gaussian_model(&xs, &[80.0, 70.0, 6.0])) {
            *yi += g;
        }
        let ir = fit_multi_gaussian_full(
            &xs,
            &ys,
            8.0,
            DEFAULT_FIT_SENSITIVITY,
            &FitConstraintFlags::default(),
            SolverOptions::default(),
        )
        .expect("multi-peak fit should succeed");
        let n = ir.fit.parameters.len();
        assert!(n >= 6 && n.is_multiple_of(3), "param count {n}");
        // Names, values, and errors all line up for the results table.
        assert_eq!(ir.fit.param_names.len(), n);
        assert_eq!(ir.std_errors().len(), n);
        assert_eq!(ir.fit.y_fit.len(), xs.len());
        // Per-peak naming is 1-based Height/Center/FWHM triples.
        assert_eq!(ir.fit.param_names[0], "Height1");
        assert_eq!(ir.fit.param_names[1], "Position1");
        assert_eq!(ir.fit.param_names[2], "FWHM1");
        // The packaged curve equals the model evaluated at the fitted params.
        assert_eq!(ir.fit.y_fit, multi_gaussian_model(&xs, &ir.fit.parameters));
        // Both peaks recovered.
        assert!((nearest_peak(&ir.fit.parameters, 30.0)[1] - 30.0).abs() < 1.0);
        assert!((nearest_peak(&ir.fit.parameters, 70.0)[1] - 70.0).abs() < 1.0);
    }

    #[test]
    fn fit_peak_constrained_all_free_recovers_peak() {
        let xs = grid(100);
        let ys = gaussian_model(&xs, &[60.0, 45.0, 7.0]);
        let cons = vec![Constraint::Free; 3];
        let ir = fit_peak_constrained(
            PeakModel::Gaussian,
            &xs,
            &ys,
            &cons,
            &FitConstraintFlags::default(),
            SolverOptions::default(),
        )
        .unwrap();
        let p = &ir.fit.parameters;
        assert!((p[1] - 45.0).abs() < 1.0, "centre {}", p[1]);
        assert!((p[2] - 7.0).abs() < 1.0, "fwhm {}", p[2]);
        assert_eq!(ir.fit.param_names, PeakModel::Gaussian.param_names_for(3));
    }

    #[test]
    fn fit_peak_constrained_fixed_holds_param_at_estimate() {
        let xs = grid(100);
        let ys = gaussian_model(&xs, &[60.0, 45.0, 7.0]);
        // The fixed parameter must stay bit-identical to its estimate.
        let p0 = PeakModel::Gaussian
            .estimate(&xs, &ys, &FitConstraintFlags::default())
            .unwrap();
        let mut cons = vec![Constraint::Free; 3];
        cons[1] = Constraint::Fixed; // hold the centre
        let ir = fit_peak_constrained(
            PeakModel::Gaussian,
            &xs,
            &ys,
            &cons,
            &FitConstraintFlags::default(),
            SolverOptions::default(),
        )
        .unwrap();
        assert_eq!(ir.fit.parameters[1], p0[1]);
    }

    #[test]
    fn fit_peak_from_uses_explicit_p0_and_recovers() {
        let xs = grid(100);
        let ys = gaussian_model(&xs, &[60.0, 45.0, 7.0]);
        // A deliberately-off initial guess; LM should still converge.
        let p0 = [20.0, 40.0, 12.0];
        let cons = vec![Constraint::Free; 3];
        let ir = fit_peak_from(
            PeakModel::Gaussian,
            &xs,
            &ys,
            &p0,
            &cons,
            SolverOptions::default(),
        )
        .unwrap();
        let p = &ir.fit.parameters;
        assert!((p[1] - 45.0).abs() < 1.0, "centre {}", p[1]);
        assert!((p[2] - 7.0).abs() < 1.0, "fwhm {}", p[2]);
        // fit_peak_constrained estimates p0 then delegates here, so the two
        // agree when started from the estimate.
        let est = PeakModel::Gaussian
            .estimate(&xs, &ys, &FitConstraintFlags::default())
            .unwrap();
        let via_estimate = fit_peak_from(
            PeakModel::Gaussian,
            &xs,
            &ys,
            &est,
            &cons,
            SolverOptions::default(),
        )
        .unwrap();
        let direct = fit_peak_constrained(
            PeakModel::Gaussian,
            &xs,
            &ys,
            &cons,
            &FitConstraintFlags::default(),
            SolverOptions::default(),
        )
        .unwrap();
        assert_eq!(via_estimate.fit.parameters, direct.fit.parameters);
    }

    #[test]
    fn fit_peak_constrained_rejects_count_mismatch() {
        let xs = grid(50);
        let ys = gaussian_model(&xs, &[60.0, 25.0, 7.0]);
        // Gaussian has 3 parameters; a 2-entry constraint vector is rejected.
        assert!(
            fit_peak_constrained(
                PeakModel::Gaussian,
                &xs,
                &ys,
                &[Constraint::Free; 2],
                &FitConstraintFlags::default(),
                SolverOptions::default()
            )
            .is_none()
        );
    }

    #[test]
    fn fit_multi_gaussian_single_peak() {
        let xs = grid(100);
        let ys = gaussian_model(&xs, &[50.0, 45.0, 7.0]);
        let res = fit_multi_gaussian(
            &xs,
            &ys,
            7.0,
            DEFAULT_FIT_SENSITIVITY,
            &FitConstraintFlags::default(),
            SolverOptions::default(),
        )
        .unwrap();
        let p = nearest_peak(&res.parameters, 45.0);
        assert!((p[0] - 50.0).abs() < 2.0, "height {}", p[0]);
        assert!((p[1] - 45.0).abs() < 0.5, "centre {}", p[1]);
        assert!((p[2] - 7.0).abs() < 0.5, "fwhm {}", p[2]);
    }

    #[test]
    fn estimate_multi_gaussian_seeds_height_and_position() {
        let xs = grid(100);
        let ys = gaussian_model(&xs, &[50.0, 45.0, 7.0]);
        let (seeds, cons) = estimate_multi_gaussian(
            &xs,
            &ys,
            7.0,
            DEFAULT_FIT_SENSITIVITY,
            &FitConstraintFlags::default(),
        )
        .unwrap();
        assert_eq!(seeds.len() % 3, 0);
        assert_eq!(seeds.len(), cons.len());
        // Final constraints: height Positive, centre Free, FWHM Positive.
        assert_eq!(cons[0], Constraint::Positive);
        assert_eq!(cons[1], Constraint::Free);
        assert_eq!(cons[2], Constraint::Positive);
    }

    /// Two peaks of height 100 (centre 30, fwhm 8) and 60 (centre 70, fwhm 6);
    /// expected constraints are silx `FitTheories.estimate_height_position_fwhm`
    /// output for each config (fittheories.py:420-452).
    fn two_peak_curve() -> (Vec<f64>, Vec<f64>) {
        let xs = grid(100);
        let mut ys = gaussian_model(&xs, &[100.0, 30.0, 8.0]);
        for (yi, g) in ys.iter_mut().zip(gaussian_model(&xs, &[60.0, 70.0, 6.0])) {
            *yi += g;
        }
        (xs, ys)
    }

    fn cons_for(flags: &FitConstraintFlags) -> Vec<Constraint> {
        let (xs, ys) = two_peak_curve();
        estimate_multi_gaussian(&xs, &ys, 8.0, DEFAULT_FIT_SENSITIVITY, flags)
            .unwrap()
            .1
    }

    #[test]
    fn constraint_flags_default_matches_silx_default_config() {
        let f = FitConstraintFlags::default();
        assert!(f.positive_height_area && f.positive_fwhm && f.force_peak_presence);
        assert!(!f.no_constraints && !f.same_fwhm && !f.quoted_position);
        use Constraint::{Free, Positive};
        assert_eq!(
            cons_for(&f),
            [Positive, Free, Positive, Positive, Free, Positive]
        );
    }

    #[test]
    fn constraint_flags_quoted_position_bounds_to_data_range() {
        let f = FitConstraintFlags {
            quoted_position: true,
            ..Default::default()
        };
        let q = Constraint::Quoted {
            min: 0.0,
            max: 99.0,
        };
        use Constraint::Positive;
        assert_eq!(cons_for(&f), [Positive, q, Positive, Positive, q, Positive]);
    }

    #[test]
    fn constraint_flags_same_fwhm_ties_other_peaks_to_the_largest() {
        let f = FitConstraintFlags {
            same_fwhm: true,
            ..Default::default()
        };
        let c = cons_for(&f);
        assert_eq!(c[2], Constraint::Positive);
        assert_eq!(
            c[5],
            Constraint::Factor {
                reference: 2,
                factor: 1.0
            }
        );
    }

    #[test]
    fn constraint_flags_no_constraints_and_unset_positive_leave_all_free() {
        let none = FitConstraintFlags {
            no_constraints: true,
            same_fwhm: true,
            quoted_position: true,
            ..Default::default()
        };
        assert!(cons_for(&none).iter().all(|c| *c == Constraint::Free));
        let unset = FitConstraintFlags {
            positive_height_area: false,
            positive_fwhm: false,
            ..Default::default()
        };
        assert!(cons_for(&unset).iter().all(|c| *c == Constraint::Free));
    }

    #[test]
    fn constraint_flags_force_peak_presence_off_returns_no_peaks_on_flat_data() {
        let xs = grid(100);
        let ys = vec![1.0; 100];
        let off = FitConstraintFlags {
            force_peak_presence: false,
            ..Default::default()
        };
        assert_eq!(
            estimate_multi_gaussian(&xs, &ys, 8.0, DEFAULT_FIT_SENSITIVITY, &off),
            Ok((Vec::new(), Vec::new()))
        );
        // Forced peak on flat data: silx's quick refine raises "Singular
        // matrix" (flat 1.0/3.0, zeros and a ramp all do).
        for ys in [ys.clone(), vec![3.0; 100], vec![0.0; 100], xs.clone()] {
            assert_eq!(
                estimate_multi_gaussian(
                    &xs,
                    &ys,
                    8.0,
                    DEFAULT_FIT_SENSITIVITY,
                    &Default::default()
                ),
                Err(FitError::SingularMatrix)
            );
        }
    }

    #[test]
    fn fit_error_text_is_the_silx_exception_message() {
        for (e, text, lin_alg) in [
            (FitError::SingularMatrix, "Singular matrix", true),
            (
                FitError::NoFreeParameters,
                "No free parameters to fit",
                false,
            ),
            (
                FitError::InvalidConstraint,
                "Invalid parameter limits",
                false,
            ),
            (
                FitError::NonFinite,
                "array must not contain infs or NaNs",
                false,
            ),
        ] {
            assert_eq!(e.to_string(), text);
            assert_eq!(e.is_lin_alg_error(), lin_alg, "{e:?}");
        }
    }

    #[test]
    fn estimate_multi_gaussian_rejects_empty_and_mismatch() {
        assert_eq!(
            estimate_multi_gaussian(&[], &[], 5.0, 2.5, &FitConstraintFlags::default()),
            Err(FitError::NotEnoughData)
        );
        assert_eq!(
            estimate_multi_gaussian(
                &[0.0, 1.0],
                &[1.0],
                5.0,
                2.5,
                &FitConstraintFlags::default()
            ),
            Err(FitError::LengthMismatch)
        );
    }

    #[test]
    fn estimate_multi_gaussian_seeds_an_edge_adjacent_peak() {
        // Edge-padded peak_search (fittheories.py:280-313) seeds the peak near
        // the last sample. Values are silx's FitTheories estimate (auto fwhm)
        // for 100/40/8 + 80/c/8 on arange(100); c=99 and a fixed fwhm of 8 at
        // c=98 raise LinAlgError "Singular matrix" in silx's quick refine.
        let xs = grid(100);
        let make = |c: f64| -> Vec<f64> {
            xs.iter()
                .map(|&x| {
                    gaussian_model(&[x], &[100.0, 40.0, 8.0, 0.0])[0]
                        + gaussian_model(&[x], &[80.0, c, 8.0, 0.0])[0]
                })
                .collect()
        };
        let flags = FitConstraintFlags::default();
        let estimate = |c: f64, fwhm: Option<f64>| {
            let ys = make(c);
            let f = fwhm.unwrap_or_else(|| crate::core::peaks::guess_fwhm(&ys));
            estimate_multi_gaussian(&xs, &ys, f, DEFAULT_FIT_SENSITIVITY, &flags).map(|r| r.0)
        };
        let close = |got: Result<Vec<f64>, FitError>, want: [f64; 6]| {
            let got = got.expect("estimate succeeds");
            assert_eq!(got.len(), 6, "{got:?}");
            for (g, w) in got.iter().zip(want) {
                assert!((g - w).abs() < 1e-3, "{got:?} vs {want:?}");
            }
        };
        close(
            estimate(97.0, None),
            [100.0, 40.0, 8.0, 23.583, 95.575, 3.725],
        );
        close(
            estimate(98.0, None),
            [100.0, 40.0, 8.0, 13.206, 96.231, 2.931],
        );
        assert_eq!(estimate(99.0, None), Err(FitError::SingularMatrix));
        assert_eq!(estimate(98.0, Some(8.0)), Err(FitError::SingularMatrix));
    }

    #[test]
    fn fit_manager_sensitivity_seeds_marginal_peaks_the_pyx_default_misses() {
        // silx FitManager estimation searches with DEFAULT_CONFIG
        // ["Sensitivity"] = 2.5 (fittheories.py:107, passed as search_sens at
        // :338/:356), not the standalone peak_search pyx default of 3.5. On a
        // high baseline, a small peak's significance (~curvature / sqrt(level))
        // can land between the two: here the h=100 peak at x=140 on a 10000
        // baseline is found at 2.5 but dropped at 3.5, so the FitManager
        // default seeds 2 peaks (6 params) where 3.5 would seed only 1.
        assert_eq!(DEFAULT_FIT_SENSITIVITY, 2.5);
        let fwhm = 8.0;
        let xs = grid(200);
        let ys: Vec<f64> = xs
            .iter()
            .map(|&x| {
                10000.0
                    + gaussian_model(&[x], &[2000.0, 60.0, fwhm, 0.0])[0]
                    + gaussian_model(&[x], &[100.0, 140.0, fwhm, 0.0])[0]
            })
            .collect();
        let (seeds_fit, _) = estimate_multi_gaussian(
            &xs,
            &ys,
            fwhm,
            DEFAULT_FIT_SENSITIVITY,
            &FitConstraintFlags::default(),
        )
        .unwrap();
        assert_eq!(
            seeds_fit.len(),
            6,
            "FitManager sensitivity must seed both peaks"
        );
        let (seeds_pyx, _) = estimate_multi_gaussian(
            &xs,
            &ys,
            fwhm,
            crate::core::peaks::DEFAULT_PEAK_SENSITIVITY,
            &FitConstraintFlags::default(),
        )
        .unwrap();
        assert_eq!(
            seeds_pyx.len(),
            3,
            "the pyx default 3.5 drops the marginal peak"
        );
    }

    #[test]
    fn estimation_seeds_baseline_corrected_heights() {
        // R2-29: silx seeds `y[peak] − bg[peak]` (fittheories.py:374/:378)
        // and refines against `yw = y − bg` (:386-387), where bg is the
        // default strip background — DEFAULT_CONFIG StripBackgroundFlag /
        // SmoothingFlag are True (:142-147). On a 100-high flat baseline the
        // h=10 peak must seed/refine to ~10, not ~110.
        let xs: Vec<f64> = (0..81).map(|i| i as f64 * 0.5).collect();
        let ys: Vec<f64> = xs
            .iter()
            .map(|&x| 100.0 + gaussian_model(&[x], &[10.0, 20.0, 3.0, 0.0])[0])
            .collect();
        let (seeds, _) = estimate_multi_gaussian(
            &xs,
            &ys,
            6.0,
            DEFAULT_FIT_SENSITIVITY,
            &FitConstraintFlags::default(),
        )
        .unwrap();
        assert_eq!(seeds.len(), 3, "one peak, got {seeds:?}");
        assert!(
            seeds[0] > 5.0 && seeds[0] < 30.0,
            "height must be baseline-corrected, got {}",
            seeds[0]
        );
        assert!((seeds[1] - 20.0).abs() < 2.0, "centre {}", seeds[1]);
    }

    #[test]
    fn forced_peak_is_picked_from_the_stripped_signal() {
        // R2-29: when the search finds nothing, ForcePeakPresence takes the
        // argmax of `y − bg` (fittheories.py:361-364), not of raw `y`. On a
        // steep ramp the raw maximum is the ramp's top-right sample; the
        // stripped maximum is the actual peak.
        let xs: Vec<f64> = (0..81).map(|i| i as f64 * 0.5).collect();
        let ys: Vec<f64> = xs
            .iter()
            .map(|&x| 2.0 * x + gaussian_model(&[x], &[10.0, 20.0, 3.0, 0.0])[0])
            .collect();
        // Absurd sensitivity: the search returns nothing, forcing the pick.
        let (seeds, _) =
            estimate_multi_gaussian(&xs, &ys, 6.0, 1e9, &FitConstraintFlags::default()).unwrap();
        assert_eq!(seeds.len(), 3, "forced single peak, got {seeds:?}");
        assert!(
            (seeds[1] - 20.0).abs() < 3.0,
            "forced pick must come from y − bg (peak at 20), got centre {}",
            seeds[1]
        );
    }

    // --- Non-peak theories: erf, step/slit/atan models, estimators ---------

    #[test]
    fn erf_matches_known_values() {
        // Reference values to full precision; A&S 7.1.26 is good to ~1.5e-7.
        assert_eq!(erf(0.0), 0.0);
        assert!((erf(0.5) - 0.520_499_877_813_046_5).abs() < 1e-6);
        assert!((erf(1.0) - 0.842_700_792_949_714_9).abs() < 1e-6);
        assert!((erf(2.0) - 0.995_322_265_018_952_7).abs() < 1e-6);
        // Odd symmetry.
        assert!((erf(-1.0) + erf(1.0)).abs() < 1e-12);
    }

    #[test]
    fn erfc_keeps_relative_precision_into_the_far_tail() {
        // R2-30: `1 - erf(x)` collapses to exactly 0 for x >= ~5.9; the
        // vendored fdlibm `erfc` computes the tail directly, keeping <1 ulp
        // relative accuracy like the libm `erfc` silx links. References are
        // libm values (Python `math.erfc`).
        for &(x, reference) in &[
            (0.5, 0.479_500_122_186_953_5),
            (2.0, 4.677_734_981_047_264_5e-3),
            (5.0, 1.537_459_794_428_035e-12),
            (6.0, 2.151_973_671_249_891_3e-17),
            (10.0, 2.088_487_583_762_544_6e-45),
            (15.0, 7.212_994_172_451_208e-100),
            (26.0, 5.663_192_408_856_143e-296),
        ] {
            let rel = (erfc(x) - reference) / reference;
            assert!(rel.abs() < 1e-13, "erfc({x}) rel err {rel:e}");
        }
        // Exact anchor points and the negative branch.
        assert_eq!(erfc(0.0), 1.0);
        assert!((erfc(-2.0) - (2.0 - erfc(2.0))).abs() < 1e-15);
        assert!((erfc(-10.0) - 2.0).abs() < 1e-12);
        // erfc = 1 - erf to rounding error where both are O(1).
        for &x in &[-2.0, -0.3, 0.0, 0.7, 1.5] {
            assert!((erfc(x) - (1.0 - erf(x))).abs() < 1e-15);
        }
    }

    #[test]
    fn hypermet_tail_survives_the_large_erfc_argument_regime() {
        // R2-30 end-to-end: sigma=5, st_slope=0.7, dx=+5 puts the short-tail
        // erfc argument at w = 5.7578… — where `1 - erf` was exactly 0, zeroing
        // the tail (and its LM gradient). Reference computed with libm erfc:
        // gauss 4.839414490382867 + tail 4.183776300786361.
        let fwhm = 11.774_100_225_154_747; // sigma = 5.0
        let params = [100.0, 50.0, fwhm, 1.0, 0.7, 0.0, 0.0, 0.0, 0.0];
        let y = hypermet_model(&[55.0], &params)[0];
        let reference = 9.023_190_791_169_228;
        assert!(
            ((y - reference) / reference).abs() < 1e-9,
            "hypermet tail regime: {y} vs {reference}"
        );
    }

    #[test]
    fn convolve_valid_matches_numpy_reversed_kernel() {
        // numpy reverses the kernel: out[k] = sum_j y[k+j] * kernel[m-1-j].
        // [1,0,0] picks y[k+2], so valid output is [y[2], y[3]].
        assert_eq!(
            convolve_valid(&[1.0, 2.0, 3.0, 4.0], &[1.0, 0.0, 0.0]),
            vec![3.0, 4.0]
        );
        // Step-up edge kernel on a ramp: single 'valid' output = 2.5.
        let out = convolve_valid(&[1.0, 2.0, 3.0, 4.0, 5.0], &[0.25, 0.75, 0.0, -0.75, -0.25]);
        assert_eq!(out.len(), 1);
        assert!((out[0] - 2.5).abs() < 1e-12);
        // Kernel longer than data → empty.
        assert!(convolve_valid(&[1.0], &[1.0, 2.0]).is_empty());
    }

    #[test]
    fn stepup_model_half_height_at_center_and_asymptotes() {
        let p = [10.0, 0.0, 4.0]; // height, center, fwhm
        // erf(0)=0 exactly → exactly height/2 at the centre.
        assert_eq!(stepup_model(&[0.0], &p)[0], 5.0);
        // Asymptotes: 0 on the far left, height on the far right.
        assert!(stepup_model(&[-1000.0], &p)[0].abs() < 1e-9);
        assert!((stepup_model(&[1000.0], &p)[0] - 10.0).abs() < 1e-9);
        // Monotone increasing.
        let xs = linspace(-20.0, 20.0, 81);
        let ys = stepup_model(&xs, &p);
        assert!(ys.windows(2).all(|w| w[1] >= w[0]));
    }

    #[test]
    fn stepdown_model_half_height_at_center_and_asymptotes() {
        let p = [10.0, 0.0, 4.0];
        assert_eq!(stepdown_model(&[0.0], &p)[0], 5.0); // erfc(0)=1
        assert!((stepdown_model(&[-1000.0], &p)[0] - 10.0).abs() < 1e-9);
        assert!(stepdown_model(&[1000.0], &p)[0].abs() < 1e-9);
        let xs = linspace(-20.0, 20.0, 81);
        let ys = stepdown_model(&xs, &p);
        assert!(ys.windows(2).all(|w| w[1] <= w[0]));
    }

    #[test]
    fn atan_stepup_model_half_height_at_center_and_monotonic() {
        let p = [10.0, 0.0, 4.0]; // height, position, width
        assert_eq!(atan_stepup_model(&[0.0], &p)[0], 5.0); // atan(0)=0
        assert!(atan_stepup_model(&[-1.0e8], &p)[0].abs() < 1e-6);
        assert!((atan_stepup_model(&[1.0e8], &p)[0] - 10.0).abs() < 1e-6);
        let xs = linspace(-50.0, 50.0, 101);
        let ys = atan_stepup_model(&xs, &p);
        assert!(ys.windows(2).all(|w| w[1] >= w[0]));
    }

    #[test]
    fn slit_model_is_symmetric_and_localised() {
        let p = [10.0, 0.0, 10.0, 2.0]; // height, position, fwhm, beamfwhm
        // Symmetric about the position.
        for &d in &[1.0, 3.0, 7.0, 12.0] {
            let a = slit_model(&[d], &p)[0];
            let b = slit_model(&[-d], &p)[0];
            assert!((a - b).abs() < 1e-12, "slit asymmetric at {d}: {a} vs {b}");
        }
        // Inside the slit it is high; far outside it is 0.
        assert!(slit_model(&[0.0], &p)[0] > 5.0);
        assert!(slit_model(&[1000.0], &p)[0].abs() < 1e-9);
        assert!(slit_model(&[-1000.0], &p)[0].abs() < 1e-9);
    }

    #[test]
    fn estimate_stepup_recovers_center_height_bg() {
        // silx estimate_stepup (fittheories.py:1150-1157): on a positive
        // baseline (min(y) = 3 > 0) the seeded height is the rescaled
        // derivative-peak height ≈ max(y) = 11, not the amplitude
        // max - min = 8 (which estimate_stepdown keeps).
        let xs = linspace(0.0, 100.0, 101);
        let ys: Vec<f64> = stepup_model(&xs, &[8.0, 40.0, 6.0])
            .iter()
            .map(|v| v + 3.0)
            .collect();
        let s = estimate_stepup(&xs, &ys, &FitConstraintFlags::default()).unwrap();
        assert_eq!(s.len(), 3);
        assert!((s[0] - 11.0).abs() < 0.5, "height seed {}", s[0]);
        assert!((s[1] - 40.0).abs() < 3.0, "center seed {}", s[1]);
    }

    #[test]
    fn estimate_stepup_zero_baseline_height_is_the_amplitude() {
        // Boundary: with min(y) = 0 the rescaled derivative peak ≈ max(y)
        // = amplitude, so the height seed stays ≈ 8 either way.
        let xs = linspace(0.0, 100.0, 101);
        let ys = stepup_model(&xs, &[8.0, 40.0, 6.0]);
        let s = estimate_stepup(&xs, &ys, &FitConstraintFlags::default()).unwrap();
        assert!((s[0] - 8.0).abs() < 0.5, "height seed {}", s[0]);
    }

    #[test]
    fn estimate_atan_stepup_inherits_the_stepup_height_rule() {
        // silx's Atan theory estimates via estimate_stepup
        // (fittheories.py:1466), so it seeds ≈ max(y) on a positive baseline
        // too.
        let xs = linspace(0.0, 100.0, 101);
        let ys: Vec<f64> = stepup_model(&xs, &[8.0, 40.0, 6.0])
            .iter()
            .map(|v| v + 3.0)
            .collect();
        let s = estimate_atan_stepup(&xs, &ys, &FitConstraintFlags::default()).unwrap();
        assert!((s[0] - 11.0).abs() < 0.5, "height seed {}", s[0]);
    }

    #[test]
    fn estimate_stepdown_recovers_center_height_bg() {
        let xs = linspace(0.0, 100.0, 101);
        let ys: Vec<f64> = stepdown_model(&xs, &[8.0, 40.0, 6.0])
            .iter()
            .map(|v| v + 3.0)
            .collect();
        let s = estimate_stepdown(&xs, &ys, &FitConstraintFlags::default()).unwrap();
        assert_eq!(s.len(), 3);
        assert!((s[0] - 8.0).abs() < 0.5, "height seed {}", s[0]);
        assert!((s[1] - 40.0).abs() < 3.0, "center seed {}", s[1]);
    }

    #[test]
    fn estimate_slit_centers_on_the_slit() {
        let xs = linspace(0.0, 100.0, 201);
        let ys: Vec<f64> = slit_model(&xs, &[10.0, 50.0, 20.0, 3.0])
            .iter()
            .map(|v| v + 2.0)
            .collect();
        let s = estimate_slit(&xs, &ys, &FitConstraintFlags::default()).unwrap();
        assert_eq!(s.len(), 4);
        assert!((s[1] - 50.0).abs() < 2.0, "position seed {}", s[1]);
        // On a positive x domain the raw beamfwhm (>= 0.5 * centre_down) always
        // exceeds edge_distance / 10, so the min clamp binds: the derivative
        // peaks sit at 40.557 / 59.443, giving 1.8886274408189245 in silx
        // `estimate_slit` (ref16.py; fittheories.py:1077).
        assert!(
            (s[3] - 1.8886274408189245).abs() < 1e-6,
            "beamfwhm seed {}",
            s[3]
        );
    }

    #[test]
    fn estimate_slit_beamfwhm_reproduces_the_silx_index_quirk() {
        // silx seeds beamfwhm = 0.5 * (largestup[2] + largestdown[1]) — the up
        // FWHM averaged with the down-step CENTRE, not the down FWHM
        // (fittheories.py:1076; the docstring at :1065 says "average of FWHM"
        // but the code indexes the centre). On a negative x domain the down
        // centre is negative, the raw value goes negative, the min clamp keeps
        // it, and the max clamp floors it at range * 3 / len(x)
        // (fittheories.py:1077-1078) — whereas averaging the two FWHMs (both
        // positive, ~22 here) would clamp at edge_distance / 10 = 2 instead.
        let xs = linspace(-100.0, 0.0, 201);
        let ys: Vec<f64> = slit_model(&xs, &[10.0, -50.0, 20.0, 3.0])
            .iter()
            .map(|v| v + 2.0)
            .collect();
        let s = estimate_slit(&xs, &ys, &FitConstraintFlags::default()).unwrap();
        let floor = 100.0 * 3.0 / 201.0;
        assert!(
            (s[3] - floor).abs() < 1e-9,
            "beamfwhm {} must sit on the range*3/n floor {}",
            s[3],
            floor
        );
    }

    #[test]
    fn peak_model_names_and_parameters_are_silx_theory_labels() {
        // silx `FitTheories.THEORY` keys and `parameters` (fittheories.py:1323-1530).
        let cases: [(PeakModel, &str, &[&str]); 19] = [
            (
                PeakModel::Gaussian,
                "Gaussians",
                &["Height", "Position", "FWHM"],
            ),
            (
                PeakModel::Lorentzian,
                "Lorentz",
                &["Height", "Position", "FWHM"],
            ),
            (
                PeakModel::GaussianArea,
                "Area Gaussians",
                &["Area", "Position", "FWHM"],
            ),
            (
                PeakModel::LorentzianArea,
                "Area Lorentz",
                &["Area", "Position", "FWHM"],
            ),
            (
                PeakModel::PseudoVoigt,
                "Pseudo-Voigt Line",
                &["Height", "Position", "FWHM", "Eta"],
            ),
            (
                PeakModel::AreaPseudoVoigt,
                "Area Pseudo-Voigt",
                &["Area", "Position", "FWHM", "Eta"],
            ),
            (
                PeakModel::SplitGaussian,
                "Split Gaussian",
                &["Height", "Position", "LowFWHM", "HighFWHM"],
            ),
            (
                PeakModel::SplitLorentzian,
                "Split Lorentz",
                &["Height", "Position", "LowFWHM", "HighFWHM"],
            ),
            (
                PeakModel::SplitPseudoVoigt,
                "Split Pseudo-Voigt",
                &["Height", "Position", "LowFWHM", "HighFWHM", "Eta"],
            ),
            (
                PeakModel::SplitPseudoVoigt2,
                "Split Pseudo-Voigt 2",
                &[
                    "Height", "Position", "LowFWHM", "HighFWHM", "LowEta", "HighEta",
                ],
            ),
            (
                PeakModel::StepDown,
                "Step Down",
                &["Height", "Position", "FWHM"],
            ),
            (
                PeakModel::StepUp,
                "Step Up",
                &["Height", "Position", "FWHM"],
            ),
            (
                PeakModel::Slit,
                "Slit",
                &["Height", "Position", "FWHM", "BeamFWHM"],
            ),
            (
                PeakModel::AtanStepUp,
                "Atan",
                &["Height", "Position", "Width"],
            ),
            (
                PeakModel::Hypermet,
                "Hypermet",
                &[
                    "G_Area", "Position", "FWHM", "ST_Area", "ST_Slope", "LT_Area", "LT_Slope",
                    "Step_H",
                ],
            ),
            (
                PeakModel::Polynomial2,
                "Degree 2 Polynomial",
                &["a", "b", "c"],
            ),
            (
                PeakModel::Polynomial3,
                "Degree 3 Polynomial",
                &["a", "b", "c", "d"],
            ),
            (
                PeakModel::Polynomial4,
                "Degree 4 Polynomial",
                &["a", "b", "c", "d", "e"],
            ),
            (
                PeakModel::Polynomial5,
                "Degree 5 Polynomial",
                &["a", "b", "c", "d", "e", "f"],
            ),
        ];
        for (model, name, params) in cases {
            assert_eq!(model.name(), name);
            assert_eq!(model.param_names(), params, "{name}");
        }
    }

    #[test]
    fn peak_model_step_variants_delegate() {
        assert_eq!(PeakModel::StepUp.name(), "Step Up");
        assert_eq!(PeakModel::StepDown.name(), "Step Down");
        assert_eq!(PeakModel::Slit.name(), "Slit");
        assert_eq!(PeakModel::AtanStepUp.name(), "Atan");
        assert_eq!(
            PeakModel::StepUp.param_names(),
            vec!["Height", "Position", "FWHM"]
        );
        assert_eq!(PeakModel::Slit.param_names().len(), 4);
        assert_eq!(
            PeakModel::AtanStepUp.param_names(),
            vec!["Height", "Position", "Width"]
        );
        // eval delegates to the matching model function.
        let xs = linspace(-5.0, 5.0, 11);
        let p = [3.0, 0.0, 2.0];
        assert_eq!(PeakModel::StepUp.eval(&xs, &p), stepup_model(&xs, &p));
        assert_eq!(PeakModel::StepDown.eval(&xs, &p), stepdown_model(&xs, &p));
        assert_eq!(
            PeakModel::AtanStepUp.eval(&xs, &p),
            atan_stepup_model(&xs, &p)
        );
    }

    #[test]
    fn iterative_fit_recovers_stepup() {
        let xs = linspace(0.0, 100.0, 101);
        let truth = [8.0, 40.0, 6.0];
        let ys = stepup_model(&xs, &truth);
        let fit = IterativeFit::new(PeakModel::StepUp)
            .fit_full(&xs, &ys)
            .unwrap();
        let p = &fit.fit.parameters;
        assert!((p[0] - truth[0]).abs() < 1.0, "height {}", p[0]);
        assert!((p[1] - truth[1]).abs() < 1.0, "center {}", p[1]);
    }

    // --- Peak-on-background fit (silx background-then-peak workflow) --------

    #[test]
    fn fit_peak_with_background_none_is_byte_identical_to_plain_fit() {
        use crate::core::background::{Background, BackgroundConfig};
        let xs = grid(100);
        let ys = gaussian_model(&xs, &[100.0, 50.0, 8.0]);
        let bgfit = fit_peak_with_background(
            PeakModel::Gaussian,
            Background::None.with(&BackgroundConfig::default()),
            &xs,
            &ys,
            &FitConstraintFlags::default(),
            SolverOptions::default(),
        )
        .unwrap();
        let plain = IterativeFit::new(PeakModel::Gaussian)
            .fit_full(&xs, &ys)
            .unwrap();
        // No background: residual == y exactly, so the peak fit and the total
        // curve match the plain iterative fit bit-for-bit.
        assert!(bgfit.background.iter().all(|&b| b == 0.0));
        assert_eq!(bgfit.peak.fit.parameters, plain.fit.parameters);
        assert_eq!(bgfit.total, bgfit.peak.fit.y_fit);
        assert_eq!(bgfit.total, plain.fit.y_fit);
    }

    #[test]
    fn fit_peak_with_background_constant_offset_recovers_peak() {
        use crate::core::background::{Background, BackgroundConfig};
        let xs = grid(100);
        // Gaussian sitting on a +25 constant pedestal.
        let ys: Vec<f64> = gaussian_model(&xs, &[100.0, 50.0, 8.0])
            .iter()
            .map(|v| v + 25.0)
            .collect();
        let bgfit = fit_peak_with_background(
            PeakModel::Gaussian,
            Background::Constant.with(&BackgroundConfig::default()),
            &xs,
            &ys,
            &FitConstraintFlags::default(),
            SolverOptions::default(),
        )
        .unwrap();
        // Constant background = min(y) ≈ the 25 pedestal (tails approach it).
        assert!(
            (bgfit.background[0] - 25.0).abs() < 1.0,
            "background {}",
            bgfit.background[0]
        );
        assert!(bgfit.background.iter().all(|&b| b == bgfit.background[0]));
        // Centre recovered, and the reconstructed total tracks the data.
        // Parameters: Constant, then Height, Center, FWHM.
        let p = &bgfit.peak.fit.parameters;
        assert_eq!(p.len(), 4);
        assert!((p[2] - 50.0).abs() < 2.0, "centre {}", p[2]);
        let max_err = ys
            .iter()
            .zip(&bgfit.total)
            .map(|(&d, &t)| (d - t).abs())
            .fold(0.0_f64, f64::max);
        assert!(max_err < 5.0, "max |data - total| = {max_err}");
    }

    #[test]
    fn fit_peak_with_background_linear_recovers_peak_on_slope() {
        use crate::core::background::{Background, BackgroundConfig};
        let xs = grid(120);
        // Gaussian on a rising line y = 0.5*x + 10.
        let base = line(&xs, &[0.5, 10.0]);
        let peak = gaussian_model(&xs, &[80.0, 60.0, 8.0]);
        let ys: Vec<f64> = base.iter().zip(&peak).map(|(&b, &p)| b + p).collect();
        let bgfit = fit_peak_with_background(
            PeakModel::Gaussian,
            Background::Linear.with(&BackgroundConfig::default()),
            &xs,
            &ys,
            &FitConstraintFlags::default(),
            SolverOptions::default(),
        )
        .unwrap();
        // The fitted background follows the positive slope.
        assert!(
            *bgfit.background.last().unwrap() > bgfit.background[0],
            "background not rising: {} -> {}",
            bgfit.background[0],
            bgfit.background.last().unwrap()
        );
        // Peak centre and width recovered on the residual.
        let p = &bgfit.peak.fit.parameters;
        assert!((p[3] - 60.0).abs() < 3.0, "centre {}", p[3]);
        assert!((p[4] - 8.0).abs() < 4.0, "fwhm {}", p[4]);
        // Total tracks the data (peak height 80 → allow a modest residual).
        let max_err = ys
            .iter()
            .zip(&bgfit.total)
            .map(|(&d, &t)| (d - t).abs())
            .fold(0.0_f64, f64::max);
        assert!(max_err < 12.0, "max |data - total| = {max_err}");
    }

    /// The data of `ref1.py` (silx FitManager reference): a Gaussian
    /// (height 20, centre 5, FWHM 0.8) on `3 + 0.4 x`, with a deterministic
    /// integer-hash noise, sampled at 201 points over [0, 10].
    fn silx_reference_data() -> (Vec<f64>, Vec<f64>) {
        let n = 201;
        let xs: Vec<f64> = (0..n).map(|i| 10.0 * i as f64 / (n - 1) as f64).collect();
        let sigma = 0.8 / 2.35482;
        let ys = xs
            .iter()
            .enumerate()
            .map(|(i, &x)| {
                let noise = ((i * 7919) % 101) as f64 / 200.0 - 0.25;
                3.0 + 0.4 * x + 20.0 * (-0.5 * ((x - 5.0) / sigma).powi(2)).exp() + noise
            })
            .collect();
        (xs, ys)
    }

    /// Assert `fit` matches silx's `FitManager.fit_results` / `chisq`.
    fn assert_matches_silx(fit: &BackgroundPeakFit, values: &[f64], chisq: f64) {
        let p = &fit.peak.fit.parameters;
        assert_eq!(p.len(), values.len(), "{:?}", fit.peak.fit.param_names);
        for (i, (&got, &want)) in p.iter().zip(values).enumerate() {
            assert!(
                (got - want).abs() <= 1e-5 * want.abs().max(1.0),
                "{} = {got}, silx {want}",
                fit.peak.fit.param_names[i]
            );
        }
        let rc = fit.peak.reduced_chisq();
        assert!(
            (rc - chisq).abs() <= 1e-5 * chisq,
            "chisq {rc}, silx {chisq}"
        );
    }

    #[test]
    fn weighted_linear_and_gaussian_estimate_match_silx_leastsq() {
        // silx `leastsq(model, x, y, p0, sigma=...)` on the same data; the Gaussian
        // runs from this estimator's own seed (ref6.py), since silx stops at
        // deltachi from wherever it starts.
        let (xs, ys) = silx_reference_data();
        let sqrt_y: Vec<f64> = ys.iter().map(|y| y.sqrt()).collect();
        let mut explicit: Vec<f64> = (0..xs.len())
            .map(|i| 0.1 + 0.05 * i as f64 / xs.len() as f64 * 10.0)
            .collect();
        explicit[10] = 0.0;
        let close = |got: &[f64], want: &[f64]| {
            for (g, w) in got.iter().zip(want) {
                assert!((g - w).abs() <= 1e-5 * w.abs().max(1.0), "{g} vs silx {w}");
            }
        };
        let lin = |s: &[f64]| {
            LinearFit
                .fit_weighted(&xs, &ys, Some(s))
                .unwrap()
                .parameters
        };
        close(&lin(&sqrt_y), &[0.4471723940803459, 3.3253431691506417]);
        close(&lin(&explicit), &[0.8060121302931904, 2.9031943725819422]);
        let gau = |s: &[f64]| {
            GaussianEstimateFit
                .fit_weighted(&xs, &ys, Some(s))
                .unwrap()
                .parameters
        };
        close(
            &gau(&sqrt_y),
            &[
                20.11474475690026,
                5.0090684933534755,
                0.3511744638019683,
                4.647414162950466,
            ],
        );
        close(
            &gau(&explicit),
            &[
                20.791627249095995,
                5.006569001632782,
                0.37061991558872176,
                3.804866697398955,
            ],
        );
        // Unweighted results are unchanged by the weighted path.
        assert_eq!(
            LinearFit.fit(&xs, &ys).unwrap().parameters,
            LinearFit.fit_weighted(&xs, &ys, None).unwrap().parameters
        );
        // A sigma of the wrong length is rejected.
        assert!(LinearFit.fit_weighted(&xs, &ys, Some(&[1.0])).is_none());
        assert!(
            GaussianEstimateFit
                .fit_weighted(&xs, &ys, Some(&[1.0]))
                .is_none()
        );
    }

    /// `ref15.py` curves: two Gaussians (8 @ 3, 15 @ 7) on a constant, and the
    /// same noise on a two-step edge and a slit.
    fn silx_two_peak_data() -> (Vec<f64>, Vec<f64>, Vec<f64>, Vec<f64>) {
        let xs: Vec<f64> = (0..201).map(|i| 10.0 * i as f64 / 200.0).collect();
        let noise = |i: usize| ((i * 7919) % 101) as f64 / 200.0 - 0.25;
        let g = |x: f64, h: f64, c: f64, w: f64| h * (-0.5 * ((x - c) / w).powi(2)).exp();
        let sig = |x: f64, c: f64, w: f64| 1.0 / (1.0 + (-(x - c) / w).exp());
        let peaks = xs
            .iter()
            .enumerate()
            .map(|(i, &x)| 2.0 + g(x, 8.0, 3.0, 0.4) + g(x, 15.0, 7.0, 0.6) + noise(i))
            .collect();
        let steps = xs
            .iter()
            .enumerate()
            .map(|(i, &x)| 1.0 + 5.0 * sig(x, 3.0, 0.15) + 9.0 * sig(x, 7.0, 0.15) + 0.2 * noise(i))
            .collect();
        let slit = xs
            .iter()
            .enumerate()
            .map(|(i, &x)| {
                1.0 + 8.0 * sig(x, 3.0, 0.1) - 8.0 * sig(x, 7.0, 0.1) + 0.3 * x + 0.1 * noise(i)
            })
            .collect();
        (xs, peaks, steps, slit)
    }

    fn assert_close(got: &[f64], want: &[f64]) {
        assert_eq!(got.len(), want.len(), "{got:?}");
        for (g, w) in got.iter().zip(want) {
            assert!(
                (g - w).abs() <= 1e-6 * w.abs().max(1.0),
                "{got:?} vs silx {want:?}"
            );
        }
    }

    #[test]
    fn peak_estimators_seed_every_silx_peak() {
        // silx FitTheories.estimate_* (ref15.py): one group per found peak,
        // the second (largest) being height 15.07 @ 6.999; no background.
        let (xs, ys, _, _) = silx_two_peak_data();
        let (h, c, f) = (15.066349056063551, 6.9992154871985255, 1.43084860303766);
        let got = estimate_height_position_fwhm(&xs, &ys).unwrap();
        assert_close(&[got.0, got.1, got.2], &[h, c, f]);
        let flags = FitConstraintFlags::default();
        let last = |p: Vec<f64>, n: usize| p[p.len() - n..].to_vec();
        for (p, n) in [
            (estimate_gaussian_area(&xs, &ys, &flags).unwrap(), 3),
            (estimate_lorentzian_area(&xs, &ys, &flags).unwrap(), 3),
            (estimate_pseudo_voigt_area(&xs, &ys, &flags).unwrap(), 4),
            (estimate_split_pseudo_voigt2(&xs, &ys, &flags).unwrap(), 6),
        ] {
            assert_eq!(p.len(), 2 * n, "{p:?}");
            assert!((p[1] - 3.0).abs() < 0.1, "{p:?}");
            let _ = last(p, n);
        }
        assert_close(
            &last(estimate_gaussian_area(&xs, &ys, &flags).unwrap(), 3),
            &[22.947422875943293, c, f],
        );
        assert_close(
            &last(estimate_lorentzian_area(&xs, &ys, &flags).unwrap(), 3),
            &[33.86270021047822, c, f],
        );
        assert_close(
            &last(estimate_pseudo_voigt_area(&xs, &ys, &flags).unwrap(), 4),
            &[28.405061543210756, c, f, 0.5],
        );
        assert_close(
            &last(estimate_split_pseudo_voigt2(&xs, &ys, &flags).unwrap(), 6),
            &[h, c, f, f, 0.5, 0.5],
        );
    }

    #[test]
    fn step_and_slit_estimators_match_silx() {
        // silx FitTheories.estimate_stepup / estimate_stepdown / estimate_slit
        // (ref15.py) on a two-step edge (heights 5 @ 3 and 9 @ 7) and slits.
        let (xs, peaks, steps, slit) = silx_two_peak_data();
        let up = estimate_stepup(&xs, &steps, &FitConstraintFlags::default()).unwrap();
        assert_close(
            &up,
            &[14.716404842779676, 7.00101354123821, 0.5855918384286409],
        );
        let down_y: Vec<f64> = steps.iter().map(|v| 20.0 - v).collect();
        let down = estimate_stepdown(&xs, &down_y, &FitConstraintFlags::default()).unwrap();
        assert_close(
            &down,
            &[14.097999939269064, 7.001013541238781, 0.5855918383413693],
        );
        let s = estimate_slit(&xs, &peaks, &FitConstraintFlags::default()).unwrap();
        assert_close(
            &s,
            &[
                15.329880062797644,
                5.300000000000001,
                4.8,
                0.15233706787270807,
            ],
        );
        let s = estimate_slit(&xs, &slit, &FitConstraintFlags::default()).unwrap();
        assert_close(
            &s,
            &[
                8.03116964385776,
                5.025,
                3.9499999999999997,
                0.39252878108017414,
            ],
        );
    }

    #[test]
    fn peak_model_constraints_match_silx_estimate_cons() {
        // silx estimate_* constraint arrays (ref17.py): code 1 Positive,
        // 2 Quoted, 0 Free; eta is quoted even under NoConstraintsFlag.
        use Constraint::{Free, Positive, Quoted};
        let xs = [0.0, 10.0];
        let q = |min, max| Quoted { min, max };
        let dflt = FitConstraintFlags::default();
        assert_eq!(
            PeakModel::PseudoVoigt.estimate_constraints(&dflt, &xs, &[]),
            [Positive, Free, Positive, Free]
        );
        let eta_pos = FitConstraintFlags {
            quoted_eta: true,
            quoted_position: true,
            ..dflt
        };
        assert_eq!(
            PeakModel::PseudoVoigt.estimate_constraints(&eta_pos, &xs, &[]),
            [Positive, q(0.0, 10.0), Positive, q(0.0, 1.0)]
        );
        let none = FitConstraintFlags {
            quoted_eta: true,
            no_constraints: true,
            ..dflt
        };
        assert_eq!(
            PeakModel::PseudoVoigt.estimate_constraints(&none, &xs, &[]),
            [Free, Free, Free, q(0.0, 1.0)]
        );
        let no_height = FitConstraintFlags {
            quoted_eta: true,
            positive_height_area: false,
            ..dflt
        };
        assert_eq!(
            PeakModel::SplitPseudoVoigt2.estimate_constraints(&no_height, &xs, &[]),
            [Free, Free, Positive, Positive, q(0.0, 1.0), q(0.0, 1.0)]
        );
        let no_fwhm = FitConstraintFlags {
            positive_fwhm: false,
            ..dflt
        };
        assert_eq!(
            PeakModel::SplitGaussian.estimate_constraints(&no_fwhm, &xs, &[]),
            [Positive, Free, Free, Free]
        );
        assert_eq!(
            PeakModel::StepUp.estimate_constraints(&eta_pos, &xs, &[]),
            [Positive, q(0.0, 10.0), Positive]
        );
        assert_eq!(
            PeakModel::Slit.estimate_constraints(&eta_pos, &xs, &[]),
            [Positive, q(0.0, 10.0), Positive, Positive]
        );
    }

    #[test]
    fn hypermet_estimate_zeroes_fixes_and_quotes_tails_like_silx() {
        // silx FitTheories.estimate_ahypermet (ref19.py) on
        // y = 1 + a*gauss(10, fwhm 2.5) + 0.01*noise, x = linspace(0, 20, 201).
        use Constraint::{Fixed, Free, Positive, Quoted};
        let xs = linspace(0.0, 20.0, 201);
        let data = |a: f64| -> Vec<f64> {
            xs.iter()
                .enumerate()
                .map(|(i, &x)| {
                    let noise = (((i * 7919) % 101) as f64 - 50.0) / 200.0;
                    let s = 2.5 / (2.0 * (2.0 * 2.0_f64.ln()).sqrt());
                    1.0 + a * (-0.5 * ((x - 10.0) / s).powi(2)).exp() + noise * 0.01
                })
                .collect()
        };
        let q = |min, max| Quoted { min, max };
        let base = FitConstraintFlags::default();
        let cases: [(f64, FitConstraintFlags, [f64; 8], [Constraint; 8]); 6] = [
            // Below every threshold: all tails zero and FIXED.
            (
                12.0,
                base,
                [
                    31.939523308090195,
                    9.99997276393238,
                    2.5003348052712755,
                    0.0,
                    0.0,
                    0.0,
                    0.0,
                    0.0,
                ],
                [
                    Positive,
                    q(8.749805361296742, 11.250140166568018),
                    Positive,
                    Fixed,
                    Fixed,
                    Fixed,
                    Fixed,
                    Fixed,
                ],
            ),
            // area > 1000: the long tail activates.
            (
                3000.0,
                base,
                [
                    7983.3230749306995,
                    9.999999884113105,
                    2.499978709068953,
                    0.0,
                    0.0,
                    0.05,
                    20.0,
                    0.0,
                ],
                [
                    Positive,
                    q(8.75001052957863, 11.249989238647581),
                    Positive,
                    Fixed,
                    Fixed,
                    q(0.01, 0.3),
                    q(5.0, 50.0),
                    Fixed,
                ],
            ),
            // area > 50000 and height > 5000: every tail active.
            (
                20000.0,
                base,
                [
                    53222.142971666566,
                    9.999999984259114,
                    2.4999782417064234,
                    0.05,
                    0.7,
                    0.05,
                    20.0,
                    0.002,
                ],
                [
                    Positive,
                    q(8.750010863405903, 11.249989105112325),
                    Positive,
                    q(0.001, 0.1),
                    q(0.5, 2.0),
                    q(0.01, 0.3),
                    q(5.0, 50.0),
                    q(0.0001, 0.01),
                ],
            ),
            // HypermetTails = 5: short tail and step disabled.
            (
                20000.0,
                FitConstraintFlags {
                    hypermet: HypermetConfig {
                        tails: 5,
                        ..HypermetConfig::default()
                    },
                    ..base
                },
                [
                    53222.142971666566,
                    9.999999984259114,
                    2.4999782417064234,
                    0.0,
                    0.0,
                    0.05,
                    20.0,
                    0.0,
                ],
                [
                    Positive,
                    q(8.750010863405903, 11.249989105112325),
                    Positive,
                    Fixed,
                    Fixed,
                    q(0.01, 0.3),
                    q(5.0, 50.0),
                    Fixed,
                ],
            ),
            // Quoted position and positive FWHM off.
            (
                20000.0,
                FitConstraintFlags {
                    positive_fwhm: false,
                    hypermet: HypermetConfig {
                        quoted_position: false,
                        ..HypermetConfig::default()
                    },
                    ..base
                },
                [
                    53222.142971666566,
                    9.999999984259114,
                    2.4999782417064234,
                    0.05,
                    0.7,
                    0.05,
                    20.0,
                    0.002,
                ],
                [
                    Positive,
                    Free,
                    Free,
                    q(0.001, 0.1),
                    q(0.5, 2.0),
                    q(0.01, 0.3),
                    q(5.0, 50.0),
                    q(0.0001, 0.01),
                ],
            ),
            // Yscaling multiplies the counts the thresholds see.
            (
                600.0,
                FitConstraintFlags {
                    yscaling: crate::core::peaks::YScaling::Fixed(100.0),
                    ..base
                },
                [
                    1596.6674109225357,
                    9.999999374036776,
                    2.4999820844976983,
                    0.05,
                    0.7,
                    0.05,
                    20.0,
                    0.002,
                ],
                [
                    Positive,
                    q(8.750008331787926, 11.249990416285625),
                    Positive,
                    q(0.001, 0.1),
                    q(0.5, 2.0),
                    q(0.01, 0.3),
                    q(5.0, 50.0),
                    q(0.0001, 0.01),
                ],
            ),
        ];
        for (i, (a, flags, want_p, want_c)) in cases.iter().enumerate() {
            let (p, c) = estimate_hypermet(&xs, &data(*a), flags).unwrap();
            for (got, want) in p.iter().zip(want_p) {
                assert!(
                    (got - want).abs() <= 1e-4 * want.abs().max(1e-3),
                    "case {i}: {p:?} vs silx {want_p:?}"
                );
            }
            assert_eq!(p.len(), 8);
            for (got, want) in c.iter().zip(want_c) {
                match (got, want) {
                    (Quoted { min: a, max: b }, Quoted { min: c, max: d }) => {
                        assert!(
                            (a - c).abs() <= 1e-4 * c.abs().max(1e-3)
                                && (b - d).abs() <= 1e-4 * d.abs(),
                            "case {i}: {c:?}"
                        );
                    }
                    _ => assert_eq!(got, want, "case {i}"),
                }
            }
        }
    }

    #[test]
    fn estimate_strip_config_matches_silx_estimate() {
        use crate::core::background::EstimationStrip;
        // silx FitTheories.estimate_height_position_fwhm (ref11.py) on the
        // reference curve with y[10] = 0. FitManager pushes SmoothingFlag=False
        // into the estimator, hence the first case.
        let (xs, mut ys) = silx_reference_data();
        ys[10] = 0.0;
        let seed = |strip: EstimationStrip| {
            let flags = FitConstraintFlags {
                strip,
                ..Default::default()
            };
            let fwhm = crate::core::peaks::guess_fwhm(&ys);
            estimate_multi_gaussian(&xs, &ys, fwhm, DEFAULT_FIT_SENSITIVITY, &flags)
                .unwrap()
                .0
        };
        let check = |got: Vec<f64>, want: [f64; 3]| {
            for (g, w) in got.iter().zip(want) {
                assert!(
                    (g - w).abs() <= 1e-6 * w.abs().max(1.0),
                    "{got:?} vs {want:?}"
                );
            }
        };
        let base = EstimationStrip::default();
        check(
            seed(EstimationStrip {
                smoothing: false,
                ..base
            }),
            [20.60318658749619, 4.996105391651199, 0.8575372347448054],
        );
        check(
            seed(EstimationStrip {
                enabled: false,
                ..base
            }),
            [22.560290925000217, 5.011127822888073, 1.2130210945658468],
        );
        check(
            seed(EstimationStrip {
                smoothing: false,
                width: 5,
                iterations: 100,
                threshold_factor: 0.5,
                ..base
            }),
            [17.789705469176884, 4.998393384825537, 0.6816550729149944],
        );
    }

    #[test]
    fn weighted_multi_gaussian_matches_silx_weight_flag() {
        use crate::core::background::{Background, BackgroundConfig};
        // silx FitManager, theory "Gaussians", WeightFlag=True (sigma = sqrt(y)),
        // and an explicit `sigmay` (ref2.py).
        let (xs, ys) = silx_reference_data();
        let flags = FitConstraintFlags::default();
        let fwhm = crate::core::peaks::guess_fwhm(&ys);
        let sqrt_y: Vec<f64> = ys.iter().map(|y| y.sqrt()).collect();
        let run = |bg: Background, sigma: &[f64]| {
            fit_multi_gaussian_with_background(
                bg.with(&BackgroundConfig::default()),
                &xs,
                &ys,
                fwhm,
                DEFAULT_FIT_SENSITIVITY,
                &flags,
                SolverOptions::weighted(Some(sigma)),
            )
            .unwrap()
        };
        assert_matches_silx(
            &run(Background::Constant, &sqrt_y),
            &[
                4.6474799789791685,
                20.116351841880082,
                5.009044816930685,
                0.8268563290930959,
            ],
            0.2909811585276547,
        );
        assert_matches_silx(
            &run(Background::Linear, &sqrt_y),
            &[
                2.9846102523966165,
                0.4022861894732023,
                19.987170401512735,
                4.999136531569112,
                0.8003320865025664,
            ],
            0.004198596755888089,
        );
        let explicit: Vec<f64> = (0..xs.len())
            .map(|i| 0.1 + 0.05 * i as f64 / xs.len() as f64 * 10.0)
            .collect();
        assert_matches_silx(
            &run(Background::Constant, &explicit),
            &[
                3.787920249184972,
                20.804018696891415,
                5.006564127054398,
                0.8737140535410235,
            ],
            13.95122805099524,
        );
        // A zero sigma weighs as 1 (silx `sigma + (sigma == 0)`).
        let mut zero_sigma = explicit.clone();
        zero_sigma[10] = 0.0;
        assert_matches_silx(
            &run(Background::Constant, &zero_sigma),
            &[
                3.8049821365988223,
                20.79376084580933,
                5.006547468741333,
                0.8725464531653033,
            ],
            13.73767890781413,
        );
    }

    #[test]
    fn iterative_fit_with_sigma_matches_in_range_subset() {
        let (xs, ys) = silx_reference_data();
        let sigma: Vec<f64> = ys.iter().map(|y| y.sqrt()).collect();
        let weighted = IterativeFit::new(PeakModel::Gaussian).with_sigma(sigma.clone());
        let via_range = fit_in_range(&xs, &ys, 3.0, 7.0, &weighted).unwrap();
        let keep: Vec<usize> = (0..xs.len())
            .filter(|&i| (3.0..=7.0).contains(&xs[i]))
            .collect();
        let sub = IterativeFit::new(PeakModel::Gaussian)
            .with_sigma(keep.iter().map(|&i| sigma[i]).collect())
            .fit_full(
                &keep.iter().map(|&i| xs[i]).collect::<Vec<_>>(),
                &keep.iter().map(|&i| ys[i]).collect::<Vec<_>>(),
            )
            .unwrap();
        assert_eq!(via_range.fit.parameters, sub.fit.parameters);
        let plain =
            fit_in_range(&xs, &ys, 3.0, 7.0, &IterativeFit::new(PeakModel::Gaussian)).unwrap();
        assert_ne!(via_range.fit.parameters, plain.fit.parameters);
    }

    #[test]
    fn multi_gaussian_refines_background_coefficients_like_silx() {
        use crate::core::background::{Background, BackgroundConfig};
        // Values from silx FitManager, theory "Gaussians" (ref1.py).
        let (xs, ys) = silx_reference_data();
        let flags = FitConstraintFlags::default();
        let run = |bg: Background| {
            fit_multi_gaussian_with_background(
                bg.with(&BackgroundConfig::default()),
                &xs,
                &ys,
                crate::core::peaks::guess_fwhm(&ys),
                DEFAULT_FIT_SENSITIVITY,
                &flags,
                SolverOptions::default(),
            )
            .unwrap()
        };
        assert_matches_silx(
            &run(Background::Constant),
            &[
                4.999894197552283,
                19.97774691585908,
                5.005593720897595,
                0.80082347274935,
            ],
            1.4019002046664768,
        );
        assert_matches_silx(
            &run(Background::Linear),
            &[
                2.992578352253716,
                0.4015701943095517,
                19.97992381234217,
                4.999020901570109,
                0.8004834487498387,
            ],
            0.02175363034636698,
        );
        assert_matches_silx(
            &run(Background::Polynomial { degree: 2 }),
            &[
                -0.00046336801791341617,
                0.4062038085189714,
                2.9857217594759944,
                19.97646319007641,
                4.999020744213197,
                0.8002311365094468,
            ],
            0.02185586725117019,
        );
        // Strip / Snip keep their filter settings as FIXED parameters.
        assert_matches_silx(
            &run(Background::Strip),
            &[
                2.0,
                5000.0,
                20.149833454850604,
                4.9990288417161155,
                0.814495006830867,
            ],
            0.06629724835734278,
        );
        assert_matches_silx(
            &run(Background::Snip),
            &[
                16.0,
                19.839528696003033,
                4.998802340795875,
                0.7994421223072102,
            ],
            0.061248333095514716,
        );
    }

    #[test]
    fn single_peak_model_over_linear_background_matches_silx_gaussians() {
        use crate::core::background::{Background, BackgroundConfig};
        let (xs, ys) = silx_reference_data();
        let fit = fit_peak_with_background(
            PeakModel::Gaussian,
            Background::Linear.with(&BackgroundConfig::default()),
            &xs,
            &ys,
            &FitConstraintFlags::default(),
            SolverOptions::default(),
        )
        .unwrap();
        assert_eq!(
            fit.peak.fit.param_names,
            ["Constant", "Slope", "Height1", "Position1", "FWHM1"]
        );
        assert_matches_silx(
            &fit,
            &[
                2.992578352253716,
                0.4015701943095517,
                19.97992381234217,
                4.999020901570109,
                0.8004834487498387,
            ],
            0.02175363034636698,
        );
    }

    #[test]
    fn fit_peak_with_background_rejects_bad_input() {
        use crate::core::background::{Background, BackgroundConfig};
        let xs = grid(10);
        let ys = constant(&xs, &[1.0]);
        // Length mismatch.
        assert!(
            fit_peak_with_background(
                PeakModel::Gaussian,
                Background::None.with(&BackgroundConfig::default()),
                &xs,
                &ys[..5],
                &FitConstraintFlags::default(),
                SolverOptions::default()
            )
            .is_none()
        );
        // Empty input.
        assert!(
            fit_peak_with_background(
                PeakModel::Gaussian,
                Background::None.with(&BackgroundConfig::default()),
                &[],
                &[],
                &FitConstraintFlags::default(),
                SolverOptions::default()
            )
            .is_none()
        );
    }

    #[test]
    fn single_peak_estimators_follow_the_estimation_flags_like_silx() {
        // silx FitTheories with StripBackgroundFlag False vs the default
        // (ref21.py): the strip switch reaches every estimator, not only the
        // multi-gaussian one.
        let xs = linspace(0.0, 100.0, 201);
        let y: Vec<f64> = xs
            .iter()
            .map(|&x| {
                10.0 * (-4.0 * 2f64.ln() * ((x - 40.0) / 8.0).powi(2)).exp()
                    + 0.2 * x
                    + 3.0
                    + 0.5 * x.sin()
            })
            .collect();
        let mut off = FitConstraintFlags::default();
        off.strip.enabled = false;
        let on = FitConstraintFlags::default();
        let close = |got: &[f64], want: &[f64]| {
            for (g, w) in got.iter().zip(want) {
                assert!(
                    (g - w).abs() <= 2e-3 * w.abs().max(1.0),
                    "{got:?} vs {want:?}"
                );
            }
        };
        let g = |f| estimate_gaussian(&xs, &y, f).unwrap();
        close(
            &g(&on)[..3],
            &[10.34444060552611, 39.99835266784773, 8.585194252346236],
        );
        close(
            &g(&off)[..3],
            &[14.793479621253855, 42.758318301528675, 35.574786720932686],
        );
        let sl = |f| estimate_slit(&xs, &y, f).unwrap();
        close(
            &sl(&on)[..4],
            &[10.875701538456248, 40.25, 7.5, 1.492537313432836],
        );
        close(
            &sl(&off)[..4],
            &[22.74681717944512, 66.75, 66.5, 1.492537313432836],
        );
    }
}
