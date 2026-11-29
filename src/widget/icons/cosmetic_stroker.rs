//! The antialiased half of Qt's `qcosmeticstroker.cpp`, which draws every pen
//! no wider than a device pixel as a one-pixel line.

/// A path element in device coordinates; every subpath starts with `Move`.
#[derive(Clone, Copy)]
pub(super) enum Element {
    Move((f64, f64)),
    Line((f64, f64)),
    Cubic((f64, f64), (f64, f64), (f64, f64)),
}

const CAP_BEGIN: u8 = 1;
const CAP_END: u8 = 2;

/// Walk `path` as `QCosmeticStroker::drawPath`, calling `plot(x, y, coverage)`
/// for every pixel touched; pixels may lie outside the target. `caps` is false
/// for a flat cap.
pub(super) fn stroke(path: &[Element], caps: bool, plot: &mut dyn FnMut(i64, i64, u32)) {
    let mut rest = path;
    while let Some((&Element::Move(start), tail)) = rest.split_first() {
        let end = tail
            .iter()
            .position(|e| matches!(e, Element::Move(_)))
            .unwrap_or(tail.len());
        let (subpath, next) = tail.split_at(end);
        rest = next;
        let closed = subpath.last().is_some_and(|e| match *e {
            Element::Line(p) | Element::Cubic(_, _, p) | Element::Move(p) => p == start,
        });
        let open_caps = caps && !closed;
        let mut from = start;
        for (i, element) in subpath.iter().enumerate() {
            let mut flags = 0;
            if open_caps && i == 0 {
                flags |= CAP_BEGIN;
            }
            if open_caps && i + 1 == subpath.len() {
                flags |= CAP_END;
            }
            match *element {
                Element::Line(to) => {
                    line(from, to, flags, plot);
                    from = to;
                }
                Element::Cubic(c1, c2, to) => {
                    cubic([from, c1, c2, to], 6, flags, plot);
                    from = to;
                }
                Element::Move(_) => {}
            }
        }
    }
}

/// `renderCubicSubdivision`.
fn cubic(p: [(f64, f64); 4], level: u8, caps: u8, plot: &mut dyn FnMut(i64, i64, u32)) {
    let [p0, p1, p2, p3] = p;
    let (dx, dy) = (p0.0 - p3.0, p0.1 - p3.1);
    let limit = 0.25 * (dx.abs() + dy.abs());
    let off = |q: (f64, f64)| (dx * (p3.1 - q.1) - dy * (p3.0 - q.0)).abs();
    if level == 0 || (off(p1) < limit && off(p2) < limit) {
        line(p0, p3, caps, plot);
        return;
    }
    let mid = |a: (f64, f64), b: (f64, f64)| ((a.0 + b.0) * 0.5, (a.1 + b.1) * 0.5);
    let c = mid(p1, p2);
    let (a, b) = (mid(p0, p1), mid(p2, p3));
    let (a2, b2) = (mid(a, c), mid(c, b));
    let m = mid(a2, b2);
    cubic([p0, a, a2, m], level - 1, caps & CAP_BEGIN, plot);
    cubic([m, b2, b, p3], level - 1, caps & CAP_END, plot);
}

/// `drawLineAA`: step along the longer axis, splitting each step's coverage
/// between the two pixels across it.
fn line(from: (f64, f64), to: (f64, f64), caps: u8, plot: &mut dyn FnMut(i64, i64, u32)) {
    // `toF26Dot6` truncates.
    let fixed = |v: f64| (v * 64.0) as i64;
    let (mut a, mut b) = ((fixed(from.0), fixed(from.1)), (fixed(to.0), fixed(to.1)));
    let vertical = (b.0 - a.0).abs() < (b.1 - a.1).abs();
    if vertical {
        // Step along `.0` from here on.
        a = (a.1, a.0);
        b = (b.1, b.0);
    }
    if a.0 == b.0 {
        return;
    }
    let slope = (b.1 - a.1) * (1 << 16) / (b.0 - a.0);
    let mut caps = caps;
    if a.0 > b.0 {
        std::mem::swap(&mut a, &mut b);
        caps = ((caps & CAP_BEGIN) << 1) | ((caps & CAP_END) >> 1);
    }
    let mut minor = (a.1 - 32) * (1 << 10);
    minor -= (((a.0 & 63) - 32) * slope) >> 6;
    // `capAdjust`: a cap lengthens the line by half a pixel.
    if caps & CAP_BEGIN != 0 {
        a.0 -= 32;
        minor -= slope >> 1;
    }
    if caps & CAP_END != 0 {
        b.0 += 32;
    }
    let (mut major, end) = (a.0 >> 6, b.0 >> 6);
    let (start_alpha, end_alpha) = if major == end {
        (b.0 - a.0, 0)
    } else {
        (64 - (a.0 & 63), b.0 & 63)
    };
    let mut step = |major: i64, minor: i64, weight: i64| {
        let alpha = (minor >> 8) & 255;
        for (across, alpha) in [(minor >> 16, 255 - alpha), ((minor >> 16) + 1, alpha)] {
            let (x, y) = if vertical {
                (across, major)
            } else {
                (major, across)
            };
            plot(x, y, ((alpha * weight) >> 6) as u32);
        }
    };
    step(major, minor, start_alpha);
    minor += slope;
    major += 1;
    while major < end {
        step(major, minor, 64);
        minor += slope;
        major += 1;
    }
    if end_alpha != 0 {
        step(major, minor, end_alpha);
    }
}
