//! Marker glyphs of the legend icons, shared by the legend list
//! (`high_level`) and the curve legends row (`curve_legends_widget`).

use egui::{Color32, Pos2, Rect, Shape, Stroke, Vec2, pos2};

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
    match symbol {
        Symbol::Circle => vec![Shape::circle_filled(c, half, color)],
        Symbol::Point => vec![Shape::circle_filled(c, half * 0.6, color)],
        Symbol::Pixel => vec![Shape::rect_filled(
            Rect::from_center_size(c, Vec2::splat(half * 0.9)),
            0.0,
            color,
        )],
        Symbol::Square => vec![Shape::rect_filled(
            Rect::from_center_size(c, Vec2::splat(half * 2.0)),
            0.0,
            color,
        )],
        Symbol::Diamond => vec![poly(vec![
            pos2(c.x, c.y - half),
            pos2(c.x + half, c.y),
            pos2(c.x, c.y + half),
            pos2(c.x - half, c.y),
        ])],
        Symbol::Triangle => vec![poly(vec![
            pos2(c.x, c.y - half),
            pos2(c.x + half, c.y + half),
            pos2(c.x - half, c.y + half),
        ])],
        Symbol::Cross => vec![
            seg(pos2(c.x - half, c.y - half), pos2(c.x + half, c.y + half)),
            seg(pos2(c.x - half, c.y + half), pos2(c.x + half, c.y - half)),
        ],
        Symbol::Plus => vec![
            seg(pos2(c.x, c.y - half), pos2(c.x, c.y + half)),
            seg(pos2(c.x - half, c.y), pos2(c.x + half, c.y)),
        ],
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
