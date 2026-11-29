//! Qt's `QFontMetrics` for the host's egui fonts. Qt sizes widgets (header
//! sections, label rows, colorbar ticks) from the font's ascent and descent,
//! which egui's row height does not reproduce, so they are read from the face.

/// `QFontMetrics::ascent` and `descent` of `font_id` in the host's fonts: the
/// line metrics of the face egui lays the text out with, each rounded up to a
/// whole point. egui keeps no descent, so they are read from the face.
pub(crate) fn font_metrics(ctx: &egui::Context, font_id: &egui::FontId) -> (f32, f32) {
    with_face(ctx, font_id, |face, size| {
        ((face.ascent * size).ceil(), (face.descent * size).ceil())
    })
    .unwrap_or_default()
}

/// `QFontMetrics::maxWidth` (`QFontEngineFT::maxCharWidth`): the face's `hhea`
/// `advanceWidthMax` at the pixel size, as FreeType's `max_advance` is. A
/// hinted TrueType face is sized at a whole `ppem` (Noto Sans 7, 9, 11 and
/// 14 pt at 96 dpi are 9, 12, 15 and 19 ppem, not 9.33 and so on), and the
/// scaled advance is rounded to a pixel.
pub(crate) fn max_width(ctx: &egui::Context, font_id: &egui::FontId) -> f32 {
    with_face(ctx, font_id, |face, size| {
        (face.max_width * size.round()).round()
    })
    .unwrap_or_default()
}

/// The line metrics of the face egui lays `font_id` out with, and its size in
/// pixels (egui's font size times the face's scale tweak).
fn with_face<R>(
    ctx: &egui::Context,
    font_id: &egui::FontId,
    read: impl FnOnce(FaceMetrics, f32) -> R,
) -> Option<R> {
    ctx.fonts(|fonts| {
        let definitions = fonts.definitions();
        let face = definitions
            .families
            .get(&font_id.family)
            .and_then(|faces| definitions.font_data.get(faces.first()?))?;
        let metrics = face_metrics(&face.font, face.index)?;
        Some(read(metrics, font_id.size * face.tweak.scale))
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

/// `QFontMetrics::boundingRect(rect, flags, text).width()`, which is what
/// `QLabel::sizeHint` measures: the shaped width of the line rounded up, not
/// to nearest as `horizontal_advance` is (silx's Background and Status: labels
/// are 69 and 39 px where `horizontalAdvance` gives 68 and 38).
pub(crate) fn bounding_width(ctx: &egui::Context, font_id: &egui::FontId, text: &str) -> f32 {
    let galley =
        ctx.fonts_mut(|f| f.layout_no_wrap(text.to_owned(), font_id.clone(), egui::Color32::BLACK));
    // Not `ceil` of the bare width: a sum of exact pixels may land 1e-4 above.
    (galley.size().x - 1e-3).ceil()
}

/// `qRound`: halves go away from zero.
fn q_round(x: f32) -> f32 {
    x.round()
}

/// A face's line metrics per em.
#[derive(Clone, Copy)]
struct FaceMetrics {
    ascent: f32,
    descent: f32,
    max_width: f32,
}

/// The [`FaceMetrics`] as skrifa (egui's font reader) picks them: the `OS/2`
/// typo metrics under `USE_TYPO_METRICS`, else `hhea`; `max_width` is `hhea`'s
/// `advanceWidthMax`.
fn face_metrics(font: &[u8], index: u32) -> Option<FaceMetrics> {
    use skrifa::MetadataProvider;
    let face = skrifa::FontRef::from_index(font, index).ok()?;
    let metrics = face.metrics(
        skrifa::instance::Size::unscaled(),
        skrifa::instance::LocationRef::default(),
    );
    let em = f32::from(metrics.units_per_em);
    Some(FaceMetrics {
        ascent: metrics.ascent / em,
        descent: -metrics.descent / em,
        max_width: metrics.max_width? / em,
    })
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

    /// Noto Sans under Fusion at 96 dpi, measured offscreen: 7, 9, 11 and
    /// 14 pt are 26, 34, 43 and 54 px (`advanceWidthMax` 2840 of 1000 units).
    #[test]
    fn max_width_of_noto_sans_matches_qt() {
        use crate::test_util::HeadlessRun;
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
            for (pt, px) in [(7.0, 26.0), (9.0, 34.0), (11.0, 43.0), (14.0, 54.0)] {
                let font =
                    egui::FontId::new(pt * 96.0 / 72.0, egui::FontFamily::Name("noto".into()));
                assert_eq!(max_width(ui.ctx(), &font), px, "{pt} pt");
            }
        });
    }

    /// DejaVu Sans `advanceWidthMax` is 3838 of 2048 units: 12 px is 22.49,
    /// and 13.33 px is sized at 13 ppem, 24.36.
    #[test]
    fn max_width_sizes_the_face_at_a_whole_ppem() {
        use crate::test_util::HeadlessRun;
        let ctx = egui::Context::default();
        for _ in 0..3 {
            let _ = ctx.run_headless(egui::RawInput::default(), |ui| {
                let at = |size| crate::widget::plot_font::font_id(ui.ctx(), size);
                if at(12.0).family == crate::widget::plot_font::family() {
                    assert_eq!(max_width(ui.ctx(), &at(12.0)), 22.0);
                    assert_eq!(max_width(ui.ctx(), &at(40.0 / 3.0)), 24.0);
                }
            });
        }
    }
}
