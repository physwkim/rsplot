//! Row of curve legends (silx `plot/tools/CurveLegendsWidget.py`).

use crate::widget::palette::FusionEnabled;
use egui::{Color32, Pos2, Rect, Shape, Stroke, pos2, vec2};

use crate::core::items::{LineStyle, Symbol};
use crate::widget::legend_symbol::legend_symbol_shapes;

/// Icon size (silx `LegendIconWidget.sizeHint`: 50 x 15).
/// Qt palette `Disabled`/`WindowText` of the Fusion style.
const DISABLED_GREY: Color32 = Color32::from_gray(190);

const ICON_SIZE: (f32, f32) = (50.0, 15.0);

/// One curve as the legends row shows it (silx `_LegendWidget`).
#[derive(Clone, Debug)]
pub struct CurveLegendEntry {
    pub legend: String,
    pub color: Color32,
    pub line_style: LineStyle,
    /// The curve's current line width; the icon line is drawn this thick.
    pub line_width: f32,
    pub symbol: Option<Symbol>,
    /// An invisible curve's legend is drawn disabled.
    pub visible: bool,
    /// A highlighted curve's label gets a black border.
    pub highlighted: bool,
    /// LUT drawn as an 8 px strip behind the icon (silx `setColormap`).
    pub colormap: Option<Vec<Color32>>,
    /// LUT the marker is repeated along, one colour per position (silx
    /// `setSymbolColormap`).
    pub symbol_colormap: Option<Vec<Color32>>,
}

/// Icon of one legend: a full-width line in the curve's style plus its marker
/// (silx `LegendIcon`).
pub fn legend_icon_shapes(entry: &CurveLegendEntry, rect: Rect) -> Vec<Shape> {
    let mut shapes = Vec::new();
    let color = if entry.visible {
        entry.color
    } else {
        DISABLED_GREY
    };
    let c = rect.center();
    if let Some(lut) = &entry.colormap {
        let lut = colormap_samples(lut, entry.visible);
        // `centre.y - 4 + 1`, 8 px high, with the integer centre of a Qt rect.
        let top = rect.top() + (rect.height() / 2.0).floor() - 3.0;
        let n = lut.len() as f32;
        for (i, &fill) in lut.iter().enumerate() {
            let (x0, x1) = (
                rect.left() + rect.width() * i as f32 / n,
                rect.left() + rect.width() * (i + 1) as f32 / n,
            );
            shapes.push(Shape::rect_filled(
                Rect::from_min_max(pos2(x0, top), pos2(x1, top + 8.0)),
                0.0,
                fill,
            ));
        }
    }
    if entry.line_style.draws_line() {
        let stroke = Stroke::new(entry.line_width, color);
        let (a, b) = (pos2(rect.left(), c.y), pos2(rect.right(), c.y));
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
        let half = rect.height() / 2.0;
        match &entry.symbol_colormap {
            None => shapes.extend(legend_symbol_shapes(symbol, c, half, color)),
            Some(lut) => {
                let lut = colormap_samples(lut, entry.visible);
                let ratio = rect.width() / rect.height();
                let count = (ratio + 2.0) as usize;
                for i in 0..count {
                    let pos =
                        ((lut.len() as f32 / count as f32 * i as f32) as usize).min(lut.len() - 1);
                    let delta = ratio * ((i as f32 - (count as f32 - 1.0) / 2.0) / count as f32);
                    let at = pos2(c.x + delta * rect.height(), c.y);
                    shapes.extend(legend_symbol_shapes(symbol, at, half, lut[pos]));
                }
            }
        }
    }
    shapes
}

/// The 32-colour preview of a LUT (silx `createColormapImage`: a longer LUT is
/// stepped through by `len / 32`, a shorter one repeated), grayed with Qt's
/// `Format_Grayscale8` weights when the icon is disabled.
fn colormap_samples(lut: &[Color32], enabled: bool) -> Vec<Color32> {
    const SIZE: usize = 32;
    if lut.is_empty() {
        return vec![Color32::TRANSPARENT; SIZE];
    }
    let mut out: Vec<Color32> = if lut.len() > SIZE {
        lut.iter()
            .step_by(lut.len() / SIZE)
            .take(SIZE)
            .copied()
            .collect()
    } else {
        (0..SIZE).map(|i| lut[i * (lut.len() - 1) / SIZE]).collect()
    };
    if !enabled {
        for c in &mut out {
            let g = ((11 * c.r() as u32 + 16 * c.g() as u32 + 5 * c.b() as u32) / 32) as u8;
            *c = Color32::from_rgb(g, g, g);
        }
    }
    out
}

/// Legends laid out in a wrapping row; remembers where each was drawn so
/// [`Self::curve_at`] can answer silx `curveAt`.
#[derive(Default)]
pub struct CurveLegendsWidget {
    rects: Vec<Rect>,
}

impl CurveLegendsWidget {
    pub fn new() -> Self {
        Self::default()
    }

    /// Index into the last frame's entries of the curve drawn under `pos`
    /// (silx `curveAt`). An index, not a legend: two curves may share one.
    pub fn curve_at(&self, pos: Pos2) -> Option<usize> {
        self.rects.iter().position(|r| r.contains(pos))
    }

    /// Draw the legends; returns the index of the entry that was clicked
    /// (silx `sigCurveClicked`).
    pub fn show(&mut self, ui: &mut egui::Ui, entries: &[CurveLegendEntry]) -> Option<usize> {
        self.rects.clear();
        let mut clicked = None;
        ui.horizontal_wrapped(|ui| {
            crate::widget::palette::qwidget_defaults(ui);
            ui.spacing_mut().item_spacing.x = 0.0;
            // The enabled text colour, a hidden curve's highlight included.
            let highlight = ui.visuals().text_color();
            for (index, e) in entries.iter().enumerate() {
                let resp = ui
                    .scope(|ui| {
                        ui.fusion_enabled_ui(e.visible, |ui| {
                            ui.add_space(10.0);
                            let (rect, _) = ui.allocate_exact_size(
                                vec2(ICON_SIZE.0, ICON_SIZE.1),
                                egui::Sense::hover(),
                            );
                            // Disabled colours are already in the shapes; the disabled
                            // ui's fade would apply on top of them.
                            let mut painter = ui.painter().clone();
                            painter.set_opacity(1.0);
                            painter.extend(legend_icon_shapes(e, rect));
                            let label = ui.label(&e.legend);
                            if e.highlighted {
                                ui.painter().rect_stroke(
                                    label.rect.expand(1.0),
                                    0.0,
                                    Stroke::new(1.0, highlight),
                                    egui::StrokeKind::Outside,
                                );
                            }
                            ui.add_space(10.0);
                        });
                    })
                    .response
                    .interact(egui::Sense::click());
                self.rects.push(resp.rect);
                if resp.clicked() {
                    clicked = Some(index);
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
            line_width: 2.0,
            symbol: None,
            visible: true,
            highlighted: false,
            colormap: None,
            symbol_colormap: None,
        }
    }

    #[test]
    fn icon_line_spans_the_icon_and_has_the_curve_width() {
        let r = Rect::from_min_size(pos2(0.0, 0.0), vec2(30.0, 16.0));
        let thick = CurveLegendEntry {
            line_width: 5.0,
            ..entry("a")
        };
        let shapes = legend_icon_shapes(&thick, r);
        let Shape::LineSegment { points, stroke } = &shapes[0] else {
            panic!("expected one line segment, got {shapes:?}");
        };
        assert_eq!(stroke.width, 5.0);
        assert_eq!((points[0].x, points[1].x), (r.left(), r.right()));
    }

    #[test]
    fn symbol_is_drawn_in_a_box_as_high_as_the_icon() {
        // silx scales its unit symbol box by the icon height (15): a square
        // spans 0.1..0.9 of it.
        let r = Rect::from_min_size(pos2(0.0, 0.0), vec2(50.0, 15.0));
        let square = CurveLegendEntry {
            line_style: LineStyle::None,
            symbol: Some(Symbol::Square),
            ..entry("a")
        };
        let shapes = legend_icon_shapes(&square, r);
        let Shape::Path(path) = &shapes[0] else {
            panic!("expected a polygon, got {shapes:?}");
        };
        let xs = path.points.iter().map(|p| p.x);
        let width = xs.clone().fold(f32::MIN, f32::max) - xs.fold(f32::MAX, f32::min);
        assert!((width - 12.0).abs() < 1e-3, "square is {width} px wide");
    }

    fn lut() -> Vec<Color32> {
        (0..64)
            .map(|i| Color32::from_rgb(i as u8 * 4, 0, 255 - i as u8 * 4))
            .collect()
    }

    #[test]
    fn disabled_icon_is_drawn_in_the_disabled_grey_not_the_curve_colour() {
        let r = Rect::from_min_size(pos2(0.0, 0.0), vec2(50.0, 15.0));
        let off = CurveLegendEntry {
            visible: false,
            symbol: Some(Symbol::Circle),
            ..entry("a")
        };
        let shapes = legend_icon_shapes(&off, r);
        let Shape::LineSegment { stroke, .. } = &shapes[0] else {
            panic!("expected the line first, got {shapes:?}");
        };
        assert_eq!(stroke.color, DISABLED_GREY);
        assert!(
            shapes
                .iter()
                .all(|s| !format!("{s:?}").contains("Color32(255, 0, 0")),
            "no shape keeps the curve colour: {shapes:?}"
        );
    }

    #[test]
    fn colormap_is_an_8_px_strip_of_32_lut_samples_behind_the_line() {
        let r = Rect::from_min_size(pos2(0.0, 0.0), vec2(50.0, 15.0));
        let e = CurveLegendEntry {
            colormap: Some(lut()),
            ..entry("a")
        };
        let shapes = legend_icon_shapes(&e, r);
        let cells: Vec<_> = shapes
            .iter()
            .filter_map(|s| match s {
                Shape::Rect(rect) => Some(rect),
                _ => None,
            })
            .collect();
        assert_eq!(cells.len(), 32);
        assert_eq!(cells[0].rect.top(), 4.0, "centre.y - 4 + 1");
        assert_eq!(cells[0].rect.height(), 8.0);
        assert_eq!(cells[0].rect.left(), 0.0);
        assert_eq!(cells[31].rect.right(), 50.0);
        assert_eq!(cells[0].fill, lut()[0]);
        assert_eq!(
            cells[16].fill,
            lut()[32],
            "a 64-colour LUT is down-sampled by 2"
        );
        assert!(matches!(shapes.last(), Some(Shape::LineSegment { .. })));
    }

    #[test]
    fn symbol_colormap_repeats_the_marker_int_ratio_plus_2_times() {
        let r = Rect::from_min_size(pos2(0.0, 0.0), vec2(50.0, 15.0));
        let e = CurveLegendEntry {
            line_style: LineStyle::None,
            symbol: Some(Symbol::Square),
            symbol_colormap: Some(lut()),
            ..entry("a")
        };
        let squares: Vec<_> = legend_icon_shapes(&e, r)
            .into_iter()
            .filter_map(|s| match s {
                Shape::Path(p) => Some(p),
                _ => None,
            })
            .collect();
        // ratio = 50/15 -> int(ratio + 2) = 5 markers, one colour each.
        assert_eq!(squares.len(), 5);
        let cx = |p: &egui::epaint::PathShape| {
            p.points.iter().map(|q| q.x).sum::<f32>() / p.points.len() as f32
        };
        let ratio = 50.0 / 15.0;
        for (i, sq) in squares.iter().enumerate() {
            let want = 25.0 + 15.0 * ratio * ((i as f32 - 2.0) / 5.0);
            assert!((cx(sq) - want).abs() < 1e-3, "marker {i} at {}", cx(sq));
            assert_eq!(
                sq.fill,
                lut()[(((32.0 / 5.0) * i as f32) as usize).min(31) * 2],
                "marker {i}"
            );
        }
    }

    #[test]
    fn a_tick_symbol_is_drawn_as_a_stroke_in_the_icon() {
        let r = Rect::from_min_size(pos2(0.0, 0.0), vec2(30.0, 16.0));
        let tick = CurveLegendEntry {
            line_style: LineStyle::None,
            symbol: Some(Symbol::TickLeft),
            ..entry("a")
        };
        assert!(matches!(
            legend_icon_shapes(&tick, r)[..],
            [Shape::LineSegment { .. }]
        ));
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
            4,
            "cross is two white outline bars under two coloured bars"
        );
        let none = CurveLegendEntry {
            line_style: LineStyle::None,
            ..entry("a")
        };
        assert!(legend_icon_shapes(&none, r).is_empty());
    }

    #[test]
    fn legend_icon_is_50_by_15() {
        let ctx = egui::Context::default();
        let mut w = CurveLegendsWidget::new();
        let _ = ctx.run_headless(egui::RawInput::default(), |ui| {
            w.show(ui, &[entry("")]);
        });
        // 10 px leading padding plus the icon; an empty label adds no width.
        assert_eq!(w.rects[0].width(), 10.0 + 50.0);
    }

    fn highlight_strokes(visuals: egui::Visuals) -> Vec<Color32> {
        let ctx = egui::Context::default();
        ctx.set_visuals(visuals);
        let mut w = CurveLegendsWidget::new();
        let on = CurveLegendEntry {
            highlighted: true,
            ..entry("on")
        };
        let hidden = CurveLegendEntry {
            visible: false,
            ..on.clone()
        };
        let out = ctx.run_headless(egui::RawInput::default(), |ui| {
            w.show(ui, &[on.clone(), hidden.clone()]);
        });
        out.shapes
            .iter()
            .filter_map(|c| match &c.shape {
                Shape::Rect(r) if r.stroke.width > 0.0 => Some(r.stroke.color),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn the_highlight_is_framed_in_the_enabled_text_colour() {
        let fusion = crate::widget::palette::fusion_visuals();
        assert_eq!(highlight_strokes(fusion), [Color32::BLACK; 2]);
        let dark = egui::Visuals::dark();
        let text = dark.text_color();
        assert_eq!(highlight_strokes(dark), [text; 2]);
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
        let (r0, r1) = (w.rects[0], w.rects[1]);
        assert_eq!(w.curve_at(r0.center()), Some(0));
        assert_eq!(w.curve_at(r1.center()), Some(1));
        assert_eq!(w.curve_at(pos2(-5.0, -5.0)), None);
    }
}
