//! Qt-style form-layout helpers, used by the dialog widgets and exported for
//! applications building silx-style forms on top of rsplot. silx's dialogs
//! are `QFormLayout`s — labels in one aligned column, fields stretching to
//! the dialog edge, action buttons hugging the right — which plain
//! left-to-right rows don't reproduce: every row's field starts where its
//! own label ends, and a field can't know how much width trailing buttons
//! will need.
//!
//! Layout model (one pass, no retained state): inside a `ui.horizontal` row,
//! [`label`] occupies a fixed-width cell so stacked rows align; [`fill`]
//! lays its trailing widgets from the row's right edge inward, then hands
//! the space left in the middle to the field closure as a left-to-right
//! `Ui` — size a widget to `ui.available_width()` there to stretch it up to
//! the trailing widgets (Qt's field stretch).

use egui::{Align, Layout, Rect, Ui};

/// A form row: a caption column `width` px wide (wider if the caption is),
/// then the field laid out by `add_field`, which receives the caption's id
/// (for `labelled_by`). As in a `QFormLayout` the row is as tall as its tallest
/// field and the caption is stretched to that height, its text centred
/// vertically (`QLabel`'s `AlignVCenter`): the caption's cell is reserved, the
/// field is laid out, and the caption is painted last, once the height is known.
pub fn row<R>(
    ui: &mut Ui,
    width: f32,
    caption: &str,
    add_field: impl FnOnce(&mut Ui, egui::Id) -> R,
) -> R {
    caption_row(ui, width, caption, Align::Center, add_field)
}

/// [`row`] with the caption at the top of the row (`QLabel.setAlignment(Qt.AlignTop)`):
/// its baseline is the font's ascent below the row's top.
pub fn row_top<R>(
    ui: &mut Ui,
    width: f32,
    caption: &str,
    add_field: impl FnOnce(&mut Ui, egui::Id) -> R,
) -> R {
    caption_row(ui, width, caption, Align::Min, add_field)
}

fn caption_row<R>(
    ui: &mut Ui,
    width: f32,
    caption: &str,
    valign: Align,
    add_field: impl FnOnce(&mut Ui, egui::Id) -> R,
) -> R {
    let id = ui.id().with(("form_caption", caption));
    ui.horizontal(|ui| {
        let galley = ui.painter().layout_no_wrap(
            caption.to_owned(),
            egui::TextStyle::Body.resolve(ui.style()),
            ui.visuals().text_color(),
        );
        let cell_width = width.max(galley.size().x);
        let origin = ui.cursor().min;
        ui.add_space(cell_width + ui.spacing().item_spacing.x);
        let inner = add_field(ui, id);
        let height = ui.min_rect().bottom() - origin.y;
        let cell = Rect::from_min_size(origin, egui::vec2(cell_width, height));
        let response = ui.interact(cell, id, egui::Sense::hover());
        let enabled = ui.is_enabled();
        response
            .widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, enabled, caption));
        let top = match valign {
            Align::Min => {
                let font = egui::TextStyle::Body.resolve(ui.style());
                cell.top() + crate::widget::qt_font_metrics::galley_shift(ui, &font)
            }
            _ => cell.center().y - galley.size().y / 2.0,
        };
        let at = egui::pos2(cell.left(), top);
        ui.painter().galley(at, galley, ui.visuals().text_color());
        inner
    })
    .inner
}

/// `QLineEdit::sizeHint` height for a font of `font_height` (`QFontMetrics::height`):
/// the text line, at least 14 px, plus the 2 px frame and 2 px margin a side.
pub fn line_edit_height(font_height: f32) -> f32 {
    font_height.max(14.0) + 8.0
}

/// Where `QLineEdit::paintEvent` puts the text line in a line edit `height`
/// px high: `(height - fm.height() + 1) / 2` below its top.
pub fn line_edit_text_top(height: f32, font_height: f32) -> f32 {
    ((height - font_height + 1.0) / 2.0).floor()
}

/// `QSpinBox::sizeHint` width: the wider advance of the range's minimum and
/// maximum text, each followed by a space, plus 24 px (2 cursor, 16 buttons,
/// 2 x 3 `PM_SpinBoxFrameWidth`). Qt sizes the face at a whole ppem, so the
/// advance is taken at the rounded size (11 pt, 14.67 px, is 15 ppem).
pub fn spin_box_width(ctx: &egui::Context, font: &egui::FontId, min: &str, max: &str) -> f32 {
    let font = &egui::FontId::new(font.size.round(), font.family.clone());
    let advance = |text: &str| {
        crate::widget::qt_font_metrics::horizontal_advance(ctx, font, &format!("{text} "))
    };
    advance(min).max(advance(max)) + 24.0
}

/// `QSpinBox::sizeHint` height: one px more than a line edit's.
pub fn spin_box_height(font_height: f32) -> f32 {
    line_edit_height(font_height) + 1.0
}

/// silx's `QSpacerItem(1, 1, Fixed, Fixed)` between form rows
/// (`ColormapDialog.py:1082`): a 1 px row on top of the grid spacing, so the
/// gap around it is the spacing plus 1.
pub fn spacer_row(ui: &mut Ui) {
    ui.add_space(1.0);
}

/// A fixed-width, left-aligned, vertically centered cell: the generic column
/// building block ([`label`] is `cell` holding a `ui.label`). Content wider
/// than `width` widens the cell rather than truncating.
pub fn cell<R>(ui: &mut Ui, width: f32, add_contents: impl FnOnce(&mut Ui) -> R) -> R {
    let h = ui.spacing().interact_size.y;
    ui.allocate_ui_with_layout(
        egui::vec2(width, h),
        Layout::left_to_right(Align::Center),
        |ui| {
            ui.set_min_size(egui::vec2(width, h));
            add_contents(ui)
        },
    )
    .inner
}

/// The fixed label column of a form row: a `width`-wide [`cell`] holding a
/// label, so stacked rows align their fields like a `QFormLayout` label
/// column. Returns the label's response (for hover text).
pub fn label(ui: &mut Ui, width: f32, text: impl Into<egui::WidgetText>) -> egui::Response {
    cell(ui, width, |ui| ui.label(text))
}

/// Fill the rest of a form row: `trailing` is laid out from the row's right
/// edge inward (right-aligned buttons, delete boxes), then `field` receives
/// what is left in the middle as a left-to-right `Ui`. A field sized to
/// `ui.available_width()` stretches exactly up to the trailing widgets; a
/// fixed-size field simply sits left in the gap. Pass an empty `trailing`
/// closure when the row has no trailing widgets.
pub fn fill<R>(ui: &mut Ui, trailing: impl FnOnce(&mut Ui), field: impl FnOnce(&mut Ui) -> R) -> R {
    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
        trailing(ui);
        ui.with_layout(Layout::left_to_right(Align::Center), field)
            .inner
    })
    .inner
}

/// A `ui.group` spanning the available width, like a `QGroupBox` stacked in
/// a dialog (egui groups shrink-wrap to their content, which leaves ragged
/// right edges when boxes stack).
pub fn group<R>(ui: &mut Ui, add_contents: impl FnOnce(&mut Ui) -> R) -> egui::InnerResponse<R> {
    ui.group(|ui| {
        ui.set_width(ui.available_width());
        add_contents(ui)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::HeadlessRun;

    /// `QSpinBox::sizeHint` for the percentile range 0..100 in Noto Sans under
    /// Fusion, measured offscreen: 7, 9, 11 and 14 pt are 42, 48, 54 and 62 px
    /// wide and one px higher than a line edit.
    #[test]
    fn spin_box_size_follows_qspinbox_size_hint() {
        let Ok(bytes) = std::fs::read("/usr/share/fonts/truetype/noto/NotoSans-Regular.ttf") else {
            eprintln!("Noto Sans is not installed; skipped");
            return;
        };
        let ctx = egui::Context::default();
        let mut defs = egui::FontDefinitions::default();
        defs.font_data
            .insert("noto".into(), egui::FontData::from_owned(bytes).into());
        defs.families
            .insert(egui::FontFamily::Name("noto".into()), vec!["noto".into()]);
        ctx.set_fonts(defs);
        let _ = ctx.run_headless(egui::RawInput::default(), |ui| {
            // Qt's `fm.height()` is 14, 17, 20 and 26 at these sizes.
            for (pt, width, font_height, height) in [
                (7.0, 42.0, 14.0, 23.0),
                (9.0, 48.0, 17.0, 26.0),
                (11.0, 54.0, 20.0, 29.0),
                (14.0, 62.0, 26.0, 35.0),
            ] {
                let font =
                    egui::FontId::new(pt * 96.0 / 72.0, egui::FontFamily::Name("noto".into()));
                assert_eq!(
                    spin_box_width(ui.ctx(), &font, "0", "100"),
                    width,
                    "{pt} pt"
                );
                assert_eq!(spin_box_height(font_height), height, "{pt} pt");
            }
        });
    }

    /// The caption is centred on its row's field whatever the field's height.
    #[test]
    fn the_caption_is_centred_on_the_height_of_its_field() {
        let ctx = egui::Context::default();
        let mut fields = Vec::new();
        let out = ctx.run_headless(egui::RawInput::default(), |ui| {
            for (caption, h) in [("Short:", 25.0), ("Tall:", 40.0)] {
                row(ui, 84.0, caption, |ui, _| {
                    fields.push(
                        ui.allocate_exact_size(egui::vec2(50.0, h), egui::Sense::hover())
                            .0,
                    );
                });
            }
        });
        let mut centres = Vec::new();
        for clipped in &out.shapes {
            if let egui::Shape::Text(t) = &clipped.shape {
                centres.push(Rect::from_min_size(t.pos, t.galley.size()).center().y);
            }
        }
        assert_eq!(centres.len(), 2);
        for (c, f) in centres.iter().zip(&fields) {
            assert!((c - f.center().y).abs() <= 0.5, "caption {c} field {f:?}");
        }
    }
}
