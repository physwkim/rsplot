//! Paints a `usvg` tree as Qt's raster engine paints the shapes qtsvg hands it.
//! Blurred groups go through [`svg_filter`]; other groups that need a layer of
//! their own (filter, clip, mask, blend mode) and embedded images stay with
//! resvg.

use resvg::tiny_skia::{self, Pixmap, PremultipliedColorU8, Transform};
use resvg::usvg;

use super::cosmetic_stroker::{self, Element};
use super::gray_raster::{self, Segment};
use super::qstroker::{self, Cap, Join, Pen};
use super::svg_filter;

/// Paint `tree` onto `canvas`, scaled by `scale`.
pub(super) fn paint(tree: &usvg::Tree, scale: f32, canvas: &mut Pixmap) {
    group(
        tree.root(),
        Transform::from_scale(scale, scale),
        1.0,
        canvas,
    );
}

/// qtsvg has no group layers: a group's opacity multiplies into each shape.
pub(super) fn group(parent: &usvg::Group, ts: Transform, opacity: f32, canvas: &mut Pixmap) {
    for node in parent.children() {
        match node {
            usvg::Node::Group(g) => {
                let layered = !g.filters().is_empty()
                    || g.clip_path().is_some()
                    || g.mask().is_some()
                    || g.blend_mode() != usvg::BlendMode::Normal;
                if layered {
                    if !svg_filter::paint(g, ts, opacity, canvas) {
                        delegate(node, ts, opacity, canvas);
                    }
                } else {
                    let opacity = opacity * g.opacity().get();
                    group(g, ts.pre_concat(g.transform()), opacity, canvas);
                }
            }
            usvg::Node::Path(p) => path(p, ts, opacity, canvas),
            usvg::Node::Text(t) => {
                let g = t.flattened();
                let opacity = opacity * g.opacity().get();
                group(g, ts.pre_concat(g.transform()), opacity, canvas);
            }
            usvg::Node::Image(_) => delegate(node, ts, opacity, canvas),
        }
    }
}

fn delegate(node: &usvg::Node, ts: Transform, opacity: f32, canvas: &mut Pixmap) {
    let (Some(bbox), Some(mut layer)) = (
        node.abs_layer_bounding_box(),
        Pixmap::new(canvas.width(), canvas.height()),
    ) else {
        return;
    };
    // `render_node` moves the node's bounding box to the origin; undo that.
    resvg::render_node(
        node,
        ts.pre_translate(bbox.x(), bbox.y()),
        &mut layer.as_mut(),
    );
    let paint = tiny_skia::PixmapPaint {
        opacity,
        ..Default::default()
    };
    canvas.draw_pixmap(0, 0, layer.as_ref(), &paint, Transform::identity(), None);
}

fn path(path: &usvg::Path, ts: Transform, opacity: f32, canvas: &mut Pixmap) {
    if !path.is_visible() {
        return;
    }
    if path.paint_order() == usvg::PaintOrder::FillAndStroke {
        fill(path, ts, opacity, canvas);
        stroke(path, ts, opacity, canvas);
    } else {
        stroke(path, ts, opacity, canvas);
        fill(path, ts, opacity, canvas);
    }
}

fn fill(path: &usvg::Path, ts: Transform, opacity: f32, canvas: &mut Pixmap) {
    let Some(fill) = path.fill() else { return };
    let alpha = opacity * fill.opacity().get();
    let Some(source) = Source::new(fill.paint(), alpha, ts, canvas) else {
        return;
    };
    let even_odd = fill.rule() == usvg::FillRule::EvenOdd;
    area(elements(path.data()), ts, even_odd, &source, canvas);
}

fn stroke(path: &usvg::Path, ts: Transform, opacity: f32, canvas: &mut Pixmap) {
    let Some(stroke) = path.stroke() else { return };
    let alpha = opacity * stroke.opacity().get();
    let Some(source) = Source::new(stroke.paint(), alpha, ts, canvas) else {
        return;
    };
    let (uniform, scale) = scale_of(ts);
    let width = stroke.width().get();
    let dashed = stroke.to_tiny_skia().dash;
    let dashed = dashed.and_then(|d| path.data().dash(&d, scale));
    let data = dashed.as_ref().unwrap_or(path.data());
    // `QRasterPaintEngine`'s `fast_pen`.
    if uniform && width * scale <= 1.0 {
        let opacity = ((256.0 * width * scale) as u32).min(256);
        let (width, height) = (canvas.width() as i64, canvas.height() as i64);
        let pixels = canvas.pixels_mut();
        let caps = stroke.linecap() != usvg::LineCap::Butt;
        cosmetic_stroker::stroke(&map(elements(data), ts), caps, &mut |x, y, coverage| {
            if (0..width).contains(&x) && (0..height).contains(&y) {
                let i = (y * width + x) as usize;
                // A solid pen takes the opacity into its colour, others into
                // the coverage.
                let src = match source {
                    Source::Solid(color) => byte_mul(
                        color.map(|c| ((u32::from(c) * opacity) >> 8) as u8),
                        coverage,
                    ),
                    Source::Pixels(_) => byte_mul(source.at(i), (coverage * opacity) >> 8),
                };
                blend(&mut pixels[i], src);
            }
        });
    } else {
        // Outlined in the path's coordinates, then transformed.
        let outline = qstroker::stroke(&elements(data), qt_pen(stroke));
        area(outline, ts, false, &source, canvas);
    }
}

/// The `QPen` qtsvg builds for `stroke`.
fn qt_pen(stroke: &usvg::Stroke) -> Pen {
    Pen {
        width: f64::from(stroke.width().get()),
        cap: match stroke.linecap() {
            usvg::LineCap::Butt => Cap::Flat,
            usvg::LineCap::Round => Cap::Round,
            usvg::LineCap::Square => Cap::Square,
        },
        join: match stroke.linejoin() {
            usvg::LineJoin::Miter => Join::Svg,
            usvg::LineJoin::MiterClip => Join::Miter,
            usvg::LineJoin::Round => Join::Round,
            usvg::LineJoin::Bevel => Join::Bevel,
        },
        miter_limit: f64::from(stroke.miterlimit().get()),
    }
}

/// Fill an outline in the path's coordinates, as `QOutlineMapper` hands it to
/// the rasteriser.
fn area(
    outline: Vec<Element>,
    ts: Transform,
    even_odd: bool,
    source: &Source,
    canvas: &mut Pixmap,
) {
    // Curves become lines before the transform, to a quarter device pixel.
    let threshold = 0.25 / f64::from(scale_of(ts).1);
    let p = gray_raster::to_26_6;
    let outline: Vec<Segment> = map(flatten(&outline, threshold), ts)
        .iter()
        .filter_map(|&e| match e {
            Element::Move(a) => Some(Segment::Move(p(a))),
            Element::Line(a) => Some(Segment::Line(p(a))),
            Element::Cubic(..) => None,
        })
        .collect();
    let (width, height) = (canvas.width() as usize, canvas.height() as usize);
    let coverage = gray_raster::coverage(&outline, width, height, even_odd);
    for (i, (pixel, cover)) in canvas.pixels_mut().iter_mut().zip(coverage).enumerate() {
        if cover != 0 {
            blend(pixel, byte_mul(source.at(i), u32::from(cover)));
        }
    }
}

/// `QBezier::addToPolygon` on every curve of `path`.
fn flatten(path: &[Element], threshold: f64) -> Vec<Element> {
    let mut out = Vec::with_capacity(path.len());
    let mut last = (0.0, 0.0);
    for &element in path {
        match element {
            Element::Move(p) | Element::Line(p) => {
                out.push(element);
                last = p;
            }
            Element::Cubic(c1, c2, to) => {
                let mut stack = vec![([last, c1, c2, to], 9)];
                while let Some((b, level)) = stack.pop() {
                    let [p1, p2, p3, p4] = b;
                    let (dx, dy) = (p4.0 - p1.0, p4.1 - p1.1);
                    let mut l = dx.abs() + dy.abs();
                    let d = if l > 1.0 {
                        (dx * (p1.1 - p2.1) - dy * (p1.0 - p2.0)).abs()
                            + (dx * (p1.1 - p3.1) - dy * (p1.0 - p3.0)).abs()
                    } else {
                        l = 1.0;
                        (p1.0 - p2.0).abs()
                            + (p1.1 - p2.1).abs()
                            + (p1.0 - p3.0).abs()
                            + (p1.1 - p3.1).abs()
                    };
                    if d < threshold * l || level == 0 {
                        out.push(Element::Line(p4));
                    } else {
                        let mid =
                            |a: (f64, f64), b: (f64, f64)| ((a.0 + b.0) * 0.5, (a.1 + b.1) * 0.5);
                        let (m12, m23, m34) = (mid(p1, p2), mid(p2, p3), mid(p3, p4));
                        let (a, z) = (mid(m12, m23), mid(m23, m34));
                        let m = mid(a, z);
                        stack.push(([m, z, m34, p4], level - 1));
                        stack.push(([p1, m12, a, m], level - 1));
                    }
                }
                last = to;
            }
        }
    }
    out
}

fn map(mut elements: Vec<Element>, ts: Transform) -> Vec<Element> {
    let map = |(x, y): (f64, f64)| {
        (
            f64::from(ts.sx) * x + f64::from(ts.kx) * y + f64::from(ts.tx),
            f64::from(ts.ky) * x + f64::from(ts.sy) * y + f64::from(ts.ty),
        )
    };
    for element in &mut elements {
        *element = match *element {
            Element::Move(a) => Element::Move(map(a)),
            Element::Line(a) => Element::Line(map(a)),
            Element::Cubic(a, b, c) => Element::Cubic(map(a), map(b), map(c)),
        };
    }
    elements
}

/// `data` as the elements a `QPainterPath` would hold.
fn elements(data: &tiny_skia::Path) -> Vec<Element> {
    use tiny_skia::PathSegment;

    let wide = |p: tiny_skia::Point| (f64::from(p.x), f64::from(p.y));
    let mut out = Vec::new();
    let (mut start, mut last) = ((0.0, 0.0), (0.0, 0.0));
    let mut closed = false;
    for segment in data.segments() {
        // A segment after `Close` starts a new subpath where the old one began.
        if closed && !matches!(segment, PathSegment::MoveTo(_)) {
            out.push(Element::Move(start));
        }
        closed = false;
        let element = match segment {
            PathSegment::MoveTo(p) => {
                start = wide(p);
                Element::Move(start)
            }
            PathSegment::LineTo(p) => Element::Line(wide(p)),
            // `QPainterPath::quadTo` stores the equivalent cubic.
            PathSegment::QuadTo(c, p) => {
                let (c, p) = (wide(c), wide(p));
                let toward =
                    |a: (f64, f64)| (a.0 + 2.0 / 3.0 * (c.0 - a.0), a.1 + 2.0 / 3.0 * (c.1 - a.1));
                Element::Cubic(toward(last), toward(p), p)
            }
            PathSegment::CubicTo(a, b, p) => Element::Cubic(wide(a), wide(b), wide(p)),
            PathSegment::Close => {
                closed = true;
                if last == start {
                    continue;
                }
                Element::Line(start)
            }
        };
        last = match element {
            Element::Move(p) | Element::Line(p) | Element::Cubic(_, _, p) => p,
        };
        out.push(element);
    }
    out
}

/// `qt_scaleForTransform`: whether `ts` scales every direction alike, and the
/// larger scale. The tolerance covers `usvg`'s `f32` transforms.
fn scale_of(ts: Transform) -> (bool, f32) {
    let (x, y) = (ts.sx.hypot(ts.ky), ts.kx.hypot(ts.sy));
    let scale = x.max(y);
    let orthogonal = (ts.sx * ts.kx + ts.ky * ts.sy).abs() <= 1e-5 * x * y;
    (orthogonal && (x - y).abs() <= 1e-5 * scale, scale)
}

/// Premultiplied RGBA of a paint, per device pixel.
enum Source {
    Solid([u8; 4]),
    Pixels(Pixmap),
}

impl Source {
    fn new(paint: &usvg::Paint, alpha: f32, ts: Transform, canvas: &Pixmap) -> Option<Self> {
        let stops = |g: &[usvg::Stop]| {
            g.iter()
                .map(|s| {
                    let c = s.color();
                    let a = (s.opacity().get() * alpha * 255.0).round() as u8;
                    let color = tiny_skia::Color::from_rgba8(c.red, c.green, c.blue, a);
                    tiny_skia::GradientStop::new(s.offset().get(), color)
                })
                .collect::<Vec<_>>()
        };
        let spread = |m: usvg::SpreadMethod| match m {
            usvg::SpreadMethod::Pad => tiny_skia::SpreadMode::Pad,
            usvg::SpreadMethod::Reflect => tiny_skia::SpreadMode::Reflect,
            usvg::SpreadMethod::Repeat => tiny_skia::SpreadMode::Repeat,
        };
        let mut shader = match paint {
            usvg::Paint::Color(c) => {
                let a = (alpha * 255.0).round() as u32;
                let [r, g, b, _] = byte_mul([c.red, c.green, c.blue, 255], a);
                return Some(Self::Solid([r, g, b, a as u8]));
            }
            usvg::Paint::LinearGradient(g) => tiny_skia::LinearGradient::new(
                (g.x1(), g.y1()).into(),
                (g.x2(), g.y2()).into(),
                stops(g.stops()),
                spread(g.spread_method()),
                g.transform(),
            )?,
            usvg::Paint::RadialGradient(g) => tiny_skia::RadialGradient::new(
                (g.fx(), g.fy()).into(),
                g.fr().get(),
                (g.cx(), g.cy()).into(),
                g.r().get(),
                stops(g.stops()),
                spread(g.spread_method()),
                g.transform(),
            )?,
            // No bundled icon paints with a pattern.
            usvg::Paint::Pattern(_) => return None,
        };
        shader.transform(ts);
        let mut pixels = Pixmap::new(canvas.width(), canvas.height())?;
        let all =
            tiny_skia::Rect::from_xywh(0.0, 0.0, canvas.width() as f32, canvas.height() as f32)?;
        let paint = tiny_skia::Paint {
            shader,
            ..Default::default()
        };
        pixels.fill_rect(all, &paint, Transform::identity(), None);
        Some(Self::Pixels(pixels))
    }

    fn at(&self, i: usize) -> [u8; 4] {
        match self {
            Self::Solid(color) => *color,
            Self::Pixels(p) => rgba(p.pixels()[i]),
        }
    }
}

pub(super) fn rgba(p: PremultipliedColorU8) -> [u8; 4] {
    [p.red(), p.green(), p.blue(), p.alpha()]
}

/// Qt's `BYTE_MUL`.
pub(super) fn byte_mul(color: [u8; 4], alpha: u32) -> [u8; 4] {
    color.map(|c| {
        let t = u32::from(c) * alpha;
        ((t + (t >> 8) + 0x80) >> 8) as u8
    })
}

/// Premultiplied source-over.
pub(super) fn blend(pixel: &mut PremultipliedColorU8, src: [u8; 4]) {
    let under = byte_mul(rgba(*pixel), 255 - u32::from(src[3]));
    let [r, g, b, a] = std::array::from_fn(|i| src[i].saturating_add(under[i]));
    if let Some(p) = PremultipliedColorU8::from_rgba(r.min(a), g.min(a), b.min(a), a) {
        *pixel = p;
    }
}
