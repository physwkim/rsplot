//! The font silx's OpenGL backend draws all plot text in: DejaVu Sans 10 pt
//! (`BackendOpenGL.getDefaultFont`, BackendOpenGL.py:1187, which loads matplotlib's
//! `sans-serif` file `DejaVuSans.ttf`). Bundled with its licence under
//! `assets/fonts/` and registered additively into its own named family, so the
//! application's own `FontDefinitions` are never replaced. The family falls
//! back to the host's proportional fonts, as Qt falls back to the system's,
//! so a character DejaVu Sans lacks (Hangul, CJK) is drawn by the font the
//! host's own UI draws it with.

use egui::epaint::text::{FontInsert, FontPriority, InsertFontFamily};
use egui::{Context, FontData, FontDefinitions, FontFamily, FontId, Id};

const FAMILY_NAME: &str = "rsplot-dejavu-sans";
/// Name of the font family drawing Qt-style bold labels (`<b>` in silx's
/// `PositionInfo`, the mask tools). A host that defines this family in its own
/// `FontDefinitions` (its desktop bold font) is used as is; otherwise rsplot
/// registers its bundled DejaVu Sans Bold under it.
pub const BOLD_FAMILY_NAME: &str = "rsplot-bold";
pub(crate) const DEJAVU_SANS_BOLD: &[u8] = include_bytes!("../../assets/fonts/DejaVuSans-Bold.ttf");
pub(crate) const DEJAVU_SANS: &[u8] = include_bytes!("../../assets/fonts/DejaVuSans.ttf");

/// The named family holding DejaVu Sans.
pub(crate) fn family() -> FontFamily {
    FontFamily::Name(FAMILY_NAME.into())
}

/// The named family holding DejaVu Sans Bold (silx's `<b>` labels).
pub(crate) fn bold_family() -> FontFamily {
    FontFamily::Name(BOLD_FAMILY_NAME.into())
}

/// Plot text size at `dpi`: silx's default `QFont` is 10 pt, also for the title.
pub(crate) fn text_px(dpi: f32) -> f32 {
    crate::core::items::points_to_px(10.0, dpi)
}

/// The plot text font at the DPI of `ctx`.
pub(crate) fn text_font(ctx: &Context) -> FontId {
    font_id(ctx, text_px(crate::core::items::dots_per_inch(ctx)))
}

/// A DejaVu Sans font of `size` logical pixels.
///
/// egui applies `add_font` at the start of the next pass, and an unknown named
/// family cannot be laid out, so until it is active the proportional family stands
/// in for that one pass and a repaint is requested.
pub(crate) fn font_id(ctx: &Context, size: f32) -> FontId {
    let (registered, missing) = ctx.fonts(|f| {
        let defs = f.definitions();
        (defs.families.contains_key(&family()), missing_fonts(defs))
    });
    if !missing.is_empty() {
        let pass = FontsQueued(ctx.cumulative_pass_nr());
        // A font added now is in the definitions only from the next pass.
        if ctx.data(|d| d.get_temp::<FontsQueued>(Id::NULL)) != Some(pass) {
            ctx.data_mut(|d| d.insert_temp(Id::NULL, pass));
            for font in missing {
                ctx.add_font(font);
            }
            ctx.request_repaint();
        }
    }
    if registered {
        FontId::new(size, family())
    } else {
        FontId::proportional(size)
    }
}

/// The pass in which [`font_id`] last asked egui for its missing fonts.
#[derive(Clone, Copy, PartialEq)]
struct FontsQueued(u64);

/// What rsplot's families lack in `defs`: the bundled DejaVu Sans faces, and
/// after them each of the host's proportional fonts, under a name of the
/// family's own (`add_font` passes over a name already defined). A bold
/// family the host defined is its own and left as it is.
fn missing_fonts(defs: &FontDefinitions) -> Vec<FontInsert> {
    let host = defs
        .families
        .get(&FontFamily::Proportional)
        .map_or(&[][..], Vec::as_slice);
    let mut missing = Vec::new();
    for (own, data, family) in [
        (FAMILY_NAME, DEJAVU_SANS, family()),
        (BOLD_FAMILY_NAME, DEJAVU_SANS_BOLD, bold_family()),
    ] {
        let list = defs.families.get(&family);
        match list.and_then(|l| l.first()) {
            None => missing.push(FontInsert::new(
                own,
                FontData::from_static(data),
                vec![InsertFontFamily {
                    family: family.clone(),
                    priority: FontPriority::Highest,
                }],
            )),
            Some(first) if first != own => continue,
            Some(_) => {}
        }
        let list = list.map_or(&[][..], Vec::as_slice);
        for name in host {
            let present = list.iter().any(|n| {
                n.strip_prefix(own)
                    .and_then(|n| n.strip_prefix('/'))
                    .is_some_and(|n| n == name)
            });
            if present {
                continue;
            }
            let Some(data) = defs.font_data.get(name) else {
                continue;
            };
            missing.push(FontInsert::new(
                &format!("{own}/{name}"),
                (**data).clone(),
                vec![InsertFontFamily {
                    family: family.clone(),
                    priority: FontPriority::Lowest,
                }],
            ));
        }
    }
    missing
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

mod glyph_raster;
mod hinted_extent;
mod ink_edge;

use glyph_raster::PlacedGlyph;
pub(crate) use glyph_raster::{GlyphImage, glyph_image};

use std::sync::Arc;

use crate::core::tick_format::MathChar;

/// A DejaVu Sans face of silx's plot text.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Face {
    Regular,
    Bold,
}

impl Face {
    fn data(self) -> &'static [u8] {
        match self {
            Self::Regular => DEJAVU_SANS,
            Self::Bold => DEJAVU_SANS_BOLD,
        }
    }
}

/// mathtext's superscript shrink and `DejaVuSansFontConstants`.
const SHRINK: f64 = 0.7;
const X_HEIGHT: f64 = 1120.0 / 2048.0;
const SUP1: f64 = 845.824 / 1120.0;
const DELTA: f64 = 0.025;
const SCRIPT_SPACE: f64 = 0.05;
/// mathtext's space either side of a binary operator, in quads.
const BINOP_SPACE: f64 = 0.2;

/// Where mathtext sets each character of `text` at `em` device pixels under
/// `dpi`: its pen from the left and its rise above the baseline, in pixels.
/// Glyphs advance by their unhinted widths; a superscript's by the full-size
/// width shrunk, after a `delta` kern and before a `script_space`, raised by
/// `sup1` x-heights (`Parser.subsuper`); a spaced operator takes 0.2 quad
/// either side (`Parser.symbol`). `None` for a character DejaVu Sans lacks.
pub(crate) fn math_layout(text: &[MathChar], em: f32, dpi: f32) -> Option<Vec<(f64, f64)>> {
    let fs = f64::from(em * dpi.floor() / dpi);
    let unit = (fs * 64.0).round() / 64.0 / 2048.0;
    let x_height = X_HEIGHT * f64::from(em);
    let quad = units_advance(Face::Regular, 'm')? * unit;
    let mut pen = 0.0;
    let mut in_script = false;
    let mut out = Vec::with_capacity(text.len());
    for m in text {
        if m.script != in_script {
            pen += if m.script {
                SHRINK * DELTA * x_height
            } else {
                SCRIPT_SPACE * x_height
            };
            in_script = m.script;
        }
        let space = if m.spaced { BINOP_SPACE * quad } else { 0.0 };
        let scale = if m.script { SHRINK } else { 1.0 };
        pen += space;
        out.push((pen, if m.script { SUP1 * x_height } else { 0.0 }));
        pen += units_advance(face_of(m), m.c)? * unit * scale + space;
    }
    Some(out)
}

/// silx's `rasterMathText` image of an axis' offset `text` at `em` device
/// pixels under `dpi`, in the order&offset font: the [`math_layout`], its
/// baseline from the unhinted box as [`text_rows`] takes it, each glyph
/// hinted at its own size.
pub(crate) fn math_image(text: &[MathChar], em: f32, dpi: f32) -> Option<Arc<GlyphImage>> {
    use skrifa::MetadataProvider;
    use skrifa::instance::{LocationRef, Size};
    let placed = math_layout(text, em, dpi)?;
    let fs = f64::from(em * dpi.floor() / dpi);
    let px = |units: f32| (f64::from(units) * (fs * 64.0).round() / 2048.0).round() / 64.0;
    let (mut h, mut d) = (0.0f64, 0.0f64);
    for (m, &(_, rise)) in text.iter().zip(&placed) {
        let font = skrifa::FontRef::new(face_of(m).data()).ok()?;
        let gid = font.charmap().map(m.c)?;
        let bounds = font
            .glyph_metrics(Size::unscaled(), LocationRef::default())
            .bounds(gid)?;
        let scale = if m.script { SHRINK } else { 1.0 };
        h = h.max(px(bounds.y_max) * scale + rise);
        d = d.max(px(-bounds.y_min) * scale - rise);
    }
    let baseline = h + (1.2 * f64::from(em) - h.ceil() - d.ceil()) / 2.0;
    let glyphs: Vec<PlacedGlyph> = text
        .iter()
        .zip(placed)
        .map(|(m, (x, rise))| PlacedGlyph {
            face: face_of(m),
            c: m.c,
            ppem: (fs * if m.script { SHRINK } else { 1.0 }).round() as u32,
            x,
            baseline: baseline - rise,
        })
        .collect();
    glyph_raster::rasterise(&glyphs)
}

fn face_of(m: &MathChar) -> Face {
    if m.bold { Face::Bold } else { Face::Regular }
}

/// The advance of `c` in `face`, in font units.
fn units_advance(face: Face, c: char) -> Option<f64> {
    use skrifa::MetadataProvider;
    use skrifa::instance::{LocationRef, Size};
    let font = skrifa::FontRef::new(face.data()).ok()?;
    let gid = font.charmap().map(c)?;
    font.glyph_metrics(Size::unscaled(), LocationRef::default())
        .advance_width(gid)
        .map(f64::from)
}

/// How silx rasterised a text: tick labels are mathtext (`$\mathdefault{..}$`,
/// glyph extents unhinted), titles and axis labels plain text (hinted extents).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(crate) enum Raster {
    Math,
    Plain,
}

/// Rows, fractional, from the top of silx's rasterised text image down to the
/// baseline and to the bottom edge of the ink.
#[derive(Clone, Copy, Debug)]
pub(crate) struct TextRows {
    pub(crate) baseline: f32,
    pub(crate) bottom: f32,
}

/// The [`TextRows`] of `text` in silx's `rasterMathText` image at `em` device
/// pixels (`pt * dpi / 72`) under `dpi`.
///
/// matplotlib lays the text out top-aligned with `linespacing` 1.2: the
/// baseline is `a + (1.2 (MA + MD) - h) / 2` below the top, `MA + MD` being one
/// em for DejaVu Sans. Plain text takes `a`, `h = a + d` from the hinted glyphs;
/// mathtext takes the unhinted glyph extents with `h`, `d` rounded up. FreeType
/// hints at `pt * int(dpi) / 72` ppem: it takes `dpi` as an integer.
pub(crate) fn text_rows(raster: Raster, text: &str, em: f32, dpi: f32) -> TextRows {
    use crate::widget::memo::{Memo, memo};
    static CACHE: Memo<(Raster, String, u32, u32), TextRows> = Memo::new();
    let key = (raster, text.to_owned(), em.to_bits(), dpi.to_bits());
    memo(&CACHE, key, || text_rows_uncached(raster, text, em, dpi))
}

fn text_rows_uncached(raster: Raster, text: &str, em: f32, dpi: f32) -> TextRows {
    let fs = em * dpi.floor() / dpi;
    let plain = || {
        use hinted_extent::{DESCENT, FIRST_PPEM, TOP};
        let row = usize::try_from(fs.round() as i64 - i64::from(FIRST_PPEM)).ok()?;
        let (top, descent) = TOP.get(row).zip(DESCENT.get(row))?;
        let (mut a, mut d) = (f32::MIN, f32::MIN);
        for c in text.chars().filter(|c| *c != ' ') {
            let (ca, cd) = match (c as usize).checked_sub('!' as usize).filter(|&c| c < 94) {
                Some(col) => (f32::from(top[col]), f32::from(descent[col])),
                None => unhinted_extent(c, fs)?,
            };
            a = a.max(ca);
            d = d.max(cd);
        }
        (a != f32::MIN).then(|| {
            let baseline = a + (1.2 * em - (a + d)) / 2.0;
            TextRows {
                baseline,
                bottom: baseline + d,
            }
        })
    };
    let math = || {
        // (yMin, yMax) of the glyphs mathtext sets tick labels from.
        let (mut lo, mut hi) = (i16::MAX, i16::MIN);
        for c in text.chars() {
            let (y0, y1) = match c {
                '0' | '3' | '6' | '8' | '9' => (-29, 1520),
                '2' => (0, 1520),
                '5' => (-29, 1493),
                '1' | '4' | '7' | 'E' => (0, 1493),
                '.' => (0, 254),
                '-' | '\u{2212}' => (479, 643),
                '+' => (0, 1284),
                'e' => (-29, 1147),
                _ => (0, 1493),
            };
            lo = lo.min(y0);
            hi = hi.max(y1);
        }
        // FreeType scales font units to 26.6 pixels from a 26.6 ppem.
        let ppem = (fs * 64.0).round();
        let px = |units: i16| (f32::from(units) * ppem / 2048.0).round() / 64.0;
        let h = px(hi);
        let d = px((-lo).max(0));
        let baseline = h + (1.2 * em - h.ceil() - d.ceil()) / 2.0;
        TextRows {
            baseline,
            bottom: baseline,
        }
    };
    match raster {
        Raster::Plain => plain().unwrap_or_else(math),
        Raster::Math => math(),
    }
}

/// Ink ascent and descent of a glyph outside the hinted table (`'♥'`): FreeType
/// leaves it unhinted, so matplotlib reports its outline bounds at 26.6 scale.
fn unhinted_extent(c: char, fs: f32) -> Option<(f32, f32)> {
    use skrifa::MetadataProvider;
    let font = skrifa::FontRef::new(DEJAVU_SANS).ok()?;
    let gid = font.charmap().map(c)?;
    let bounds = font
        .glyph_metrics(
            skrifa::instance::Size::unscaled(),
            skrifa::instance::LocationRef::default(),
        )
        .bounds(gid)?;
    let ppem = (fs.round() * 64.0).round();
    let px = |units: f32| (units * ppem / 2048.0).round() / 64.0;
    Some((px(bounds.y_max), px((-bounds.y_min).max(0.0))))
}

/// Columns of silx's text image: its width, and the whole columns left of
/// the first ink column (one, unless the ink starts in column 0).
#[derive(Clone, Copy, Debug)]
pub(crate) struct TextColumns {
    pub(crate) width: f32,
    pub(crate) ink_x: f32,
}

/// The [`TextColumns`] of silx's `rasterMathText` image of `text` at `em` device pixels
/// under `dpi`: the ink with one blank column either side, cropped from
/// `max(0, first - 1)` to `last + 2` of the canvas matplotlib sized from the
/// text's unhinted advances. `None` for characters DejaVu Sans lacks.
///
/// Plain text sets each glyph on hinted integer advances plus 26.6 kerning;
/// mathtext keeps the unrounded advances. Ink edges are the glyph bounds at
/// FreeType's 26.6 scale; the last column is the last one the hinted outline
/// of the last glyph gives coverage (see [`ink_edge::last_column`]).
pub(crate) fn text_columns(raster: Raster, text: &str, em: f32, dpi: f32) -> Option<TextColumns> {
    use crate::widget::memo::{Memo, memo};
    static CACHE: Memo<(Raster, String, u32, u32), Option<TextColumns>> = Memo::new();
    let key = (raster, text.to_owned(), em.to_bits(), dpi.to_bits());
    memo(&CACHE, key, || text_columns_uncached(raster, text, em, dpi))
}

fn text_columns_uncached(raster: Raster, text: &str, em: f32, dpi: f32) -> Option<TextColumns> {
    use skrifa::MetadataProvider;
    let font = skrifa::FontRef::new(DEJAVU_SANS).ok()?;
    let metrics = font.glyph_metrics(
        skrifa::instance::Size::unscaled(),
        skrifa::instance::LocationRef::default(),
    );
    let charmap = font.charmap();
    let fs = f64::from(em * dpi.floor() / dpi);
    let ppem = fs.round();
    let r26 = |v: f64| (v * 64.0 + 0.5).floor() / 64.0;
    let chars: Vec<char> = text
        .chars()
        .map(|c| {
            if raster == Raster::Math && c == '-' {
                '\u{2212}'
            } else {
                c
            }
        })
        .collect();
    let mut pen = 0.0;
    let mut canvas = 0.0;
    let (mut first, mut last): (Option<f64>, Option<(f64, char, f64)>) = (None, None);
    for (i, &c) in chars.iter().enumerate() {
        let gid = charmap.map(c)?;
        let advance = f64::from(metrics.advance_width(gid)?);
        let kern = chars.get(i + 1).map_or(0.0, |&n| pair_kerning(c, n));
        if c != ' ' {
            let bounds = metrics.bounds(gid)?;
            let edge = |units: f32| pen + r26(f64::from(units) * ppem / 2048.0);
            first.get_or_insert(edge(bounds.x_min));
            last = Some((edge(bounds.x_max), c, pen));
        }
        canvas += advance * fs / 2048.0;
        // FT_Get_Kerning DEFAULT: 26.6, scaled down below 25 ppem, then to whole pixels.
        let mut k = (kern * ppem / 2048.0 * 64.0 + 0.5).floor();
        if ppem < 25.0 {
            k = (k * ppem / 25.0 + 0.5).floor();
        }
        canvas += ((k + 32.0) / 64.0).floor();
        pen += match raster {
            Raster::Math => advance * (fs * 64.0).round() / 64.0 / 2048.0,
            Raster::Plain => {
                (r26(advance * ppem / 2048.0) + 0.5).floor() + r26(kern * ppem / 2048.0)
            }
        };
    }
    let canvas = canvas.ceil() + 1.0;
    let (first, (right, c, glyph_pen)) = first.zip(last)?;
    // The baseline sits `rows.baseline` below the image top, whose height is whole.
    let ty = -text_rows(raster, text, em, dpi).baseline;
    let last_column = match ink_edge::last_column(c, ppem as u32, glyph_pen, f64::from(ty)) {
        Some((column, _)) => column as f64,
        None => right.ceil() - 1.0,
    }
    .min(canvas - 1.0);
    let first_column = first.floor().max(0.0);
    Some(TextColumns {
        width: (last_column + 2.0 - (first_column - 1.0).max(0.0)) as f32,
        ink_x: first_column.min(1.0) as f32,
    })
}

/// The kerning DejaVu Sans' `kern`/GPOS gives `a` followed by `b`, in font units.
fn pair_kerning(a: char, b: char) -> f64 {
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};
    static CACHE: OnceLock<Mutex<HashMap<(char, char), f64>>> = OnceLock::new();
    let mut cache = CACHE.get_or_init(Default::default).lock().unwrap();
    *cache.entry((a, b)).or_insert_with(|| {
        let Some(font) = harfrust::Font::new(DEJAVU_SANS, 0) else {
            return 0.0;
        };
        let shaper = harfrust::ShaperFont::new(&font);
        let shape = |features: &[harfrust::Feature]| {
            let mut buffer = harfrust::Buffer::new();
            buffer.push_str(&format!("{a}{b}"));
            buffer.guess_segment_properties();
            harfrust::shape(
                &shaper,
                &mut buffer,
                harfrust::ShapeOptions::new().features(features),
            )
            .ok()?;
            Some(f64::from(buffer.glyph_positions()[0].x_advance))
        };
        let off = [harfrust::Feature::new(harfrust::Tag::new(b"kern"), 0, ..)];
        shape(&[])
            .zip(shape(&off))
            .map_or(0.0, |(on, off)| on - off)
    })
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

    /// ⌚: in egui's bundled emoji fonts, not in DejaVu Sans.
    const EMOJI: char = '\u{231A}';

    fn draws(ctx: &Context, font: impl Fn(&Context) -> FontId, c: char) -> bool {
        let font = font(ctx);
        ctx.fonts_mut(|f| f.has_glyph(&font, c))
    }

    #[test]
    fn a_character_dejavu_lacks_is_drawn_by_the_hosts_font() {
        let dejavu = skrifa::FontRef::new(DEJAVU_SANS).unwrap();
        use skrifa::MetadataProvider;
        assert!(dejavu.charmap().map(EMOJI).is_none());
        let ctx = Context::default();
        settled(&ctx);
        assert!(draws(&ctx, |_| FontId::proportional(12.0), EMOJI));
        assert!(draws(&ctx, |c| font_id(c, 12.0), EMOJI));
        assert!(draws(&ctx, |c| bold_font_id(c, 12.0), EMOJI));
        assert!(draws(&ctx, |c| font_id(c, 12.0), 'A'));
    }

    #[test]
    fn a_font_the_host_adds_later_is_fallen_back_to_as_well() {
        let ctx = Context::default();
        let defaults = egui::FontDefinitions::default();
        let mut defs = defaults.clone();
        defs.families
            .insert(FontFamily::Proportional, vec!["Ubuntu-Light".into()]);
        ctx.set_fonts(defs);
        settled(&ctx);
        assert!(!draws(&ctx, |c| font_id(c, 12.0), EMOJI));
        ctx.add_font(FontInsert::new(
            "host-emoji",
            (*defaults.font_data["NotoEmoji-Regular"]).clone(),
            vec![InsertFontFamily {
                family: FontFamily::Proportional,
                priority: FontPriority::Lowest,
            }],
        ));
        settled(&ctx);
        assert!(draws(&ctx, |c| font_id(c, 12.0), EMOJI));
    }

    /// Baseline row of `rasterMathText("100")` (last ink row + 1, measured on
    /// silx's image) at (dpi, point size), 32 combinations.
    #[test]
    fn the_baseline_row_follows_matplotlib_hinting() {
        let rows = [
            (96.0, 7.0, 10),
            (96.0, 8.0, 11),
            (96.0, 9.0, 12),
            (96.0, 10.0, 13),
            (96.0, 11.0, 15),
            (96.0, 12.0, 16),
            (96.0, 14.0, 19),
            (96.0, 16.0, 21),
            (101.6, 7.0, 10),
            (101.6, 8.0, 11),
            (101.6, 9.0, 13),
            (101.6, 10.0, 14),
            (101.6, 11.0, 15),
            (101.6, 12.0, 17),
            (101.6, 14.0, 20),
            (101.6, 16.0, 22),
            (120.0, 7.0, 12),
            (120.0, 8.0, 13),
            (120.0, 9.0, 15),
            (120.0, 10.0, 16),
            (120.0, 11.0, 18),
            (120.0, 12.0, 20),
            (120.0, 14.0, 23),
            (120.0, 16.0, 26),
            (144.0, 7.0, 14),
            (144.0, 8.0, 16),
            (144.0, 9.0, 18),
            (144.0, 10.0, 20),
            (144.0, 11.0, 22),
            (144.0, 12.0, 24),
            (144.0, 14.0, 27),
            (144.0, 16.0, 31),
        ];
        for (dpi, pt, base) in rows {
            let em = pt / 72.0 * dpi;
            let a = text_rows(Raster::Plain, "100", em, dpi);
            assert_eq!((a.baseline - 1e-3).ceil(), base as f32, "dpi {dpi} pt {pt}");
        }
    }

    /// `rasterMathText` of `'♥'` (outside the hinted table) measured from
    /// matplotlib's `get_text_width_height_descent`: ascent `0.7292 ppem`, no descent.
    #[test]
    fn a_plain_non_ascii_glyph_takes_its_unhinted_extents() {
        for (dpi, ppem, a) in [
            (96.0, 13.0, 9.469),
            (120.0, 17.0, 12.391),
            (144.0, 20.0, 14.578),
        ] {
            let em = 10.0 / 72.0 * dpi;
            let got = text_rows(Raster::Plain, "\u{2665}", em, dpi);
            let want = a + (1.2 * em - a) / 2.0;
            assert!(
                (got.baseline - want).abs() < 0.01,
                "ppem {ppem}: {got:?} vs {want}"
            );
        }
    }

    /// Bottom edge of `$\mathdefault{1}$` measured from silx's `rasterMathText`.
    #[test]
    fn the_mathtext_baseline_follows_the_unhinted_extents() {
        let edges = [
            (96.0, 7.0, 8.894),
            (96.0, 10.0, 12.722),
            (101.6, 10.0, 13.204),
            (101.6, 16.0, 21.408),
            (144.0, 12.0, 22.910),
            (144.0, 16.0, 30.533),
        ];
        // 120 dpi / 14 pt: the height is 17.01 px unrounded but 17.0 in
        // FreeType's 26.6 units, so mathtext rounds it up to 17 rows, not 18.
        let em = 14.0 / 72.0 * 120.0;
        let b = text_rows(Raster::Math, "1", em, 120.0);
        assert!((b.baseline - 22.5).abs() < 0.02, "{b:?}");
        for (dpi, pt, edge) in edges {
            let em = pt / 72.0 * dpi;
            let got = text_rows(Raster::Math, "1", em, dpi);
            assert!(
                (got.baseline - edge).abs() < 0.02,
                "dpi {dpi} pt {pt}: {got:?} vs {edge}"
            );
        }
        // The `0` of the user's probe: ink rows 2..12 in a 14 row image.
        let zero = text_rows(Raster::Math, "0", 10.0 / 72.0 * 101.6, 101.6);
        assert!((12.85..12.9).contains(&zero.baseline), "{zero:?}");
    }

    /// Columns of `rasterMathText` measured on silx's image, per string at
    /// 8, 10, 12, 16 pt under 96, 101.6, 120, 144 dpi (dpi-major).
    #[test]
    fn the_columns_follow_freetype_hinted_metrics() {
        let sweep: &[(Raster, &str, [u16; 16])] = &[
            (
                Raster::Math,
                "0",
                [8, 9, 11, 13, 8, 9, 11, 14, 9, 11, 13, 17, 11, 13, 15, 19],
            ),
            (
                Raster::Math,
                "1",
                [7, 9, 10, 12, 7, 9, 11, 12, 9, 11, 11, 15, 10, 11, 14, 17],
            ),
            (
                Raster::Math,
                "50",
                [
                    15, 17, 21, 27, 15, 18, 22, 28, 17, 22, 26, 33, 21, 26, 30, 39,
                ],
            ),
            (
                Raster::Math,
                "100",
                [
                    21, 26, 31, 40, 22, 27, 33, 42, 26, 32, 37, 50, 31, 37, 45, 58,
                ],
            ),
            (
                Raster::Math,
                "20",
                [
                    15, 17, 21, 27, 15, 18, 22, 28, 17, 22, 26, 34, 21, 26, 30, 39,
                ],
            ),
            (
                Raster::Math,
                "2.5",
                [
                    18, 21, 26, 33, 18, 23, 27, 35, 21, 27, 32, 42, 26, 32, 38, 49,
                ],
            ),
            (
                Raster::Math,
                "-1",
                [
                    16, 20, 24, 30, 17, 21, 25, 31, 20, 25, 28, 38, 24, 28, 34, 44,
                ],
            ),
            (
                Raster::Math,
                "1e3",
                [
                    21, 25, 30, 39, 22, 27, 32, 41, 25, 32, 37, 49, 30, 37, 44, 57,
                ],
            ),
            (
                Raster::Math,
                "0.5",
                [
                    18, 21, 26, 33, 18, 23, 27, 35, 21, 27, 32, 42, 26, 32, 38, 49,
                ],
            ),
            (
                Raster::Math,
                "999",
                [
                    21, 26, 31, 41, 22, 27, 33, 42, 26, 32, 38, 51, 31, 38, 46, 59,
                ],
            ),
            (
                Raster::Math,
                "10",
                [
                    15, 17, 21, 26, 15, 18, 22, 27, 17, 22, 25, 33, 21, 25, 29, 38,
                ],
            ),
            (
                Raster::Math,
                "5",
                [8, 9, 10, 13, 8, 9, 11, 14, 9, 11, 12, 15, 10, 12, 15, 18],
            ),
            (
                Raster::Plain,
                "label",
                [
                    28, 32, 38, 50, 28, 35, 41, 52, 32, 41, 48, 64, 38, 48, 57, 74,
                ],
            ),
            (
                Raster::Plain,
                "Ag",
                [
                    15, 18, 21, 27, 15, 19, 23, 28, 18, 23, 26, 34, 21, 26, 31, 41,
                ],
            ),
            (
                Raster::Plain,
                "xmark",
                [
                    36, 43, 53, 68, 38, 46, 55, 70, 43, 55, 64, 87, 53, 64, 77, 103,
                ],
            ),
            (
                Raster::Plain,
                "ymark",
                [
                    36, 43, 53, 68, 38, 46, 55, 70, 43, 55, 64, 87, 53, 64, 77, 103,
                ],
            ),
            (
                Raster::Plain,
                "Columns",
                [
                    49, 58, 70, 91, 50, 63, 76, 95, 58, 75, 88, 118, 70, 88, 105, 139,
                ],
            ),
            (
                Raster::Plain,
                "Rows",
                [
                    30, 35, 42, 54, 30, 37, 45, 56, 35, 45, 52, 70, 42, 52, 63, 81,
                ],
            ),
            (
                Raster::Plain,
                "Title",
                [
                    24, 29, 34, 46, 24, 31, 38, 47, 29, 38, 44, 59, 34, 44, 52, 69,
                ],
            ),
            (
                Raster::Plain,
                "Time (s)",
                [
                    46, 54, 65, 85, 46, 57, 69, 88, 54, 69, 80, 111, 65, 80, 98, 129,
                ],
            ),
            (
                Raster::Plain,
                "Intensity",
                [
                    49, 58, 69, 90, 49, 61, 76, 96, 58, 75, 89, 118, 69, 89, 104, 138,
                ],
            ),
            (
                Raster::Plain,
                "x",
                [8, 9, 10, 13, 8, 9, 11, 14, 9, 11, 13, 17, 10, 13, 15, 19],
            ),
        ];
        for (raster, text, widths) in sweep {
            let mut got = Vec::new();
            for dpi in [96.0, 101.6, 120.0, 144.0] {
                for pt in [8.0, 10.0, 12.0, 16.0] {
                    let w = text_columns(*raster, text, pt / 72.0 * dpi, dpi)
                        .unwrap()
                        .width;
                    got.push(w as u16);
                }
            }
            assert_eq!(&got, widths, "{text:?}");
        }
    }

    /// Single letters, plain text, at 8, 10, 12, 16 pt under 96, 101.6, 120,
    /// 144 dpi (dpi-major), measured on silx's image: the last column of
    /// round and diagonal tips alike comes from the hinted outline.
    #[test]
    fn the_last_column_of_a_letter_follows_the_hinted_outline() {
        let letters: &[(char, [u16; 16])] = &[
            (
                'a',
                [7, 8, 10, 12, 7, 9, 10, 13, 8, 10, 12, 16, 10, 12, 14, 18],
            ),
            (
                'b',
                [8, 9, 11, 14, 8, 10, 11, 13, 9, 11, 13, 16, 11, 13, 14, 19],
            ),
            (
                'c',
                [7, 8, 9, 12, 7, 8, 10, 12, 8, 10, 11, 15, 9, 11, 13, 17],
            ),
            (
                'd',
                [7, 9, 10, 13, 7, 9, 11, 13, 9, 11, 12, 16, 10, 12, 15, 19],
            ),
            (
                'e',
                [8, 9, 10, 13, 8, 9, 11, 14, 9, 11, 13, 17, 10, 13, 15, 19],
            ),
            ('f', [6, 6, 7, 9, 6, 7, 8, 10, 6, 8, 9, 12, 7, 9, 10, 13]),
            (
                'g',
                [7, 9, 10, 13, 7, 9, 11, 13, 9, 11, 12, 16, 10, 12, 15, 19],
            ),
            (
                'h',
                [8, 9, 10, 13, 8, 9, 11, 13, 9, 11, 12, 15, 10, 12, 14, 18],
            ),
            ('i', [4, 4, 4, 5, 4, 4, 5, 5, 4, 5, 5, 5, 4, 5, 5, 5]),
            ('j', [4, 4, 4, 5, 4, 4, 5, 6, 4, 5, 5, 6, 4, 5, 6, 7]),
            (
                'k',
                [8, 9, 11, 14, 8, 9, 11, 13, 9, 11, 13, 16, 11, 13, 14, 19],
            ),
            ('l', [4, 4, 4, 5, 4, 4, 5, 5, 4, 5, 5, 5, 4, 5, 5, 5]),
            (
                'm',
                [
                    11, 13, 16, 20, 11, 14, 17, 20, 13, 17, 19, 24, 16, 19, 22, 29,
                ],
            ),
            (
                'n',
                [8, 9, 10, 13, 8, 9, 11, 13, 9, 11, 12, 15, 10, 12, 14, 18],
            ),
            (
                'o',
                [8, 9, 10, 13, 8, 9, 11, 14, 9, 11, 13, 17, 10, 13, 15, 19],
            ),
            (
                'p',
                [8, 9, 11, 14, 8, 10, 11, 13, 9, 11, 13, 16, 11, 13, 14, 19],
            ),
            (
                'q',
                [7, 9, 10, 13, 7, 9, 11, 13, 9, 11, 12, 16, 10, 12, 15, 19],
            ),
            ('r', [6, 7, 8, 10, 6, 7, 8, 10, 7, 8, 10, 12, 8, 10, 10, 14]),
            (
                's',
                [7, 8, 9, 11, 7, 8, 10, 12, 8, 9, 11, 14, 9, 11, 13, 17],
            ),
            ('t', [6, 6, 7, 9, 6, 7, 8, 10, 6, 8, 9, 11, 7, 9, 10, 13]),
            (
                'u',
                [7, 9, 10, 13, 7, 9, 11, 13, 9, 11, 12, 15, 10, 12, 14, 18],
            ),
            (
                'v',
                [8, 9, 10, 13, 8, 9, 11, 14, 9, 11, 13, 17, 10, 13, 15, 19],
            ),
            (
                'w',
                [
                    10, 12, 14, 18, 10, 12, 15, 19, 12, 15, 17, 22, 14, 17, 20, 26,
                ],
            ),
            (
                'x',
                [8, 9, 10, 13, 8, 9, 11, 14, 9, 11, 13, 17, 10, 13, 15, 19],
            ),
            (
                'y',
                [8, 9, 10, 13, 8, 9, 11, 14, 9, 11, 13, 17, 10, 13, 15, 19],
            ),
            (
                'z',
                [7, 8, 9, 12, 7, 8, 10, 12, 8, 10, 11, 15, 9, 11, 13, 17],
            ),
            (
                'A',
                [9, 10, 12, 16, 9, 11, 13, 16, 10, 13, 15, 20, 12, 15, 18, 23],
            ),
            (
                'B',
                [8, 9, 11, 13, 8, 10, 12, 14, 9, 12, 14, 17, 11, 14, 15, 19],
            ),
            (
                'C',
                [9, 10, 12, 15, 9, 11, 12, 16, 10, 12, 14, 19, 12, 14, 17, 22],
            ),
            (
                'D',
                [9, 11, 13, 15, 9, 11, 14, 16, 11, 14, 16, 20, 13, 16, 18, 22],
            ),
            (
                'E',
                [8, 9, 11, 12, 8, 9, 11, 13, 9, 11, 13, 16, 11, 13, 14, 18],
            ),
            (
                'F',
                [7, 8, 10, 11, 7, 9, 10, 12, 8, 10, 12, 14, 10, 12, 13, 16],
            ),
            (
                'G',
                [9, 10, 13, 16, 9, 11, 13, 17, 10, 13, 15, 20, 13, 15, 18, 24],
            ),
            (
                'H',
                [9, 10, 12, 14, 9, 11, 13, 15, 10, 13, 15, 18, 12, 15, 16, 20],
            ),
            ('I', [4, 4, 5, 5, 4, 4, 5, 5, 4, 5, 5, 6, 5, 5, 5, 6]),
            ('J', [4, 4, 5, 6, 4, 4, 5, 6, 4, 5, 5, 7, 5, 5, 6, 8]),
            (
                'K',
                [9, 10, 12, 15, 9, 11, 13, 15, 10, 13, 15, 19, 12, 15, 17, 21],
            ),
            (
                'L',
                [8, 9, 10, 12, 8, 9, 11, 13, 9, 11, 13, 15, 10, 13, 14, 17],
            ),
            (
                'M',
                [
                    10, 11, 14, 17, 10, 12, 14, 17, 11, 14, 17, 21, 14, 17, 19, 24,
                ],
            ),
            (
                'N',
                [9, 10, 12, 14, 9, 11, 13, 15, 10, 13, 14, 18, 12, 14, 16, 20],
            ),
            (
                'O',
                [
                    10, 11, 13, 17, 10, 12, 14, 18, 11, 14, 16, 21, 13, 16, 19, 25,
                ],
            ),
            (
                'P',
                [8, 9, 11, 12, 8, 9, 11, 13, 9, 11, 13, 16, 11, 13, 14, 18],
            ),
            (
                'Q',
                [
                    10, 11, 13, 17, 10, 12, 14, 18, 11, 14, 16, 21, 13, 16, 19, 25,
                ],
            ),
            (
                'R',
                [9, 10, 12, 14, 9, 11, 13, 15, 10, 13, 15, 18, 12, 15, 16, 21],
            ),
            (
                'S',
                [8, 9, 11, 14, 8, 10, 11, 14, 9, 11, 13, 17, 11, 13, 15, 19],
            ),
            (
                'T',
                [8, 9, 11, 14, 8, 10, 12, 15, 9, 12, 14, 18, 11, 14, 16, 21],
            ),
            (
                'U',
                [9, 10, 12, 15, 9, 11, 12, 16, 10, 12, 14, 18, 12, 14, 16, 21],
            ),
            (
                'V',
                [9, 10, 12, 16, 9, 11, 13, 16, 10, 13, 15, 20, 12, 15, 18, 23],
            ),
            (
                'W',
                [
                    12, 14, 17, 22, 12, 15, 18, 22, 14, 18, 21, 27, 17, 21, 24, 32,
                ],
            ),
            (
                'X',
                [9, 10, 12, 15, 9, 11, 13, 16, 10, 13, 15, 19, 12, 15, 17, 22],
            ),
            (
                'Y',
                [8, 9, 11, 14, 8, 10, 12, 15, 9, 12, 14, 18, 11, 14, 16, 21],
            ),
            (
                'Z',
                [9, 10, 12, 15, 9, 10, 12, 16, 10, 12, 14, 19, 12, 14, 17, 22],
            ),
        ];
        for (letter, widths) in letters {
            let mut got = Vec::new();
            for dpi in [96.0, 101.6, 120.0, 144.0] {
                for pt in [8.0, 10.0, 12.0, 16.0] {
                    let text = letter.to_string();
                    let c = text_columns(Raster::Plain, &text, pt / 72.0 * dpi, dpi).unwrap();
                    got.push(c.width as u16);
                }
            }
            assert_eq!(&got, widths, "{letter}");
        }
    }

    /// `rasterMathText` images made by matplotlib 3.11.2 at 101.6 dpi, 10 pt:
    /// size, columns left of the ink, and the coverage summed along each row.
    #[test]
    fn glyph_images_match_matplotlibs_hinted_rasterisation() {
        type Case = (Raster, &'static str, usize, usize, usize, &'static [u32]);
        let cases: [Case; 3] = [
            (
                Raster::Plain,
                "Image z=0",
                77,
                1,
                16,
                &[
                    0, 13, 1236, 1278, 7843, 7297, 4223, 6247, 6359, 4264, 5390, 6770, 334, 662,
                    827, 0,
                ],
            ),
            (
                Raster::Math,
                "100",
                27,
                1,
                14,
                &[
                    0, 0, 117, 2641, 2190, 1796, 1772, 1777, 1785, 1771, 1805, 2302, 2725, 0,
                ],
            ),
            (
                Raster::Math,
                "0.5",
                23,
                0,
                14,
                &[
                    0, 0, 208, 2207, 1123, 1078, 1860, 1294, 1079, 1070, 1158, 2123, 1784, 0,
                ],
            ),
        ];
        let em = 10.0 * 101.6 / 72.0;
        for (raster, text, width, ink_x, height, sums) in cases {
            let baseline = f64::from(text_rows(raster, text, em, 101.6).baseline);
            let img = glyph_image(raster, text, em, 101.6, (0.0, baseline)).expect(text);
            assert_eq!(
                (img.width, img.height, img.ink_x),
                (width, height, ink_x),
                "{text}"
            );
            for (r, want) in sums.iter().enumerate() {
                let got: u32 = img.coverage[r * img.width..(r + 1) * img.width]
                    .iter()
                    .map(|&v| u32::from(v))
                    .sum();
                assert!(got.abs_diff(*want) <= 60, "{text} row {r}: {got} vs {want}");
            }
        }
    }

    /// mathtext's layout of silx's offset texts (`MathTextParser("path")`,
    /// matplotlib 3.11.2, the order&offset font at 11 pt, 96 dpi): each
    /// glyph's character, face, superscript, pen and rise.
    #[test]
    fn offset_texts_are_laid_out_as_mathtext_does() {
        use crate::core::tick_format::TickOffset;
        type Glyph = (char, bool, bool, f64, f64);
        let cases: &[(i32, f64, &[Glyph])] = &[
            (
                -12,
                0.0,
                &[
                    ('×', false, false, 0.0000, 0.0000),
                    ('1', true, false, 12.2934, 0.0000),
                    ('0', true, false, 22.5021, 0.0000),
                    ('−', true, true, 32.8512, 6.0573),
                    ('1', true, true, 41.4566, 6.0573),
                    ('2', true, true, 48.6027, 6.0573),
                ],
            ),
            (
                -9,
                0.0,
                &[
                    ('×', false, false, 0.0000, 0.0000),
                    ('1', true, false, 12.2934, 0.0000),
                    ('0', true, false, 22.5021, 0.0000),
                    ('−', true, true, 32.8512, 6.0573),
                    ('9', true, true, 41.4566, 6.0573),
                ],
            ),
            (
                -6,
                0.0,
                &[
                    ('×', false, false, 0.0000, 0.0000),
                    ('1', true, false, 12.2934, 0.0000),
                    ('0', true, false, 22.5021, 0.0000),
                    ('−', true, true, 32.8512, 6.0573),
                    ('6', true, true, 41.4566, 6.0573),
                ],
            ),
            (
                -5,
                0.0,
                &[
                    ('×', false, false, 0.0000, 0.0000),
                    ('1', true, false, 12.2934, 0.0000),
                    ('0', true, false, 22.5021, 0.0000),
                    ('−', true, true, 32.8512, 6.0573),
                    ('5', true, true, 41.4566, 6.0573),
                ],
            ),
            (
                6,
                0.0,
                &[
                    ('×', false, false, 0.0000, 0.0000),
                    ('1', true, false, 12.2934, 0.0000),
                    ('0', true, false, 22.5021, 0.0000),
                    ('6', true, true, 32.8512, 6.0573),
                ],
            ),
            (
                9,
                0.0,
                &[
                    ('×', false, false, 0.0000, 0.0000),
                    ('1', true, false, 12.2934, 0.0000),
                    ('0', true, false, 22.5021, 0.0000),
                    ('9', true, true, 32.8512, 6.0573),
                ],
            ),
            (
                12,
                0.0,
                &[
                    ('×', false, false, 0.0000, 0.0000),
                    ('1', true, false, 12.2934, 0.0000),
                    ('0', true, false, 22.5021, 0.0000),
                    ('1', true, true, 32.8512, 6.0573),
                    ('2', true, true, 39.9973, 6.0573),
                ],
            ),
            (
                -10,
                0.0,
                &[
                    ('×', false, false, 0.0000, 0.0000),
                    ('1', true, false, 12.2934, 0.0000),
                    ('0', true, false, 22.5021, 0.0000),
                    ('−', true, true, 32.8512, 6.0573),
                    ('1', true, true, 41.4566, 6.0573),
                    ('0', true, true, 48.6027, 6.0573),
                ],
            ),
            (
                0,
                1000000.0,
                &[
                    ('+', true, false, 0.0000, 0.0000),
                    ('1', true, false, 12.2934, 0.0000),
                    ('0', true, false, 22.5021, 0.0000),
                    ('6', true, true, 32.8512, 6.0573),
                ],
            ),
            (
                0,
                -1000000.0,
                &[
                    ('−', true, false, 0.0000, 0.0000),
                    ('1', true, false, 12.2934, 0.0000),
                    ('×', true, false, 25.3606, 0.0000),
                    ('1', true, false, 40.5124, 0.0000),
                    ('0', true, false, 50.7211, 0.0000),
                    ('6', true, true, 61.0702, 6.0573),
                ],
            ),
            (
                0,
                1000.0,
                &[
                    ('+', true, false, 0.0000, 0.0000),
                    ('1', true, false, 12.2934, 0.0000),
                    ('0', true, false, 22.5021, 0.0000),
                    ('3', true, true, 32.8512, 6.0573),
                ],
            ),
            (
                -6,
                0.5,
                &[
                    ('×', false, false, 0.0000, 0.0000),
                    ('1', true, false, 12.2934, 0.0000),
                    ('0', true, false, 22.5021, 0.0000),
                    ('−', true, true, 32.8512, 6.0573),
                    ('6', true, true, 41.4566, 6.0573),
                    ('+', true, false, 49.0037, 0.0000),
                    ('5', true, false, 61.2972, 0.0000),
                    ('×', true, false, 74.3643, 0.0000),
                    ('1', true, false, 89.5162, 0.0000),
                    ('0', true, false, 99.7249, 0.0000),
                    ('−', true, true, 110.0740, 6.0573),
                    ('1', true, true, 118.6794, 6.0573),
                ],
            ),
            (
                0,
                123456.0,
                &[
                    ('+', true, false, 0.0000, 0.0000),
                    ('1', true, false, 12.2934, 0.0000),
                    ('.', true, false, 22.5021, 0.0000),
                    ('2', true, false, 28.0757, 0.0000),
                    ('3', true, false, 38.2844, 0.0000),
                    ('4', true, false, 48.4931, 0.0000),
                    ('5', true, false, 58.7019, 0.0000),
                    ('6', true, false, 68.9106, 0.0000),
                    ('×', true, false, 81.9777, 0.0000),
                    ('1', true, false, 97.1296, 0.0000),
                    ('0', true, false, 107.3383, 0.0000),
                    ('5', true, true, 117.6874, 6.0573),
                ],
            ),
            (
                -7,
                0.0,
                &[
                    ('×', false, false, 0.0000, 0.0000),
                    ('1', true, false, 12.2934, 0.0000),
                    ('0', true, false, 22.5021, 0.0000),
                    ('−', true, true, 32.8512, 6.0573),
                    ('7', true, true, 41.4566, 6.0573),
                ],
            ),
            (
                0,
                100000.0,
                &[
                    ('+', true, false, 0.0000, 0.0000),
                    ('1', true, false, 12.2934, 0.0000),
                    ('0', true, false, 22.5021, 0.0000),
                    ('5', true, true, 32.8512, 6.0573),
                ],
            ),
            (
                0,
                1000000000000.0,
                &[
                    ('+', true, false, 0.0000, 0.0000),
                    ('1', true, false, 12.2934, 0.0000),
                    ('0', true, false, 22.5021, 0.0000),
                    ('1', true, true, 32.8512, 6.0573),
                    ('2', true, true, 39.9973, 6.0573),
                ],
            ),
        ];
        let em = 11.0 * 96.0 / 72.0;
        for &(order, offset, want) in cases {
            let text = TickOffset { order, offset }.text();
            let got = math_layout(&text, em, 96.0).unwrap();
            assert_eq!(text.len(), want.len(), "{order} {offset}");
            for ((m, (x, rise)), &(c, bold, script, wx, wrise)) in text.iter().zip(got).zip(want) {
                assert_eq!(
                    (m.c, m.bold, m.script),
                    (c, bold, script),
                    "{order} {offset}"
                );
                assert!(
                    (x - wx).abs() < 1e-3 && (rise - wrise).abs() < 1e-3,
                    "{order} {offset} {c}: ({x}, {rise}) vs ({wx}, {wrise})"
                );
            }
        }
    }

    /// silx's `rasterMathText` images of offset texts in its order&offset
    /// font (matplotlib 3.11.2, 11 pt, 96 dpi): size, columns left of the ink,
    /// and the coverage summed along each row.
    #[test]
    fn offset_images_match_matplotlibs_rasterisation() {
        use crate::core::tick_format::TickOffset;
        type Case = (i32, f64, usize, usize, usize, &'static [u32]);
        let cases: &[Case] = &[
            (
                12,
                0.0,
                47,
                1,
                16,
                &[
                    0, 124, 1932, 972, 3038, 3245, 3491, 4056, 5442, 2820, 2819, 2945, 2859, 2444,
                    2933, 0,
                ],
            ),
            (
                -5,
                0.0,
                48,
                1,
                16,
                &[
                    0, 242, 1029, 629, 3577, 3920, 3107, 3632, 3827, 2764, 2870, 2934, 2843, 2527,
                    2455, 0,
                ],
            ),
            (
                0,
                1000100.0,
                115,
                1,
                16,
                &[
                    0, 52, 923, 512, 8531, 9322, 9100, 10149, 10164, 11265, 10801, 9108, 9562,
                    9464, 11174, 0,
                ],
            ),
            (
                3,
                1000000.0,
                80,
                1,
                16,
                &[
                    0, 92, 1978, 967, 5824, 6755, 6361, 6971, 7289, 7327, 7287, 5440, 5273, 4827,
                    6305, 0,
                ],
            ),
        ];
        let em = 11.0 * 96.0 / 72.0;
        for &(order, offset, width, ink_x, height, sums) in cases {
            let img = math_image(&TickOffset { order, offset }.text(), em, 96.0).unwrap();
            assert_eq!(
                (img.width, img.height, img.ink_x),
                (width, height, ink_x),
                "{order} {offset}"
            );
            for (r, want) in sums.iter().enumerate() {
                let got: u32 = img.coverage[r * img.width..(r + 1) * img.width]
                    .iter()
                    .map(|&v| u32::from(v))
                    .sum();
                assert!(
                    got.abs_diff(*want) <= 60,
                    "{order} {offset} row {r}: {got} vs {want}"
                );
            }
        }
    }
}
