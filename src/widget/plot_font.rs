//! The font silx's OpenGL backend draws all plot text in: DejaVu Sans 10 pt
//! (`BackendOpenGL.getDefaultFont`, BackendOpenGL.py:1187, which loads matplotlib's
//! `sans-serif` file `DejaVuSans.ttf`). Bundled with its licence under
//! `assets/fonts/` and registered additively into its own named family, so the
//! application's own `FontDefinitions` are never replaced.

use egui::epaint::text::{FontInsert, FontPriority, InsertFontFamily};
use egui::{Context, FontData, FontFamily, FontId};

const FAMILY_NAME: &str = "rsplot-dejavu-sans";
/// Name of the font family drawing Qt-style bold labels (`<b>` in silx's
/// `PositionInfo`, the mask tools). A host that defines this family in its own
/// `FontDefinitions` (its desktop bold font) is used as is; otherwise rsplot
/// registers its bundled DejaVu Sans Bold under it.
pub const BOLD_FAMILY_NAME: &str = "rsplot-bold";
const DEJAVU_SANS_BOLD: &[u8] = include_bytes!("../../assets/fonts/DejaVuSans-Bold.ttf");
pub(crate) const DEJAVU_SANS: &[u8] = include_bytes!("../../assets/fonts/DejaVuSans.ttf");

/// The named family holding DejaVu Sans.
pub(crate) fn family() -> FontFamily {
    FontFamily::Name(FAMILY_NAME.into())
}

/// The named family holding DejaVu Sans Bold (silx's `<b>` labels).
pub(crate) fn bold_family() -> FontFamily {
    FontFamily::Name(BOLD_FAMILY_NAME.into())
}

/// Plot text size: silx's default `QFont` is 10 pt, also for the title.
pub(crate) fn text_px() -> f32 {
    crate::core::items::points_to_px(10.0)
}

/// A DejaVu Sans font of `size` logical pixels.
///
/// egui applies `add_font` at the start of the next pass, and an unknown named
/// family cannot be laid out, so until it is active the proportional family stands
/// in for that one pass and a repaint is requested.
pub(crate) fn font_id(ctx: &Context, size: f32) -> FontId {
    let registered = ctx.fonts(|f| f.families().contains(&family()));
    if registered {
        return FontId::new(size, family());
    }
    let host_bold = ctx.fonts(|f| f.families().contains(&bold_family()));
    let bundled = [
        (FAMILY_NAME, DEJAVU_SANS, family()),
        (BOLD_FAMILY_NAME, DEJAVU_SANS_BOLD, bold_family()),
    ];
    for (name, data, family) in bundled.into_iter().take(if host_bold { 1 } else { 2 }) {
        ctx.add_font(FontInsert::new(
            name,
            FontData::from_static(data),
            vec![InsertFontFamily {
                family,
                priority: FontPriority::Highest,
            }],
        ));
    }
    ctx.request_repaint();
    FontId::proportional(size)
}

/// A DejaVu Sans Bold font of `size` logical pixels, with the same
/// first-pass fallback as [`font_id`].
pub(crate) fn bold_font_id(ctx: &Context, size: f32) -> FontId {
    let regular = font_id(ctx, size);
    if regular.family == family() {
        FontId::new(size, bold_family())
    } else {
        regular
    }
}

/// `QFontMetrics` of a font: Qt takes FreeType's ascent and descent each
/// rounded up to a whole pixel, and a text box is their sum tall with the
/// baseline `ascent` below its top. egui's `row_height` is the unrounded sum
/// (16.34 px where Qt has 17 for Noto Sans at 12 px).
#[derive(Clone, Copy, Debug)]
pub(crate) struct QtFontMetrics {
    pub ascent: f32,
    pub descent: f32,
    /// How far below the top of a Qt text box egui must start a galley so
    /// the baselines agree: `ascent` less where egui puts the baseline in it.
    pub galley_shift: f32,
}

impl QtFontMetrics {
    /// `QFontMetrics::height()`.
    pub fn height(self) -> f32 {
        self.ascent + self.descent
    }
}

/// The [`QtFontMetrics`] of `font`.
pub(crate) fn qt_metrics(ui: &egui::Ui, font: &FontId) -> QtFontMetrics {
    let galley = ui.fonts_mut(|f| f.layout_no_wrap("X".into(), font.clone(), egui::Color32::BLACK));
    let glyph = &galley.rows[0].glyphs[0];
    QtFontMetrics {
        ascent: glyph.font_ascent.ceil(),
        descent: (glyph.font_height - glyph.font_ascent).ceil(),
        galley_shift: glyph.font_ascent.ceil() - glyph.pos.y,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::HeadlessRun;

    fn width(ctx: &Context, font: FontId) -> f32 {
        let mut w = 0.0;
        for _ in 0..3 {
            ctx.run_headless(egui::RawInput::default(), |ui| {
                w = ui
                    .painter()
                    .layout_no_wrap("XXXXXXXX".into(), font.clone(), egui::Color32::BLACK)
                    .size()
                    .x;
            });
        }
        w
    }

    fn settled(ctx: &Context) -> (f32, f32) {
        for _ in 0..3 {
            ctx.run_headless(egui::RawInput::default(), |ui| {
                font_id(ui.ctx(), 12.0);
            });
        }
        (
            width(ctx, bold_font_id(ctx, 12.0)),
            width(ctx, font_id(ctx, 12.0)),
        )
    }

    #[test]
    fn the_bundled_bold_is_registered_when_the_host_defines_none() {
        let ctx = Context::default();
        let (bold, regular) = settled(&ctx);
        assert!(bold > regular + 1.0, "{bold} vs {regular}");
    }

    #[test]
    fn a_host_defined_bold_family_is_used_as_is() {
        let ctx = Context::default();
        let mut defs = egui::FontDefinitions::default();
        defs.font_data.insert(
            "host-bold".into(),
            FontData::from_static(DEJAVU_SANS).into(),
        );
        defs.families
            .insert(bold_family(), vec!["host-bold".into()]);
        ctx.set_fonts(defs);
        // Regular DejaVu stands in for the host's bold: same advance as the
        // plot family, narrower than the bundled DejaVu Bold.
        let (bold, regular) = settled(&ctx);
        assert!((bold - regular).abs() < 0.01, "{bold} vs {regular}");
    }

    /// DejaVu Sans `hhea`: ascender 1901, descender -483 of 2048 units, so at
    /// 12 px Qt has ascent ceil(11.14) = 12, descent ceil(2.83) = 3.
    #[test]
    fn qt_metrics_round_ascent_and_descent_up() {
        let ctx = Context::default();
        let mut m = None;
        for _ in 0..3 {
            ctx.run_headless(egui::RawInput::default(), |ui| {
                let font = font_id(ui.ctx(), 12.0);
                if font.family == family() {
                    m = Some(qt_metrics(ui, &font));
                }
            });
        }
        let m = m.expect("the bundled font is registered");
        assert_eq!((m.ascent, m.descent, m.height()), (12.0, 3.0, 15.0));
        // egui's baseline in a galley is the ascent rounded to the pixel: 11.
        assert_eq!(m.galley_shift, 1.0);
    }
}
