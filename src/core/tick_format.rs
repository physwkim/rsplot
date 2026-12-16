//! silx's linear tick labels (`_PlotAxis._defaultFormatTicks`): matplotlib's
//! `ScalarFormatter` (`ticker.py`) as silx's `DefaultTickFormatter` sets it
//! up, offset and scientific notation on, in mathtext, under matplotlib's
//! defaults `axes.formatter.limits` (-5, 6) and `offset_threshold` 4. The
//! labels keep a short mantissa; what they leave out is a [`TickOffset`],
//! drawn at the axis end.

const POWER_LIMITS: (i32, i32) = (-5, 6);
const OFFSET_THRESHOLD: i32 = 4;

/// What an axis' labels leave out: each tick is `label × 10^order + offset`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct TickOffset {
    pub(crate) order: i32,
    pub(crate) offset: f64,
}

/// One character of the offset text as mathtext sets it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct MathChar {
    pub(crate) c: char,
    /// In the bold order&offset font; the leading `\times`, outside
    /// `\mathdefault`, is the math font's regular.
    pub(crate) bold: bool,
    /// In a superscript.
    pub(crate) script: bool,
    /// A binary operator, with mathtext's space either side.
    pub(crate) spaced: bool,
}

/// The labels of `locs` on an axis showing `[vmin, vmax]`, and their offset
/// (`format_ticks`, `get_offset`).
pub(crate) fn format_ticks(locs: &[f64], vmin: f64, vmax: f64) -> (Vec<String>, TickOffset) {
    if locs.is_empty() {
        return (Vec::new(), TickOffset::default());
    }
    let (vmin, vmax) = if vmin <= vmax {
        (vmin, vmax)
    } else {
        (vmax, vmin)
    };
    let visible: Vec<f64> = locs
        .iter()
        .copied()
        .filter(|v| vmin <= *v && *v <= vmax)
        .collect();
    let offset = compute_offset(&visible);
    let order = order_of_magnitude(&visible, offset, vmin, vmax);
    let decimals = decimals(locs, offset, order, vmin, vmax);
    let scale = pow10(order);
    let labels = locs
        .iter()
        .map(|&x| {
            let xp = (x - offset) / scale;
            let xp = if xp.abs() < 1e-8 { 0.0 } else { xp };
            format!("{xp:.decimals$}")
        })
        .collect();
    (labels, TickOffset { order, offset })
}

impl TickOffset {
    /// The text silx draws for it, `$\times\mathdefault{10^{order}}\mathdefault{+offset}$`
    /// with matplotlib's minus signs; empty when there is nothing to draw.
    pub(crate) fn text(&self) -> Vec<MathChar> {
        let mut out = Vec::new();
        if self.order != 0 {
            out.push(MathChar {
                c: '×',
                bold: false,
                script: false,
                spaced: false,
            });
            push_scientific(&mut out, pow10(self.order));
        }
        if self.offset != 0.0 {
            if self.offset > 0.0 {
                push_bold(&mut out, "+", false);
            }
            push_scientific(&mut out, self.offset);
        }
        out
    }
}

/// `format_data` in mathtext: `s × 10^{e}`, `10^{e}` for `s = 1`, `s` for `e = 0`.
fn push_scientific(out: &mut Vec<MathChar>, value: f64) {
    let e = value.abs().log10().floor() as i32;
    let s = round_to(value / pow10(e), 10);
    let significand = if s.fract() == 0.0 {
        format!("{}", s as i64)
    } else {
        let digits = format!("{s:.9}");
        digits
            .trim_end_matches('0')
            .trim_end_matches('.')
            .to_owned()
    };
    if e == 0 {
        push_bold(out, &significand, false);
        return;
    }
    if s != 1.0 {
        push_bold(out, &significand, false);
        out.push(MathChar {
            c: '×',
            bold: true,
            script: false,
            spaced: true,
        });
    }
    push_bold(out, "10", false);
    push_bold(out, &e.to_string(), true);
}

fn push_bold(out: &mut Vec<MathChar>, text: &str, script: bool) {
    out.extend(text.chars().map(|c| MathChar {
        c: if c == '-' { '\u{2212}' } else { c },
        bold: true,
        script,
        spaced: false,
    }));
}

/// `_compute_offset`: the part all visible ticks share, kept when it saves
/// at least `offset_threshold` digits.
fn compute_offset(visible: &[f64]) -> f64 {
    let lmin = visible.iter().copied().fold(f64::INFINITY, f64::min);
    let lmax = visible.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    if visible.is_empty() || lmin == lmax || (lmin <= 0.0 && 0.0 <= lmax) {
        return 0.0;
    }
    let (abs_min, abs_max) = if lmin.abs() <= lmax.abs() {
        (lmin.abs(), lmax.abs())
    } else {
        (lmax.abs(), lmin.abs())
    };
    let sign = 1f64.copysign(lmin);
    let oom_max = abs_max.log10().ceil();
    // The least power of ten above which both still agree, counting down.
    let agree_above = |differ: &dyn Fn(f64) -> bool| {
        let mut oom = oom_max;
        while oom >= -330.0 {
            if differ(pow10_f(oom)) {
                return Some(oom + 1.0);
            }
            oom -= 1.0;
        }
        None
    };
    let Some(mut oom) = agree_above(&|p| floor_div(abs_min, p) != floor_div(abs_max, p)) else {
        return 0.0;
    };
    if (abs_max - abs_min) / pow10_f(oom) <= 1e-2 {
        match agree_above(&|p| floor_div(abs_max, p) - floor_div(abs_min, p) > 1.0) {
            Some(o) => oom = o,
            None => return 0.0,
        }
    }
    let kept = floor_div(abs_max, pow10_f(oom));
    if kept >= pow10(OFFSET_THRESHOLD - 1) {
        sign * kept * pow10_f(oom)
    } else {
        0.0
    }
}

/// `_set_order_of_magnitude`: the exponent the labels drop, outside the
/// power limits only.
fn order_of_magnitude(visible: &[f64], offset: f64, vmin: f64, vmax: f64) -> i32 {
    if visible.is_empty() {
        return 0;
    }
    let oom = if offset != 0.0 {
        (vmax - vmin).log10().floor()
    } else {
        let val = visible.iter().fold(0.0f64, |m, v| m.max(v.abs()));
        if val == 0.0 { 0.0 } else { val.log10().floor() }
    } as i32;
    if oom <= POWER_LIMITS.0 || oom >= POWER_LIMITS.1 {
        oom
    } else {
        0
    }
}

/// `_set_format`: the fewest decimals that still tell the labels apart.
fn decimals(locs: &[f64], offset: f64, order: i32, vmin: f64, vmax: f64) -> usize {
    let mut values = locs.to_vec();
    if locs.len() < 2 {
        values.extend([vmin, vmax]);
    }
    let scale = pow10(order);
    let scaled: Vec<f64> = values.iter().map(|v| (v - offset) / scale).collect();
    let lo = scaled.iter().copied().fold(f64::INFINITY, f64::min);
    let hi = scaled.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let mut range = hi - lo;
    if range == 0.0 {
        range = scaled.iter().fold(0.0f64, |m, v| m.max(v.abs()));
    }
    if range == 0.0 {
        range = 1.0;
    }
    let scaled = &scaled[..locs.len()];
    let range_oom = range.log10().floor() as i32;
    let mut sigfigs = (3 - range_oom).max(0);
    let thresh = 1e-3 * pow10(range_oom);
    while sigfigs >= 0 {
        let p = pow10(sigfigs);
        let off = scaled
            .iter()
            .map(|&l| (l - (l * p).round_ties_even() / p).abs())
            .fold(0.0f64, f64::max);
        if off < thresh {
            sigfigs -= 1;
        } else {
            break;
        }
    }
    (sigfigs + 1) as usize
}

/// `10 ** e` as Python and numpy give it: the power of ten correctly rounded.
fn pow10(e: i32) -> f64 {
    format!("1e{e}").parse().unwrap_or(f64::NAN)
}

fn pow10_f(e: f64) -> f64 {
    pow10(e as i32)
}

/// Python's `round(x, digits)`: correctly rounded to `digits` decimals.
fn round_to(x: f64, digits: usize) -> f64 {
    format!("{x:.digits$}").parse().unwrap_or(x)
}

/// Python's float `a // b` (CPython `float_floor_div`).
fn floor_div(a: f64, b: f64) -> f64 {
    let m = a % b;
    let mut div = (a - m) / b;
    if m != 0.0 && (b < 0.0) != (m < 0.0) {
        div -= 1.0;
    }
    if div == 0.0 {
        return 0.0f64.copysign(a / b);
    }
    let f = div.floor();
    if div - f > 0.5 { f + 1.0 } else { f }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// silx's visible ticks (`niceNumbersAdaptative`, `_frange`) for each
    /// range, and the labels, `_orderOfMagnitude` and `offset` its
    /// `DefaultTickFormatter` gave them under matplotlib 3.11.2.
    #[test]
    fn labels_and_offsets_match_silxs_tick_formatter() {
        type Case = (f64, f64, &'static [f64], &'static [&'static str], i32, f64);
        let cases: &[Case] = &[
            (
                0.0,
                1.0,
                &[0.0, 0.2, 0.4, 0.6000000000000001, 0.8, 1.0],
                &["0.0", "0.2", "0.4", "0.6", "0.8", "1.0"],
                0,
                0.0,
            ),
            (
                0.0,
                1e-12,
                &[0.0, 2e-13, 4e-13, 6.000000000000001e-13, 8e-13, 1e-12],
                &["0.0", "0.2", "0.4", "0.6", "0.8", "1.0"],
                -12,
                0.0,
            ),
            (0.0, 3e-09, &[0.0, 1e-09, 2e-09], &["0", "1", "2"], -9, 0.0),
            (
                0.0,
                1.2e-06,
                &[0.0, 5e-07, 1e-06],
                &["0.0", "0.5", "1.0"],
                -6,
                0.0,
            ),
            (
                0.0,
                1e-05,
                &[0.0, 2e-06, 4e-06, 6e-06, 8e-06, 9.999999999999999e-06],
                &["0.0", "0.2", "0.4", "0.6", "0.8", "1.0"],
                -5,
                0.0,
            ),
            (
                0.0,
                0.0001,
                &[0.0, 2e-05, 4e-05, 6.000000000000001e-05, 8e-05, 0.0001],
                &[
                    "0.00000", "0.00002", "0.00004", "0.00006", "0.00008", "0.00010",
                ],
                0,
                0.0,
            ),
            (
                0.0,
                1000.0,
                &[0.0, 200.0, 400.0, 600.0, 800.0, 1000.0],
                &["0", "200", "400", "600", "800", "1000"],
                0,
                0.0,
            ),
            (
                0.0,
                1200000.0,
                &[0.0, 500000.0, 1000000.0],
                &["0.0", "0.5", "1.0"],
                6,
                0.0,
            ),
            (
                0.0,
                1000000000.0,
                &[
                    0.0,
                    200000000.0,
                    400000000.0,
                    600000000.0,
                    800000000.0,
                    1000000000.0,
                ],
                &["0.0", "0.2", "0.4", "0.6", "0.8", "1.0"],
                9,
                0.0,
            ),
            (
                0.0,
                1000000000000.0,
                &[
                    0.0,
                    200000000000.0,
                    400000000000.0,
                    600000000000.0,
                    800000000000.0,
                    1000000000000.0,
                ],
                &["0.0", "0.2", "0.4", "0.6", "0.8", "1.0"],
                12,
                0.0,
            ),
            (
                0.0,
                3000000000000.0,
                &[0.0, 2000000000000.0],
                &["0", "2"],
                12,
                0.0,
            ),
            (
                -1000000.0,
                1000000.0,
                &[-1000000.0, -500000.0, 0.0, 500000.0, 1000000.0],
                &["-1.0", "-0.5", "0.0", "0.5", "1.0"],
                6,
                0.0,
            ),
            (
                -1000000000000.0,
                -1000000000.0,
                &[
                    -1000000000000.0,
                    -800000000000.0,
                    -600000000000.0,
                    -400000000000.0,
                    -200000000000.0,
                ],
                &["-1.0", "-0.8", "-0.6", "-0.4", "-0.2"],
                12,
                0.0,
            ),
            (
                -0.0002,
                0.0001,
                &[-0.0002, -0.0001, 0.0, 0.0001],
                &["-0.0002", "-0.0001", "0.0000", "0.0001"],
                0,
                0.0,
            ),
            (
                -5e-10,
                -1e-10,
                &[-5e-10, -4e-10, -3e-10, -1.9999999999999998e-10],
                &["-5", "-4", "-3", "-2"],
                -10,
                0.0,
            ),
            (
                1000000.0,
                1000010.0,
                &[
                    1000000.0, 1000002.0, 1000004.0, 1000006.0, 1000008.0, 1000010.0,
                ],
                &["0", "2", "4", "6", "8", "10"],
                0,
                1000000.0,
            ),
            (
                -1000010.0,
                -1000000.0,
                &[
                    -1000010.0, -1000008.0, -1000006.0, -1000004.0, -1000002.0, -1000000.0,
                ],
                &["-10", "-8", "-6", "-4", "-2", "0"],
                0,
                -1000000.0,
            ),
            (
                1000.0,
                1001.0,
                &[
                    1000.0,
                    1000.2,
                    1000.4000000000001,
                    1000.6000000000001,
                    1000.8000000000002,
                ],
                &["0.0", "0.2", "0.4", "0.6", "0.8"],
                0,
                1000.0,
            ),
            (
                0.5,
                0.50001,
                &[
                    0.5,
                    0.500002,
                    0.5000039999999999,
                    0.5000059999999998,
                    0.5000079999999998,
                    0.5000099999999997,
                ],
                &["0", "2", "4", "6", "8", "10"],
                -6,
                0.5,
            ),
            (
                123456.0,
                123457.0,
                &[
                    123456.0,
                    123456.2,
                    123456.4,
                    123456.59999999999,
                    123456.79999999999,
                    123456.99999999999,
                ],
                &["0.0", "0.2", "0.4", "0.6", "0.8", "1.0"],
                0,
                123456.0,
            ),
            (
                1e-05,
                2e-05,
                &[
                    1.1999999999999999e-05,
                    1.3999999999999998e-05,
                    1.6e-05,
                    1.8e-05,
                    2e-05,
                ],
                &["1.2", "1.4", "1.6", "1.8", "2.0"],
                -5,
                0.0,
            ),
            (
                2.5e-07,
                3e-07,
                &[2.5e-07, 2.6e-07, 2.7e-07, 2.8e-07, 2.9000000000000003e-07],
                &["2.5", "2.6", "2.7", "2.8", "2.9"],
                -7,
                0.0,
            ),
            (
                7111.9,
                7112.1,
                &[7111.900000000001, 7112.000000000001],
                &["7111.9", "7112.0"],
                0,
                0.0,
            ),
            (
                7900.0,
                8100.0,
                &[7900.0, 7950.0, 8000.0, 8050.0, 8100.0],
                &["7900", "7950", "8000", "8050", "8100"],
                0,
                0.0,
            ),
            (
                1790000000.0,
                2410000000.0,
                &[1800000000.0, 2000000000.0, 2200000000.0, 2400000000.0],
                &["1.8", "2.0", "2.2", "2.4"],
                9,
                0.0,
            ),
            (
                99999.5,
                100000.5,
                &[99999.6, 99999.8, 100000.0, 100000.2, 100000.4],
                &["-0.4", "-0.2", "0.0", "0.2", "0.4"],
                0,
                100000.0,
            ),
            (
                1000000000000.0,
                1000000100000.0,
                &[
                    1000000000000.0,
                    1000000020000.0,
                    1000000040000.0,
                    1000000060000.0,
                    1000000080000.0,
                    1000000100000.0,
                ],
                &["0", "20000", "40000", "60000", "80000", "100000"],
                0,
                1000000000000.0,
            ),
            (
                -3.0,
                7.0,
                &[-2.0, 0.0, 2.0, 4.0, 6.0],
                &["-2", "0", "2", "4", "6"],
                0,
                0.0,
            ),
            (
                0.0,
                255.0,
                &[0.0, 100.0, 200.0],
                &["0", "100", "200"],
                0,
                0.0,
            ),
            (
                1e-12,
                1000000000000.0,
                &[
                    200000000000.0,
                    400000000000.0,
                    600000000000.0,
                    800000000000.0,
                    1000000000000.0,
                ],
                &["0.2", "0.4", "0.6", "0.8", "1.0"],
                12,
                0.0,
            ),
        ];
        for &(lo, hi, locs, labels, order, offset) in cases {
            let (got, got_offset) = format_ticks(locs, lo, hi);
            assert_eq!(got, labels, "{lo}..{hi}");
            assert_eq!(got_offset, TickOffset { order, offset }, "{lo}..{hi}");
        }
    }

    /// `get_offset`'s text: the multiplier, the offset signed, the minus
    /// matplotlib's, and only `×` between a significand and its power spaced.
    #[test]
    fn the_offset_text_is_silxs() {
        let text = |order, offset| -> String {
            TickOffset { order, offset }
                .text()
                .iter()
                .map(|m| match (m.bold, m.script, m.spaced) {
                    (false, _, _) => format!("[{}]", m.c),
                    (true, true, _) => format!("^{}", m.c),
                    (true, false, true) => format!(" {} ", m.c),
                    (true, false, false) => m.c.to_string(),
                })
                .collect()
        };
        assert_eq!(text(0, 0.0), "");
        assert_eq!(text(12, 0.0), "[×]10^1^2");
        assert_eq!(text(-5, 0.0), "[×]10^\u{2212}^5");
        assert_eq!(text(0, 1e6), "+10^6");
        assert_eq!(text(0, -1e6), "\u{2212}1 × 10^6");
        assert_eq!(text(0, 5.0), "+5");
        assert_eq!(text(0, 123456.0), "+1.23456 × 10^5");
        assert_eq!(text(-6, 0.5), "[×]10^\u{2212}^6+5 × 10^\u{2212}^1");
    }
}
