//! Marker glyphs of the legend icons, shared by the legend list
//! (`high_level`) and the curve legends row (`curve_legends_widget`).

use egui::{Color32, Pos2, Shape, Stroke, pos2};

use crate::core::items::Symbol;

/// The shapes of a curve's marker [`Symbol`] centered at `c` with half-extent
/// `half` (silx `LegendIcon` symbol path). Filled glyphs (circle / square /
/// diamond / triangle / point / pixel / heart) are solid; stroke glyphs
/// (cross / plus / lines / ticks / carets) use a `color` stroke.
pub(crate) fn legend_symbol_shapes(
    symbol: Symbol,
    c: Pos2,
    half: f32,
    color: Color32,
) -> Vec<Shape> {
    let stroke = Stroke::new(1.5_f32, color);
    let seg = |a: Pos2, b: Pos2| Shape::line_segment([a, b], stroke);
    let caret = |apex: Pos2, arm_a: Pos2, arm_b: Pos2| vec![seg(apex, arm_a), seg(apex, arm_b)];
    let poly = |pts: Vec<Pos2>| Shape::convex_polygon(pts, color, Stroke::NONE);
    // silx `LegendIconWidget` draws its symbols in a unit box (the icon height)
    // centered at `c`, with a 1 px white outline on the filled ones.
    let unit = |x: f32, y: f32| pos2(c.x + (x - 0.5) * 2.0 * half, c.y + (y - 0.5) * 2.0 * half);
    let outline = Stroke::new(1.0_f32, Color32::WHITE);
    let filled = |pts: Vec<Pos2>| Shape::convex_polygon(pts, color, outline);
    // `+` is two bars 0.2 wide spanning the box; `x` is the same turned 45°.
    // egui cannot outline a union, so the white outline is the same bars
    // widened by the 1 px pen's half width, drawn underneath.
    let bars = |turn: f32| {
        let (sin, cos) = turn.sin_cos();
        let pad = 0.5 / (2.0 * half);
        let bar = |half_long: f32, half_short: f32, pad: f32, fill: Color32| {
            let corner = |a: f32, b: f32| {
                pos2(
                    c.x + (a * cos - b * sin) * 2.0 * half,
                    c.y + (a * sin + b * cos) * 2.0 * half,
                )
            };
            let (l, w) = (half_long + pad, half_short + pad);
            Shape::convex_polygon(
                vec![corner(-l, -w), corner(l, -w), corner(l, w), corner(-l, w)],
                fill,
                Stroke::NONE,
            )
        };
        vec![
            bar(0.5, 0.1, pad, Color32::WHITE),
            bar(0.1, 0.5, pad, Color32::WHITE),
            bar(0.5, 0.1, 0.0, color),
            bar(0.1, 0.5, 0.0, color),
        ]
    };
    match symbol {
        Symbol::Circle => vec![Shape::circle_filled(c, 0.4 * 2.0 * half, color)],
        Symbol::Point => vec![Shape::circle_filled(c, 0.2 * 2.0 * half, color)],
        Symbol::Pixel => vec![Shape::circle_filled(c, 0.1 * 2.0 * half, color)],
        Symbol::Square => vec![filled(vec![
            unit(0.1, 0.1),
            unit(0.9, 0.1),
            unit(0.9, 0.9),
            unit(0.1, 0.9),
        ])],
        Symbol::Diamond => vec![filled(vec![
            unit(0.5, 0.0),
            unit(0.9, 0.5),
            unit(0.5, 1.0),
            unit(0.1, 0.5),
        ])],
        Symbol::Triangle => vec![filled(vec![unit(0.5, 0.0), unit(0.9, 0.8), unit(0.1, 0.8)])],
        Symbol::Cross => bars(std::f32::consts::FRAC_PI_4),
        Symbol::Plus => bars(0.0),
        Symbol::VerticalLine => vec![seg(pos2(c.x, c.y - half), pos2(c.x, c.y + half))],
        Symbol::HorizontalLine => vec![seg(pos2(c.x - half, c.y), pos2(c.x + half, c.y))],
        Symbol::TickLeft => vec![seg(pos2(c.x - half, c.y), c)],
        Symbol::TickRight => vec![seg(c, pos2(c.x + half, c.y))],
        Symbol::TickUp => vec![seg(pos2(c.x, c.y - half), c)],
        Symbol::TickDown => vec![seg(c, pos2(c.x, c.y + half))],
        Symbol::CaretLeft => caret(
            pos2(c.x - half, c.y),
            pos2(c.x + half, c.y - half),
            pos2(c.x + half, c.y + half),
        ),
        Symbol::CaretRight => caret(
            pos2(c.x + half, c.y),
            pos2(c.x - half, c.y - half),
            pos2(c.x - half, c.y + half),
        ),
        Symbol::CaretUp => caret(
            pos2(c.x, c.y - half),
            pos2(c.x - half, c.y + half),
            pos2(c.x + half, c.y + half),
        ),
        Symbol::CaretDown => caret(
            pos2(c.x, c.y + half),
            pos2(c.x - half, c.y - half),
            pos2(c.x + half, c.y - half),
        ),
        Symbol::Heart => {
            // Two upper humps + a lower point: a simplified filled heart for the
            // legend, standing in for the GPU cardioid marker (silx '♥').
            let hump = half * 0.5;
            let hy = c.y - half * 0.35;
            vec![
                Shape::circle_filled(pos2(c.x - half * 0.45, hy), hump, color),
                Shape::circle_filled(pos2(c.x + half * 0.45, hy), hump, color),
                poly(vec![
                    pos2(c.x - half * 0.95, hy),
                    pos2(c.x + half * 0.95, hy),
                    pos2(c.x, c.y + half * 0.95),
                ]),
            ]
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn silx_symbols_are_drawn_in_the_unit_box() {
        // silx LegendIconWidget: square is 0.1..0.9 of the icon height, the
        // circle has diameter 0.8, the diamond spans the full height.
        let c = pos2(10.0, 10.0);
        let bounds = |symbol| {
            let shapes = legend_symbol_shapes(symbol, c, 4.0, Color32::RED);
            shapes
                .iter()
                .map(Shape::visual_bounding_rect)
                .reduce(|a, b| a.union(b))
                .unwrap()
        };
        let sq = bounds(Symbol::Square);
        assert!((sq.width() - 6.4 - 1.0).abs() < 0.01, "{sq:?}");
        let circle = bounds(Symbol::Circle);
        assert!((circle.width() - 6.4).abs() < 0.01, "{circle:?}");
        let plus = bounds(Symbol::Plus);
        assert!((plus.width() - 8.0 - 1.0).abs() < 0.01, "{plus:?}");
        let diamond = bounds(Symbol::Diamond);
        assert!((diamond.height() - 8.0 - 1.0).abs() < 0.01, "{diamond:?}");
    }

    #[test]
    fn ticks_and_carets_are_strokes_not_dots() {
        let c = pos2(10.0, 10.0);
        for s in [Symbol::TickLeft, Symbol::TickUp] {
            let shapes = legend_symbol_shapes(s, c, 4.0, Color32::RED);
            assert!(matches!(shapes[..], [Shape::LineSegment { .. }]), "{s:?}");
        }
        let caret = legend_symbol_shapes(Symbol::CaretDown, c, 4.0, Color32::RED);
        assert_eq!(caret.len(), 2);
        assert!(caret.iter().all(|s| matches!(s, Shape::LineSegment { .. })));
    }
}
