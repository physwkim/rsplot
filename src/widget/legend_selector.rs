//! Curve legend list with its context menu (silx `plot/LegendSelector.py`:
//! `LegendListView`, `LegendListContextMenu`, `LegendsDockWidget`).

use egui::{Color32, Rect, Sense, pos2, vec2};

use crate::core::items::{LineStyle, Symbol};
use crate::core::transform::YAxis;
use crate::widget::curve_legends_widget::{CurveLegendEntry, legend_icon_shapes};

/// One curve as the list shows it (silx `LegendModel` row).
#[derive(Clone, Debug)]
pub struct LegendRow {
    pub legend: String,
    pub color: Color32,
    pub line_style: LineStyle,
    /// The curve's current line width (silx `LegendIcon` pen width).
    pub line_width: f32,
    pub symbol: Option<Symbol>,
    /// The row's check box: whether the curve is shown.
    pub visible: bool,
    /// The plot's active curve; its row is highlighted.
    pub active: bool,
}

/// What the user asked for; the host applies it to the plot (silx
/// `LegendsDockWidget._legendSignalHandler`).
#[derive(Clone, Debug, PartialEq)]
pub enum LegendSelectorAction {
    /// Left click on a legend, or "Set Active".
    SetActive(String),
    /// The row's check box (silx `checkBoxClicked` → `setVisible`).
    SetVisible(String, bool),
    /// "Map to left" / "Map to right" (silx `setYAxis`).
    SetYAxis(String, YAxis),
    /// "Lines" toggle: the line style to set (`LineStyle::None` hides the line).
    SetLineStyle(String, LineStyle),
    /// "Points" toggle: the symbol to set (`None` hides the markers).
    SetSymbol(String, Option<Symbol>),
    Remove(String),
    /// A rename accepted by [`validate_rename`].
    Rename {
        old: String,
        new: String,
    },
}

/// silx `RenameCurveDialog.preAccept`: the error shown for a rejected name.
pub fn validate_rename(text: &str, existing: &[String]) -> Result<(), String> {
    if text.is_empty() {
        return Err("Invalid Curve Name".into());
    }
    if existing.iter().any(|e| e == text) {
        return Err("Invalid Curve Name\nCurve already exists.".into());
    }
    Ok(())
}

const ROW_HEIGHT: f32 = 22.0;
/// `LegendIconWidget.sizeHint()`: 50x15.
const ICON_SIZE: egui::Vec2 = vec2(50.0, 15.0);

/// `LegendListItemWidget.paint`: the icon sits 2 px from the left, centred
/// vertically; the label starts 10 px after the icon width.
fn row_icon_rect_and_label_x(rect: Rect) -> (Rect, f32) {
    let y = rect.top() + ((rect.height() - ICON_SIZE.y) * 0.5).floor();
    let icon = Rect::from_min_size(pos2(rect.left() + 2.0, y), ICON_SIZE);
    (icon, rect.left() + ICON_SIZE.x + 10.0)
}

struct RenameState {
    old: String,
    text: String,
    error: Option<String>,
}

/// The legend list: a row per curve with icon, name and a visibility check box;
/// a left click activates the curve, a right click opens the context menu (Set
/// Active, Map to left/right, Points, Lines, Remove curve, Rename curve).
#[derive(Default)]
pub struct LegendSelector {
    rename: Option<RenameState>,
    /// Last drawn line style and symbol of each legend, which the "Lines" and
    /// "Points" toggles restore (silx `LegendModel` keeps the icon's style).
    remembered: std::collections::HashMap<String, (LineStyle, Symbol)>,
    /// Row rectangles of the last frame, in row order.
    rects: Vec<Rect>,
}

impl LegendSelector {
    pub fn new() -> Self {
        Self::default()
    }

    /// Remember the style of every row that draws a line or a symbol.
    fn remember(&mut self, rows: &[LegendRow]) {
        for row in rows {
            let entry = self
                .remembered
                .entry(row.legend.clone())
                .or_insert((LineStyle::Solid, Symbol::Circle));
            if row.line_style.draws_line() {
                entry.0 = row.line_style.clone();
            }
            if let Some(symbol) = row.symbol {
                entry.1 = symbol;
            }
        }
    }

    /// silx `toggleLinesAction`: a drawn line is hidden; a hidden one comes
    /// back in its previous style, solid when none was seen (silx gives a
    /// line-less curve `"-"`).
    pub fn toggled_line_style(&self, row: &LegendRow) -> LineStyle {
        if row.line_style.draws_line() {
            LineStyle::None
        } else {
            self.remembered
                .get(&row.legend)
                .map_or(LineStyle::Solid, |m| m.0.clone())
        }
    }

    /// silx `togglePointsAction`: markers are hidden, or restored to their
    /// previous symbol, a circle (`"o"`) when none was seen.
    pub fn toggled_symbol(&self, row: &LegendRow) -> Option<Symbol> {
        match row.symbol {
            Some(_) => None,
            None => Some(
                self.remembered
                    .get(&row.legend)
                    .map_or(Symbol::Circle, |m| m.1),
            ),
        }
    }

    /// Draw `rows` and return what the user asked for this frame.
    pub fn show(&mut self, ui: &mut egui::Ui, rows: &[LegendRow]) -> Vec<LegendSelectorAction> {
        let mut actions = Vec::new();
        self.rects.clear();
        self.remember(rows);
        let names: Vec<String> = rows.iter().map(|r| r.legend.clone()).collect();
        for (i, row) in rows.iter().enumerate() {
            let line_toggle = self.toggled_line_style(row);
            let symbol_toggle = self.toggled_symbol(row);
            let (rect, response) =
                ui.allocate_exact_size(vec2(ui.available_width(), ROW_HEIGHT), Sense::click());
            self.rects.push(rect);
            response.widget_info(|| {
                egui::WidgetInfo::labeled(egui::WidgetType::Label, true, &row.legend)
            });
            // silx `paint`: State_MouseOver fills the palette highlight.
            let bg = if response.hovered() || row.active {
                ui.visuals().selection.bg_fill
            } else if i % 2 == 1 {
                Color32::from_gray(240)
            } else {
                Color32::WHITE
            };
            let fg = if row.active {
                ui.visuals().selection.stroke.color
            } else {
                Color32::BLACK
            };
            let painter = ui.painter();
            painter.rect_filled(rect, 0.0, bg);
            let (icon_rect, label_x) = row_icon_rect_and_label_x(rect);
            let entry = CurveLegendEntry {
                legend: row.legend.clone(),
                color: row.color,
                line_style: row.line_style.clone(),
                line_width: row.line_width,
                symbol: row.symbol,
                visible: row.visible,
                highlighted: row.active,
            };
            for shape in legend_icon_shapes(&entry, icon_rect) {
                painter.add(shape);
            }
            painter.text(
                pos2(label_x, rect.center().y),
                egui::Align2::LEFT_CENTER,
                &row.legend,
                egui::FontId::proportional(13.0),
                fg,
            );
            let check_rect = Rect::from_center_size(
                pos2(rect.right() - 14.0, rect.center().y),
                vec2(18.0, 18.0),
            );
            let mut visible = row.visible;
            if ui
                .put(check_rect, egui::Checkbox::without_text(&mut visible))
                .changed()
            {
                actions.push(LegendSelectorAction::SetVisible(
                    row.legend.clone(),
                    visible,
                ));
            }
            if response.clicked() {
                actions.push(LegendSelectorAction::SetActive(row.legend.clone()));
            }
            response.context_menu(|ui| {
                let name = row.legend.clone();
                if ui.button("Set Active").clicked() {
                    actions.push(LegendSelectorAction::SetActive(name.clone()));
                    ui.close();
                }
                if ui.button("Map to left").clicked() {
                    actions.push(LegendSelectorAction::SetYAxis(name.clone(), YAxis::Left));
                    ui.close();
                }
                if ui.button("Map to right").clicked() {
                    actions.push(LegendSelectorAction::SetYAxis(name.clone(), YAxis::Right));
                    ui.close();
                }
                ui.separator();
                if ui.checkbox(&mut row.symbol.is_some(), "Points").clicked() {
                    actions.push(LegendSelectorAction::SetSymbol(name.clone(), symbol_toggle));
                    ui.close();
                }
                if ui
                    .checkbox(&mut row.line_style.draws_line(), "Lines")
                    .clicked()
                {
                    actions.push(LegendSelectorAction::SetLineStyle(
                        name.clone(),
                        line_toggle.clone(),
                    ));
                    ui.close();
                }
                ui.separator();
                if ui.button("Remove curve").clicked() {
                    actions.push(LegendSelectorAction::Remove(name.clone()));
                    ui.close();
                }
                if ui.button("Rename curve").clicked() {
                    self.rename = Some(RenameState {
                        old: name.clone(),
                        text: name,
                        error: None,
                    });
                    ui.close();
                }
            });
        }
        self.show_rename(ui.ctx(), &names, &mut actions);
        actions
    }

    fn show_rename(
        &mut self,
        ctx: &egui::Context,
        existing: &[String],
        actions: &mut Vec<LegendSelectorAction>,
    ) {
        let Some(state) = self.rename.as_mut() else {
            return;
        };
        let mut accepted = false;
        let mut cancelled = false;
        egui::Window::new(format!("Rename Curve {}", state.old))
            .collapsible(false)
            .resizable(false)
            .show(ctx, |ui| {
                ui.text_edit_singleline(&mut state.text);
                if let Some(e) = &state.error {
                    ui.colored_label(Color32::RED, e);
                }
                ui.horizontal(|ui| {
                    if ui.button("OK").clicked() {
                        match validate_rename(&state.text, existing) {
                            Ok(()) => accepted = true,
                            Err(e) => state.error = Some(e),
                        }
                    }
                    if ui.button("Cancel").clicked() {
                        cancelled = true;
                    }
                });
            });
        if accepted {
            actions.push(LegendSelectorAction::Rename {
                old: state.old.clone(),
                new: state.text.clone(),
            });
        }
        if accepted || cancelled {
            self.rename = None;
        }
    }

    /// Index of the row drawn under `pos` on the last frame.
    pub fn row_at(&self, pos: egui::Pos2) -> Option<usize> {
        self.rects.iter().position(|r| r.contains(pos))
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn row_icon_is_the_silx_50x15_hint_centred_with_the_label_after_it() {
        let row = Rect::from_min_size(pos2(10.0, 100.0), vec2(200.0, ROW_HEIGHT));
        let (icon, label_x) = row_icon_rect_and_label_x(row);
        assert_eq!(icon.size(), vec2(50.0, 15.0));
        assert_eq!(icon.min, pos2(12.0, 103.0));
        assert_eq!(label_x, 70.0);
        assert!(icon.bottom() <= row.bottom() && label_x > icon.right());
    }

    use super::*;

    fn row(name: &str) -> LegendRow {
        LegendRow {
            legend: name.into(),
            color: Color32::BLUE,
            line_style: LineStyle::Solid,
            line_width: 2.0,
            symbol: None,
            visible: true,
            active: false,
        }
    }

    fn frame(
        ctx: &egui::Context,
        w: &mut LegendSelector,
        rows: &[LegendRow],
        events: Vec<egui::Event>,
    ) -> Vec<LegendSelectorAction> {
        use crate::test_util::HeadlessRun;
        let mut out = Vec::new();
        let raw = egui::RawInput {
            events,
            ..Default::default()
        };
        let _ = ctx.run_headless(raw, |ui| out = w.show(ui, rows));
        out
    }

    #[test]
    fn left_click_on_a_row_sets_it_active_and_the_check_box_toggles_visibility() {
        let ctx = egui::Context::default();
        let mut w = LegendSelector::new();
        let rows = [row("first"), row("second")];
        assert!(frame(&ctx, &mut w, &rows, vec![]).is_empty());
        let r1 = w.rects[1];
        let click = |p: egui::Pos2| {
            let b = egui::PointerButton::Primary;
            let m = egui::Modifiers::NONE;
            vec![
                egui::Event::PointerMoved(p),
                egui::Event::PointerButton {
                    pos: p,
                    button: b,
                    pressed: true,
                    modifiers: m,
                },
                egui::Event::PointerButton {
                    pos: p,
                    button: b,
                    pressed: false,
                    modifiers: m,
                },
            ]
        };
        let name_pos = pos2(r1.left() + 50.0, r1.center().y);
        let mut got = Vec::new();
        for ev in click(name_pos) {
            got.extend(frame(&ctx, &mut w, &rows, vec![ev]));
        }
        assert_eq!(got, vec![LegendSelectorAction::SetActive("second".into())]);

        let check_pos = pos2(r1.right() - 14.0, r1.center().y);
        let mut got = Vec::new();
        for ev in click(check_pos) {
            got.extend(frame(&ctx, &mut w, &rows, vec![ev]));
        }
        assert_eq!(
            got,
            vec![LegendSelectorAction::SetVisible("second".into(), false)]
        );
    }

    /// Fill colour of the background rectangle drawn for `rect` this frame.
    fn fill_of(out: &egui::FullOutput, rect: Rect) -> Option<Color32> {
        out.shapes.iter().find_map(|s| match &s.shape {
            egui::Shape::Rect(r) if r.rect == rect => Some(r.fill),
            _ => None,
        })
    }

    #[test]
    fn hovered_row_is_filled_with_the_palette_highlight() {
        use crate::test_util::HeadlessRun;
        let ctx = egui::Context::default();
        let mut w = LegendSelector::new();
        let rows = [row("first"), row("second")];
        let run = |w: &mut LegendSelector, events: Vec<egui::Event>| {
            let raw = egui::RawInput {
                events,
                ..Default::default()
            };
            ctx.run_headless(raw, |ui| {
                w.show(ui, &rows);
            })
        };
        let out = run(&mut w, vec![]);
        let (r0, r1) = (w.rects[0], w.rects[1]);
        assert_eq!(fill_of(&out, r0), Some(Color32::WHITE));
        let highlight = ctx.global_style().visuals.selection.bg_fill;
        let p = pos2(r1.left() + 50.0, r1.center().y);
        run(&mut w, vec![egui::Event::PointerMoved(p)]);
        let out = run(&mut w, vec![]);
        assert_eq!(fill_of(&out, r1), Some(highlight));
        assert_eq!(fill_of(&out, r0), Some(Color32::WHITE));
    }

    #[test]
    fn line_toggle_hides_a_line_and_restores_the_previous_style() {
        let mut w = LegendSelector::new();
        let mut r = row("a");
        r.line_style = LineStyle::Dashed;
        w.remember(&[r.clone()]);
        assert_eq!(w.toggled_line_style(&r), LineStyle::None);
        r.line_style = LineStyle::None;
        w.remember(&[r.clone()]);
        assert_eq!(w.toggled_line_style(&r), LineStyle::Dashed);
        // A curve never seen with a line comes back solid.
        let mut fresh = row("b");
        fresh.line_style = LineStyle::None;
        assert_eq!(w.toggled_line_style(&fresh), LineStyle::Solid);
    }

    #[test]
    fn points_toggle_hides_markers_and_restores_the_previous_symbol() {
        let mut w = LegendSelector::new();
        let mut r = row("a");
        r.symbol = Some(Symbol::Square);
        w.remember(&[r.clone()]);
        assert_eq!(w.toggled_symbol(&r), None);
        r.symbol = None;
        w.remember(&[r.clone()]);
        assert_eq!(w.toggled_symbol(&r), Some(Symbol::Square));
        assert_eq!(w.toggled_symbol(&row("b")), Some(Symbol::Circle));
    }

    #[test]
    fn rename_rejects_empty_and_existing_names() {
        let existing = vec!["a".to_string(), "b".to_string()];
        assert_eq!(validate_rename("c", &existing), Ok(()));
        assert_eq!(
            validate_rename("", &existing),
            Err("Invalid Curve Name".into())
        );
        assert_eq!(
            validate_rename("a", &existing),
            Err("Invalid Curve Name\nCurve already exists.".into())
        );
    }
}
