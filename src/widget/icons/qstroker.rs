//! Qt's `QStroker`: the outline of a stroked path, to be filled by winding.
//! Curves are offset by `QBezier::shifted`, whose loose tolerance draws a wide
//! curve measurably thinner than an exact offset.

use std::f64::consts::PI;

use super::cosmetic_stroker::Element;

type Point = (f64, f64);
type Bezier = [Point; 4];
/// `QLineF`.
type Line = (Point, Point);

/// `QT_PATH_KAPPA`; `QBezier`'s `KAPPA` is the same number.
const KAPPA: f64 = 0.5522847498;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Cap {
    Flat,
    Square,
    Round,
}

/// `Qt::PenJoinStyle`; qtsvg turns SVG's `miter` into `Svg`.
#[derive(Clone, Copy)]
pub(super) enum Join {
    Bevel,
    Miter,
    Round,
    Svg,
}

#[derive(Clone, Copy)]
pub(super) struct Pen {
    pub width: f64,
    pub cap: Cap,
    pub join: Join,
    pub miter_limit: f64,
}

/// `QStroker::LineJoinMode`: caps are drawn as joins.
#[derive(Clone, Copy)]
enum Mode {
    Flat,
    Square,
    Miter,
    Svg,
    RoundJoin,
    RoundCap,
}

#[derive(Clone, Copy)]
enum Segment {
    Line(Point),
    Cubic(Point, Point, Point),
}

impl Segment {
    fn end(&self) -> Point {
        match *self {
            Self::Line(p) | Self::Cubic(_, _, p) => p,
        }
    }
}

/// The outline of `path` (in the coordinates the pen is measured in).
pub(super) fn stroke(path: &[Element], pen: Pen) -> Vec<Element> {
    let mut stroker = Stroker {
        pen,
        // `setStrokeWidth`
        threshold: (1.0 / pen.width).clamp(0.00025, 0.25),
        back1: (0.0, 0.0),
        back2: (0.0, 0.0),
        out: Vec::new(),
    };
    let mut start = (0.0, 0.0);
    let mut segments = Vec::new();
    for &element in path {
        match element {
            Element::Move(p) => {
                stroker.subpath(start, &segments);
                segments.clear();
                start = p;
            }
            Element::Line(p) => segments.push(Segment::Line(p)),
            Element::Cubic(a, b, p) => segments.push(Segment::Cubic(a, b, p)),
        }
    }
    stroker.subpath(start, &segments);
    stroker.out
}

struct Stroker {
    pen: Pen,
    threshold: f64,
    /// The last two points emitted: the tangent a join starts from.
    back1: Point,
    back2: Point,
    out: Vec<Element>,
}

impl Stroker {
    fn move_to(&mut self, p: Point) {
        (self.back2, self.back1) = (self.back1, p);
        self.out.push(Element::Move(p));
    }

    fn line_to(&mut self, p: Point) {
        (self.back2, self.back1) = (self.back1, p);
        self.out.push(Element::Line(p));
    }

    fn cubic_to(&mut self, c1: Point, c2: Point, end: Point) {
        self.back2 = if c2 != end {
            c2
        } else if c1 != end {
            c1
        } else {
            self.back1
        };
        self.back1 = end;
        self.out.push(Element::Cubic(c1, c2, end));
    }

    /// `processCurrentSubpath`: one side forward, the other backward.
    fn subpath(&mut self, start: Point, segments: &[Segment]) {
        let Some(last) = segments.last() else { return };
        let end = last.end();
        let mut back = Vec::with_capacity(segments.len());
        for (i, segment) in segments.iter().enumerate().rev() {
            let to = if i == 0 { start } else { segments[i - 1].end() };
            back.push(match *segment {
                Segment::Line(_) => Segment::Line(to),
                Segment::Cubic(a, b, _) => Segment::Cubic(b, a, to),
            });
        }
        let (forward_closed, forward_start) = self.side(start, segments, false);
        let (backward_closed, _) = self.side(end, &back, !forward_closed);
        if let (false, Some(tangent)) = (backward_closed, forward_start) {
            self.join(start, tangent, self.cap_mode());
        }
    }

    /// `qt_stroke_side`: whether the side closed on itself, and the tangent it
    /// started with.
    fn side(
        &mut self,
        start: Point,
        segments: &[Segment],
        cap_first: bool,
    ) -> (bool, Option<Line>) {
        let offset = self.pen.width / 2.0;
        let mut previous = start;
        let mut first = None;
        for &segment in segments {
            match segment {
                Segment::Line(to) => {
                    if fuzzy_eq(previous, to) {
                        continue;
                    }
                    let normal = set_length(normal_vector((previous, to)), offset);
                    let shift = delta(normal);
                    let line = (add(previous, shift), add(to, shift));
                    self.start_segment(previous, line, line.0, cap_first, &mut first);
                    self.line_to(line.1);
                    previous = to;
                }
                Segment::Cubic(c1, c2, to) => {
                    let bezier = [previous, c1, c2, to];
                    let curves = shifted(bezier, offset, self.threshold);
                    if let Some(head) = curves.first() {
                        let tangent = start_tangent(bezier);
                        let shift = sub(head[0], bezier[0]);
                        let tangent = (add(tangent.0, shift), add(tangent.1, shift));
                        self.start_segment(previous, tangent, head[0], cap_first, &mut first);
                        for curve in &curves {
                            self.cubic_to(curve[1], curve[2], curve[3]);
                        }
                    }
                    previous = to;
                }
            }
        }
        if !fuzzy_eq(start, previous) {
            return (false, first);
        }
        if let Some(tangent) = first {
            self.join(previous, tangent, self.join_mode());
        }
        (true, first)
    }

    /// Join the segment starting along `tangent` at `focal` to what precedes it.
    fn start_segment(
        &mut self,
        focal: Point,
        tangent: Line,
        begin: Point,
        cap_first: bool,
        first: &mut Option<Line>,
    ) {
        if first.is_some() {
            self.join(focal, tangent, self.join_mode());
            return;
        }
        if cap_first {
            self.join(focal, tangent, self.cap_mode());
        } else {
            self.move_to(begin);
        }
        *first = Some(tangent);
    }

    fn cap_mode(&self) -> Mode {
        match self.pen.cap {
            Cap::Flat => Mode::Flat,
            Cap::Square => Mode::Square,
            Cap::Round => Mode::RoundCap,
        }
    }

    fn join_mode(&self) -> Mode {
        match self.pen.join {
            Join::Bevel => Mode::Flat,
            Join::Miter => Mode::Miter,
            Join::Round => Mode::RoundJoin,
            Join::Svg => Mode::Svg,
        }
    }

    /// `joinPoints`.
    fn join(&mut self, focal: Point, next: Line, mode: Mode) {
        if fuzzy_eq(self.back1, next.0) {
            return;
        }
        let previous = (self.back2, self.back1);
        let (crossing, bounded) = match intersect(previous, next) {
            Some((point, bounded)) => (Some(point), bounded),
            None => (None, false),
        };
        // The inside of a corner is cut short through the focal point.
        let turn = angle_to((previous.1, next.0), previous);
        let inside = bounded || (turn > 90.0 && !fuzzy(turn, 90.0));
        let offset = self.pen.width / 2.0;
        // A `previous` running along `next` comes from a bezier that shifting
        // reversed.
        let reversed = dot(delta(previous), delta(next)) > 0.0;
        let outward = if reversed {
            (previous.1, previous.0)
        } else {
            let d = delta(previous);
            (add(previous.0, d), add(previous.1, d))
        };
        match mode {
            Mode::Flat => {
                if inside {
                    self.line_to(focal);
                }
                self.line_to(next.0);
            }
            Mode::Miter => {
                if inside {
                    self.line_to(focal);
                    self.line_to(next.0);
                    return;
                }
                let limit = self.pen.width * self.pen.miter_limit;
                match crossing {
                    Some(point) if length((self.back1, point)) <= limit => self.line_to(point),
                    _ => {
                        let a = set_length(previous, limit);
                        let a = add(a.1, delta(previous));
                        let b = set_length(next, limit);
                        let b = sub(b.0, delta(b));
                        self.line_to(a);
                        self.line_to(b);
                    }
                }
                self.line_to(next.0);
            }
            Mode::Svg => {
                if inside {
                    self.line_to(focal);
                } else if let Some(point) = crossing
                    && length((focal, point)) <= self.pen.width * self.pen.miter_limit / 2.0
                {
                    self.line_to(point);
                }
                self.line_to(next.0);
            }
            Mode::Square => {
                let a = set_length(outward, offset).1;
                let back = (next.1, next.0);
                let d = delta(back);
                let b = set_length((add(back.0, d), add(back.1, d)), offset);
                self.line_to(a);
                self.line_to(b.1);
                self.line_to(b.0);
            }
            Mode::RoundJoin => {
                if (bounded || turn > 90.01) && length(next) > offset {
                    self.line_to(focal);
                    self.line_to(next.0);
                    return;
                }
                let from = angle(previous);
                let sweep = (angle(next) - from).abs();
                for [c1, c2, end] in arc(focal, offset, from + 90.0, -sweep) {
                    self.cubic_to(c1, c2, end);
                }
                self.line_to(next.0);
            }
            Mode::RoundCap => {
                let a = set_length(outward, KAPPA * offset);
                let spoke = (focal, previous.1);
                let (dx, dy) = delta(spoke);
                let side = (add(spoke.0, (-dy, dx)), add(spoke.1, (-dy, dx)));
                let side = set_length(side, KAPPA * offset);
                self.cubic_to(a.1, side.1, side.0);
                let mirrored = sub(side.0, delta(side));
                let shift = sub(next.0, a.0);
                self.cubic_to(mirrored, add(a.1, shift), add(a.0, shift));
            }
        }
    }
}

fn add(a: Point, b: Point) -> Point {
    (a.0 + b.0, a.1 + b.1)
}

fn sub(a: Point, b: Point) -> Point {
    (a.0 - b.0, a.1 - b.1)
}

fn mid(a: Point, b: Point) -> Point {
    ((a.0 + b.0) * 0.5, (a.1 + b.1) * 0.5)
}

fn dot(a: Point, b: Point) -> f64 {
    a.0 * b.0 + a.1 * b.1
}

/// `qFuzzyCompare`.
fn fuzzy(a: f64, b: f64) -> bool {
    (a - b).abs() * 1e12 <= a.abs().min(b.abs())
}

fn fuzzy_eq(a: Point, b: Point) -> bool {
    fuzzy(a.0, b.0) && fuzzy(a.1, b.1)
}

/// `qFuzzyIsNull`.
fn fuzzy_null(a: f64) -> bool {
    a.abs() <= 1e-12
}

fn delta((a, b): Line) -> Point {
    sub(b, a)
}

fn length(line: Line) -> f64 {
    let (dx, dy) = delta(line);
    dx.hypot(dy)
}

/// A null line keeps its end.
fn set_length(line: Line, new: f64) -> Line {
    let old = length(line);
    if old > 0.0 {
        let (dx, dy) = delta(line);
        (line.0, add(line.0, (new * (dx / old), new * (dy / old))))
    } else {
        line
    }
}

fn normal_vector(line: Line) -> Line {
    let (dx, dy) = delta(line);
    (line.0, add(line.0, (dy, -dx)))
}

/// Where the infinite lines cross, and whether that is on both segments.
fn intersect(first: Line, second: Line) -> Option<(Point, bool)> {
    let a = delta(first);
    let b = sub(second.0, second.1);
    let c = sub(first.0, second.0);
    let denominator = a.1 * b.0 - a.0 * b.1;
    if denominator == 0.0 || !denominator.is_finite() {
        return None;
    }
    let along_first = (b.1 * c.0 - b.0 * c.1) / denominator;
    let along_second = (a.0 * c.1 - a.1 * c.0) / denominator;
    let point = add(first.0, (a.0 * along_first, a.1 * along_first));
    let on = |t: f64| (0.0..=1.0).contains(&t);
    Some((point, on(along_first) && on(along_second)))
}

/// `QLineF::angle`: degrees counter-clockwise from the x axis, y pointing down.
fn angle(line: Line) -> f64 {
    let (dx, dy) = delta(line);
    let degrees = (-dy).atan2(dx) * 180.0 / PI;
    let degrees = if degrees < 0.0 {
        degrees + 360.0
    } else {
        degrees
    };
    if fuzzy(degrees, 360.0) { 0.0 } else { degrees }
}

fn angle_to(from: Line, to: Line) -> f64 {
    if fuzzy_eq(from.0, from.1) || fuzzy_eq(to.0, to.1) {
        return 0.0;
    }
    let turn = angle(to) - angle(from);
    let turn = if turn < 0.0 { turn + 360.0 } else { turn };
    if fuzzy(turn, 360.0) { 0.0 } else { turn }
}

fn point_at([a, b, c, d]: Bezier, t: f64) -> Point {
    let lerp = |p: Point, q: Point| (p.0 * (1.0 - t) + q.0 * t, p.1 * (1.0 - t) + q.1 * t);
    let (ab, bc, cd) = (lerp(a, b), lerp(b, c), lerp(c, d));
    lerp(lerp(ab, bc), lerp(bc, cd))
}

fn normal_at([a, b, c, d]: Bezier, t: f64) -> Point {
    let s = 1.0 - t;
    let (u, v, w) = (s * s, t * s, t * t);
    (
        (b.1 - a.1) * u + (c.1 - b.1) * v + (d.1 - c.1) * w,
        -(b.0 - a.0) * u - (c.0 - b.0) * v - (d.0 - c.0) * w,
    )
}

fn start_tangent([a, b, c, d]: Bezier) -> Line {
    let end = [b, c].into_iter().find(|&p| !fuzzy_eq(a, p)).unwrap_or(d);
    (a, end)
}

fn split([a, b, c, d]: Bezier) -> [Bezier; 2] {
    let (ab, bc, cd) = (mid(a, b), mid(b, c), mid(c, d));
    let (abc, bcd) = (mid(ab, bc), mid(bc, cd));
    let m = mid(abc, bcd);
    [[a, ab, abc, m], [m, bcd, cd, d]]
}

/// `parameterSplitLeft`, keeping both halves.
fn split_at([a, b, c, d]: Bezier, t: f64) -> [Bezier; 2] {
    let lerp = |p: Point, q: Point| (p.0 + t * (q.0 - p.0), p.1 + t * (q.1 - p.1));
    let (ab, bc, cd) = (lerp(a, b), lerp(b, c), lerp(c, d));
    let (abc, bcd) = (lerp(ab, bc), lerp(bc, cd));
    let m = lerp(abc, bcd);
    [[a, ab, abc, m], [m, bcd, cd, d]]
}

enum Shift {
    Ok(Bezier),
    Split(Bezier),
    Discard,
    Circle,
}

/// `shift`: move the control polygon `offset` along its normals, and judge the
/// result by `good_offset`.
fn shift(curve: Bezier, offset: f64, threshold: f64) -> Shift {
    let mut points = [curve[0]; 4];
    let mut map = [0; 4];
    let mut count = 1;
    for i in 1..4 {
        if !fuzzy_eq(curve[i - 1], curve[i]) {
            points[count] = curve[i];
            count += 1;
        }
        map[i] = count - 1;
    }
    if count == 1 {
        return Shift::Discard;
    }
    let small = |axis: fn(Point) -> f64| {
        let values = curve.map(axis);
        let low = values.into_iter().fold(f64::INFINITY, f64::min);
        let high = values.into_iter().fold(f64::NEG_INFINITY, f64::max);
        high - low < 0.1 * offset
    };
    if count == 4 && small(|p| p.0) && small(|p| p.1) {
        let a = sub(curve[0], curve[1]);
        let b = sub(curve[2], curve[3]);
        // Qt's expression, precedence included.
        let l = a.0 * a.0 + a.1 * a.1 * b.0 * b.0 + b.1 * b.1;
        let d = dot(a, b);
        if d < 0.0 && d * d < 0.8 * l {
            return Shift::Circle;
        }
    }
    let unit_normal = |from: Point, to: Point| {
        let d = sub(to, from);
        let l = d.0.hypot(d.1);
        (d.1 / l, -d.0 / l)
    };
    if points[1] == points[0] {
        return Shift::Discard;
    }
    let mut normal = unit_normal(points[0], points[1]);
    let moved = |p: Point, n: Point, k: f64| (p.0 + k * n.0, p.1 + k * n.1);
    let mut shifted = [moved(points[0], normal, offset); 4];
    for i in 1..count - 1 {
        let next = unit_normal(points[i], points[i + 1]);
        let r = 1.0 + dot(normal, next);
        shifted[i] = if fuzzy_null(r) {
            moved(points[i], normal, offset)
        } else {
            moved(points[i], add(normal, next), offset / r)
        };
        normal = next;
    }
    shifted[count - 1] = moved(points[count - 1], normal, offset);
    let result = map.map(|i| shifted[i]);
    if count > 2 && !good_offset(curve, result, offset, threshold) {
        Shift::Split(result)
    } else {
        Shift::Ok(result)
    }
}

fn good_offset(curve: Bezier, shifted: Bezier, offset: f64, threshold: f64) -> bool {
    [0.25, 0.5, 0.75].into_iter().all(|t| {
        let apart = sub(point_at(curve, t), point_at(shifted, t));
        if (dot(apart, apart) - offset * offset).abs() > threshold * offset * offset {
            return false;
        }
        let normal = normal_at(curve, t);
        let l = normal.0.abs() + normal.1.abs();
        l == 0.0 || (normal.0 * apart.1 - normal.1 * apart.0).abs() / l <= threshold * offset
    })
}

/// `addCircle`: a semicircle around a tiny curve that turns back on itself.
fn add_circle([a, b, c, d]: Bezier, offset: f64) -> Option<[Bezier; 2]> {
    let unit = |p: Point| {
        let l = p.0.hypot(p.1);
        (!fuzzy_null(l)).then(|| (p.0 / l, p.1 / l))
    };
    let first = unit((b.1 - a.1, a.0 - b.0))?;
    let last = unit((d.1 - c.1, c.0 - d.0))?;
    let middle = (a.0 - b.0 - c.0 + d.0, a.1 - b.1 - c.1 + d.1);
    let l = -middle.0.hypot(middle.1);
    let mut normals = [first, (middle.0 / l, middle.1 / l), last];
    let mut angles = [0, 1].map(|i| dot(normals[i], normals[i + 1]).clamp(-1.0, 1.0).acos() / PI);
    let mut sign = 1.0;
    if angles[0] + angles[1] > 1.0 {
        normals[1] = (-normals[1].0, -normals[1].1);
        angles = angles.map(|a| 1.0 - a);
        sign = -1.0;
    }
    let on = [a, mid(a, d), d];
    let circle: [Point; 3] =
        std::array::from_fn(|i| add(on[i], (normals[i].0 * offset, normals[i].1 * offset)));
    Some([0, 1].map(|i| {
        let k = 2.0 * KAPPA * sign * offset * angles[i];
        let (n, m) = (normals[i], normals[i + 1]);
        [
            circle[i],
            add(circle[i], (-n.1 * k, n.0 * k)),
            add(circle[i + 1], (m.1 * k, -m.0 * k)),
            circle[i + 1],
        ]
    }))
}

/// `QBezier::shifted` with `qt_stroke_side`'s room for 16 curves.
fn shifted(curve: Bezier, offset: f64, mut threshold: f64) -> Vec<Bezier> {
    const ROOM: usize = 16 - 1;
    const DEPTH: usize = 10;
    if curve.iter().all(|&p| fuzzy_eq(curve[0], p)) {
        return Vec::new();
    }
    loop {
        let mut stack = vec![curve];
        let mut out = Vec::new();
        while let Some(&top) = stack.last() {
            if stack.len() == DEPTH || out.len() + stack.len() == ROOM {
                break;
            }
            match shift(top, offset, threshold) {
                Shift::Discard => {
                    stack.pop();
                }
                Shift::Ok(result) => {
                    out.push(result);
                    stack.pop();
                }
                Shift::Circle if ROOM - out.len() >= 2 => {
                    out.extend(add_circle(top, offset).into_iter().flatten());
                    stack.pop();
                }
                Shift::Circle | Shift::Split(_) => {
                    let [near, far] = split(top);
                    stack.pop();
                    stack.extend([far, near]);
                }
            }
        }
        if stack.is_empty() {
            return out;
        }
        // Out of room: try again more loosely, and at last take what there is.
        threshold *= 1.5;
        if threshold > 2.0 {
            while let Some(top) = stack.pop() {
                if let Shift::Ok(result) | Shift::Split(result) = shift(top, offset, threshold) {
                    out.push(result);
                }
            }
            return out;
        }
    }
}

/// `qt_t_for_arc_angle`: the bezier parameter of a quarter arc at `degrees`.
fn t_for_arc_angle(degrees: f64) -> f64 {
    if fuzzy_null(degrees) {
        return 0.0;
    }
    if fuzzy(degrees, 90.0) {
        return 1.0;
    }
    let (sin, cos) = degrees.to_radians().sin_cos();
    let mut tc = degrees / 90.0;
    for _ in 0..2 {
        tc -= ((((2.0 - 3.0 * KAPPA) * tc + 3.0 * (KAPPA - 1.0)) * tc) * tc + 1.0 - cos)
            / (((6.0 - 9.0 * KAPPA) * tc + 6.0 * (KAPPA - 1.0)) * tc);
    }
    let mut ts = tc;
    for _ in 0..2 {
        ts -= ((((3.0 * KAPPA - 2.0) * ts - 6.0 * KAPPA + 3.0) * ts + 3.0 * KAPPA) * ts - sin)
            / (((9.0 * KAPPA - 6.0) * ts + 12.0 * KAPPA - 6.0) * ts + 3.0 * KAPPA);
    }
    0.5 * (tc + ts)
}

/// `qt_find_ellipse_coords` for a circle.
fn on_circle(center: Point, radius: f64, degrees: f64) -> Point {
    let theta = (degrees - 360.0 * (degrees / 360.0).floor()) / 90.0;
    let quadrant = theta as i32;
    let mut t = t_for_arc_angle(90.0 * (theta - f64::from(quadrant)));
    if quadrant & 1 != 0 {
        t = 1.0 - t;
    }
    let s = 1.0 - t;
    let (a, b, c, d) = (s * s * s, 3.0 * s * s * t, 3.0 * s * t * t, t * t * t);
    let (mut x, mut y) = (a + b + c * KAPPA, d + c + b * KAPPA);
    if quadrant == 1 || quadrant == 2 {
        x = -x;
    }
    if quadrant == 0 || quadrant == 1 {
        y = -y;
    }
    add(center, (radius * x, radius * y))
}

/// `qt_curves_for_arc` for a circle.
fn arc(center: Point, radius: f64, start: f64, sweep: f64) -> Vec<[Point; 3]> {
    let k = radius * KAPPA;
    let (x, y, r) = (center.0, center.1, radius);
    let points = [
        (x + r, y),
        (x + r, y + k),
        (x + k, y + r),
        (x, y + r),
        (x - k, y + r),
        (x - r, y + k),
        (x - r, y),
        (x - r, y - k),
        (x - k, y - r),
        (x, y - r),
        (x + k, y - r),
        (x + r, y - k),
        (x + r, y),
    ];
    let sweep = sweep.clamp(-360.0, 360.0);
    let step: i32 = if sweep > 0.0 { 1 } else { -1 };
    let mut first = (start / 90.0).floor() as i32;
    let mut last = ((start + sweep) / 90.0).floor() as i32;
    let mut from = (start - f64::from(first) * 90.0) / 90.0;
    let mut to = (start + sweep - f64::from(last) * 90.0) / 90.0;
    if step < 0 {
        (from, to) = (1.0 - from, 1.0 - to);
    }
    if fuzzy_null(from - 1.0) {
        from = 0.0;
        first += step;
    }
    if fuzzy_null(to) {
        to = 1.0;
        last -= step;
    }
    let (from, to) = (t_for_arc_angle(from * 90.0), t_for_arc_angle(to * 90.0));
    let end = last + step;
    let mut out = Vec::new();
    let mut i = first;
    while i != end {
        let j = 3 * (3 - i.rem_euclid(4)) as usize;
        let mut curve: Bezier = std::array::from_fn(|n| points[j + n]);
        if step > 0 {
            curve.reverse();
        }
        if first == last && fuzzy(from, to) {
            return out;
        }
        let low = if i == first { from } else { 0.0 };
        let high = if i == last { to } else { 1.0 };
        // `bezierOnInterval`
        if !fuzzy_null(low) {
            curve = split_at(curve, low)[1];
        }
        if !fuzzy_null(high - 1.0) {
            curve = split_at(curve, (high - low) / (1.0 - low))[0];
        }
        out.push([curve[1], curve[2], curve[3]]);
        i += step;
    }
    if let Some(tail) = out.last_mut() {
        tail[2] = on_circle(center, radius, start + sweep);
    }
    out
}
