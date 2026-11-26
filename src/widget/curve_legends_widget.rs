//! Row of curve legends (silx `plot/tools/CurveLegendsWidget.py`).

use egui::{Color32, Pos2, Rect, Shape, Stroke, pos2, vec2};

use crate::core::items::{LineStyle, Symbol};

/// One curve as the legends row shows it (silx `_LegendWidget`).
#[derive(Clone, Debug)]
pub struct CurveLegendEntry {
    pub legend: String,
    pub color: Color32,
    pub line_style: LineStyle,
    pub symbol: Option<Symbol>,
    /// An invisible curve's legend is drawn disabled.
    pub visible: bool,
    /// A highlighted curve's label gets a black border.
    pub highlighted: bool,
}

/// Icon of one legend: a full-width line in the curve's style plus its marker
/// (silx `LegendIcon`).
pub fn legend_icon_shapes(entry: &CurveLegendEntry, rect: Rect) -> Vec<Shape> {
    let mut shapes = Vec::new();
    let color = entry.color;
    let c = rect.center();
    if entry.line_style.draws_line() {
        let stroke = Stroke::new(2.0, color);
        let (a, b) = (pos2(rect.left() + 2.0, c.y), pos2(rect.right() - 2.0, c.y));
        match entry.line_style.painter_dashes(stroke.width) {
            None => shapes.push(Shape::line_segment([a, b], stroke)),
            Some((dashes, gaps, offset)) => {
                shapes.extend(Shape::dashed_line_with_offset(
                    &[a, b],
                    stroke,
                    &dashes,
                    &gaps,
                    offset,
                ));
            }
        }
    }
    if let Some(symbol) = entry.symbol {
        shapes.extend(symbol_shapes(symbol, c, 4.0, color));
    }
    shapes
}

fn symbol_shapes(symbol: Symbol, c: Pos2, half: f32, color: Color32) -> Vec<Shape> {
    let stroke = Stroke::new(1.5, color);
    let seg = |a: Pos2, b: Pos2| Shape::line_segment([a, b], stroke);
    let poly = |pts: Vec<Pos2>| Shape::convex_polygon(pts, color, Stroke::NONE);
    match symbol {
        Symbol::Square | Symbol::Pixel => vec![Shape::rect_filled(
            Rect::from_center_size(c, vec2(half * 2.0, half * 2.0)),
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
        // Circle, Point and the tick/caret glyphs: a dot.
        _ => vec![Shape::circle_filled(c, half, color)],
    }
}

/// Legends laid out in a wrapping row; remembers where each was drawn so
/// [`Self::curve_at`] can answer silx `curveAt`.
#[derive(Default)]
pub struct CurveLegendsWidget {
    rects: Vec<(String, Rect)>,
}

impl CurveLegendsWidget {
    pub fn new() -> Self {
        Self::default()
    }

    /// Legend of the curve drawn under `pos` in the last frame (silx `curveAt`).
    pub fn curve_at(&self, pos: Pos2) -> Option<&str> {
        self.rects
            .iter()
            .find(|(_, r)| r.contains(pos))
            .map(|(name, _)| name.as_str())
    }

    /// Draw the legends; returns the legend of a curve that was clicked
    /// (silx `sigCurveClicked`).
    pub fn show(&mut self, ui: &mut egui::Ui, entries: &[CurveLegendEntry]) -> Option<String> {
        self.rects.clear();
        let mut clicked = None;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            for e in entries {
                let resp = ui
                    .scope(|ui| {
                        ui.add_enabled_ui(e.visible, |ui| {
                            ui.add_space(10.0);
                            let (rect, _) =
                                ui.allocate_exact_size(vec2(30.0, 16.0), egui::Sense::hover());
                            ui.painter().extend(legend_icon_shapes(e, rect));
                            // Not selectable: a selectable label would take the click that
                            // makes the curve active.
                            let label = ui.add(egui::Label::new(&e.legend).selectable(false));
                            if e.highlighted {
                                ui.painter().rect_stroke(
                                    label.rect.expand(1.0),
                                    0.0,
                                    Stroke::new(1.0, Color32::BLACK),
                                    egui::StrokeKind::Outside,
                                );
                            }
                            ui.add_space(10.0);
                        });
                    })
                    .response
                    .interact(egui::Sense::click());
                self.rects.push((e.legend.clone(), resp.rect));
                if resp.clicked() {
                    clicked = Some(e.legend.clone());
                }
            }
        });
        clicked
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::HeadlessRun;

    fn entry(name: &str) -> CurveLegendEntry {
        CurveLegendEntry {
            legend: name.into(),
            color: Color32::RED,
            line_style: LineStyle::Solid,
            symbol: None,
            visible: true,
            highlighted: false,
        }
    }

    #[test]
    fn icon_is_line_plus_symbol_and_omits_what_the_curve_omits() {
        let r = Rect::from_min_size(pos2(0.0, 0.0), vec2(30.0, 16.0));
        assert_eq!(legend_icon_shapes(&entry("a"), r).len(), 1);
        let both = CurveLegendEntry {
            symbol: Some(Symbol::Square),
            ..entry("a")
        };
        assert_eq!(legend_icon_shapes(&both, r).len(), 2);
        let sym_only = CurveLegendEntry {
            line_style: LineStyle::None,
            symbol: Some(Symbol::Cross),
            ..entry("a")
        };
        assert_eq!(
            legend_icon_shapes(&sym_only, r).len(),
            2,
            "cross is two strokes"
        );
        let none = CurveLegendEntry {
            line_style: LineStyle::None,
            ..entry("a")
        };
        assert!(legend_icon_shapes(&none, r).is_empty());
    }

    #[test]
    fn curve_at_finds_the_legend_drawn_under_a_point() {
        let ctx = egui::Context::default();
        let mut w = CurveLegendsWidget::new();
        let entries = [entry("first"), entry("second")];
        let _ = ctx.run_headless(egui::RawInput::default(), |ui| {
            assert!(w.show(ui, &entries).is_none());
        });
        assert_eq!(w.rects.len(), 2);
        let (n0, r0) = w.rects[0].clone();
        let (n1, r1) = w.rects[1].clone();
        assert_eq!((n0.as_str(), n1.as_str()), ("first", "second"));
        assert_eq!(w.curve_at(r0.center()), Some("first"));
        assert_eq!(w.curve_at(r1.center()), Some("second"));
        assert_eq!(w.curve_at(pos2(-5.0, -5.0)), None);
    }
}
