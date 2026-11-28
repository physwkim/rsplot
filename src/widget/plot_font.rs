//! The font silx's OpenGL backend draws all plot text in: DejaVu Sans 10 pt
//! (`BackendOpenGL.getDefaultFont`, BackendOpenGL.py:1187, which loads matplotlib's
//! `sans-serif` file `DejaVuSans.ttf`). Bundled with its licence under
//! `assets/fonts/` and registered additively into its own named family, so the
//! application's own `FontDefinitions` are never replaced.

use egui::epaint::text::{FontInsert, FontPriority, InsertFontFamily};
use egui::{Context, FontData, FontFamily, FontId};

const FAMILY_NAME: &str = "rsplot-dejavu-sans";
pub(crate) const DEJAVU_SANS: &[u8] = include_bytes!("../../assets/fonts/DejaVuSans.ttf");

/// The named family holding DejaVu Sans.
pub(crate) fn family() -> FontFamily {
    FontFamily::Name(FAMILY_NAME.into())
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
    ctx.add_font(FontInsert::new(
        FAMILY_NAME,
        FontData::from_static(DEJAVU_SANS),
        vec![InsertFontFamily {
            family: family(),
            priority: FontPriority::Highest,
        }],
    ));
    ctx.request_repaint();
    FontId::proportional(size)
}
