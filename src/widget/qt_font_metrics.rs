//! Qt's `QFontMetrics` for the host's egui fonts. Qt sizes widgets (header
//! sections, label rows, colorbar ticks) from the font's ascent and descent,
//! which egui's row height does not reproduce, so they are read from the face.

/// `QFontMetrics::ascent` and `descent` of `font_id` in the host's fonts: the
/// line metrics of the face egui lays the text out with, each rounded up to a
/// whole point. egui keeps no descent, so they are read from the face.
pub(crate) fn font_metrics(ctx: &egui::Context, font_id: &egui::FontId) -> (f32, f32) {
    ctx.fonts(|fonts| {
        let definitions = fonts.definitions();
        definitions
            .families
            .get(&font_id.family)
            .and_then(|faces| definitions.font_data.get(faces.first()?))
            .and_then(|face| {
                let (ascent, descent) = line_metrics(&face.font, face.index)?;
                let size = font_id.size * face.tweak.scale;
                Some(((ascent * size).ceil(), (descent * size).ceil()))
            })
            .unwrap_or_default()
    })
}

/// `QFontMetrics::height`: the ascent plus the descent, each rounded up on
/// its own as `font_metrics` gives them.
pub(crate) fn height(ctx: &egui::Context, font_id: &egui::FontId) -> f32 {
    let (ascent, descent) = font_metrics(ctx, font_id);
    ascent + descent
}

/// `QFontMetrics::horizontalAdvance(text)`, which is also
/// `boundingRect(text).width()` for a single line: the shaped width with
/// kerning, `qRound`ed. Qt's FreeType engine uses design metrics under
/// every hint style, so the glyph advances are fractional and only their sum
/// is rounded (half up).
pub(crate) fn horizontal_advance(ctx: &egui::Context, font_id: &egui::FontId, text: &str) -> f32 {
    let galley =
        ctx.fonts_mut(|f| f.layout_no_wrap(text.to_owned(), font_id.clone(), egui::Color32::BLACK));
    q_round(galley.size().x)
}

/// `qRound`: halves go away from zero.
fn q_round(x: f32) -> f32 {
    x.round()
}

/// A face's ascent and descent per em, as skrifa (egui's font reader) picks
/// them: the `OS/2` typo metrics under `USE_TYPO_METRICS`, else `hhea`.
fn line_metrics(font: &[u8], index: u32) -> Option<(f32, f32)> {
    use skrifa::MetadataProvider;
    let face = skrifa::FontRef::from_index(font, index).ok()?;
    let metrics = face.metrics(
        skrifa::instance::Size::unscaled(),
        skrifa::instance::LocationRef::default(),
    );
    let em = f32::from(metrics.units_per_em);
    Some((metrics.ascent / em, -metrics.descent / em))
}

/// How far below the top of a Qt text box egui must start a galley so the
/// baselines agree: Qt's rounded-up ascent less where egui puts the baseline
/// in the galley (its glyph offset, rounded to a pixel).
pub(crate) fn galley_shift(ctx: &egui::Context, font_id: &egui::FontId) -> f32 {
    let galley =
        ctx.fonts_mut(|f| f.layout_no_wrap("X".into(), font_id.clone(), egui::Color32::BLACK));
    let (ascent, _) = font_metrics(ctx, font_id);
    ascent - galley.rows[0].glyphs[0].pos.y
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `QFontMetrics` ascent and descent of the face egui lays text out with,
    /// each rounded up: egui's Ubuntu-Light (`hhea` 932 and -189 per 1000
    /// units) and Hack (`hhea` 1901 and -483 per 2048 units), neither flagged
    /// `USE_TYPO_METRICS`. The height adds the two rounded values: Hack's
    /// 11.14 and 2.83 at 12 px make 15, not 14.
    #[test]
    fn font_metrics_round_up_the_faces_line_metrics() {
        use crate::test_util::HeadlessRun;
        let ctx = egui::Context::default();
        let _ = ctx.run_headless(egui::RawInput::default(), |ui| {
            for (font, ascent, descent, units_per_em) in [
                (
                    egui::TextStyle::Body.resolve(ui.style()),
                    932.0,
                    189.0,
                    1000.0,
                ),
                (egui::FontId::monospace(12.0), 1901.0, 483.0, 2048.0),
            ] {
                let em = font.size / units_per_em;
                let metrics = font_metrics(ui.ctx(), &font);
                let (ascent, descent) = ((ascent * em).ceil(), (descent * em).ceil());
                assert_eq!(metrics, (ascent, descent), "{font:?}");
                assert_eq!(height(ui.ctx(), &font), ascent + descent, "{font:?}");
                // The face egui puts the baseline with.
                let laid_out = ui.ctx().fonts_mut(|fonts| {
                    let face = fonts.fonts.font(&font.family);
                    face.styled_metrics(1.0, font.size, &Default::default())
                        .ascent
                });
                assert_eq!(metrics.0, laid_out.ceil(), "{font:?}");
            }
        });
    }

    /// A DejaVu Sans 12 px line is 12 + 3 high in Qt and egui starts its
    /// glyphs 1 px above where Qt's baseline is.
    #[test]
    fn dejavu_ascent_descent_and_galley_shift() {
        use crate::test_util::HeadlessRun;
        let ctx = egui::Context::default();
        for _ in 0..3 {
            let _ = ctx.run_headless(egui::RawInput::default(), |ui| {
                let font = crate::widget::plot_font::font_id(ui.ctx(), 12.0);
                if font.family == crate::widget::plot_font::family() {
                    assert_eq!(font_metrics(ui.ctx(), &font), (12.0, 3.0));
                    assert_eq!(galley_shift(ui.ctx(), &font), 1.0);
                }
            });
        }
    }

    #[test]
    fn q_round_takes_a_half_up() {
        assert_eq!(q_round(11.5), 12.0);
        assert_eq!(q_round(11.49), 11.0);
        assert_eq!(q_round(0.5), 1.0);
    }

    /// The advance is the rounded sum of the fractional glyph advances, not
    /// the sum of rounded ones, and egui's kerning of a pair is kept.
    #[test]
    fn horizontal_advance_rounds_the_kerned_sum() {
        use crate::test_util::HeadlessRun;
        let ctx = egui::Context::default();
        let _ = ctx.run_headless(egui::RawInput::default(), |ui| {
            let font = egui::FontId::proportional(13.0);
            let width = |text: &str| {
                ui.fonts_mut(|f| {
                    f.layout_no_wrap(text.to_owned(), font.clone(), egui::Color32::BLACK)
                        .size()
                        .x
                })
            };
            for text in ["AV", "To", "Columns", "11.5 mm", ""] {
                assert_eq!(
                    horizontal_advance(ui.ctx(), &font, text),
                    width(text).round()
                );
            }
            let pair = width("AV");
            let apart = width("A") + width("V");
            assert!(pair < apart, "no kerning in {pair} vs {apart}");
            // "il" at 13 px: each glyph rounds up alone, their sum does not.
            let alone = |text: &str| horizontal_advance(ui.ctx(), &font, text);
            let differs = ["il", "ilil", "Columns", "limits", "ijl"]
                .into_iter()
                .any(|text| {
                    let each: f32 = text.chars().map(|c| alone(&c.to_string())).sum();
                    each != alone(text)
                });
            assert!(differs);
        });
    }
}
