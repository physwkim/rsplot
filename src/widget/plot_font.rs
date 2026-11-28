//! The font silx's OpenGL backend draws all plot text in: DejaVu Sans 10 pt
//! (`BackendOpenGL.getDefaultFont`, BackendOpenGL.py:1187, which loads matplotlib's
//! `sans-serif` file `DejaVuSans.ttf`). Bundled with its licence under
//! `assets/fonts/` and registered additively into its own named family, so the
//! application's own `FontDefinitions` are never replaced.

use egui::epaint::text::{FontInsert, FontPriority, InsertFontFamily};
use egui::{Context, FontData, FontFamily, FontId};

const FAMILY_NAME: &str = "rsplot-dejavu-sans";
const BOLD_FAMILY_NAME: &str = "rsplot-dejavu-sans-bold";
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
    for (name, data, family) in [
        (FAMILY_NAME, DEJAVU_SANS, family()),
        (BOLD_FAMILY_NAME, DEJAVU_SANS_BOLD, bold_family()),
    ] {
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
