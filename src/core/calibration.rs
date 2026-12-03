//! Axis calibrations, mirroring `silx.math.calibration`.
//!
//! A calibration is a transformation applied to an axis (a 1-D index/channel
//! axis), `x ↦ f(x)`. silx defines an abstract base plus `NoCalibration`,
//! `LinearCalibration`, `ArrayCalibration` and `FunctionCalibration`. The only
//! consumer ported so far is [`StackView`](crate::StackView), which keeps one
//! calibration per volume dimension and uses them to place the displayed image
//! (origin + scale) and compute the per-frame Z value.
//!
//! StackView only ever uses *affine* calibrations for the graph axes — silx's
//! `getCalibrations` explicitly replaces any non-affine calibration with
//! `NoCalibration` before scaling the axes (`StackView.getCalibrations`). So the
//! affine pair below ([`Calibration::None`] and [`Calibration::Linear`]) is the
//! complete set StackView can act on; the silx "drop non-affine for graph axes"
//! filter is structurally a no-op here because every variant is affine. The
//! array and function calibrations are the standalone [`ArrayCalibration`] and
//! [`FunctionCalibration`] types; StackView does not take them.

/// An affine axis calibration `x ↦ a + b·x`, mirroring the affine subset of
/// `silx.math.calibration` (`NoCalibration` and `LinearCalibration`).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum Calibration {
    /// Identity calibration `x ↦ x` — silx `NoCalibration` (slope `1.0`).
    #[default]
    None,
    /// Linear calibration `x ↦ constant + slope·x` — silx `LinearCalibration`
    /// (`constant` is the y-intercept, `slope` the slope).
    Linear {
        /// y-intercept `a` of `x ↦ a + b·x`.
        constant: f64,
        /// slope `b` of `x ↦ a + b·x`.
        slope: f64,
    },
}

impl Calibration {
    /// Build a linear calibration from a `(constant, slope)` pair — silx's
    /// 2-tuple `(a, b)` shorthand accepted by `StackView.setStack`.
    pub fn linear(constant: f64, slope: f64) -> Self {
        Calibration::Linear { constant, slope }
    }

    /// Apply the calibration to a value — silx `AbstractCalibration.__call__`.
    pub fn apply(self, x: f64) -> f64 {
        match self {
            Calibration::None => x,
            Calibration::Linear { constant, slope } => constant + slope * x,
        }
    }

    /// The slope `b` — silx `get_slope` (`NoCalibration` returns `1.0`).
    pub fn slope(self) -> f64 {
        match self {
            Calibration::None => 1.0,
            Calibration::Linear { slope, .. } => slope,
        }
    }

    /// Whether the calibration is affine (`x ↦ a + b·x`) — silx `is_affine`.
    /// Always `true` for this affine-only set; kept to mirror silx's API and to
    /// document why StackView's non-affine filter never fires here.
    pub fn is_affine(self) -> bool {
        true
    }
}

/// Why an [`ArrayCalibration`] was refused or applied wrongly (silx raises
/// `ValueError`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CalibrationError {
    /// The calibration array is empty.
    Empty,
    /// The input is neither the calibration array's length nor a valid index.
    SizeMismatch,
}

/// silx `ArrayCalibration`: a one-to-one mapping `x ↦ x'` given by an array,
/// applied to an axis of the same length or to a single index.
#[derive(Clone, Debug, PartialEq)]
pub struct ArrayCalibration {
    values: Vec<f64>,
}

impl ArrayCalibration {
    /// Build from the calibration array; empty input is refused.
    pub fn new(values: Vec<f64>) -> Result<Self, CalibrationError> {
        if values.is_empty() {
            return Err(CalibrationError::Empty);
        }
        Ok(Self { values })
    }

    /// Calibrate the entire axis `x` (silx `__call__` on an array): `x` must
    /// have the calibration array's length; the result is the array itself.
    pub fn apply_axis(&self, x: &[f64]) -> Result<&[f64], CalibrationError> {
        if x.len() == self.values.len() {
            Ok(&self.values)
        } else {
            Err(CalibrationError::SizeMismatch)
        }
    }

    /// Calibrate one value by index (silx `__call__` on an `int`). A negative
    /// index counts from the end, as numpy indexing does.
    pub fn apply_index(&self, index: isize) -> Result<f64, CalibrationError> {
        let n = self.values.len() as isize;
        let i = if index < 0 { index + n } else { index };
        usize::try_from(i)
            .ok()
            .and_then(|i| self.values.get(i))
            .copied()
            .ok_or(CalibrationError::SizeMismatch)
    }

    /// silx `is_affine`: at least two values, all `numpy.allclose` to the
    /// `linspace` between the first and last (`rtol 1e-5`, `atol 1e-8`).
    pub fn is_affine(&self) -> bool {
        let n = self.values.len();
        if n < 2 {
            return false;
        }
        let (first, last) = (self.values[0], self.values[n - 1]);
        self.values.iter().enumerate().all(|(i, &v)| {
            let expected = first + (last - first) * i as f64 / (n - 1) as f64;
            (v - expected).abs() <= 1e-8 + 1e-5 * expected.abs()
        })
    }

    /// silx `get_slope`: the spacing when affine, `None` where silx raises.
    pub fn slope(&self) -> Option<f64> {
        self.is_affine().then(|| self.values[1] - self.values[0])
    }
}

/// silx `FunctionCalibration`: `x ↦ f(x)` for a caller function.
pub struct FunctionCalibration {
    function: Box<dyn Fn(f64) -> f64>,
    is_affine: bool,
}

impl FunctionCalibration {
    /// `is_affine` is the caller's claim, as in silx (default `false`).
    pub fn new(function: impl Fn(f64) -> f64 + 'static, is_affine: bool) -> Self {
        Self {
            function: Box::new(function),
            is_affine,
        }
    }

    /// silx `__call__`.
    pub fn apply(&self, x: f64) -> f64 {
        (self.function)(x)
    }

    /// silx `is_affine`.
    pub fn is_affine(&self) -> bool {
        self.is_affine
    }

    /// silx `get_slope`: `f(2) - f(1)` when affine, `None` where silx raises.
    pub fn slope(&self) -> Option<f64> {
        self.is_affine.then(|| self.apply(2.0) - self.apply(1.0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn none_is_identity_with_unit_slope() {
        let c = Calibration::None;
        assert_eq!(c.apply(0.0), 0.0);
        assert_eq!(c.apply(7.5), 7.5);
        assert_eq!(c.slope(), 1.0);
        assert!(c.is_affine());
    }

    #[test]
    fn linear_applies_intercept_and_slope() {
        // silx LinearCalibration(constant=2.0, slope=0.5): x -> 2 + 0.5x
        let c = Calibration::linear(2.0, 0.5);
        assert_eq!(c.apply(0.0), 2.0); // origin = c(0) = intercept
        assert_eq!(c.apply(4.0), 4.0); // 2 + 0.5*4
        assert_eq!(c.apply(-2.0), 1.0); // 2 + 0.5*-2
        assert_eq!(c.slope(), 0.5);
        assert!(c.is_affine());
    }

    #[test]
    fn default_is_no_calibration() {
        assert_eq!(Calibration::default(), Calibration::None);
    }

    /// Values from silx `ArrayCalibration` / `FunctionCalibration`.
    #[test]
    fn array_and_function_calibrations_follow_silx() {
        for (v, affine, slope) in [
            (vec![1.0, 3.0, 5.0, 7.0], true, Some(2.0)),
            (vec![1.0, 2.0, 4.0], false, None),
            (vec![5.0], false, None),
            (vec![0.0, 1.0, 2.000001, 3.0], true, Some(1.0)),
            (vec![0.0, 1.0, 2.01, 3.0], false, None),
        ] {
            let c = ArrayCalibration::new(v.clone()).unwrap();
            assert_eq!((c.is_affine(), c.slope()), (affine, slope), "{v:?}");
        }
        let c = ArrayCalibration::new(vec![1.0, 3.0, 5.0]).unwrap();
        assert_eq!(c.apply_axis(&[0.0; 3]), Ok(&[1.0, 3.0, 5.0][..]));
        assert_eq!(c.apply_index(2), Ok(5.0));
        assert_eq!(
            c.apply_axis(&[1.0, 2.0]),
            Err(CalibrationError::SizeMismatch)
        );
        assert_eq!(c.apply_index(3), Err(CalibrationError::SizeMismatch));
        // numpy negative indexing: -1 is the last value, -len the first.
        assert_eq!(c.apply_index(-1), Ok(5.0));
        assert_eq!(c.apply_index(-3), Ok(c.apply_index(0).unwrap()));
        assert_eq!(c.apply_index(-4), Err(CalibrationError::SizeMismatch));
        assert_eq!(ArrayCalibration::new(vec![]), Err(CalibrationError::Empty));
        let f = FunctionCalibration::new(|x| 3.0 * x + 1.0, true);
        assert_eq!((f.apply(2.0), f.slope()), (7.0, Some(3.0)));
        let g = FunctionCalibration::new(|x| x * x, false);
        assert_eq!((g.is_affine(), g.slope()), (false, None));
    }
}
