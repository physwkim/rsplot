//! Qt's `QFontMetrics` for the host's egui fonts. Qt sizes widgets (header
//! sections, label rows, colorbar ticks) from the font's ascent and descent,
//! which egui's row height does not reproduce, so they are read from the face.

/// `QFontMetrics::ascent` and `descent` of `font_id` in the host's fonts: the
/// face's line metrics at the whole-pixel size ([`whole_ppem`]), each rounded
/// to a pixel on its own (Noto Sans: `round(1069 * ppem / 1000)` and
/// `round(293 * ppem / 1000)` fit every size from 6 to 20 pt). egui keeps no
/// descent, so they are read from the face.
pub fn font_metrics(ctx: &egui::Context, font_id: &egui::FontId) -> (f32, f32) {
    with_face(ctx, font_id, |face| {
        (
            (face.metrics.ascent * face.ppem).round(),
            (face.metrics.descent * face.ppem).round(),
        )
    })
    .unwrap_or_default()
}

/// `QFontMetrics::maxWidth` (`QFontEngineFT::maxCharWidth`): the face's `hhea`
/// `advanceWidthMax` at the whole-pixel size, rounded to a pixel.
pub fn max_width(ctx: &egui::Context, font_id: &egui::FontId) -> f32 {
    with_face(ctx, font_id, |face| {
        (face.metrics.max_width * face.ppem).round()
    })
    .unwrap_or_default()
}

/// A face's line metrics with the size Qt lays it out at: Qt sizes the face at
/// a whole pixel (`round(pt * dpi / 72)`), so two point sizes with the same
/// ppem have identical metrics. Every function here reads its size from this
/// and never from the fractional `font_id.size`.
struct SizedFace<'a> {
    data: &'a egui::FontData,
    metrics: FaceMetrics,
    ppem: f32,
    /// The egui font size that lays the face out at `ppem` pixels (egui's
    /// per-face scale tweak included).
    egui_size: f32,
}

/// The [`SizedFace`] egui lays `font_id` out with.
fn with_face<R>(
    ctx: &egui::Context,
    font_id: &egui::FontId,
    read: impl FnOnce(SizedFace<'_>) -> R,
) -> Option<R> {
    ctx.fonts(|fonts| {
        let definitions = fonts.definitions();
        let face = definitions
            .families
            .get(&font_id.family)
            .and_then(|faces| definitions.font_data.get(faces.first()?))?;
        let ppem = (font_id.size * face.tweak.scale).round();
        Some(read(SizedFace {
            data: face,
            metrics: face_metrics(face.bytes(), face.index)?,
            ppem,
            egui_size: ppem / face.tweak.scale,
        }))
    })
}

/// `QFontMetrics::height`: the ascent plus the descent as `font_metrics`
/// gives them.
pub fn height(ctx: &egui::Context, font_id: &egui::FontId) -> f32 {
    let (ascent, descent) = font_metrics(ctx, font_id);
    ascent + descent
}

/// `QFontMetrics::horizontalAdvance(text)`, which is also
/// `boundingRect(text).width()` for a single line, at the whole-pixel size.
/// Qt's FreeType engine uses design metrics under every hint style: each
/// glyph's advance is truncated to FreeType's 26.6 fixed point, each kerning
/// adjustment rounded to it, and only the sum is `qRound`ed. That fits all
/// five strings of the 6 to 20 pt sweep. egui snaps its glyph positions to
/// whole pixels, so the shaping is redone here.
pub fn horizontal_advance(ctx: &egui::Context, font_id: &egui::FontId, text: &str) -> f32 {
    q_round(natural_width(ctx, font_id, text).0)
}

/// `QFontMetricsF::horizontalAdvance(text)`.
pub(crate) fn horizontal_advance_f(ctx: &egui::Context, font_id: &egui::FontId, text: &str) -> f32 {
    natural_width(ctx, font_id, text).0
}

/// `QTextLine::naturalTextWidth`, the width a `QTextDocument` lays a line out
/// by: the float advance plus the overhang of the last glyph's ink past it
/// (qtextlayout.cpp:2131, the negative right bearing), not `ceil`ed.
pub(crate) fn natural_text_width(ctx: &egui::Context, font_id: &egui::FontId, text: &str) -> f32 {
    let (width, overhang) = natural_width(ctx, font_id, text);
    width + overhang
}

/// `QFontMetrics::boundingRect(rect, flags, text).width()`, the width `QLabel`,
/// `QPushButton` and `QCheckBox` size their text with: the float advance, plus
/// how far the last glyph's pixel bitmap reaches past its rounded advance,
/// `ceil`ed. Fits all 70 rows of the 7 to 14 pt label probe.
pub fn text_width(ctx: &egui::Context, font_id: &egui::FontId, text: &str) -> f32 {
    let (width, overhang) = natural_width(ctx, font_id, text);
    (width + overhang).ceil()
}

/// The shaped width of `text` in pixels, and the overhang of its last glyph:
/// `ceil(xMax)` of its outline minus its advance rounded, never negative.
fn natural_width(ctx: &egui::Context, font_id: &egui::FontId, text: &str) -> (f32, f32) {
    let shaped = with_face(ctx, font_id, |face| shaped(&face, text)).flatten();
    match shaped {
        Some(shaped) => (shaped.sixty_fourths as f32 / 64.0, shaped.overhang as f32),
        None => {
            let font_id = text_font(ctx, font_id);
            let galley =
                ctx.fonts_mut(|f| f.layout_no_wrap(text.to_owned(), font_id, egui::Color32::BLACK));
            (galley.size().x, 0.0)
        }
    }
}

#[derive(Clone, Copy)]
struct Shaped {
    /// The width in 26.6 pixels.
    sixty_fourths: f64,
    /// See [`natural_width`].
    overhang: f64,
}

/// `text` shaped at the face's ppem: the glyph advances shaped without kerning
/// (truncated) plus the kerning shaping adds (rounded). Widgets measure the
/// same texts every frame, so results are kept per face, size and text; the
/// face is told apart by its table directory, which holds every table's
/// checksum.
fn shaped(face: &SizedFace<'_>, text: &str) -> Option<Shaped> {
    use crate::widget::memo::{Memo, memo};
    use std::hash::{Hash, Hasher};
    static CACHE: Memo<(u64, u32, u32, String), Option<Shaped>> = Memo::new();
    let bytes = face.data.bytes();
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    (bytes.len(), &bytes[..bytes.len().min(1024)]).hash(&mut hasher);
    let key = (
        hasher.finish(),
        face.data.index,
        face.ppem.to_bits(),
        text.to_owned(),
    );
    memo(&CACHE, key, || shape_uncached(face, text))
}

fn shape_uncached(face: &SizedFace<'_>, text: &str) -> Option<Shaped> {
    use skrifa::MetadataProvider;
    use skrifa::raw::TableProvider;
    let font = skrifa::FontRef::from_index(face.data.bytes(), face.data.index).ok()?;
    let units_per_em = f64::from(font.head().ok()?.units_per_em());
    let shaper_font = harfrust::Font::new(face.data.font.clone(), face.data.index)?;
    let shaper = harfrust::ShaperFont::new(&shaper_font);
    let shape = |features: &[harfrust::Feature]| {
        let mut buffer = harfrust::Buffer::new();
        buffer.push_str(text);
        buffer.guess_segment_properties();
        harfrust::shape(
            &shaper,
            &mut buffer,
            harfrust::ShapeOptions::new().features(features),
        )
        .ok()?;
        Some(buffer)
    };
    let no_kern = [harfrust::Feature::new(harfrust::Tag::new(b"kern"), 0, ..)];
    let plain = shape(&no_kern)?;
    let kerned = shape(&[])?;
    let scale = f64::from(face.ppem) * 64.0 / units_per_em;
    let advances: Vec<f64> = plain
        .glyph_positions()
        .iter()
        .map(|p| (f64::from(p.x_advance) * scale + 1e-4).floor())
        .collect();
    let sixty_fourths = advances.iter().sum::<f64>()
        + plain
            .glyph_positions()
            .iter()
            .zip(kerned.glyph_positions())
            .map(|(plain, kerned)| {
                (f64::from(kerned.x_advance - plain.x_advance) * scale + 0.5).floor()
            })
            .sum::<f64>();
    let overhang = plain
        .glyph_infos()
        .last()
        .zip(advances.last())
        .and_then(|(info, advance)| {
            let bounds = font
                .glyph_metrics(
                    skrifa::instance::Size::unscaled(),
                    skrifa::instance::LocationRef::default(),
                )
                .bounds(skrifa::GlyphId::new(info.glyph_id))?;
            let ink_right = (f64::from(bounds.x_max) * scale / 64.0 - 1e-6).ceil();
            Some((ink_right - (advance / 64.0 + 0.5).floor()).max(0.0))
        })
        .unwrap_or(0.0);
    Some(Shaped {
        sixty_fourths,
        overhang,
    })
}

/// `font_id` at its whole ppem: the size Qt draws a text style at, and so
/// the one every widget must draw with when it lays out by [`font_metrics`],
/// [`height`] and [`text_width`], which are measured at that size.
pub fn text_font(ctx: &egui::Context, font_id: &egui::FontId) -> egui::FontId {
    with_face(ctx, font_id, |face| {
        egui::FontId::new(face.egui_size, font_id.family.clone())
    })
    .unwrap_or_else(|| font_id.clone())
}

/// The text style [`whole_ppem`] keeps the caller's Body under.
const POINT_SIZE_BODY: &str = "rsplot::point_size_body";

/// Runs `add` in `ui` with every text style and the override font at its
/// whole ppem ([`text_font`]), as Qt draws all widget text, then gives the
/// caller back its own. The caller's Body stays at [`point_size_body`].
pub fn whole_ppem<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let ctx = ui.ctx().clone();
    let style = ui.style_mut();
    let caller = (style.text_styles.clone(), style.override_font_id.clone());
    let body = point_size_body(style);
    for font in style
        .text_styles
        .values_mut()
        .chain(style.override_font_id.as_mut())
    {
        *font = text_font(&ctx, font);
    }
    style
        .text_styles
        .insert(egui::TextStyle::Name(POINT_SIZE_BODY.into()), body);
    let inner = add(ui);
    let style = ui.style_mut();
    (style.text_styles, style.override_font_id) = caller;
    inner
}

/// The Body font at the size the host set, before [`whole_ppem`] rounds it:
/// the point size Qt scales relative sizes from (`<small>` is 0.8 of it,
/// qtextformat.cpp:304).
pub fn point_size_body(style: &egui::Style) -> egui::FontId {
    style
        .text_styles
        .get(&egui::TextStyle::Name(POINT_SIZE_BODY.into()))
        .cloned()
        .unwrap_or_else(|| egui::TextStyle::Body.resolve(style))
}

/// Where Qt puts a text line of height `line` in a cell of height `cell`,
/// from the cell's top: `QStyle::drawItemText` (a `QLabel`, a header
/// section, a check box label) goes through `qt_format_text`, whose
/// `yoff = (r.height() - height)/2` is a float (qpainter.cpp:7424) and whose
/// glyphs are placed at `qRound` of their y (qpaintengine_raster.cpp:2812).
pub(crate) fn drawn_text_offset(cell: f32, line: f32) -> f32 {
    q_round((cell - line) / 2.0)
}

/// Where Qt puts a box of height `size` in a cell of height `cell`, from the
/// cell's top: `QStyle::alignedRect` halves each height as an integer
/// (qstyle.cpp:2236). Pixmaps (`drawItemPixmap`, qstyle.cpp:652) and item-view
/// text (`viewItemDrawText`, qcommonstyle.cpp:872) take this path.
pub(crate) fn aligned_rect_offset(cell: f32, size: f32) -> f32 {
    (cell / 2.0).floor() - (size / 2.0).floor()
}

/// `qRound`: halves go away from zero.
pub(crate) fn q_round(x: f32) -> f32 {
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
/// baselines agree: Qt's rounded ascent less where egui puts the baseline
/// in a bottom-aligned galley (`Painter::text`, `TextEdit`): its glyph offset,
/// rounded to a pixel.
pub fn galley_shift(ctx: &egui::Context, font_id: &egui::FontId) -> f32 {
    shift_for(ctx, font_id, egui::Align::Max)
}

/// [`galley_shift`] for an `egui::Label` in a `Ui`, which centres its glyphs
/// in the row (`Ui::text_valign`) and so puts the baseline up to a pixel
/// lower than a bottom-aligned galley does.
pub fn label_shift(ctx: &egui::Context, font_id: &egui::FontId) -> f32 {
    shift_for(ctx, font_id, egui::Align::Center)
}

fn shift_for(ctx: &egui::Context, font_id: &egui::FontId, valign: egui::Align) -> f32 {
    let job = egui::text::LayoutJob::single_section(
        "X".into(),
        egui::TextFormat {
            font_id: font_id.clone(),
            valign,
            ..Default::default()
        },
    );
    let galley = ctx.fonts_mut(|f| f.layout_job(job));
    let (ascent, _) = font_metrics(ctx, font_id);
    ascent - galley.rows[0].glyphs[0].pos.y
}

/// Each text a frame drew, with the size of its sections' fonts.
#[cfg(test)]
pub(crate) fn drawn_text_sizes(output: &egui::FullOutput) -> Vec<(String, f32)> {
    fn walk(shape: &egui::Shape, out: &mut Vec<(String, f32)>) {
        match shape {
            egui::Shape::Vec(shapes) => shapes.iter().for_each(|s| walk(s, out)),
            egui::Shape::Text(t) => out.extend(
                t.galley
                    .job
                    .sections
                    .iter()
                    .map(|s| (t.galley.text().to_owned(), s.format.font_id.size)),
            ),
            _ => {}
        }
    }
    let mut out = Vec::new();
    output.shapes.iter().for_each(|c| walk(&c.shape, &mut out));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_kept_shaping_matches_a_fresh_one() {
        let ctx = egui::Context::default();
        for size in [12.0, 13.0, 17.0] {
            let font = egui::FontId::proportional(size);
            let (kept, again, fresh) = with_face(&ctx, &font, |face| {
                let width = |s: Option<Shaped>| s.map(|s| (s.sixty_fourths, s.overhang));
                (
                    width(shaped(&face, "Limits: -0.74043")),
                    width(shaped(&face, "Limits: -0.74043")),
                    width(shape_uncached(&face, "Limits: -0.74043")),
                )
            })
            .unwrap();
            assert!(fresh.is_some(), "{size}");
            assert_eq!(kept, fresh, "{size}");
            assert_eq!(again, fresh, "{size}");
        }
    }

    /// egui's glyph ascent at `text_font` is the ascent `font_metrics`
    /// measures; at the fractional size of egui's Body style (12.5 px) the
    /// two differ by a pixel and every layout built on them drifts.
    #[test]
    fn text_font_draws_at_the_size_the_metrics_measure() {
        use crate::test_util::HeadlessRun;
        let ctx = egui::Context::default();
        let _ = ctx.run_headless(egui::RawInput::default(), |ui| {
            for style in [egui::TextStyle::Body, egui::TextStyle::Small] {
                let font = style.resolve(ui.style());
                let drawn = text_font(ui.ctx(), &font);
                assert_eq!(text_font(ui.ctx(), &drawn), drawn, "idempotent");
                let galley = ui.ctx().fonts_mut(|f| {
                    f.layout_no_wrap("X".into(), drawn.clone(), egui::Color32::BLACK)
                });
                let ascent = galley.rows[0].glyphs[0].font_ascent.round();
                assert_eq!(
                    ascent,
                    font_metrics(ui.ctx(), &font).0,
                    "{style:?} {drawn:?}"
                );
            }
        });
    }

    /// `QFontMetrics` ascent and descent of the face egui lays text out with,
    /// each rounded at the whole ppem: egui's Ubuntu-Light (`hhea` 932 and -189 per 1000
    /// units) and Hack (`hhea` 1901 and -483 per 2048 units), neither flagged
    /// `USE_TYPO_METRICS`. The height adds the two rounded values.
    #[test]
    fn font_metrics_round_the_faces_line_metrics() {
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
                let (ascent, descent) = ((ascent * em).round(), (descent * em).round());
                assert_eq!(metrics, (ascent, descent), "{font:?}");
                assert_eq!(height(ui.ctx(), &font), ascent + descent, "{font:?}");
                // The face egui puts the baseline with.
                let laid_out = ui.ctx().fonts_mut(|fonts| {
                    let galley =
                        fonts.layout_no_wrap("X".into(), font.clone(), egui::Color32::WHITE);
                    galley.rows[0].row.glyphs[0].font_ascent
                });
                assert_eq!(metrics.0, laid_out.round(), "{font:?}");
            }
        });
    }

    /// A DejaVu Sans 12 px line is 11 + 3 high in Qt and egui starts its
    /// glyphs on Qt's baseline.
    #[test]
    fn dejavu_ascent_descent_and_galley_shift() {
        use crate::test_util::HeadlessRun;
        let ctx = egui::Context::default();
        for _ in 0..3 {
            let _ = ctx.run_headless(egui::RawInput::default(), |ui| {
                let font = crate::widget::plot_font::font_id(ui.ctx(), 12.0);
                if font.family == crate::widget::plot_font::family() {
                    assert_eq!(font_metrics(ui.ctx(), &font), (11.0, 3.0));
                    assert_eq!(galley_shift(ui.ctx(), &font), 0.0);
                }
            });
        }
    }

    /// An even gap is split exactly by both rules; an odd gap is where they
    /// part when the line is even: `drawItemText` rounds the half up,
    /// `alignedRect` halves each height as an integer and drops it.
    #[test]
    fn the_two_centring_rules_part_at_an_odd_gap() {
        // Even gaps: silx's 25 and 26 px rows around a 17 px line, 24 and 16.
        for (cell, line, at) in [(25.0, 17.0, 4.0), (26.0, 16.0, 5.0), (24.0, 16.0, 4.0)] {
            assert_eq!(drawn_text_offset(cell, line), at, "{cell} {line}");
            assert_eq!(aligned_rect_offset(cell, line), at, "{cell} {line}");
        }
        // Odd gaps, 23 and 25 px rows around a 14 px line.
        assert_eq!(drawn_text_offset(23.0, 14.0), 5.0);
        assert_eq!(aligned_rect_offset(23.0, 14.0), 4.0);
        assert_eq!(drawn_text_offset(25.0, 14.0), 6.0);
        assert_eq!(aligned_rect_offset(25.0, 14.0), 5.0);
        // Both heights odd, so the integer halves cancel the half pixel.
        assert_eq!(drawn_text_offset(26.0, 15.0), 6.0);
        assert_eq!(aligned_rect_offset(26.0, 15.0), 6.0);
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
        let bytes = crate::test_util::NOTO_SANS;
        let ctx = egui::Context::default();
        let mut defs = egui::FontDefinitions::default();
        defs.font_data
            .insert("noto".into(), egui::FontData::from_static(bytes).into());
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

    /// Noto Sans under Fusion at 96 dpi, swept offscreen from 6 to 20 pt in
    /// half-point steps: every metric depends on the whole ppem alone
    /// (`round(pt * 96 / 72)`). Columns: pt, ascent, descent, height,
    /// maxWidth, and the horizontalAdvance of "100 ", "1000 ",
    /// "Axes selection:", "Image index (Dim0):" and "Scale:".
    #[test]
    fn noto_sans_matches_qts_sweep_at_every_size() {
        use crate::test_util::HeadlessRun;
        const SWEEP: [(f32, f32, f32, f32, f32, [f32; 5]); 29] = [
            (6.00, 9.0, 2.0, 11.0, 23.0, [16.0, 20.0, 55.0, 76.0, 21.0]),
            (6.50, 10.0, 3.0, 13.0, 26.0, [18.0, 23.0, 62.0, 85.0, 24.0]),
            (7.00, 10.0, 3.0, 13.0, 26.0, [18.0, 23.0, 62.0, 85.0, 24.0]),
            (7.50, 11.0, 3.0, 14.0, 28.0, [20.0, 25.0, 69.0, 94.0, 27.0]),
            (8.00, 12.0, 3.0, 15.0, 31.0, [22.0, 28.0, 76.0, 104.0, 29.0]),
            (8.50, 12.0, 3.0, 15.0, 31.0, [22.0, 28.0, 76.0, 104.0, 29.0]),
            (9.00, 13.0, 4.0, 17.0, 34.0, [24.0, 31.0, 83.0, 113.0, 32.0]),
            (9.50, 14.0, 4.0, 18.0, 37.0, [26.0, 33.0, 90.0, 123.0, 35.0]),
            (
                10.00,
                14.0,
                4.0,
                18.0,
                37.0,
                [26.0, 33.0, 90.0, 123.0, 35.0],
            ),
            (
                10.50,
                15.0,
                4.0,
                19.0,
                40.0,
                [28.0, 36.0, 97.0, 132.0, 37.0],
            ),
            (
                11.00,
                16.0,
                4.0,
                20.0,
                43.0,
                [30.0, 38.0, 103.0, 142.0, 40.0],
            ),
            (
                11.50,
                16.0,
                4.0,
                20.0,
                43.0,
                [30.0, 38.0, 103.0, 142.0, 40.0],
            ),
            (
                12.00,
                17.0,
                5.0,
                22.0,
                45.0,
                [32.0, 41.0, 110.0, 151.0, 43.0],
            ),
            (
                12.50,
                18.0,
                5.0,
                23.0,
                48.0,
                [34.0, 43.0, 117.0, 161.0, 46.0],
            ),
            (
                13.00,
                18.0,
                5.0,
                23.0,
                48.0,
                [34.0, 43.0, 117.0, 161.0, 46.0],
            ),
            (
                13.50,
                19.0,
                5.0,
                24.0,
                51.0,
                [36.0, 46.0, 124.0, 170.0, 48.0],
            ),
            (
                14.00,
                20.0,
                6.0,
                26.0,
                54.0,
                [38.0, 48.0, 131.0, 180.0, 51.0],
            ),
            (
                14.50,
                20.0,
                6.0,
                26.0,
                54.0,
                [38.0, 48.0, 131.0, 180.0, 51.0],
            ),
            (
                15.00,
                21.0,
                6.0,
                27.0,
                57.0,
                [40.0, 51.0, 138.0, 189.0, 54.0],
            ),
            (
                15.50,
                22.0,
                6.0,
                28.0,
                60.0,
                [41.0, 53.0, 145.0, 199.0, 56.0],
            ),
            (
                16.00,
                22.0,
                6.0,
                28.0,
                60.0,
                [41.0, 53.0, 145.0, 199.0, 56.0],
            ),
            (
                16.50,
                24.0,
                6.0,
                30.0,
                62.0,
                [43.0, 56.0, 152.0, 208.0, 59.0],
            ),
            (
                17.00,
                25.0,
                7.0,
                32.0,
                65.0,
                [45.0, 59.0, 159.0, 217.0, 62.0],
            ),
            (
                17.50,
                25.0,
                7.0,
                32.0,
                65.0,
                [45.0, 59.0, 159.0, 217.0, 62.0],
            ),
            (
                18.00,
                26.0,
                7.0,
                33.0,
                68.0,
                [47.0, 61.0, 166.0, 227.0, 64.0],
            ),
            (
                18.50,
                27.0,
                7.0,
                34.0,
                71.0,
                [49.0, 64.0, 173.0, 236.0, 67.0],
            ),
            (
                19.00,
                27.0,
                7.0,
                34.0,
                71.0,
                [49.0, 64.0, 173.0, 236.0, 67.0],
            ),
            (
                19.50,
                28.0,
                8.0,
                36.0,
                74.0,
                [51.0, 66.0, 179.0, 246.0, 70.0],
            ),
            (
                20.00,
                29.0,
                8.0,
                37.0,
                77.0,
                [53.0, 69.0, 186.0, 255.0, 72.0],
            ),
        ];
        const TEXTS: [&str; 5] = [
            "100 ",
            "1000 ",
            "Axes selection:",
            "Image index (Dim0):",
            "Scale:",
        ];
        let bytes = crate::test_util::NOTO_SANS;
        let ctx = egui::Context::default();
        let mut defs = egui::FontDefinitions::default();
        defs.font_data
            .insert("noto".into(), egui::FontData::from_static(bytes).into());
        defs.families
            .insert(egui::FontFamily::Name("noto".into()), vec!["noto".into()]);
        ctx.set_fonts(defs);
        let mut wrong = Vec::new();
        let _ = ctx.run_headless(egui::RawInput::default(), |ui| {
            for (pt, ascent, descent, h, max_width_px, advances) in SWEEP {
                let font =
                    egui::FontId::new(pt * 96.0 / 72.0, egui::FontFamily::Name("noto".into()));
                let ctx = ui.ctx();
                let got = (
                    font_metrics(ctx, &font),
                    height(ctx, &font),
                    max_width(ctx, &font),
                    TEXTS.map(|t| horizontal_advance(ctx, &font, t)),
                );
                if got != ((ascent, descent), h, max_width_px, advances) {
                    wrong.push(format!(
                        "{pt} pt: got {got:?}, Qt {:?}",
                        ((ascent, descent), h, max_width_px, advances)
                    ));
                }
            }
        });
        assert!(
            wrong.is_empty(),
            "{} sizes differ:\n{}",
            wrong.len(),
            wrong.join("\n")
        );
    }

    /// `QLabel`, `QPushButton` and `QCheckBox` size their text with
    /// `boundingRect(rect, flags, text).width()`: `(pt, text, width)` in Noto
    /// Sans at 96 dpi, probed over 10 strings at 7 to 14 pt.
    #[test]
    fn text_width_matches_qts_bounding_rect_in_noto_sans() {
        use crate::test_util::HeadlessRun;
        const ROWS: [(f32, &str, f32); 70] = [
            (7.0, "ImageA: NA", 51.0),
            (7.0, "ImageB: NA", 51.0),
            (7.0, "Axes selection:", 62.0),
            (7.0, "Image index (Dim0):", 85.0),
            (7.0, "AV", 12.0),
            (7.0, "To", 10.0),
            (7.0, "Mask level:", 47.0),
            (7.0, "Function", 37.0),
            (7.0, "Background", 52.0),
            (7.0, "Reduced chisq:", 64.0),
            (8.0, "ImageA: NA", 63.0),
            (8.0, "ImageB: NA", 63.0),
            (8.0, "Axes selection:", 76.0),
            (8.0, "Image index (Dim0):", 104.0),
            (8.0, "AV", 14.0),
            (8.0, "To", 12.0),
            (8.0, "Mask level:", 57.0),
            (8.0, "Function", 45.0),
            (8.0, "Background", 63.0),
            (8.0, "Reduced chisq:", 78.0),
            (9.0, "ImageA: NA", 67.0),
            (9.0, "ImageB: NA", 68.0),
            (9.0, "Axes selection:", 83.0),
            (9.0, "Image index (Dim0):", 114.0),
            (9.0, "AV", 16.0),
            (9.0, "To", 14.0),
            (9.0, "Mask level:", 62.0),
            (9.0, "Function", 49.0),
            (9.0, "Background", 69.0),
            (9.0, "Reduced chisq:", 85.0),
            (10.0, "ImageA: NA", 74.0),
            (10.0, "ImageB: NA", 74.0),
            (10.0, "Axes selection:", 90.0),
            (10.0, "Image index (Dim0):", 123.0),
            (10.0, "AV", 16.0),
            (10.0, "To", 15.0),
            (10.0, "Mask level:", 67.0),
            (10.0, "Function", 53.0),
            (10.0, "Background", 74.0),
            (10.0, "Reduced chisq:", 92.0),
            (11.0, "ImageA: NA", 84.0),
            (11.0, "ImageB: NA", 84.0),
            (11.0, "Axes selection:", 104.0),
            (11.0, "Image index (Dim0):", 142.0),
            (11.0, "AV", 18.0),
            (11.0, "To", 17.0),
            (11.0, "Mask level:", 78.0),
            (11.0, "Function", 62.0),
            (11.0, "Background", 86.0),
            (11.0, "Reduced chisq:", 106.0),
            (12.0, "ImageA: NA", 91.0),
            (12.0, "ImageB: NA", 91.0),
            (12.0, "Axes selection:", 111.0),
            (12.0, "Image index (Dim0):", 152.0),
            (12.0, "AV", 20.0),
            (12.0, "To", 18.0),
            (12.0, "Mask level:", 83.0),
            (12.0, "Function", 66.0),
            (12.0, "Background", 91.0),
            (12.0, "Reduced chisq:", 113.0),
            (14.0, "ImageA: NA", 107.0),
            (14.0, "ImageB: NA", 108.0),
            (14.0, "Axes selection:", 132.0),
            (14.0, "Image index (Dim0):", 180.0),
            (14.0, "AV", 24.0),
            (14.0, "To", 21.0),
            (14.0, "Mask level:", 98.0),
            (14.0, "Function", 78.0),
            (14.0, "Background", 109.0),
            (14.0, "Reduced chisq:", 134.0),
        ];
        let bytes = crate::test_util::NOTO_SANS;
        let ctx = egui::Context::default();
        let mut defs = egui::FontDefinitions::default();
        defs.font_data
            .insert("noto".into(), egui::FontData::from_static(bytes).into());
        defs.families
            .insert(egui::FontFamily::Name("noto".into()), vec!["noto".into()]);
        ctx.set_fonts(defs);
        let mut wrong = Vec::new();
        let _ = ctx.run_headless(egui::RawInput::default(), |ui| {
            for (pt, text, width) in ROWS {
                let font =
                    egui::FontId::new(pt * 96.0 / 72.0, egui::FontFamily::Name("noto".into()));
                let got = text_width(ui.ctx(), &font, text);
                if got != width {
                    wrong.push(format!("{pt} pt {text:?}: got {got}, Qt {width}"));
                }
            }
        });
        assert!(
            wrong.is_empty(),
            "{} rows differ:\n{}",
            wrong.len(),
            wrong.join("\n")
        );
    }

    /// A nested [`whole_ppem`] still hands out the outermost caller's Body,
    /// and the caller gets its own styles back.
    #[test]
    fn whole_ppem_keeps_the_callers_body_and_gives_its_styles_back() {
        use crate::test_util::HeadlessRun;
        let ctx = egui::Context::default();
        let host = egui::FontId::proportional(12.5);
        ctx.all_styles_mut(|s| {
            s.text_styles.insert(egui::TextStyle::Body, host.clone());
        });
        let mut seen = None;
        let _ = ctx.run_headless(egui::RawInput::default(), |ui| {
            let caller = ui.style().text_styles.clone();
            let inner = whole_ppem(ui, |ui| {
                whole_ppem(ui, |ui| {
                    (
                        egui::TextStyle::Body.resolve(ui.style()),
                        point_size_body(ui.style()),
                    )
                })
            });
            seen = Some((inner, ui.style().text_styles == caller));
        });
        let drawn = text_font(&ctx, &host);
        assert_ne!(drawn, host, "the host size must be a fractional ppem");
        assert_eq!(seen, Some(((drawn, host), true)));
    }
}
