//! Qt's `QFontMetrics` for the host's egui fonts. Qt sizes widgets (header
//! sections, label rows, colorbar ticks) from the font's ascent and descent,
//! which egui's row height does not reproduce, so they are read from the face.

/// `OS/2` `fsSelection` bit: the face's line metrics are its typo metrics.
const USE_TYPO_METRICS: u16 = 1 << 7;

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

/// A face's ascent and descent per em, picked as skrifa (egui's font reader)
/// and FreeType pick them: the `OS/2` typo metrics under `USE_TYPO_METRICS`,
/// else `hhea`, else, when that is zero, the typo and then the win metrics.
fn line_metrics(font: &[u8], index: u32) -> Option<(f32, f32)> {
    let bytes = |at: usize| font.get(at..at + 2).map(|b| [b[0], b[1]]);
    let u16_at = |at| bytes(at).map(u16::from_be_bytes);
    let i16_at = |at| bytes(at).map(i16::from_be_bytes);
    let offset_at = |at| {
        let offset = (u32::from(u16_at(at)?) << 16) | u32::from(u16_at(at + 2)?);
        usize::try_from(offset).ok()
    };
    let face = if font.starts_with(b"ttcf") {
        offset_at(12 + 4 * usize::try_from(index).ok()?)?
    } else {
        0
    };
    let table = |tag: &[u8]| {
        let record = (0..usize::from(u16_at(face + 4)?))
            .map(|i| face + 12 + 16 * i)
            .find(|&record| font.get(record..record + 4) == Some(tag))?;
        offset_at(record + 8)
    };
    let signed = |table: Option<usize>, ascent: usize, descent: usize| {
        let table = table?;
        Some((
            i32::from(i16_at(table + ascent)?),
            -i32::from(i16_at(table + descent)?),
        ))
    };
    let os2 = table(b"OS/2");
    let typo = signed(os2, 68, 70);
    let use_typo = os2
        .and_then(|os2| u16_at(os2 + 62))
        .is_some_and(|selection| selection & USE_TYPO_METRICS != 0);
    let (ascent, descent) = if use_typo {
        typo?
    } else {
        signed(table(b"hhea"), 4, 6)
            .filter(|&metrics| metrics != (0, 0))
            .or_else(|| typo.filter(|&metrics| metrics != (0, 0)))
            .or_else(|| {
                let os2 = os2?;
                Some((i32::from(u16_at(os2 + 74)?), i32::from(u16_at(os2 + 76)?)))
            })?
    };
    let units_per_em = f32::from(u16_at(table(b"head")? + 18)?);
    Some((ascent as f32 / units_per_em, descent as f32 / units_per_em))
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
}
