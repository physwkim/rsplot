//! silx toolbar icons (`silx/resources/gui/icons/*.svg`, MIT, ESRF — see
//! `assets/silx-icons/LICENSE`), rasterized with resvg into egui textures.
//!
//! Toolbar variant → silx icon (silx action):
//! Select `normal` (pointer arrow) · Home `zoom-original` (ResetZoomAction) · Zoom `zoom` · Pan `pan` ·
//! Cursor `crosshair` · Grid `plot-grid` · ShowAxis `axis` ·
//! Aspect `shape-circle-solid` off / `shape-ellipse-solid` on ·
//! LogX `plot-xlog` · LogY `plot-ylog` (PlotWindow) ·
//! ScaleX `xscale-linear`/`-log`/`-asinh` · ScaleY `yscale-linear`/`-log`/`-asinh` ·
//! InvertX `plot-xright` normal / `plot-xleft` inverted ·
//! InvertY `plot-yup` normal / `plot-ydown` inverted ·
//! CurveStyle `plot-toggle-points` · ZoomIn `zoom-in` · ZoomOut `zoom-out` ·
//! ZoomBack `zoom-back` · Save `document-save` · Copy `edit-copy` ·
//! Print `document-print` · AutoscaleX `plot-xauto` · AutoscaleY `plot-yauto` ·
//! MedianFilter `median-filter` · PixelHistogram `pixel-intensities` ·
//! ColormapDialog display mode `colormap-range` / `colormap-histogram`.
//!
//! States follow Qt/silx: checked is a background highlight drawn by the
//! button, not the icon; disabled is [`IconMode::Disabled`], a port of Qt's
//! `QCommonStyle::generatedIconPixmap(Disabled)`. Logical icon size is 24 px
//! (Qt Fusion `PM_ToolBarIconSize` and `QToolBar().iconSize()`, verified on
//! PySide6; silx toolbars never call `setIconSize`).
//!
//! Rasterized per (name, pixel size, dark) and cached in `ctx` memory; no
//! global egui loader is installed. Dark mode mirrors silx's `_SvgIconEngine`,
//! which adds `class="dark"` to the root so the icon's `.dark *` CSS applies.

mod cosmetic_stroker;
pub(crate) mod fusion_paint;
mod gray_raster;
mod qstroker;
mod svg_filter;
mod svg_gradient;
mod svg_paint;

use std::sync::Arc;

use egui::{Color32, ColorImage, Context, Rect, TextureHandle, TextureOptions, Ui, pos2, vec2};

macro_rules! icon_table {
    ($($name:literal),* $(,)?) => {
        const ICONS: &[(&str, &str)] = &[
            $(($name, include_str!(concat!("../../assets/silx-icons/", $name, ".svg")))),*
        ];
    };
}

icon_table!(
    "mdi6-menu",
    "compare-align-auto",
    "compare-align-center",
    "compare-align-origin",
    "compare-align-stretch",
    "compare-keypoints",
    "compare-mode-a-minus-b",
    "compare-mode-a",
    "compare-mode-b",
    "compare-mode-hline",
    "compare-mode-rb-channel",
    "compare-mode-rbneg-channel",
    "compare-mode-vline",
    "normal",
    "zoom-original",
    "zoom",
    "pan",
    "shape-rectangle",
    "shape-ellipse",
    "shape-polygon",
    "crosshair",
    "plot-grid",
    "axis",
    "shape-circle-solid",
    "shape-ellipse-solid",
    "plot-xlog",
    "plot-ylog",
    "xscale-linear",
    "xscale-log",
    "xscale-asinh",
    "yscale-linear",
    "yscale-log",
    "yscale-asinh",
    "plot-xleft",
    "plot-xright",
    "plot-yup",
    "plot-ydown",
    "plot-toggle-points",
    "eye",
    "plot-symbols",
    "zoom-in",
    "zoom-out",
    "zoom-back",
    "document-save",
    "edit-copy",
    "document-print",
    "plot-xauto",
    "plot-yauto",
    "median-filter",
    "pixel-intensities",
    "shape-horizontal",
    "shape-vertical",
    "shape-diagonal",
    "shape-cross",
    "profile-clear",
    "shape-diagonal-directed",
    "slice-horizontal",
    "slice-vertical",
    "slice-cross",
    "profile1D",
    "profile2D",
    "colorbar",
    "colormap",
    "aggregation-mode",
    "image-mask",
    "plot-roi",
    "math-fit",
    "math-mean",
    "math-sigma",
    "math-amplitude",
    "math-square-amplitude",
    "math-phase",
    "math-real",
    "math-imaginary",
    "math-phase-color",
    "math-phase-color-log",
    "draw-pencil",
    "first",
    "previous",
    "next",
    "last",
    "remove",
    "add-shape-rectangle",
    "add-range-horizontal",
    "add-shape-point",
    "add-shape-cross",
    "add-shape-diagonal",
    "add-shape-circle",
    "add-shape-ellipse",
    "add-shape-arc",
    "add-shape-rotated-rectangle",
    "add-shape-horizontal",
    "add-shape-vertical",
    "add-shape-polygon",
    "add-shape-unknown",
    "scale-auto",
    "scale-fixed",
    "camera",
    "ruler",
    "mask-invert",
    "mask-clear",
    "mask-clear-all",
    "mask-undo",
    "view-refresh",
    "mask-redo",
    "document-open",
    "plot-roi-below",
    "plot-roi-between",
    "plot-roi-above",
    "cube-front",
    "cube-bottom",
    "cube-left",
    "arrow-keys",
    "side-histograms",
    "colormap-range",
    "colormap-histogram",
    "colormap-norm-linear",
    "colormap-norm-gamma",
    "colormap-norm-arcsinh",
    "colormap-norm-log",
    "colormap-norm-sqrt",
    "dialog-close",
    "dialog-reset",
    "toolbar-ext-h",
    "toolbar-ext-h-flipped",
    "stats-active-items",
    "stats-visible-data",
    "stats-whole-data",
    "stats-whole-items",
    "add",
    "rm",
);

pub(crate) fn svg_source(name: &str) -> Option<&'static str> {
    ICONS.iter().find(|(n, _)| *n == name).map(|(_, s)| *s)
}

/// Rasterize `name` into a `px`×`px` premultiplied-alpha image.
/// Icon rendering mode (Qt `QIcon::Mode`, the subset a toolbar needs).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum IconMode {
    Normal,
    Disabled,
}

/// Qt's `qGray`.
fn qt_gray(r: u8, g: u8, b: u8) -> i32 {
    (r as i32 * 11 + g as i32 * 16 + b as i32 * 5) / 32
}

/// One pixel of Qt's `QCommonStyle::generatedIconPixmap(Disabled)`: a
/// black → `bg` → white ramp indexed by the pixel's gray. The ramp offset
/// comes from the background's own intensity (weights 77/150/28, not
/// `qGray`), raised for saturated backgrounds and lowered for dark ones.
fn disabled_rgb(bg: [u8; 3], gray: i32) -> [u8; 3] {
    let [r, g, b] = bg.map(i32::from);
    let mut intensity = (77 * r + 150 * g + 28 * b) / 255;
    let f = 191;
    if (r - f > g && r - f > b) || (g - f > r && g - f > b) || (b - f > r && b - f > g) {
        intensity = (intensity + 91).min(255);
    } else if intensity <= 128 {
        intensity -= 51;
    }
    let ci = (gray / 3 + (130 - intensity / 3)).clamp(0, 255) as usize;
    let ramp = |c: u8| -> u8 {
        let c = c as usize;
        if ci < 128 {
            ((c * (ci << 1)) >> 8) as u8
        } else {
            (c + ((ci - 128) << 1)).min(255) as u8
        }
    };
    [ramp(bg[0]), ramp(bg[1]), ramp(bg[2])]
}

/// The SVG options of every icon on a host without a font of its own: text
/// resolves against the bundled DejaVu Sans only, so the glyphs do not depend on
/// the installed fonts.
fn icon_options() -> &'static resvg::usvg::Options<'static> {
    static OPTIONS: std::sync::OnceLock<resvg::usvg::Options<'static>> = std::sync::OnceLock::new();
    OPTIONS.get_or_init(|| {
        let mut options = resvg::usvg::Options::default();
        let db = options.fontdb_mut();
        db.load_font_data(super::plot_font::DEJAVU_SANS.to_vec());
        db.load_font_data(super::plot_font::DEJAVU_SANS_BOLD.to_vec());
        const FAMILY: &str = "DejaVu Sans";
        db.set_serif_family(FAMILY);
        db.set_sans_serif_family(FAMILY);
        db.set_cursive_family(FAMILY);
        db.set_fantasy_family(FAMILY);
        db.set_monospace_family(FAMILY);
        options.font_family = FAMILY.to_owned();
        options
    })
}

/// The host's desktop font, regular and bold: its proportional face and the
/// face it defines as [`plot_font::BOLD_FAMILY_NAME`](super::plot_font), or
/// `None` while that family is absent or rsplot's own.
type HostFaces = [Arc<egui::FontData>; 2];

fn host_faces(ctx: &Context) -> Option<HostFaces> {
    ctx.fonts(|fonts| {
        let definitions = fonts.definitions();
        let first = |family: &egui::FontFamily| definitions.families.get(family)?.first();
        let bold = first(&super::plot_font::bold_family())?;
        if bold == super::plot_font::BOLD_FAMILY_NAME {
            return None;
        }
        let regular = first(&egui::FontFamily::Proportional)?;
        let data = |name: &String| definitions.font_data.get(name).cloned();
        Some([data(regular)?, data(bold)?])
    })
}

struct FaceBytes(Arc<egui::FontData>);

impl AsRef<[u8]> for FaceBytes {
    fn as_ref(&self) -> &[u8] {
        self.0.bytes()
    }
}

/// `QSvgRenderer` hands an SVG's families to the host's font matching
/// (`qsvghandler.cpp:1090-1094`, `qsvgstyle.cpp:185-220`), where every family
/// the icons name resolves to the desktop sans; only the weight picks the face.
fn host_options(faces: &HostFaces) -> Option<resvg::usvg::Options<'static>> {
    use resvg::usvg::fontdb;
    let mut options = resvg::usvg::Options::default();
    let db = options.fontdb_mut();
    let mut load = |face: &Arc<egui::FontData>| {
        let source = fontdb::Source::Binary(Arc::new(FaceBytes(face.clone())));
        db.load_font_source(source)
            .get(face.index as usize)
            .copied()
    };
    let (regular, bold) = (load(&faces[0])?, load(&faces[1])?);
    options.font_resolver.select_font = Box::new(move |font, _| {
        let semibold = fontdb::Weight::SEMIBOLD.0;
        Some(if font.weight() >= semibold {
            bold
        } else {
            regular
        })
    });
    Some(options)
}

fn rasterize(
    name: &str,
    px: u32,
    dark: bool,
    mode: IconMode,
    bg: [u8; 3],
    options: &resvg::usvg::Options<'_>,
) -> Option<ColorImage> {
    let src = svg_source(name)?;
    let src = if dark {
        src.replacen("<svg", "<svg class=\"dark\"", 1)
    } else {
        src.to_owned()
    };
    let tree = resvg::usvg::Tree::from_str(&src, options).ok()?;
    let mut pixmap = resvg::tiny_skia::Pixmap::new(px, px)?;
    let size = tree.size();
    let scale = (px as f32 / size.width()).min(px as f32 / size.height());
    svg_paint::paint(&tree, scale, &mut pixmap);
    let pixels = pixmap
        .pixels()
        .iter()
        .map(|p| {
            let c = p.demultiply();
            let (r, g, b, a) = (c.red(), c.green(), c.blue(), c.alpha());
            match mode {
                IconMode::Normal => {
                    Color32::from_rgba_premultiplied(p.red(), p.green(), p.blue(), p.alpha())
                }
                IconMode::Disabled => {
                    let [r, g, b] = disabled_rgb(bg, qt_gray(r, g, b));
                    Color32::from_rgba_unmultiplied(r, g, b, a)
                }
            }
        })
        .collect();
    Some(ColorImage::new([px as usize, px as usize], pixels))
}

fn texture(
    ctx: &Context,
    name: &'static str,
    px: u32,
    dark: bool,
    mode: IconMode,
    bg: [u8; 3],
) -> Option<TextureHandle> {
    let faces = host_faces(ctx);
    // The entry holds the faces, so their addresses name them while it lives.
    let key = faces.as_ref().map(|f| f.each_ref().map(Arc::as_ptr));
    let key = key.map(|f| f.map(|p| p as usize));
    let id = egui::Id::unique(("rsplot_silx_icon", name, px, dark, mode, bg, key));
    type Entry = (TextureHandle, Option<HostFaces>);
    if let Some((t, _)) = ctx.data(|d| d.get_temp::<Entry>(id)) {
        return Some(t);
    }
    let host = faces.as_ref().and_then(host_options);
    let options = host.as_ref().unwrap_or_else(|| icon_options());
    let image = rasterize(name, px, dark, mode, bg, options)?;
    let t = ctx.load_texture(
        format!("silx-icon:{name}:{px}"),
        image,
        TextureOptions::LINEAR,
    );
    ctx.data_mut(|d| d.insert_temp::<Entry>(id, (t.clone(), faces)));
    Some(t)
}

/// Paint silx icon `name` centred in `rect`, as a square on the physical pixel
/// grid so it is 1:1 at any pixels-per-point. Returns `false` if `name` is
/// unknown or fails to rasterize (nothing painted).
pub(crate) fn paint_icon(ui: &Ui, rect: Rect, name: &'static str, mode: IconMode) -> bool {
    let ppp = ui.ctx().pixels_per_point();
    let px = (rect.width().min(rect.height()) * ppp).floor().max(1.0) as u32;
    if name == "mdi6-menu" {
        paint_menu_glyph(ui, rect, px, mode);
        return true;
    }
    let dark = ui.visuals().dark_mode;
    let bg = ui.visuals().panel_fill.to_array();
    let bg = [bg[0], bg[1], bg[2]];
    let Some(tex) = texture(ui.ctx(), name, px, dark, mode, bg) else {
        return false;
    };
    let side = px as f32 / ppp;
    let min = rect.center() - vec2(side, side) * 0.5;
    // Snap the top-left to the pixel grid.
    let min = pos2((min.x * ppp).round() / ppp, (min.y * ppp).round() / ppp);
    ui.painter().image(
        tex.id(),
        Rect::from_min_size(min, vec2(side, side)),
        Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
        Color32::WHITE,
    );
    true
}

/// silx's `mdi6.menu` icon is a `qtawesome` font glyph; its coverage is
/// computed as FreeType rasterises it ([`fusion_paint::menu_glyph`]) and painted
/// as one alpha quad per device pixel in the text colour.
fn paint_menu_glyph(ui: &Ui, rect: Rect, px: u32, mode: IconMode) {
    let ppp = ui.ctx().pixels_per_point();
    let side = px as f32 / ppp;
    let min = rect.center() - vec2(side, side) * 0.5;
    let min = pos2((min.x * ppp).round() / ppp, (min.y * ppp).round() / ppp);
    let color = fusion_text_color(ui, mode != IconMode::Disabled);
    let mut mesh = egui::Mesh::default();
    for (x, y, coverage) in fusion_paint::menu_glyph(px) {
        let at = min + vec2(x as f32, y as f32) / ppp;
        let alpha = u32::from(coverage) * u32::from(color.a()) / 255;
        mesh.add_colored_rect(
            Rect::from_min_size(at, vec2(1.0, 1.0) / ppp),
            Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), alpha as u8),
        );
    }
    ui.painter().add(egui::Shape::mesh(mesh));
}

/// Qt Fusion `PM_ToolBarIconSize`: a toolbar icon is 24x24 logical px.
pub(crate) const TOOLBAR_ICON_PX: f32 = 24.0;

/// Padding Qt Fusion adds around the icon in a `QToolButton` (32x31 for 24 px).
pub(crate) const BUTTON_PAD: egui::Vec2 = vec2(8.0, 7.0);

/// The size of a Qt `QToolButton` showing an `icon_px` icon: the icon plus
/// Fusion's padding. The buttons here are drawn at exactly this size.
pub(crate) fn tool_button_size(icon_px: f32) -> egui::Vec2 {
    vec2(icon_px, icon_px) + BUTTON_PAD
}

/// What names a button, as Qt keeps `accessibleName` apart from `toolTip`.
/// A `&str` is both.
#[derive(Clone, Copy)]
pub(crate) struct ButtonText<'a> {
    pub name: &'a str,
    pub tooltip: Option<&'a str>,
}

impl<'a> From<&'a str> for ButtonText<'a> {
    fn from(text: &'a str) -> Self {
        Self {
            name: text,
            tooltip: Some(text),
        }
    }
}

impl<'a> From<&'a String> for ButtonText<'a> {
    fn from(text: &'a String) -> Self {
        text.as_str().into()
    }
}

/// An icon-only button, as a silx toolbar/`QToolButton`: `checked` is a
/// background highlight, `!enabled` paints the Qt disabled pixmap.
pub(crate) fn icon_button<'a>(
    ui: &mut Ui,
    name: &'static str,
    checked: bool,
    enabled: bool,
    text: impl Into<ButtonText<'a>>,
) -> egui::Response {
    icon_button_sized(ui, name, TOOLBAR_ICON_PX, checked, enabled, text)
}

/// [`icon_button`] with an explicit icon size (silx `setIconSize`).
pub(crate) fn icon_button_sized<'a>(
    ui: &mut Ui,
    name: &'static str,
    icon_px: f32,
    checked: bool,
    enabled: bool,
    text: impl Into<ButtonText<'a>>,
) -> egui::Response {
    icon_button_with(ui, icon_px, checked, enabled, text, |ui, rect, mode, _| {
        paint_icon(ui, rect, name, mode);
    })
}

/// Scales each channel by `num/den` (Qt `QColor::darker(den/num*100)` /
/// `lighter`, which for the gray panels measured here is the same).
pub(crate) fn scaled(c: Color32, num: u32, den: u32) -> Color32 {
    let f = |v: u8| ((u32::from(v) * num + den / 2) / den).min(255) as u8;
    Color32::from_rgb(f(c.r()), f(c.g()), f(c.b()))
}

/// Qt Fusion's tool-button frame, from values measured on silx (window 239):
/// a 1px outline (`darker(140)`) on the button rect, filled `darker(109)` with
/// an inner `darker(107)` line when checked or pressed, `lighter(105)` when
/// only hovered; nothing otherwise and nothing for a disabled button.
pub(crate) fn paint_frame(ui: &Ui, rect: Rect, checked: bool, hovered: bool, pressed: bool) {
    let bg = ui.visuals().panel_fill;
    let sunken = checked || pressed;
    if !sunken && !hovered {
        return;
    }
    let fill = if sunken {
        scaled(bg, 100, 109)
    } else {
        scaled(bg, 105, 100)
    };
    let painter = ui.painter();
    painter.add(egui::epaint::RectShape::new(
        rect,
        2.0,
        fill,
        egui::Stroke::new(1.0, scaled(bg, 100, 140)),
        egui::StrokeKind::Inside,
    ));
    if sunken {
        painter.rect_stroke(
            rect.shrink(1.0),
            1.0,
            egui::Stroke::new(1.0, scaled(bg, 100, 107)),
            egui::StrokeKind::Inside,
        );
    }
}

/// `rect` filled with a gradient from `top` to `bottom`, sampled at the middle
/// of each row.
pub(crate) fn vertical_gradient(rect: Rect, top: Color32, bottom: Color32) -> egui::Shape {
    row_gradient(rect, |row| {
        mix(top, bottom, (row as f32 + 0.5) / rect.height())
    })
}

/// `rect` filled one flat row at a time, as Qt's raster engine shades a
/// vertical gradient; egui dithers a colour interpolated across a mesh.
pub(crate) fn row_gradient(rect: Rect, color: impl Fn(usize) -> Color32) -> egui::Shape {
    let mut mesh = egui::Mesh::default();
    for row in 0..rect.height().ceil() as usize {
        let top = rect.top() + row as f32;
        let bottom = (top + 1.0).min(rect.bottom());
        mesh.add_colored_rect(
            Rect::from_x_y_ranges(rect.x_range(), top..=bottom),
            color(row),
        );
    }
    egui::Shape::mesh(mesh)
}

/// The opaque colour `t` of the way from `from` to `to`.
pub(crate) fn mix(from: Color32, to: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let channel = |a: u8, b: u8| (f32::from(a) + (f32::from(b) - f32::from(a)) * t).round() as u8;
    Color32::from_rgb(
        channel(from.r(), to.r()),
        channel(from.g(), to.g()),
        channel(from.b(), to.b()),
    )
}

/// Text colour of a Fusion widget: the disabled palette's 190 when `enabled`
/// is false, whether or not `ui` itself is a [`FusionEnabled`] disabled one.
pub(crate) fn fusion_text_color(ui: &Ui, enabled: bool) -> Color32 {
    if enabled {
        ui.visuals().text_color()
    } else {
        crate::widget::palette::fusion_disabled_visuals(ui.visuals()).text_color()
    }
}

/// The resting frame of an always-framed Fusion tool button: the
/// `darker(140)` outline over a vertical gradient `lighter(107)` to
/// `lighter(101)`.
fn paint_idle_frame(ui: &Ui, rect: Rect) {
    let bg = ui.visuals().panel_fill;
    paint_gradient_frame(
        ui,
        rect,
        scaled(bg, 107, 100),
        scaled(bg, 101, 100),
        scaled(bg, 100, 140),
    );
}

/// A rounded `outline` frame over a vertical gradient from `top` to `bottom`.
fn paint_gradient_frame(ui: &Ui, rect: Rect, top: Color32, bottom: Color32, outline: Color32) {
    let inner = rect.shrink(1.0);
    let painter = ui.painter();
    painter.add(vertical_gradient(inner, top, bottom));
    painter.rect_stroke(
        rect,
        2.0,
        egui::Stroke::new(1.0, outline),
        egui::StrokeKind::Inside,
    );
}

/// `PE_PanelButtonCommand` of Fusion over the panel colour, pixel for pixel.
fn paint_fusion_button(ui: &Ui, rect: Rect, state: fusion_paint::ButtonState) {
    let window = ui.visuals().panel_fill;
    let pixels = fusion_paint::button_pixels(
        [window.r(), window.g(), window.b()],
        rect.width().round() as usize,
        rect.height().round() as usize,
        state,
    );
    ui.painter().add(fusion_paint::pixel_grid_shape(
        rect.min,
        rect.width().round() as usize,
        &pixels,
    ));
}

/// The panel of a `QPushButton` that is neither down nor the default one.
pub(crate) fn paint_button_panel(ui: &Ui, rect: Rect, enabled: bool, hover: bool) {
    let state = fusion_paint::ButtonState {
        enabled,
        default: false,
        down: false,
        hover,
    };
    paint_fusion_button(ui, rect, state);
}

/// A `QLabel` of `text`: its size hint is Qt's `boundingRect` width of the
/// text, which egui's galley width does not reproduce.
pub(crate) fn qt_label(ui: &mut Ui, text: &str) -> egui::Response {
    let font = egui::TextStyle::Body.resolve(ui.style());
    let width = crate::widget::qt_font_metrics::text_width(ui.ctx(), &font, text);
    let color = fusion_text_color(ui, ui.is_enabled());
    let galley = ui.painter().layout_no_wrap(
        text.to_owned(),
        crate::widget::qt_font_metrics::text_font(ui.ctx(), &font),
        color,
    );
    let (rect, response) =
        ui.allocate_exact_size(vec2(width, galley.size().y), egui::Sense::hover());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, text));
    if ui.is_rect_visible(rect) {
        ui.painter().galley(rect.min, galley, color);
    }
    response
}

/// Width of a Fusion `QPushButton` whose icon and text are `content` wide.
pub(crate) fn push_button_width(content: f32) -> f32 {
    (content + 14.0).max(80.0).ceil()
}

/// A `QPushButton` in Qt Fusion, measured over window 239: 25 px high and 80
/// wide at least, 14 px of padding around the text (and a 16 px icon with 4 px
/// before the text); a `darker(140)` outline over a gradient 253 to 237, or the
/// sunken fill of a checked or pressed button. The default button's outline is
/// the highlight colour darkened (38, 112, 158) and its gradient leans blue.
/// With an icon and no text it is 34x24, its `sizeHint` then.
pub(crate) fn push_button(
    ui: &mut Ui,
    text: &str,
    icon: Option<&'static str>,
    checked: bool,
    default: bool,
) -> egui::Response {
    push_button_sized(ui, text, icon, checked, default, 0.0)
}

/// A [`push_button`] showing only `icon`, with `name` as its accessible name.
pub(crate) fn icon_push_button(ui: &mut Ui, icon: &'static str, name: &str) -> egui::Response {
    push_button_core(ui, name, "", Some(icon), false, false, 0.0)
}

/// [`push_button`] at least `min_width` wide (a `QPushButton` stretched by a
/// `QVBoxLayout` spans its column).
pub(crate) fn push_button_sized(
    ui: &mut Ui,
    text: &str,
    icon: Option<&'static str>,
    checked: bool,
    default: bool,
    min_width: f32,
) -> egui::Response {
    push_button_core(ui, text, text, icon, checked, default, min_width)
}

fn push_button_core(
    ui: &mut Ui,
    name: &str,
    text: &str,
    icon: Option<&'static str>,
    checked: bool,
    default: bool,
    min_width: f32,
) -> egui::Response {
    const ICON_PX: f32 = 16.0;
    // qcommonstyle.cpp:1339: the label is pixmap + 4 + text, centred whole; the
    // text then starts `ICON_GAP / 2` after the pixmap.
    const ICON_GAP: f32 = 4.0;
    let enabled = ui.is_enabled();
    let color = fusion_text_color(ui, enabled);
    let font = egui::TextStyle::Button.resolve(ui.style());
    let icon_w = if icon.is_some() {
        ICON_PX + ICON_GAP
    } else {
        0.0
    };
    let advance = crate::widget::qt_font_metrics::text_width(ui.ctx(), &font, text);
    // `QPushButton::sizeHint` keeps the 80 px minimum for a button with text;
    // a lone icon takes its 4 px gap in the size but is centred without it.
    let bare = icon.is_some() && text.is_empty();
    let content = if bare { ICON_PX } else { icon_w + advance };
    let size = if bare {
        vec2(icon_w + 14.0, 24.0)
    } else {
        vec2(push_button_width(content), 25.0)
    };
    let size = vec2(size.x.max(min_width.ceil()), size.y);
    let sense = if enabled {
        egui::Sense::click()
    } else {
        egui::Sense::hover()
    };
    let (rect, response) = ui.allocate_exact_size(size, sense);
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, enabled, checked, name));
    if ui.is_rect_visible(rect) {
        paint_fusion_button(
            ui,
            rect,
            fusion_paint::ButtonState {
                enabled,
                default,
                down: checked || response.is_pointer_button_down_on(),
                hover: response.hovered(),
            },
        );
        // `CE_PushButtonLabel` centres an icon with the text's bounding width
        // on whole pixels, but a lone label as any centred line.
        let (text_x, galley) = if let Some(name) = icon {
            let x = rect.min.x + ((rect.width() - content) / 2.0).floor();
            let mode = if enabled {
                IconMode::Normal
            } else {
                IconMode::Disabled
            };
            let y = rect.min.y + ((rect.height() - ICON_PX) / 2.0).floor();
            let icon_rect = Rect::from_min_size(pos2(x, y), vec2(ICON_PX, ICON_PX));
            paint_icon(ui, icon_rect, name, mode);
            let font = crate::widget::qt_font_metrics::text_font(ui.ctx(), &font);
            let galley = ui.painter().layout_no_wrap(text.to_owned(), font, color);
            (x + ICON_PX + ICON_GAP / 2.0, galley)
        } else {
            centred_line(ui.ctx(), rect.x_range(), text, &font, color)
        };
        let text_y = rect.min.y
            + crate::widget::qt_font_metrics::drawn_text_offset(rect.height(), galley.size().y);
        ui.painter().galley(pos2(text_x, text_y), galley, color);
    }
    response
}

/// One line centred across `span` as `QPainter::drawText` centres it: by its
/// fractional advance (`qpainter.cpp:7460`), rasterized at the quarter device
/// pixel below. `span` starts on a whole point; paint the galley at the
/// returned x.
pub(crate) fn centred_line(
    ctx: &Context,
    span: egui::Rangef,
    text: &str,
    font: &egui::FontId,
    color: Color32,
) -> (f32, std::sync::Arc<egui::Galley>) {
    let advance = crate::widget::qt_font_metrics::horizontal_advance_f(ctx, font, text);
    let quarters = 4.0 * ctx.pixels_per_point();
    let x = (((span.span() - advance) / 2.0) * quarters).floor() / quarters;
    // egui rounds a galley's position to pixels but not a section's leading
    // space, which carries the fraction.
    let mut job = egui::text::LayoutJob::default();
    let font = crate::widget::qt_font_metrics::text_font(ctx, font);
    job.append(text, x - x.floor(), egui::TextFormat::simple(font, color));
    (span.min + x.floor(), ctx.fonts_mut(|f| f.layout_job(job)))
}

/// The shared button frame: size, hover/checked highlight, disabled mode and
/// tooltip. `paint` draws the content into the icon rect (mode, foreground).
pub(crate) fn icon_button_with<'a>(
    ui: &mut Ui,
    icon_px: f32,
    checked: bool,
    enabled: bool,
    text: impl Into<ButtonText<'a>>,
    paint: impl FnOnce(&Ui, Rect, IconMode, Color32),
) -> egui::Response {
    icon_button_core(ui, icon_px, false, checked, enabled, text.into(), paint)
}

/// A `QToolButton` outside a toolbar: Fusion draws it with its frame at rest
/// (measured 24x23 around a 16 px icon, outline `darker(140)` over a vertical
/// gradient from `lighter(107)` to `lighter(101)`), as in silx's panels.
pub(crate) fn framed_icon_button(
    ui: &mut Ui,
    name: &'static str,
    checked: bool,
    enabled: bool,
    tooltip: &str,
) -> egui::Response {
    icon_button_core(
        ui,
        FRAMED_ICON_PX,
        true,
        checked,
        enabled,
        tooltip.into(),
        |ui, rect, mode, _| {
            paint_icon(ui, rect, name, mode);
        },
    )
}

/// Icon size of a button in a panel rather than a toolbar (silx default
/// `QToolButton` icon size, Fusion `PM_ButtonIconSize`).
pub(crate) const FRAMED_ICON_PX: f32 = 16.0;

fn icon_button_core(
    ui: &mut Ui,
    icon_px: f32,
    framed: bool,
    checked: bool,
    enabled: bool,
    text: ButtonText<'_>,
    paint: impl FnOnce(&Ui, Rect, IconMode, Color32),
) -> egui::Response {
    let enabled = enabled && ui.is_enabled();
    let sense = if enabled {
        egui::Sense::click()
    } else {
        egui::Sense::hover()
    };
    let (rect, response) = ui.allocate_exact_size(tool_button_size(icon_px), sense);
    let response = match text.tooltip.filter(|tip| !tip.is_empty()) {
        Some(tip) => response.on_hover_text(tip).on_disabled_hover_text(tip),
        None => response,
    };
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::Role::Button, enabled, checked, text.name)
    });
    if ui.is_rect_visible(rect) {
        let visuals = ui.style().interact_selectable(&response, checked);
        let hovered = enabled && response.hovered();
        let pressed = response.is_pointer_button_down_on();
        if framed && !checked && !hovered && !pressed {
            paint_idle_frame(ui, rect);
        } else {
            paint_frame(ui, rect, checked, hovered, pressed);
        }
        let (mode, color) = if enabled {
            (IconMode::Normal, visuals.fg_stroke.color)
        } else {
            (IconMode::Disabled, fusion_text_color(ui, false))
        };
        paint(
            ui,
            Rect::from_min_size(
                rect.min
                    + vec2(
                        crate::widget::qt_font_metrics::aligned_rect_offset(rect.width(), icon_px),
                        crate::widget::qt_font_metrics::aligned_rect_offset(rect.height(), icon_px),
                    ),
                vec2(icon_px, icon_px),
            ),
            mode,
            color,
        );
    }
    response
}

/// An [`icon_button`] that opens a menu, as a `QToolButton` with
/// `InstantPopup`: Fusion draws the down arrow inside the button's bottom-right
/// corner (`QFusionStyle::drawComplexControl`, `PM_MenuButtonIndicator` 12:
/// a 6x6 cell at `(right - 7, height - 8)` holding the arrow).
pub(crate) fn popup_icon_button<'a>(
    ui: &mut Ui,
    name: &'static str,
    checked: bool,
    enabled: bool,
    text: impl Into<ButtonText<'a>>,
) -> egui::Response {
    let response = icon_button(ui, name, checked, enabled, text);
    paint_menu_indicator(ui, &response, enabled);
    response
}

/// [`popup_icon_button`] in a layout rather than a toolbar (silx's
/// `ProfileOptionToolButton` in a `QHBoxLayout`): a `QToolButton` there is
/// its 16 px icon plus Fusion's padding, drawn framed. `PM_MenuButtonIndicator`
/// only widens a `MenuButtonPopup` button, so an `InstantPopup` one keeps that
/// size and the arrow sits in its corner.
pub(crate) fn framed_popup_icon_button(
    ui: &mut Ui,
    name: &'static str,
    checked: bool,
    enabled: bool,
    tooltip: &str,
) -> egui::Response {
    let response = framed_icon_button(ui, name, checked, enabled, tooltip);
    paint_menu_indicator(ui, &response, enabled);
    response
}

fn paint_menu_indicator(ui: &Ui, response: &egui::Response, enabled: bool) {
    if ui.is_rect_visible(response.rect) {
        let cell = response.rect.max - vec2(8.0, 8.0);
        let color = fusion_text_color(ui, enabled && ui.is_enabled());
        let cell = Rect::from_min_size(cell, vec2(6.0, 6.0));
        qt_fusion_draw_arrow(ui.painter(), cell, false, arrow_color(color));
    }
}

/// `qt_fusion_draw_arrow` (`qfusionstyle.cpp:148-193`) pointing `up` or down in
/// the style option's `rect`, filled with `color` (Fusion passes the text colour
/// at alpha 160): at most 8 wide, its height `8 * size / 14` in integers, centred
/// even onto a half pixel of `rect`, which starts on a whole device pixel.
/// Painted as the pixels' coverage, which egui's feathering would smear.
pub(crate) fn qt_fusion_draw_arrow(painter: &egui::Painter, rect: Rect, up: bool, color: Color32) {
    let ppp = painter.ctx().pixels_per_point();
    let rect_size = rect.size().round();
    let size = rect_size.min_elem().min(8.0);
    let height = (8.0 * size / 14.0).floor();
    // The arrow in device pixels.
    let origin = (rect.min.to_vec2() * ppp).round();
    let min = (origin + (rect_size - vec2(size, height)) / 2.0 * ppp).to_pos2();
    let (size, height) = (size * ppp, height * ppp);
    let mut mesh = egui::Mesh::default();
    const LINES: u16 = 16;
    for y in min.y.floor() as i32..(min.y + height).ceil() as i32 {
        for x in min.x.floor() as i32..(min.x + size).ceil() as i32 {
            // Exact across each of `LINES` slices of the pixel's height.
            let covered: f32 = (0..LINES)
                .map(|i| {
                    let depth = y as f32 + (f32::from(i) + 0.5) / f32::from(LINES) - min.y;
                    if !(0.0..height).contains(&depth) {
                        return 0.0;
                    }
                    let from_base = if up { height - depth } else { depth };
                    let half = size / 2.0 * (1.0 - from_base / height);
                    let mid = min.x + size / 2.0;
                    ((x as f32 + 1.0).min(mid + half) - (x as f32).max(mid - half)).max(0.0)
                })
                .sum();
            mesh.add_colored_rect(
                Rect::from_min_size(egui::pos2(x as f32, y as f32) / ppp, vec2(1.0, 1.0) / ppp),
                color.gamma_multiply(covered / f32::from(LINES)),
            );
        }
    }
    painter.add(egui::Shape::mesh(mesh));
}

/// `QWidget`'s tool tip: an empty one shows nothing
/// (`qwidget.cpp:9318-9323`), where egui would open an empty popup.
pub(crate) fn qt_tool_tip(response: egui::Response, text: &str) -> egui::Response {
    if text.is_empty() {
        response
    } else {
        response.on_hover_text(text)
    }
}

/// The alpha 160 Fusion gives an arrow's colour (`qfusionstyle.cpp:397-398`).
fn arrow_color(text: Color32) -> Color32 {
    text.gamma_multiply(160.0 / 255.0)
}

/// The arrow part of a Qt `MenuButtonPopup` tool button (silx `ZoomModeAction`
/// with its axes menu): a 12px-wide frame glued to the right of the button
/// just drawn, same height, with Fusion's down arrow (text colour at alpha
/// 160). `checked` follows the main button.
pub(crate) fn dropdown_arrow_button(
    ui: &mut Ui,
    checked: bool,
    label: &str,
    tooltip: &str,
) -> egui::Response {
    // The button just drawn ends one item spacing before the cursor, whether
    // `ui` is the row itself or a scope opened inside it.
    let top = ui.cursor().top();
    let left = ui.next_widget_position().x - ui.spacing().item_spacing.x;
    let rect = Rect::from_min_size(
        egui::pos2(left, top),
        vec2(12.0, TOOLBAR_ICON_PX + BUTTON_PAD.y),
    );
    let response = qt_tool_tip(ui.allocate_rect(rect, egui::Sense::click()), tooltip);
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, checked, label));
    if ui.is_rect_visible(rect) {
        paint_frame(
            ui,
            rect,
            checked,
            response.hovered(),
            response.is_pointer_button_down_on(),
        );
        let color = arrow_color(ui.visuals().text_color());
        qt_fusion_draw_arrow(ui.painter(), rect, false, color);
    }
    response
}

/// The gap between two toolbar groups, drawn as silx's Qt Fusion toolbar
/// handle: a 15px cell (with the 1px item spacing either side, 17px between
/// buttons) holding two columns of six 1px dots, 3px apart, each with a light
/// 1px shadow. Colours are measured from silx and scale with the panel.
pub(crate) fn toolbar_separator(ui: &mut Ui) {
    toolbar_grip(ui, 15.0);
}

/// A `QToolBar::addSeparator` as Fusion draws `PE_IndicatorToolBarSeparator`
/// (qfusionstyle.cpp:449-461): a dark and a light vertical line in a 6px cell,
/// 6px short of the buttons' top and bottom.
pub(crate) fn toolbar_line_separator(ui: &mut Ui, icon_px: f32) {
    let size = vec2(6.0, tool_button_size(icon_px).y);
    let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
    let bg = ui.visuals().panel_fill;
    for (dx, color) in [(3.0, scaled(bg, 100, 110)), (4.0, scaled(bg, 110, 100))] {
        let line = Rect::from_min_max(
            rect.min + vec2(dx, 6.0),
            rect.left_bottom() + vec2(dx + 1.0, -6.0),
        );
        ui.painter().rect_filled(line, 0.0, color);
    }
}

/// A zero-width toolbar item (a hidden widget such as silx's
/// `_NoProfileRoiEditor`): it still takes the item spacing on either side.
pub(crate) fn toolbar_empty_slot(ui: &mut Ui) {
    ui.allocate_exact_size(
        vec2(0.0, TOOLBAR_ICON_PX + BUTTON_PAD.y),
        egui::Sense::hover(),
    );
}

/// The rects of the toolbar handles laid out since the last [`Self::take`]:
/// `toolbar_row` needs them, as they are not interactive widgets, to cut a row
/// at an item boundary.
pub(crate) struct ToolbarGrips;

impl ToolbarGrips {
    fn id() -> egui::Id {
        egui::Id::unique("rsplot_toolbar_grips")
    }

    fn record(ctx: &egui::Context, rect: egui::Rect) {
        ctx.data_mut(|d| {
            d.get_temp_mut_or_default::<Vec<egui::Rect>>(Self::id())
                .push(rect);
        });
    }

    pub(crate) fn take(ctx: &egui::Context) -> Vec<egui::Rect> {
        ctx.data_mut(|d| std::mem::take(d.get_temp_mut_or_default::<Vec<egui::Rect>>(Self::id())))
    }
}

/// The handle before the first group: silx's toolbar starts with one too,
/// 12px wide so that the first button sits 13px in.
pub(crate) fn toolbar_leading_grip(ui: &mut Ui) {
    toolbar_grip(ui, 12.0);
}

/// Fusion's toolbar handle in a `width`-px cell: two columns of six dots, the
/// columns 8 and 5px before the next button (1px spacing included). Each dot
/// is a dark pixel with a light L right of and below it. Drawn as unfeathered
/// mesh quads: egui's feathered `rect_filled` loses 1px rects.
fn toolbar_grip(ui: &mut Ui, width: f32) {
    let size = vec2(width, TOOLBAR_ICON_PX + BUTTON_PAD.y);
    let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
    ToolbarGrips::record(ui.ctx(), rect);
    if !ui.is_rect_visible(rect) {
        return;
    }
    let mut mesh = egui::Mesh::default();
    for dx in [width - 7.0, width - 4.0] {
        for k in 0..6 {
            let at = rect.min + vec2(dx, 7.0 + 3.0 * k as f32);
            for (off, dark) in [
                (vec2(1.0, 0.0), false),
                (vec2(0.0, 1.0), false),
                (vec2(1.0, 1.0), false),
                (vec2(0.0, 0.0), true),
            ] {
                // Fusion derives the handle from the toolbar colour under
                // each pixel, which is the area gradient, not the panel.
                let bg = crate::widget::high_level::toolbar_gradient_color(
                    ui.visuals().panel_fill,
                    crate::widget::high_level::TOOLBAR_BUTTON_TOP + 7.0 + 3.0 * k as f32 + off.y,
                );
                let color = if dark {
                    scaled(bg, 100, 130)
                } else {
                    scaled(bg, 1012, 1000)
                };
                mesh.add_colored_rect(Rect::from_min_size(at + off, vec2(1.0, 1.0)), color);
            }
        }
    }
    ui.painter().add(egui::Shape::mesh(mesh));
}

/// Edge of the icon of a combo entry: Qt `PM_SmallIconSize`.
const COMBO_ICON_PX: f32 = 16.0;

pub(crate) fn combo_icon(ui: &Ui, name: &'static str) -> Option<egui::Image<'static>> {
    let ppp = ui.ctx().pixels_per_point();
    let px = (COMBO_ICON_PX * ppp).round().max(1.0) as u32;
    let bg = ui.visuals().panel_fill.to_array();
    let tex = texture(
        ui.ctx(),
        name,
        px,
        ui.visuals().dark_mode,
        IconMode::Normal,
        [bg[0], bg[1], bg[2]],
    )?;
    Some(egui::Image::new(egui::load::SizedTexture::new(
        tex.id(),
        vec2(COMBO_ICON_PX, COMBO_ICON_PX),
    )))
}

/// The icon of a `fusion_combo`: a named SVG icon, or an image built at run
/// time (the colormap gradient). Either fills the same 16 px box.
pub(crate) enum ComboIcon {
    Named(&'static str),
    Image(egui::Image<'static>),
}

impl From<egui::Image<'static>> for ComboIcon {
    fn from(image: egui::Image<'static>) -> Self {
        Self::Image(image)
    }
}

impl ComboIcon {
    fn image(self, ui: &Ui) -> Option<egui::Image<'static>> {
        match self {
            Self::Named(name) => combo_icon(ui, name),
            Self::Image(image) => Some(image),
        }
    }
}

/// Icon of a colormap entry (silx `ColormapNameComboBox.createIconPreview`): a
/// 32 px square whose columns are the `lut`'s first 32 colours, cached by `key`.
pub(crate) fn lut_icon(ui: &Ui, key: &str, lut: &[[u8; 4]]) -> egui::Image<'static> {
    const SIZE: usize = 32;
    let id = egui::Id::unique(("rsplot_lut_icon", key, lut.len()));
    let tex = match ui.ctx().data(|d| d.get_temp::<TextureHandle>(id)) {
        Some(tex) => tex,
        None => {
            let row: Vec<Color32> = lut
                .iter()
                .take(SIZE)
                .map(|&[r, g, b, a]| Color32::from_rgba_unmultiplied(r, g, b, a))
                .collect();
            let pixels = (0..SIZE * SIZE)
                .map(|i| row.get(i % SIZE).copied().unwrap_or(Color32::TRANSPARENT))
                .collect();
            let tex = ui.ctx().load_texture(
                format!("lut-icon:{key}"),
                ColorImage::new([SIZE, SIZE], pixels),
                TextureOptions::LINEAR,
            );
            ui.ctx().data_mut(|d| d.insert_temp(id, tex.clone()));
            tex
        }
    };
    egui::Image::new(egui::load::SizedTexture::new(
        tex.id(),
        vec2(COMBO_ICON_PX, COMBO_ICON_PX),
    ))
}

/// A `QComboBox` whose entries carry an icon before their text, shown in the
/// box and in the list. Returns the entry picked this frame, else `selected`.
pub(crate) fn icon_combo(
    ui: &mut Ui,
    id_salt: &str,
    selected: usize,
    items: &[(&'static str, String)],
) -> usize {
    let (icon, text) = &items[selected];
    let mut picked = selected;
    fusion_combo(
        ui,
        id_salt,
        None,
        Some(ComboIcon::Named(icon)),
        text,
        |ui| {
            for (index, (icon, text)) in items.iter().enumerate() {
                let entry = match combo_icon(ui, icon) {
                    Some(image) => egui::Button::image_and_text(image, text.as_str()),
                    None => egui::Button::new(text.as_str()),
                };
                if ui.add(entry.selected(index == selected)).clicked() {
                    picked = index;
                    ui.close();
                }
            }
        },
    );
    picked
}

/// `QFontMetrics::boundingRect(text).width()`: the width `QComboBox::sizeHint`
/// measures its items with (`qcombobox.cpp:597`). `QFontEngineFT::boundingBox`
/// (`qfontengine_ft.cpp:2600`) spans from the first glyph's bitmap left
/// (`floor` of its left bearing) to the last glyph's bitmap right, which is
/// the label width [`text_width`] less that left bearing.
fn bounding_rect_width(ui: &Ui, font: &egui::FontId, text: &str) -> f32 {
    let galley = ui
        .painter()
        .layout_no_wrap(text.to_owned(), font.clone(), egui::Color32::WHITE);
    let left = galley
        .rows
        .iter()
        .flat_map(|row| &row.glyphs)
        .filter(|glyph| !glyph.uv_rect.is_nothing())
        .map(|glyph| glyph.pos.x + glyph.uv_rect.offset.x)
        .fold(f32::INFINITY, f32::min);
    let left = if left.is_finite() { left.floor() } else { 0.0 };
    crate::widget::qt_font_metrics::text_width(ui.ctx(), font, text) - left
}

/// A `QComboBox` box showing `text` (after `icon`), whose list `popup` fills;
/// `width` is its width, else the natural one.
///
/// The box is drawn as Fusion draws it, measured on silx's render (panel
/// colour 239): a rounded box ([`fusion_combo_height`] tall, 25 px at 12 px) outlined at `darker(140)`, filled
/// with a vertical gradient from 253 to 237, the icon 6 px in from the left,
/// and the down arrow (7 px wide, text colour at alpha 160) centred 11.5 px
/// in from the right edge.
pub(crate) fn fusion_combo(
    ui: &mut Ui,
    id_salt: impl std::hash::Hash + std::fmt::Debug,
    width: Option<f32>,
    icon: Option<ComboIcon>,
    text: &str,
    popup: impl FnOnce(&mut Ui),
) {
    let width = width.unwrap_or_else(|| fusion_combo_hint_width(ui, [text], icon.is_some()));
    let font = egui::TextStyle::Button.resolve(ui.style());
    let font_height = crate::widget::qt_font_metrics::height(ui.ctx(), &font);
    let height = fusion_combo_height(font_height, icon.is_some());
    fusion_combo_sized(ui, id_salt, vec2(width, height), icon, text, popup);
}

/// `QComboBox::sizeHint` height for a font `font_height` tall
/// (`QFontMetrics::height`): `QComboBoxPrivate::recomputeSizeHint`
/// (`qcombobox.cpp:633`) takes `max(ceil(height), 14) + 2`, at least 18 with an
/// icon, then `QCommonStyle::sizeFromContents(CT_ComboBox)`
/// (`qcommonstyle.cpp:4941`) adds the 2 px frame and `QFusionStyle`
/// (`qfusionstyle.cpp:2689`) 4 more: the font height plus 8.
pub(crate) fn fusion_combo_height(font_height: f32, with_icon: bool) -> f32 {
    let contents = (font_height.ceil().max(14.0) + 2.0).max(if with_icon { 18.0 } else { 0.0 });
    contents + 2.0 + 4.0
}

/// `QComboBox::sizeHint` width: the widest of `items`' `boundingRect` plus the
/// icon slot, plus 30 px: the 2 px frame and `max(23, 2 * 6 + 14)` for the
/// arrow (`qcommonstyle.cpp:4929-4941`) and Fusion's own 2
/// (`qfusionstyle.cpp:2689`).
pub(crate) fn fusion_combo_hint_width<'a>(
    ui: &Ui,
    items: impl IntoIterator<Item = &'a str>,
    with_icon: bool,
) -> f32 {
    const ICON_GAP: f32 = 4.0;
    const SIZE_HINT_EXTRA: f32 = 30.0;
    let font = egui::TextStyle::Button.resolve(ui.style());
    let widest = items
        .into_iter()
        .map(|text| bounding_rect_width(ui, &font, text))
        .fold(0.0, f32::max);
    let icon_w = if with_icon {
        COMBO_ICON_PX + ICON_GAP
    } else {
        0.0
    };
    widest + icon_w + SIZE_HINT_EXTRA
}

/// `fusion_combo` at a given `size`, for a combo whose geometry is not its
/// size hint (a table cell widget fills the cell's visual rect).
pub(crate) fn fusion_combo_sized(
    ui: &mut Ui,
    id_salt: impl std::hash::Hash + std::fmt::Debug,
    size: egui::Vec2,
    icon: Option<ComboIcon>,
    text: &str,
    popup: impl FnOnce(&mut Ui),
) {
    // Fusion's `SC_ComboBoxEditField` starts 4 px right and 2 px below the
    // frame; `CE_ComboBoxLabel` gives the icon a (16 + 4) px wide slot at its
    // left, the pixmap centred in it, and the text starts 1 px after the slot.
    const EDIT_LEFT: f32 = 4.0;
    const EDIT_TOP: f32 = 2.0;
    const ICON_SLOT_PAD: f32 = 4.0;
    const TEXT_INSET: f32 = 1.0;
    let font = egui::TextStyle::Button.resolve(ui.style());
    let galley = ui.painter().layout_no_wrap(
        text.to_owned(),
        crate::widget::qt_font_metrics::text_font(ui.ctx(), &font),
        ui.visuals().text_color(),
    );
    let slot_w = if icon.is_some() {
        COMBO_ICON_PX + ICON_SLOT_PAD
    } else {
        0.0
    };
    let (rect, button) = ui.allocate_exact_size(size, egui::Sense::click());
    ui.ctx().accesskit_node_builder(button.id, |node| {
        node.set_role(egui::accesskit::Role::ComboBox);
        node.set_label(text);
    });
    if ui.is_rect_visible(rect) {
        // A combo whose popup is open is sunken and not hovered
        // (`qfusionstyle.cpp` CC_ComboBox).
        let open = egui::Popup::is_id_open(ui.ctx(), egui::Id::unique(&id_salt));
        paint_fusion_button(
            ui,
            rect,
            fusion_paint::ButtonState {
                enabled: ui.is_enabled(),
                default: false,
                down: open,
                hover: button.hovered() && !open,
            },
        );
        let color = ui.visuals().text_color();
        // A sunken combo moves its edit field 1 px down and right
        // (`qfusionstyle.cpp:3024-3026`).
        let sunk = if open { 1.0 } else { 0.0 };
        let edit_left = rect.min.x + EDIT_LEFT + sunk;
        let edit_top = rect.min.y + EDIT_TOP + sunk;
        let edit_height = rect.height() - 2.0 * EDIT_TOP;
        if let Some(image) = icon.and_then(|icon| icon.image(ui)) {
            let pad = |slot: f32| {
                crate::widget::qt_font_metrics::aligned_rect_offset(slot, COMBO_ICON_PX)
            };
            let icon_rect = Rect::from_min_size(
                egui::pos2(
                    edit_left + pad(COMBO_ICON_PX + ICON_SLOT_PAD),
                    edit_top + pad(edit_height),
                ),
                vec2(COMBO_ICON_PX, COMBO_ICON_PX),
            );
            image.paint_at(ui, icon_rect);
        }
        let x = edit_left + slot_w + TEXT_INSET;
        ui.painter().galley(
            egui::pos2(
                x,
                edit_top
                    + crate::widget::qt_font_metrics::drawn_text_offset(
                        edit_height,
                        galley.size().y,
                    ),
            ),
            galley,
            color,
        );
        // Fusion's `SC_ComboBoxArrow` (`qfusionstyle.cpp:3010-3014`).
        let arrow = Rect::from_min_size(
            egui::pos2(rect.max.x - 21.0, rect.min.y),
            vec2(19.0, rect.height()),
        );
        qt_fusion_draw_arrow(ui.painter(), arrow, false, arrow_color(color));
    }
    egui::Popup::menu(&button)
        .id(egui::Id::unique(id_salt))
        .show(popup);
}

/// A click that is not Enter on the focused widget: Qt presses only an
/// auto-default `QPushButton` with Enter, where egui clicks any focused widget.
pub(crate) fn clicked_without_enter(ui: &Ui, response: &egui::Response) -> bool {
    response.clicked() && !(response.has_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)))
}

/// A `QCheckBox` in Qt Fusion: [`form::fusion_check_indicator`]'s 14 px box,
/// sunken while a press is held over the box (`QAbstractButton::isDown`), and
/// the label 6 px to its right.
///
/// [`form::fusion_check_indicator`]: crate::widget::form::fusion_check_indicator
pub(crate) fn fusion_checkbox(ui: &mut Ui, value: &mut bool, text: &str) -> egui::Response {
    const BOX: f32 = 14.0;
    const GAP: f32 = 6.0;
    // `CT_CheckBox` widens by `4 + PM_CheckBoxLabelSpacing` past the box
    // (qcommonstyle.cpp:4881-4887); the label still starts `GAP` after the box,
    // so these 4 px trail the text.
    const LABEL_MARGINS: f32 = 4.0;
    let enabled = ui.is_enabled();
    let color = fusion_text_color(ui, enabled);
    let font = egui::TextStyle::Body.resolve(ui.style());
    let galley = ui.painter().layout_no_wrap(
        text.to_owned(),
        crate::widget::qt_font_metrics::text_font(ui.ctx(), &font),
        color,
    );
    let font_height = crate::widget::qt_font_metrics::height(ui.ctx(), &font);
    // Fusion's `QCheckBox` is its text rect's height plus 5 tall (probed 7 to
    // 14 pt), the box centred in that rounded down, the text rounded half up.
    let height = font_height + 5.0;
    let advance = crate::widget::qt_font_metrics::text_width(ui.ctx(), &font, text);
    let size = vec2(BOX + LABEL_MARGINS + GAP + advance, height);
    let (rect, mut response) = ui.allocate_exact_size(size, egui::Sense::click());
    if clicked_without_enter(ui, &response) {
        *value = !*value;
        response.mark_changed();
    }
    response
        .widget_info(|| egui::WidgetInfo::selected(egui::Role::CheckBox, enabled, *value, text));
    if ui.is_rect_visible(rect) {
        let indicator = Rect::from_min_size(
            pos2(rect.min.x, rect.min.y + ((height - BOX) / 2.0).floor()),
            vec2(BOX, BOX),
        );
        // `QAbstractButton::down`: set by a press and cleared while the pointer
        // is off the button (qabstractbutton.cpp:434-438, 1237); `State_Sunken`.
        let sunken = response.is_pointer_button_down_on() && response.hovered();
        crate::widget::form::fusion_check_indicator(ui, indicator, *value, sunken, false);
        let painter = ui.painter();
        let text_top = rect.min.y
            + crate::widget::qt_font_metrics::drawn_text_offset(height, font_height)
            + crate::widget::qt_font_metrics::galley_shift(ui.ctx(), &font);
        // `QRect::right` is the indicator's last column, one short of `max.x`.
        painter.galley(pos2(indicator.max.x - 1.0 + GAP, text_top), galley, color);
    }
    response
}

/// A read-only `QLineEdit` in Qt Fusion: the line edit frame, the text as far
/// in as a `QLineEdit`'s, selectable and under the arrow cursor
/// (qlineedit.cpp:1349).
pub(crate) fn read_only_line_edit(ui: &mut Ui, text: &str, width: f32) -> egui::Response {
    use crate::widget::palette::FusionEnabled;
    use egui::text::{CCursor, CCursorRange};
    let font = crate::widget::form::body_text_font(ui);
    let font_height = crate::widget::qt_font_metrics::height(ui.ctx(), &font);
    let height = crate::widget::form::line_edit_height(font_height);
    let top = crate::widget::form::line_edit_text_top(height, font_height)
        + crate::widget::qt_font_metrics::galley_shift(ui.ctx(), &font);
    let id = ui.next_auto_id().with("read_only_line_edit");
    let selection = |ctx: &egui::Context| {
        egui::TextEdit::load_state(ctx, id).and_then(|state| state.cursor.char_range())
    };
    let select = |ctx: &egui::Context, range: Option<CCursorRange>| {
        let mut state = egui::TextEdit::load_state(ctx, id).unwrap_or_default();
        state.cursor.set_char_range(range);
        egui::TextEdit::store_state(ctx, id, state);
    };
    // `QLineEdit` deselects on `setText` and on losing focus.
    let replaced = ui.data_mut(|data| {
        let held = data.get_temp::<String>(id);
        data.insert_temp(id, text.to_owned());
        held.is_some_and(|held| held != text)
    });
    if replaced || !ui.memory(|m| m.has_focus(id)) {
        select(ui.ctx(), None);
    }
    let panel = ui.painter().add(egui::Shape::Noop);
    // An immutable buffer takes selection and copy but no edit.
    let mut shown = text;
    let inset = crate::widget::form::LINE_EDIT_TEXT_INSET;
    let selected = selection(ui.ctx());
    let response = ui.add_sized(
        vec2(width, height),
        egui::TextEdit::singleline(&mut shown)
            .id(id)
            .font(font)
            .frame(egui::Frame::new().inner_margin(egui::Margin {
                left: inset,
                right: inset,
                top: top as i8,
                bottom: 0,
            }))
            .return_key(None)
            .desired_width(f32::INFINITY)
            .min_size(vec2(0.0, height)),
    );
    let all = CCursorRange::two(CCursor::new(0), CCursor::new(text.chars().count()));
    // Focus from the keyboard selects all (`QLineEdit::focusInEvent`).
    if response.gained_focus() && !response.clicked() && !response.is_pointer_button_down_on() {
        select(ui.ctx(), Some(all));
        ui.ctx().request_repaint();
    }
    // Only the left button moves the cursor, where `TextEdit` takes any.
    let secondary = egui::PointerButton::Secondary;
    if ui.input(|i| i.pointer.button_down(secondary) || i.pointer.button_released(secondary))
        && response.contains_pointer()
    {
        select(ui.ctx(), selected);
        ui.ctx().request_repaint();
    } else if response.context_menu_opened() {
        // A press in the menu takes the focus, and `TextEdit` collapses an
        // unfocused selection; `QLineEdit` keeps it for its popup.
        select(ui.ctx(), selected);
    }
    // `QLineEdit::createStandardContextMenu` of a read-only line edit.
    let mut chosen = false;
    response.context_menu(|ui| {
        crate::widget::palette::qwidget_defaults(ui);
        let range = selection(ui.ctx()).filter(|range| !range.is_empty());
        let copy = egui::Button::new("Copy").shortcut_text("Ctrl+C");
        if ui.fusion_enabled(range.is_some(), copy).clicked()
            && let Some(range) = range
        {
            ui.ctx().copy_text(range.slice_str(text).to_owned());
            chosen = true;
            ui.close();
        }
        ui.separator();
        let whole = range.is_some_and(|range| range.sorted_cursors() == all.sorted_cursors());
        let select_all = egui::Button::new("Select All").shortcut_text("Ctrl+A");
        if ui
            .fusion_enabled(!text.is_empty() && !whole, select_all)
            .clicked()
        {
            select(ui.ctx(), Some(all));
            chosen = true;
            ui.close();
        }
    });
    // The popup leaves the field its focus, and with it the selection.
    if chosen || response.context_menu_opened() {
        response.request_focus();
    }
    if response.hovered() {
        ui.set_cursor_icon(egui::CursorIcon::Default);
    }
    // `QLineEdit` leaves Escape to its dialog and keeps focus; the rest is
    // `TextEdit`'s own filter.
    ui.memory_mut(|m| {
        let filter = egui::EventFilter {
            horizontal_arrows: true,
            vertical_arrows: true,
            escape: true,
            tab: false,
        };
        m.set_focus_lock_filter(id, filter);
    });
    ui.ctx()
        .accesskit_node_builder(response.id, |node| node.set_read_only());
    let visuals = ui.visuals();
    ui.painter().set(
        panel,
        fusion_paint::focusable_line_edit_frame(
            response.rect,
            visuals.panel_fill,
            visuals.extreme_bg_color,
            response.has_focus(),
        ),
    );
    response
}

/// Fusion's horizontal `QHeaderView` strip (`CE_HeaderSection`,
/// `qfusionstyle.cpp:1076`), pixel for pixel: it spans `line` across and from
/// `header`'s top to the row of `rule` (the bottom outline), and each of
/// `separators` (the last pixel column of a section; the last section has
/// none) carries the shadow and contrast lines.
pub(crate) fn header_view_shapes(
    bg: Color32,
    header: Rect,
    separators: &[f32],
    rule: f32,
    line: std::ops::Range<f32>,
) -> Vec<egui::Shape> {
    // Qt's section spans the viewport; `line` (the frame) only clips it.
    let origin = pos2(line.start.max(header.min.x).round(), header.min.y.round());
    let right = line.end.min(header.max.x).round();
    let width = (right - origin.x).max(1.0) as usize;
    let height = ((rule.floor() + 1.0 - origin.y).max(1.0)) as usize;
    let columns: Vec<usize> = separators
        .iter()
        .filter(|x| x.floor() >= origin.x)
        .map(|x| (x.floor() - origin.x) as usize)
        .collect();
    let pixels = fusion_paint::header_grid([bg.r(), bg.g(), bg.b()], width, height, &columns);
    vec![fusion_paint::pixel_grid_shape(origin, width, &pixels)]
}

/// A section of Fusion's vertical `QHeaderView` (a row number): the gradient
/// with the outline down its right edge and along its bottom row.
pub(crate) fn row_header_shapes(bg: Color32, section: Rect) -> Vec<egui::Shape> {
    let width = section.width().round().max(1.0) as usize;
    let height = section.height().round().max(1.0) as usize;
    let pixels = fusion_paint::row_header_grid([bg.r(), bg.g(), bg.b()], width, height);
    vec![fusion_paint::pixel_grid_shape(section.min, width, &pixels)]
}

/// Thickness of a Fusion scroll bar and of its end buttons.
const SCROLL_BAR: f32 = 14.0;
/// `PM_ScrollBarSliderMin` (`qfusionstyle.cpp:2557`).
const SCROLL_BAR_SLIDER_MIN: f32 = 26.0;

/// Pixels a click on a scroll bar's end button scrolls (Qt `singleStep`).
const SCROLL_STEP: f32 = 20.0;

/// The horizontal scrolling of a `QTableView` (`ScrollPerItem`): the bar's
/// unit is a column, its page the number of columns that fit the viewport
/// counted from the last one, and an offset always starts a column
/// (`QTableView::updateGeometries`). A thumb is `page / (range + page)` long,
/// not the pixel share a `QScrollArea` has.
struct ColumnScroll<'a> {
    /// The scrolled columns' widths, without the row header.
    widths: &'a [f32],
    /// The row header's width: it stands in front of column 0 in the content
    /// but is not part of Qt's viewport.
    header: f32,
    page: usize,
}

impl<'a> ColumnScroll<'a> {
    /// `columns` is the row header's width followed by the columns' widths.
    fn new(columns: &'a [f32], view: f32) -> Self {
        let (header, widths) = columns
            .split_first()
            .map_or((0.0, columns), |(h, w)| (*h, w));
        let mut taken = 0.0;
        let page = widths
            .iter()
            .rev()
            .take_while(|w| {
                taken += **w;
                taken <= view - header
            })
            .count();
        Self {
            widths,
            header,
            page: page.max(1),
        }
    }

    /// The column an offset of `px` starts at.
    fn first_at(&self, px: f32) -> usize {
        (0..self.widths.len())
            .rev()
            .find(|c| self.offset_of(*c) <= px + 0.5)
            .unwrap_or(0)
    }

    /// The offset that puts `column` right after the fixed row header.
    fn offset_of(&self, column: usize) -> f32 {
        self.widths[..column.min(self.widths.len())]
            .iter()
            .sum::<f32>()
    }

    /// `scroll_bar`'s `(offset, max, view, content)` in columns.
    fn bar(&self, first: usize) -> (f32, f32, f32, f32) {
        let max = self.widths.len().saturating_sub(self.page);
        (
            first as f32,
            max as f32,
            self.page as f32,
            (max + self.page) as f32,
        )
    }
}

/// A scroll area of `size` framed as a `QAbstractScrollArea` under Fusion
/// (measured over window 239): a 184 frame, each bar shown only when the
/// content overflows (`ScrollBarAsNeeded`), 14 px thick with an arrow button
/// at both ends, a gradient groove and handle. A bar that
/// appears narrows the other axis' viewport, so the need is judged against
/// that. Content is only measured after it is laid out, so a bar follows an
/// overflow one frame late. `columns` (the row header's width, then the
/// columns') makes the horizontal bar scroll per column as a `QTableView`.
/// The area sits on a Window-coloured parent.
pub(crate) fn fusion_scroll_area<R>(
    ui: &mut Ui,
    id_salt: impl std::hash::Hash + std::fmt::Debug,
    size: egui::Vec2,
    columns: Option<&[f32]>,
    add: impl FnOnce(&mut Ui) -> R,
) -> R {
    let backdrop = ui.visuals().panel_fill;
    fusion_scroll_area_over(ui, id_salt, size, columns, backdrop, add)
}

/// [`fusion_scroll_area`] on a parent painted `backdrop`, which the bars show
/// on their outer edge.
pub(crate) fn fusion_scroll_area_over<R>(
    ui: &mut Ui,
    id_salt: impl std::hash::Hash + std::fmt::Debug,
    size: egui::Vec2,
    columns: Option<&[f32]>,
    backdrop: Color32,
    add: impl FnOnce(&mut Ui) -> R,
) -> R {
    let (outer, _) = ui.allocate_exact_size(size, egui::Sense::hover());
    let bg = ui.visuals().panel_fill;
    let frame = Rect::from_min_max(outer.min + vec2(1.0, 1.0), outer.max - vec2(1.0, 1.0));
    let id = ui.scope_id().with(&id_salt).with("fusion_scroll_bars");
    let (show_h, show_v) = ui
        .data(|d| d.get_temp::<(bool, bool)>(id))
        .unwrap_or((false, false));
    let viewport = Rect::from_min_max(
        frame.min,
        frame.max
            - vec2(
                if show_v { SCROLL_BAR } else { 0.0 },
                if show_h { SCROLL_BAR } else { 0.0 },
            ),
    );
    ui.painter()
        .rect_filled(frame, 0.0, ui.visuals().extreme_bg_color);
    if let Some(&header) = columns.and_then(<[f32]>::first) {
        // The vertical header is its own widget, Window-coloured where it has
        // no section; the row-number sections are drawn over it.
        let strip = Rect::from_min_size(viewport.min, vec2(header, viewport.height()));
        ui.painter().rect_filled(strip.intersect(viewport), 0.0, bg);
    }
    let mut inner = ui.new_child(egui::UiBuilder::new().max_rect(viewport));
    inner.set_clip_rect(viewport);
    inner.spacing_mut().scroll.fade.strength = 0.0;
    let bar_offset = id.with("offset");
    let mut area = egui::ScrollArea::both()
        .id_salt(id_salt)
        .auto_shrink([false, false])
        .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden);
    if let Some(offset) = ui.data_mut(|d| d.remove_temp::<egui::Vec2>(bar_offset)) {
        area = area.scroll_offset(offset);
    }
    let out = area.show(&mut inner, |ui| {
        let out = add(ui);
        if let Some(columns) = columns {
            // The last column starts at the viewport's header edge, as in
            // a `QTableView`: leave the room the last page does not fill.
            let per_column = ColumnScroll::new(columns, viewport.width());
            let last: f32 = per_column.widths[per_column.widths.len() - per_column.page..]
                .iter()
                .sum();
            let slack = (viewport.width() - per_column.header - last).max(0.0);
            ui.expand_to_include_x(ui.min_rect().right() + slack);
        }
        out
    });
    let needed = bars_needed(out.content_size, frame.size());
    if needed != (show_h, show_v) {
        ui.data_mut(|d| d.insert_temp(id, needed));
        ui.ctx().request_repaint();
    }
    let mut offset = out.state.clamped_offset();
    let max = (out.content_size - out.inner_rect.size()).max(vec2(0.0, 0.0));
    let horizontal = Rect::from_min_size(
        pos2(viewport.min.x, viewport.max.y),
        vec2(viewport.width(), SCROLL_BAR),
    );
    let vertical = Rect::from_min_size(
        pos2(viewport.max.x, viewport.min.y),
        vec2(SCROLL_BAR, viewport.height()),
    );
    let view = out.inner_rect.size();
    if show_h {
        offset.x = match columns {
            None => scroll_bar(
                ui,
                horizontal,
                true,
                (offset.x, max.x, view.x, out.content_size.x),
                SCROLL_STEP,
                backdrop,
            ),
            Some(widths) => {
                let per_column = ColumnScroll::new(widths, view.x);
                let first = per_column.first_at(offset.x);
                let moved = scroll_bar(ui, horizontal, true, per_column.bar(first), 1.0, backdrop);
                if moved == first as f32 {
                    offset.x
                } else {
                    per_column.offset_of(moved.round() as usize)
                }
            }
        };
    }
    if show_v {
        offset.y = scroll_bar(
            ui,
            vertical,
            false,
            (offset.y, max.y, view.y, out.content_size.y),
            SCROLL_STEP,
            backdrop,
        );
    }
    if offset != out.state.clamped_offset() {
        ui.data_mut(|d| d.insert_temp(bar_offset, offset));
        ui.ctx().request_repaint();
    }
    if show_h && show_v {
        let corner = Rect::from_min_size(viewport.max, vec2(SCROLL_BAR, SCROLL_BAR));
        ui.painter().rect_filled(corner, 0.0, bg);
    }
    let edge = scaled(bg, 184, 239);
    // Fusion's PE_Frame strokes `drawRect` with the default bevel join, which
    // cuts a quarter of each corner pixel: it is 3/4 outline over the window.
    let corner = edge.lerp_to_gamma(bg, 0.25);
    let painter = ui.painter();
    painter.rect_stroke(
        outer,
        0.0,
        egui::Stroke::new(1.0, edge),
        egui::StrokeKind::Inside,
    );
    // A mesh, since a tessellated 1 px shape is feathered away.
    let (a, b) = (outer.min, outer.max);
    for at in [
        a,
        pos2(b.x - 1.0, a.y),
        pos2(a.x, b.y - 1.0),
        b - vec2(1.0, 1.0),
    ] {
        let mut pixel = egui::Mesh::default();
        pixel.add_colored_rect(Rect::from_min_size(at, vec2(1.0, 1.0)), corner);
        painter.add(pixel);
    }
    out.inner
}

/// Which bars `content` needs in a `frame`: `(horizontal, vertical)`.
fn bars_needed(content: egui::Vec2, frame: egui::Vec2) -> (bool, bool) {
    let mut h = content.x > frame.x;
    let mut v = content.y > frame.y;
    if v && !h {
        h = content.x > frame.x - SCROLL_BAR;
    }
    if h && !v {
        v = content.y > frame.y - SCROLL_BAR;
    }
    (h, v)
}

/// One Fusion scroll bar in `bar`; returns the offset after this frame's
/// clicks and drags. `max` is the largest offset, `view` and `content` the
/// viewport and content lengths along the bar, `step` what an end button
/// scrolls; all in the bar's own unit (pixels, or columns for a
/// [`ColumnScroll`]). `backdrop` is the parent's colour under the bar.
fn scroll_bar(
    ui: &mut Ui,
    bar: Rect,
    horizontal: bool,
    (offset, max, view, content): (f32, f32, f32, f32),
    step: f32,
    backdrop: Color32,
) -> f32 {
    use fusion_paint::ControlState;
    let along = |v: egui::Vec2| if horizontal { v.x } else { v.y };
    let span = |from: f32, to: f32| {
        if horizontal {
            Rect::from_min_max(
                pos2(bar.min.x + from, bar.min.y),
                pos2(bar.min.x + to, bar.max.y),
            )
        } else {
            Rect::from_min_max(
                pos2(bar.min.x, bar.min.y + from),
                pos2(bar.max.x, bar.min.y + to),
            )
        }
    };
    let length = along(bar.size());
    let track_len = (length - 2.0 * SCROLL_BAR).max(0.0);
    let id = ui.scope_id().with(("fusion_scroll_bar", horizontal));
    let track = ui.interact(
        span(SCROLL_BAR, length - SCROLL_BAR),
        id,
        egui::Sense::click_and_drag(),
    );
    ui.ctx().accesskit_node_builder(track.id, |node| {
        node.set_role(egui::accesskit::Role::ScrollBar);
        node.set_orientation(if horizontal {
            egui::accesskit::Orientation::Horizontal
        } else {
            egui::accesskit::Orientation::Vertical
        });
    });
    // `QCommonStyle::subControlRect`: an integer division, and with no range
    // the whole groove.
    let handle_len = if max > 0.0 {
        (track_len * view / content)
            .floor()
            .clamp(SCROLL_BAR_SLIDER_MIN.min(track_len), track_len)
    } else {
        track_len
    };
    let travel = track_len - handle_len;
    let handle_at = if max > 0.0 {
        (offset / max * travel).round()
    } else {
        0.0
    };
    let on_handle = |p: egui::Pos2| {
        let rel = along(p - track.rect.min);
        (handle_at..handle_at + handle_len).contains(&rel)
    };
    // Whether the track was pressed on the slider, kept until it is released.
    let held_id = id.with("held_on_slider");
    let held = if track.is_pointer_button_down_on() {
        let now = track.interact_pointer_pos().is_some_and(on_handle);
        Some(ui.data_mut(|d| *d.get_temp_mut_or(held_id, now)))
    } else {
        ui.data_mut(|d| d.remove_temp::<bool>(held_id));
        None
    };
    let slider_state = match held {
        Some(true) => ControlState::Pressed,
        None if track.hover_pos().is_some_and(on_handle) => ControlState::Hovered,
        _ => ControlState::Normal,
    };
    let mut offset = offset;
    if max > 0.0 && travel > 0.0 {
        if track.dragged() {
            offset += along(track.drag_delta()) / travel * max;
        } else if track.clicked()
            && let Some(p) = track.interact_pointer_pos()
        {
            let rel = along(p - track.rect.min);
            let page = if rel < handle_at {
                -view
            } else if rel > handle_at + handle_len {
                view
            } else {
                0.0
            };
            offset += page;
        }
    }
    let buttons =
        [(0.0, SCROLL_BAR, -1.0), (length - SCROLL_BAR, length, 1.0)].map(|(from, to, dir)| {
            let r = ui.interact(
                span(from, to),
                id.with(from.to_bits()),
                egui::Sense::click(),
            );
            if r.clicked() && max > 0.0 {
                offset += dir * step;
            }
            if r.is_pointer_button_down_on() {
                ControlState::Pressed
            } else if r.hovered() {
                ControlState::Hovered
            } else {
                ControlState::Normal
            }
        });
    let rgb = |c: Color32| [c.r(), c.g(), c.b()];
    let window = rgb(ui.visuals().panel_fill);
    let (width, pixels) = fusion_paint::scroll_bar_pixels(
        fusion_paint::ScrollBarPalette {
            window,
            button: window,
            base: rgb(ui.visuals().extreme_bg_color),
            window_text: rgb(ui.visuals().text_color()),
        },
        fusion_paint::ScrollBarOption {
            horizontal,
            length: length.round() as usize,
            slider: (handle_at as i64, handle_len as i64, slider_state),
            buttons,
        },
        rgb(backdrop),
    );
    ui.painter()
        .add(fusion_paint::pixel_grid_shape(bar.min, width, &pixels));
    offset.clamp(0.0, max.max(0.0))
}

/// An icon button when silx shows an icon for this action, else the text
/// button (silx has no icon file for it).
pub(crate) fn icon_or_text_button(
    ui: &mut Ui,
    icon: Option<&'static str>,
    text: &str,
    checked: bool,
    tooltip: &str,
) -> egui::Response {
    match icon {
        Some(name) => icon_button(ui, name, checked, true, tooltip),
        None => qt_tool_tip(ui.add(egui::Button::new(text).selected(checked)), tooltip),
    }
}

/// Number of textured (icon) meshes and image rects `add` paints; for tests.
#[cfg(test)]
pub(crate) fn textured_meshes(add: impl FnOnce(&mut Ui)) -> usize {
    let ctx = Context::default();
    let input = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(400.0, 200.0))),
        ..Default::default()
    };
    let mut add = Some(add);
    let mut out = ctx.run_ui(input, |ui| {
        if let Some(add) = add.take() {
            add(ui);
        }
    });
    out.textures_delta.clear();
    out.shapes
        .iter()
        .filter(|c| match &c.shape {
            egui::Shape::Mesh(m) => m.texture_id != egui::TextureId::default(),
            egui::Shape::Rect(r) => r.fill_texture_id() != egui::TextureId::default(),
            _ => false,
        })
        .count()
}

#[cfg(test)]
mod tests {
    #[test]
    fn combo_height_is_the_font_height_plus_eight() {
        assert_eq!(fusion_combo_height(17.0, false), 25.0);
        assert_eq!(fusion_combo_height(17.0, true), 25.0);
        assert_eq!(fusion_combo_height(20.0, false), 28.0);
        assert_eq!(fusion_combo_height(10.0, false), 22.0);
        assert_eq!(fusion_combo_height(14.0, true), 24.0);
    }

    use super::*;

    const BG: [u8; 3] = [239, 239, 239];

    /// The black pixels of `src` drawn at 64 px.
    fn black_pixels(src: &str) -> usize {
        let tree = resvg::usvg::Tree::from_str(src, icon_options()).expect("valid svg");
        let mut pixmap = resvg::tiny_skia::Pixmap::new(64, 64).expect("pixmap");
        let scale = 64.0 / tree.size().width();
        resvg::render(
            &tree,
            resvg::tiny_skia::Transform::from_scale(scale, scale),
            &mut pixmap.as_mut(),
        );
        pixmap
            .pixels()
            .iter()
            .filter(|p| p.alpha() == 255 && p.red() < 64 && p.green() < 64 && p.blue() < 64)
            .count()
    }

    /// silx draws the 'B' of `compare-align-origin` with an SVG `<text>`.
    #[test]
    fn an_icon_with_svg_text_draws_its_glyphs() {
        let src = svg_source("compare-align-origin").expect("bundled");
        let start = src.find("<text").expect("has text");
        let end = start + src[start..].find("</text>").expect("closed") + "</text>".len();
        let without = format!("{}{}", &src[..start], &src[end..]);
        assert!(
            black_pixels(src) > black_pixels(&without) + 20,
            "the text element draws nothing"
        );
    }

    /// The bounds of the menu-indicator arrows (6 x 4 pixel meshes) `add`
    /// paints, with the rect of the response it returns.
    fn arrows(add: impl FnOnce(&mut Ui) -> egui::Response) -> (Rect, Vec<Rect>) {
        let ctx = Context::default();
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(400.0, 200.0))),
            ..Default::default()
        };
        let mut add = Some(add);
        let mut button = Rect::NOTHING;
        let mut out = ctx.run_ui(input, |ui| {
            if let Some(add) = add.take() {
                button = add(ui).rect;
            }
        });
        out.textures_delta.clear();
        let found = out
            .shapes
            .iter()
            .filter_map(|c| match &c.shape {
                egui::Shape::Mesh(m) if m.texture_id == egui::TextureId::default() => {
                    Some(m.calc_bounds()).filter(|r| r.size() == vec2(6.0, 4.0))
                }
                _ => None,
            })
            .collect();
        (button, found)
    }

    /// silx's options button (`_PlotOptionButton.py:16`, `qtawesome` `mdi6.menu`)
    /// is a font glyph, not the 24 px svg: three bars 16 px wide whose left
    /// edge pixel is 7/8 covered, at (4, 6) in the 24 px box.
    #[test]
    fn the_options_button_draws_qtawesomes_menu_glyph() {
        let ctx = Context::default();
        ctx.set_visuals(crate::widget::palette::fusion_visuals());
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(400.0, 200.0))),
            ..Default::default()
        };
        let mut button = Rect::NOTHING;
        let mut out = ctx.run_ui(input, |ui| {
            button = popup_icon_button(ui, "mdi6-menu", false, true, "t").rect;
        });
        out.textures_delta.clear();
        let quads: Vec<(egui::Pos2, Color32)> = out
            .shapes
            .iter()
            .filter_map(|c| match &c.shape {
                egui::Shape::Mesh(m) if m.texture_id == egui::TextureId::default() => Some(m),
                _ => None,
            })
            .flat_map(|m| m.vertices.chunks(4))
            .map(|q| (q[0].pos, q[0].color))
            .collect();
        let origin = button.min + vec2(4.0, 3.0);
        assert!(
            quads.contains(&(origin + vec2(4.0, 7.0), Color32::from_black_alpha(224))),
            "{quads:?}"
        );
    }

    #[test]
    fn a_popup_icon_button_draws_fusions_arrow_in_its_bottom_right_corner() {
        let (button, found) = arrows(|ui| popup_icon_button(ui, "plot-symbols", false, true, "t"));
        assert_eq!(found.len(), 1, "{found:?}");
        let arrow = found[0];
        // Qt's 6 x 3 arrow from half a row into the 6 x 6 indicator, 8 px in
        // from the right edge and the bottom of the button.
        assert_eq!(arrow.min.x, button.max.x - 8.0);
        assert_eq!(arrow.min.y, button.max.y - 7.0);
    }

    /// `qt_fusion_draw_arrow` in the 12 x 31 menu area: 8 x 4, from row 13.5,
    /// each pixel as covered as Qt's antialiasing leaves it.
    #[test]
    fn a_dropdown_buttons_arrow_has_qts_coverage() {
        let ctx = Context::default();
        let mut vis = egui::Visuals::light();
        vis.override_text_color = Some(Color32::BLACK);
        ctx.set_visuals(vis);
        let mut rect = Rect::NOTHING;
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            rect = dropdown_arrow_button(ui, false, "a", "a").rect;
        });
        out.textures_delta.clear();
        let alpha = |x: f32, y: f32| painted_at(&out.shapes, rect.min + vec2(x + 0.5, y + 0.5)).a();
        // Full coverage is the text colour's alpha 160.
        for (row, from, expect) in [
            (13, 2, [60, 80, 80, 80, 80, 80, 80, 60]),
            (14, 2, [20, 140, 160, 160, 160, 160, 140, 20]),
            (17, 2, [0, 0, 0, 20, 20, 0, 0, 0]),
        ] {
            for (i, want) in expect.into_iter().enumerate() {
                let got = alpha((from + i) as f32, row as f32);
                assert!(got.abs_diff(want) <= 2, "row {row}, {i}: {got} != {want}");
            }
        }
    }

    /// A `MenuButtonPopup` arrow is the right 12 px of the button's own
    /// rect, so it starts where the icon part ends, with no layout gap, also
    /// when drawn inside a child scope (a `fusion_enabled_ui`).
    #[test]
    fn a_dropdown_arrow_is_glued_to_its_button_even_in_a_scope() {
        for scoped in [false, true] {
            let ctx = Context::default();
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(400.0, 200.0))),
                ..Default::default()
            };
            let mut rects = None;
            let mut out = ctx.run_ui(input, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 1.0;
                    let icon = icon_button(ui, "plot-symbols", false, true, "t").rect;
                    let arrow = if scoped {
                        ui.scope(|ui| dropdown_arrow_button(ui, false, "a", "a"))
                            .inner
                    } else {
                        dropdown_arrow_button(ui, false, "a", "a")
                    };
                    let next = icon_button(ui, "plot-symbols", false, true, "t").rect;
                    rects = Some((icon, arrow.rect, next));
                });
            });
            out.textures_delta.clear();
            let (icon, arrow, next) = rects.unwrap();
            assert_eq!(arrow.min.x, icon.max.x, "scoped={scoped}");
            assert_eq!(next.min.x, arrow.max.x + 1.0, "scoped={scoped}");
        }
    }

    /// Widths of the widgets `add` draws, in one frame, with Qt's
    /// `horizontalAdvance` of `text` in the body and button fonts.
    fn text_widths(
        text: &str,
        add: impl FnOnce(&mut Ui, &str) -> egui::Response,
    ) -> (f32, f32, f32) {
        let ctx = Context::default();
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(600.0, 200.0))),
            ..Default::default()
        };
        let mut add = Some(add);
        let mut width = 0.0;
        let mut advances = (0.0, 0.0);
        let mut out = ctx.run_ui(input, |ui| {
            if let Some(add) = add.take() {
                width = add(ui, text).rect.width();
            }
            let advance = |style| {
                let font = egui::TextStyle::resolve(&style, ui.style());
                crate::widget::qt_font_metrics::text_width(ui.ctx(), &font, text)
            };
            advances = (
                advance(egui::TextStyle::Body),
                advance(egui::TextStyle::Button),
            );
        });
        out.textures_delta.clear();
        (width, advances.0, advances.1)
    }

    const CAPTIONS: [&str; 7] = [
        "AV",
        "Background",
        "Reduced chisq:",
        "Status:",
        "A rather long caption",
        "Weighted fit",
        "Function",
    ];

    #[test]
    fn a_qt_label_is_as_wide_as_its_bounding_rect_rounded_up() {
        let mut differs = false;
        for text in CAPTIONS {
            let (width, _, _) = text_widths(text, qt_label);
            let ctx = Context::default();
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(600.0, 200.0))),
                ..Default::default()
            };
            let mut bound = 0.0;
            let mut body = 0.0;
            let mut out = ctx.run_ui(input, |ui| {
                let font = egui::TextStyle::Body.resolve(ui.style());
                bound = crate::widget::qt_font_metrics::text_width(ui.ctx(), &font, text);
                body = crate::widget::qt_font_metrics::horizontal_advance(ui.ctx(), &font, text);
            });
            out.textures_delta.clear();
            assert_eq!(width, bound, "{text}");
            differs |= bound != body;
        }
        assert!(
            differs,
            "no caption tells boundingRect from horizontalAdvance"
        );
    }

    /// Qt centres a button's text in whole pixels (integer division), so the
    /// text starts at a whole offset from the frame even when the leftover
    /// width is odd.
    #[test]
    fn push_button_text_starts_on_a_whole_pixel_of_the_frame() {
        let mut odd = false;
        for text in ["Estimate", "Dismiss", "Start Fit", "Configure"] {
            let ctx = Context::default();
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(600.0, 200.0))),
                ..Default::default()
            };
            let mut frame_left = 0.0;
            let mut content = 0.0;
            let mut out = ctx.run_ui(input, |ui| {
                let font = egui::TextStyle::Button.resolve(ui.style());
                content = crate::widget::qt_font_metrics::text_width(ui.ctx(), &font, text);
                frame_left = push_button(ui, text, None, false, false).rect.min.x;
            });
            out.textures_delta.clear();
            let text_x = out
                .shapes
                .iter()
                .find_map(|s| match &s.shape {
                    egui::epaint::Shape::Text(t) => Some(t.pos.x),
                    _ => None,
                })
                .expect("button text");
            let left = text_x - frame_left;
            assert_eq!(left, left.floor(), "{text}");
            odd |= (push_button_width(content) - content) % 2.0 != 0.0;
        }
        assert!(odd, "no caption leaves an odd margin");
    }

    /// `CE_PushButtonLabel` (qcommonstyle.cpp:1339) centres pixmap + 4 + text
    /// as one label, then starts the text at the pixmap's right edge + 2
    /// (`iconSpacing / 2`): the text sits 2 px closer to the icon than the
    /// 4 px `sizeHint` reserves.
    #[test]
    fn a_push_button_with_an_icon_starts_its_text_two_pixels_after_the_icon() {
        let ctx = Context::default();
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(600.0, 200.0))),
            ..Default::default()
        };
        let mut frame = Rect::NOTHING;
        let mut advance = 0.0;
        let mut out = ctx.run_ui(input, |ui| {
            let font = egui::TextStyle::Button.resolve(ui.style());
            advance = crate::widget::qt_font_metrics::text_width(ui.ctx(), &font, "Close");
            frame = push_button(ui, "Close", Some("dialog-close"), false, true).rect;
        });
        out.textures_delta.clear();
        let text_x = out
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                egui::epaint::Shape::Text(t) => Some(t.pos.x),
                _ => None,
            })
            .expect("button text");
        let icon_x = frame.min.x + ((frame.width() - (16.0 + 4.0 + advance)) / 2.0).floor();
        assert_eq!(text_x, icon_x + 16.0 + 2.0);
    }

    /// qcommonstyle.cpp:1339 centres the icon in whole pixels: 4 rows below
    /// the top of a 25 px button.
    #[test]
    fn a_push_button_icon_starts_four_pixels_below_the_frame() {
        let ctx = Context::default();
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(600.0, 200.0))),
            ..Default::default()
        };
        let mut frame = Rect::NOTHING;
        let mut out = ctx.run_ui(input, |ui| {
            frame = push_button(ui, "Close", Some("dialog-close"), false, true).rect;
        });
        out.textures_delta.clear();
        // The icon is the only 16x16 textured mesh of the button.
        let icon = out
            .shapes
            .iter()
            .map(|s| s.shape.visual_bounding_rect())
            .find(|r| r.size() == vec2(16.0, 16.0))
            .expect("button icon");
        assert_eq!(icon.min.y - frame.min.y, 4.0);
    }

    /// The y of the first text shape and its line height, from the top of `frame`.
    fn text_top_and_line(out: &egui::FullOutput, frame: Rect) -> (f32, f32) {
        out.shapes
            .iter()
            .find_map(|s| match &s.shape {
                egui::epaint::Shape::Text(t) => Some((t.pos.y - frame.min.y, t.galley.size().y)),
                _ => None,
            })
            .expect("text")
    }

    /// `CE_PushButtonLabel` and `CE_ComboBoxLabel` draw their text with
    /// `drawItemText`, which rounds the half pixel (qcommonstyle.cpp:1398,
    /// qfusionstyle.cpp:851). Some line heights leave an odd gap in the 25 px
    /// button and the 21 px edit field of a combo.
    #[test]
    fn a_button_and_a_combo_round_the_half_pixel_of_their_text_row() {
        let ctx = Context::default();
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(600.0, 200.0))),
            ..Default::default()
        };
        let (mut odd_button, mut odd_combo) = (false, false);
        for px in 10..=18 {
            let mut frame = Rect::NOTHING;
            let mut out = ctx.run_ui(input.clone(), |ui| {
                ui.style_mut().text_styles.insert(
                    egui::TextStyle::Button,
                    egui::FontId::proportional(px as f32),
                );
                frame = push_button(ui, "Close", None, false, true).rect;
            });
            out.textures_delta.clear();
            let (top, line) = text_top_and_line(&out, frame);
            odd_button |= (frame.height() - line) % 2.0 != 0.0;
            assert_eq!(
                top,
                crate::widget::qt_font_metrics::drawn_text_offset(frame.height(), line),
                "button {px}px"
            );

            let mut out = ctx.run_ui(input.clone(), |ui| {
                ui.style_mut().text_styles.insert(
                    egui::TextStyle::Button,
                    egui::FontId::proportional(px as f32),
                );
                let (rect, _) = ui.allocate_exact_size(vec2(100.0, 25.0), egui::Sense::hover());
                frame = rect;
                ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
                    fusion_combo_sized(ui, "combo", vec2(100.0, 25.0), None, "Text", |_| {});
                });
            });
            out.textures_delta.clear();
            let (top, line) = text_top_and_line(&out, frame);
            let edit = 25.0 - 4.0;
            odd_combo |= (edit - line) % 2.0 != 0.0;
            assert_eq!(
                top,
                2.0 + crate::widget::qt_font_metrics::drawn_text_offset(edit, line),
                "combo {px}px"
            );
        }
        assert!(odd_button && odd_combo, "no size leaves an odd gap");
    }

    /// `PE_IndicatorCheckBox` (qfusionstyle.cpp:595-626) strokes its tick
    /// from (pad + 0.11 h, 0.47 h) through (0.5 h, h - pad) to (h - pad, pad)
    /// on the 13 px rect, shifted by (-0.3, 1), and draws the box square.
    #[test]
    fn a_checked_box_draws_qts_tick_path() {
        let ctx = Context::default();
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(600.0, 200.0))),
            ..Default::default()
        };
        let mut frame = Rect::NOTHING;
        let mut out = ctx.run_ui(input, |ui| {
            frame = fusion_checkbox(ui, &mut true, "Force").rect;
        });
        out.textures_delta.clear();
        let tick = out
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                egui::epaint::Shape::Path(p) if p.points.len() == 3 => Some(p.clone()),
                _ => None,
            })
            .expect("tick");
        let top = tick.points[1].y - frame.min.y;
        let pad = 1.0 + 13.0 * 0.13;
        let want = ((frame.height() - 14.0) / 2.0).floor() + 13.0 - pad + 1.0;
        assert!((top - want).abs() < 1e-3, "{top} {want}");
        assert!((tick.points[1].x - frame.min.x - (6.5 - 0.3)).abs() < 1e-3);
        assert!((tick.stroke.width - 1.69).abs() < 1e-3);
        let box_radius = out.shapes.iter().find_map(|s| match &s.shape {
            egui::epaint::Shape::Rect(r) => Some(r.corner_radius),
            _ => None,
        });
        assert_eq!(box_radius, Some(egui::CornerRadius::ZERO));
    }

    /// A `QCheckBox` is sunken while pressed with the pointer over it
    /// (qabstractbutton.cpp:434-438); released, or dragged off, it shows the
    /// gradient.
    #[test]
    fn a_checkbox_is_sunken_only_while_pressed_over_it() {
        use egui::{Event, PointerButton, Pos2};
        let ctx = Context::default();
        let screen = Rect::from_min_size(Pos2::ZERO, vec2(200.0, 100.0));
        let inside = egui::pos2(8.0, 8.0);
        let outside = egui::pos2(150.0, 80.0);
        let frame = |events: Vec<Event>| {
            let input = egui::RawInput {
                screen_rect: Some(screen),
                events,
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| {
                ui.visuals_mut().dark_mode = false;
                ui.visuals_mut().extreme_bg_color = Color32::from_gray(255);
                ui.visuals_mut().override_text_color = Some(Color32::BLACK);
                fusion_checkbox(ui, &mut false, "Force");
            });
            out.textures_delta.clear();
            // The first rect is the box fill.
            out.shapes
                .iter()
                .find_map(|s| match &s.shape {
                    egui::epaint::Shape::Rect(r) if r.fill != Color32::TRANSPARENT => Some(r.fill),
                    _ => None,
                })
                .expect("fill")
        };
        let press = |pressed| Event::PointerButton {
            pos: inside,
            button: PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        };
        let gradient = Color32::from_gray(255);
        let sunken = Color32::from_gray(216);
        frame(vec![Event::PointerMoved(inside)]);
        assert_eq!(frame(vec![Event::PointerMoved(inside)]), gradient);
        frame(vec![press(true)]);
        assert_eq!(frame(vec![]), sunken);
        assert_eq!(frame(vec![Event::PointerMoved(outside)]), gradient);
        assert_eq!(frame(vec![press(false)]), gradient);
    }

    /// A sunken combo (popup open) draws its edit field 1 px down and right
    /// (qfusionstyle.cpp:3024-3026).
    #[test]
    fn an_open_combo_draws_its_text_one_pixel_down_and_right() {
        let ctx = Context::default();
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(600.0, 200.0))),
            ..Default::default()
        };
        let at = |open: bool| {
            let mut out = ctx.run_ui(input.clone(), |ui| {
                if open {
                    egui::Popup::open_id(ui.ctx(), egui::Id::unique("combo"));
                }
                fusion_combo_sized(ui, "combo", vec2(100.0, 25.0), None, "Text", |_| {});
            });
            out.textures_delta.clear();
            out.shapes
                .iter()
                .find_map(|s| match &s.shape {
                    egui::epaint::Shape::Text(t) => Some(t.pos),
                    _ => None,
                })
                .expect("text")
        };
        let released = at(false);
        let pressed = at(true);
        assert_eq!(pressed - released, vec2(1.0, 1.0));
    }

    /// `drawItemText` centres a text-only label by its line's fractional
    /// advance (`qpainter.cpp:7460`); Qt rasterizes at the quarter device
    /// pixel below. Measured as the ink's centroid against the same caption
    /// drawn at a whole x.
    #[test]
    fn a_push_button_label_starts_at_the_quarter_pixel_below_its_centre() {
        use crate::widget::qt_font_metrics::{horizontal_advance_f, text_font};
        // The caption's ink centroid x in device pixels, and its advance.
        let centroid = |ppp: f32, text: &'static str, width: Option<f32>| {
            let advance = std::rc::Rc::new(std::cell::Cell::new(0.0));
            let seen = advance.clone();
            let mut h = egui_kittest::Harness::builder()
                .with_accessibility_check(false)
                .with_size(vec2(160.0, 45.0))
                .with_pixels_per_point(ppp)
                .renderer(egui_kittest::wgpu::WgpuTestRenderer::from_render_state(
                    crate::test_util::render_state(),
                ))
                .build_ui(move |ui| {
                    ui.ctx()
                        .set_visuals(crate::widget::palette::fusion_visuals());
                    let font = egui::TextStyle::Button.resolve(ui.style());
                    seen.set(horizontal_advance_f(ui.ctx(), &font, text));
                    let at = Rect::from_min_size(pos2(10.0, 10.0), vec2(140.0, 25.0));
                    let mut c = ui.new_child(egui::UiBuilder::new().max_rect(at));
                    match width {
                        Some(w) => {
                            push_button_sized(&mut c, text, None, false, false, w);
                        }
                        None => {
                            let font = text_font(ui.ctx(), &font);
                            let galley =
                                ui.painter()
                                    .layout_no_wrap(text.into(), font, Color32::BLACK);
                            ui.painter()
                                .galley(pos2(20.0, 15.0), galley, Color32::BLACK);
                        }
                    }
                });
            h.run();
            let img = h.render().expect("headless wgpu render");
            let grey = |x: u32, y: u32| {
                let p = img.get_pixel(x, y);
                let a = f64::from(p[3]);
                (f64::from(p[0]) * a + 239.0 * (255.0 - a)) / 255.0
            };
            let (mut ink, mut moment) = (0.0_f64, 0.0_f64);
            let px = |v: f32| (v * ppp) as u32;
            let right = 10.0 + width.unwrap_or(140.0) - 4.0;
            for y in px(14.0)..px(31.0) {
                // The fill left of the caption, which only varies down the rows.
                let fill = grey(px(13.0), y);
                for x in px(13.0)..px(right) {
                    let dark = (fill - grey(x, y)).max(0.0);
                    ink += dark;
                    moment += dark * f64::from(x);
                }
            }
            ((moment / ink) as f32, advance.get())
        };
        for ppp in [1.0_f32, 2.0] {
            for text in ["Estimate", "Configure"] {
                let (whole, _) = centroid(ppp, text, None);
                for w in [100.0_f32, 101.0] {
                    let (got, advance) = centroid(ppp, text, Some(w));
                    let start = ((w - advance) / 2.0 * ppp * 4.0).floor() / 4.0;
                    // The button starts at x 10, the whole-x caption at 20.
                    let off = got - 10.0 * ppp - start - (whole - 20.0 * ppp);
                    assert!(off.abs() < 0.1, "{text} {w} @{ppp}: {off}");
                }
            }
        }
    }

    #[test]
    fn a_push_button_is_its_bounding_width_plus_14_but_at_least_80() {
        for text in CAPTIONS {
            let (width, _, button) =
                text_widths(text, |ui, t| push_button(ui, t, None, false, false));
            assert_eq!(width, (button + 14.0).max(80.0), "{text}");
        }
    }

    /// Probed on Qt Fusion at 7, 9, 11 and 14 pt: a `QCheckBox` is the text
    /// rect's height plus 5 tall; its box starts `(H - 14) / 2` and its text
    /// `(H - fontHeight) / 2` below the top: the box rounded down
    /// (`QRect` arithmetic), the baseline half up (`qpainter.cpp:7425`). The
    /// label starts at `SE_CheckBoxContents`, the indicator's last column plus
    /// the 6 px spacing (`qcommonstyle.cpp:2471-2475`).
    #[test]
    fn a_checkbox_places_box_and_text_by_its_qt_height() {
        for px in [9.0_f32, 12.0, 15.0, 19.0] {
            let ctx = Context::default();
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(400.0, 200.0))),
                ..Default::default()
            };
            let mut rect = Rect::NOTHING;
            let mut want = (0.0, 0.0, 0.0, 19.0);
            let mut out = ctx.run_ui(input, |ui| {
                ui.style_mut()
                    .text_styles
                    .insert(egui::TextStyle::Body, egui::FontId::proportional(px));
                rect = fusion_checkbox(ui, &mut false, "Weighted fit").rect;
                let font = egui::TextStyle::Body.resolve(ui.style());
                let h = crate::widget::qt_font_metrics::height(ui.ctx(), &font);
                want = (
                    h + 5.0,
                    ((h + 5.0 - 14.0) / 2.0).floor(),
                    3.0 + crate::widget::qt_font_metrics::galley_shift(ui.ctx(), &font),
                    19.0,
                );
            });
            out.textures_delta.clear();
            assert_eq!(rect.height(), want.0, "{px}px height");
            let box_top = out
                .shapes
                .iter()
                .find_map(|s| match &s.shape {
                    egui::epaint::Shape::Rect(r) => Some(r.rect.min.y),
                    _ => None,
                })
                .expect("box");
            let text = out
                .shapes
                .iter()
                .find_map(|s| match &s.shape {
                    egui::epaint::Shape::Text(t) => Some(t.pos),
                    _ => None,
                })
                .expect("text");
            assert_eq!(text.x - rect.min.x, want.3, "{px}px text x");
            let text_top = text.y;
            assert_eq!(box_top - rect.min.y, want.1, "{px}px box");
            assert_eq!(text_top - rect.min.y, want.2, "{px}px text");
        }
    }

    /// `QCheckBox::sizeHint` (qcheckbox.cpp:266-281): the bounding width plus
    /// the 14 px box, `CT_CheckBox`'s 4 px label margins and the 6 px spacing.
    #[test]
    fn a_checkbox_is_box_label_margins_spacing_and_bounding_width() {
        for text in CAPTIONS {
            let (width, body, _) = text_widths(text, |ui, t| fusion_checkbox(ui, &mut false, t));
            assert_eq!(width, 14.0 + 4.0 + 6.0 + body, "{text}");
        }
    }

    /// `QCheckBox(text).sizeHint()` probed under Fusion in Noto Sans at 96 dpi:
    /// `(pt, text, width, height)`.
    #[test]
    fn a_checkbox_is_as_big_as_the_qt_fusion_size_hint() {
        use crate::test_util::HeadlessRun;
        const ROWS: [(f32, &str, f32, f32); 12] = [
            (8.0, "conditional", 82.0, 20.0),
            (8.0, "Weighted fit", 87.0, 20.0),
            (8.0, "Use anchors", 88.0, 20.0),
            (9.0, "conditional", 87.0, 22.0),
            (9.0, "Weighted fit", 94.0, 22.0),
            (9.0, "AV", 40.0, 22.0),
            (10.0, "conditional", 92.0, 23.0),
            (10.0, "Use anchors", 100.0, 23.0),
            (10.0, "AV", 40.0, 23.0),
            (12.0, "conditional", 108.0, 27.0),
            (12.0, "Weighted fit", 116.0, 27.0),
            (12.0, "Use anchors", 117.0, 27.0),
        ];
        let bytes = crate::test_util::NOTO_SANS;
        let ctx = Context::default();
        let mut defs = egui::FontDefinitions::default();
        defs.font_data
            .insert("noto".into(), egui::FontData::from_static(bytes).into());
        defs.families
            .insert(egui::FontFamily::Name("noto".into()), vec!["noto".into()]);
        ctx.set_fonts(defs);
        let mut wrong = Vec::new();
        for (pt, text, width, height) in ROWS {
            let _ = ctx.run_headless(egui::RawInput::default(), |ui| {
                ui.style_mut().text_styles.insert(
                    egui::TextStyle::Body,
                    egui::FontId::new(pt * 96.0 / 72.0, egui::FontFamily::Name("noto".into())),
                );
                let got = fusion_checkbox(ui, &mut false, text).rect.size();
                if got != vec2(width, height) {
                    wrong.push(format!(
                        "{pt} pt {text:?}: got {got:?}, Qt {width}x{height}"
                    ));
                }
            });
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }

    /// A read-only line edit is `QLineEdit::sizeHint` high and starts its text
    /// where `QLineEdit::paintEvent` does: a probed 3 px in from the left, the
    /// 1 px frame plus the 2 px horizontal margin.
    #[test]
    fn a_read_only_line_edit_follows_the_qt_line_edit_rules() {
        let ctx = Context::default();
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(400.0, 200.0))),
            ..Default::default()
        };
        let mut rect = Rect::NOTHING;
        let mut want = (0.0, 0.0);
        let mut out = ctx.run_ui(input, |ui| {
            rect = read_only_line_edit(ui, "Status", 100.0).rect;
            let font = egui::TextStyle::Body.resolve(ui.style());
            let font_height = crate::widget::qt_font_metrics::height(ui.ctx(), &font);
            let height = crate::widget::form::line_edit_height(font_height);
            let top = crate::widget::form::line_edit_text_top(height, font_height)
                + crate::widget::qt_font_metrics::galley_shift(ui.ctx(), &font);
            want = (height, top);
        });
        let text = out
            .shapes
            .iter()
            .find_map(|c| match &c.shape {
                egui::Shape::Text(t) => Some(t.pos),
                _ => None,
            })
            .expect("text");
        out.textures_delta.clear();
        assert_eq!(rect.height(), want.0);
        assert_eq!(text - rect.min, vec2(3.0, want.1));
    }

    /// Tab selects a read-only `QLineEdit`'s text and a drag selects part of
    /// it (qlineedit.cpp focusInEvent); it keeps the arrow cursor (:1349).
    #[test]
    fn a_read_only_line_edit_is_selectable() {
        use egui_kittest::kittest::{NodeT, Queryable};
        fn copied(h: &mut egui_kittest::Harness<'_, &'static str>) -> Option<String> {
            h.event(egui::Event::Copy);
            h.step();
            h.output()
                .platform_output
                .commands
                .iter()
                .find_map(|c| match c {
                    egui::OutputCommand::CopyText(text) => Some(text.clone()),
                    _ => None,
                })
        }
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .build_ui_state(
                |ui, text: &mut &'static str| {
                    read_only_line_edit(ui, text, 200.0);
                },
                "Ready to Fit",
            );
        h.run();
        h.key_press(egui::Key::Tab);
        h.run();
        assert_eq!(copied(&mut h).as_deref(), Some("Ready to Fit"));
        // `setText` deselects.
        *h.state_mut() = "Fit in progress";
        h.run();
        assert_eq!(copied(&mut h), None);

        let rect = h.get_by_role(egui::accesskit::Role::TextInput).rect();
        let (from, to) = (rect.left_center(), rect.right_center());
        h.hover_at(from + vec2(1.0, 0.0));
        h.step();
        assert_eq!(
            h.output().platform_output.cursor_icon,
            egui::CursorIcon::Default
        );
        h.drag_at(from + vec2(1.0, 0.0));
        h.step();
        h.hover_at(to - vec2(1.0, 0.0));
        h.step();
        h.drop_at(to - vec2(1.0, 0.0));
        h.run();
        assert_eq!(copied(&mut h).as_deref(), Some("Fit in progress"));
        // Typing changes nothing.
        h.event(egui::Event::Text("x".into()));
        h.run();
        let field = h.get_by_role(egui::accesskit::Role::TextInput);
        assert_eq!(
            field.accesskit_node().value().as_deref(),
            Some("Fit in progress")
        );
    }

    /// A read-only `QLineEdit`'s menu holds Copy, for a selection, and
    /// Select All, while some text is unselected; opening it keeps the
    /// selection (`QLineEdit::createStandardContextMenu`).
    #[test]
    fn a_read_only_line_edit_has_the_qt_context_menu() {
        use egui_kittest::kittest::{NodeT, Queryable};
        fn copied(h: &egui_kittest::Harness<'_>) -> Option<String> {
            h.output()
                .platform_output
                .commands
                .iter()
                .find_map(|c| match c {
                    egui::OutputCommand::CopyText(text) => Some(text.clone()),
                    _ => None,
                })
        }
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .with_size(vec2(400.0, 300.0))
            .build_ui(|ui| {
                read_only_line_edit(ui, "Ready to Fit", 200.0);
            });
        h.run();
        let rect = h.get_by_role(egui::accesskit::Role::TextInput).rect();
        let open = |h: &mut egui_kittest::Harness<'_>| {
            for pressed in [true, false] {
                h.event(egui::Event::PointerButton {
                    pos: rect.left_center() + vec2(2.0, 0.0),
                    button: egui::PointerButton::Secondary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                });
                h.step();
            }
            h.run();
        };
        let enabled = |h: &egui_kittest::Harness<'_>, label| {
            !h.get_by_label_contains(label)
                .accesskit_node()
                .is_disabled()
        };
        h.hover_at(rect.left_center() + vec2(2.0, 0.0));
        h.run();
        open(&mut h);
        assert!(!enabled(&h, "Copy"));
        assert!(enabled(&h, "Select All"));
        h.key_press(egui::Key::Escape);
        h.run();
        // A right click keeps the dragged selection it would copy.
        let start = rect.left_center() + vec2(20.0, 0.0);
        h.drag_at(start);
        h.step();
        h.hover_at(start + vec2(30.0, 0.0));
        h.step();
        h.drop_at(start + vec2(30.0, 0.0));
        h.run();
        open(&mut h);
        h.get_by_label_contains("Copy").click();
        h.step();
        let dragged = copied(&h).expect("the dragged text");
        assert!(!dragged.is_empty() && dragged.len() < "Ready to Fit".len());
        h.run();
        open(&mut h);
        h.get_by_label_contains("Select All").click();
        h.run();
        open(&mut h);
        assert!(enabled(&h, "Copy"));
        assert!(!enabled(&h, "Select All"));
        h.get_by_label_contains("Copy").click();
        h.step();
        assert_eq!(copied(&h).as_deref(), Some("Ready to Fit"));
        // The field is focused again, its selection kept.
        h.run();
        assert!(h.get_by_role(egui::accesskit::Role::TextInput).is_focused());
        h.event(egui::Event::Copy);
        h.step();
        assert_eq!(copied(&h).as_deref(), Some("Ready to Fit"));
    }

    /// A focused line edit's outline is Fusion's `highlightedOutline`.
    #[test]
    fn a_focused_read_only_line_edit_has_the_highlight_outline() {
        let outlined = |h: &egui_kittest::Harness<'_>| {
            h.output().shapes.iter().any(|c| match &c.shape {
                egui::Shape::Mesh(m) => m
                    .vertices
                    .iter()
                    .any(|v| v.color == Color32::from_rgb(38, 112, 158)),
                _ => false,
            })
        };
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .build_ui(|ui| {
                read_only_line_edit(ui, "Ready", 200.0);
            });
        h.run();
        assert!(!outlined(&h));
        h.key_press(egui::Key::Tab);
        h.run();
        assert!(outlined(&h));
    }

    /// Escape is not a `QLineEdit`'s key, so the field keeps focus.
    #[test]
    fn escape_leaves_a_read_only_line_edit_focused() {
        use egui_kittest::kittest::Queryable;
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .build_ui(|ui| {
                read_only_line_edit(ui, "Ready", 200.0);
            });
        h.run();
        h.key_press(egui::Key::Tab);
        h.run();
        h.key_press(egui::Key::Escape);
        h.run();
        let field = h.get_by_role(egui::accesskit::Role::TextInput);
        assert!(field.is_focused());
    }

    /// A button's accessible name and its hover tooltip are separate: a
    /// `&str` is both, and a name without a tooltip shows nothing on hover.
    #[test]
    fn a_buttons_accessible_name_needs_no_tooltip() {
        use egui_kittest::kittest::Queryable;
        let named = ButtonText {
            name: "Print preview",
            tooltip: None,
        };
        // The button, and the tooltip when one shows.
        for (text, labelled) in [("Print preview".into(), 2), (named, 1)] {
            let mut h = egui_kittest::Harness::builder()
                .with_accessibility_check(false)
                .build_ui(move |ui| {
                    popup_icon_button(ui, "document-print", false, true, text);
                });
            h.get_by_label("Print preview").hover();
            // Past egui's tooltip delay.
            for _ in 0..8 {
                h.step();
            }
            assert_eq!(h.query_all_by_label("Print preview").count(), labelled);
        }
    }

    #[test]
    fn an_empty_tooltip_shows_nothing() {
        use egui_kittest::kittest::Queryable;
        fn shows(text: &'static str, button: fn(&mut Ui, &str)) -> bool {
            let mut h = egui_kittest::Harness::builder()
                .with_accessibility_check(false)
                .build_ui(move |ui| button(ui, text));
            h.get_by_role(egui::accesskit::Role::Button).hover();
            // Past egui's tooltip delay.
            for _ in 0..8 {
                h.step();
            }
            h.ctx.memory(|m| {
                m.areas()
                    .visible_layer_ids()
                    .iter()
                    .any(|layer| layer.order == egui::Order::Tooltip)
            })
        }
        let buttons: [fn(&mut Ui, &str); 4] = [
            |ui, tip| {
                icon_button(ui, "remove", false, true, tip);
            },
            |ui, tip| {
                dropdown_arrow_button(ui, false, "a", tip);
            },
            |ui, tip| {
                icon_or_text_button(ui, None, "x", false, tip);
            },
            |ui, tip| {
                let spec = crate::widget::form::SpinSpec {
                    range: 0..=9i32,
                    decimals: None,
                    step: |v: i32, _| v,
                    caption: egui::Id::unique("cap"),
                    tooltip: tip,
                    up_label: "up",
                    down_label: "down",
                };
                // The arrows carry no tooltip: only the value does.
                ui.add_enabled_ui(true, |ui| {
                    crate::widget::form::spin_box_by_width(ui, &mut 1, &spec, 80.0);
                });
            },
        ];
        for (i, button) in buttons.into_iter().enumerate().take(3) {
            assert!(shows("t", button), "button {i}");
            assert!(!shows("", button), "button {i}");
        }
        let spin = buttons[3];
        let shows_on_value = |text: &'static str| {
            let mut h = egui_kittest::Harness::builder()
                .with_accessibility_check(false)
                .build_ui(move |ui| spin(ui, text));
            h.get_by_role(egui::accesskit::Role::SpinButton).hover();
            for _ in 0..8 {
                h.step();
            }
            h.ctx.memory(|m| {
                m.areas()
                    .visible_layer_ids()
                    .iter()
                    .any(|layer| layer.order == egui::Order::Tooltip)
            })
        };
        assert!(shows_on_value("t"), "spin box");
        assert!(!shows_on_value(""), "spin box");
    }

    #[test]
    fn a_plain_icon_button_has_no_arrow() {
        let (_, found) = arrows(|ui| icon_button(ui, "plot-symbols", false, true, "t"));
        assert!(found.is_empty());
    }

    #[test]
    fn silx_icons_of_the_mask_ruler_viewpoint_and_roi_controls_are_bundled() {
        for name in [
            "ruler",
            "mask-invert",
            "mask-clear",
            "mask-clear-all",
            "document-open",
            "plot-roi-below",
            "plot-roi-between",
            "plot-roi-above",
            "cube-front",
            "cube-bottom",
            "cube-left",
            "arrow-keys",
            "side-histograms",
        ] {
            assert!(svg_source(name).is_some(), "{name} is not bundled");
        }
    }

    /// silx's Function combo, measured on its fit_bar render (Noto Sans
    /// 12 px): the widest item, "Degree N Polynomial", makes the combo 146 px
    /// wide, one more than its glyph ink gives.
    #[test]
    fn a_combos_width_follows_qts_bounding_rect_of_the_widest_item() {
        let bytes = crate::test_util::NOTO_SANS;
        let ctx = Context::default();
        let mut defs = egui::FontDefinitions::default();
        defs.font_data
            .insert("noto".into(), egui::FontData::from_static(bytes).into());
        defs.families
            .entry(egui::FontFamily::Proportional)
            .or_default()
            .insert(0, "noto".into());
        ctx.set_fonts(defs);
        ctx.all_styles_mut(|s| {
            s.text_styles
                .insert(egui::TextStyle::Button, egui::FontId::proportional(12.0));
        });
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(400.0, 200.0))),
            ..Default::default()
        };
        let mut width = 0.0;
        for _ in 0..2 {
            let mut out = ctx.run_ui(input.clone(), |ui| {
                width = fusion_combo_hint_width(ui, ["Degree 5 Polynomial", "Gaussians"], false);
            });
            out.textures_delta.clear();
        }
        assert_eq!(width, 146.0);
    }

    /// Qt's Fusion `QComboBox::sizeHint`: the text's `boundingRect` width plus
    /// 16 + 4 for an icon, plus 30 (frame 2, `max(23, 2 * 6 + 14)` for the
    /// arrow, Fusion's own 2).
    #[test]
    fn a_combos_natural_width_is_bounding_rect_plus_30_and_plus_20_with_an_icon() {
        let ctx = Context::default();
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(400.0, 200.0))),
            ..Default::default()
        };
        let mut widths = Vec::new();
        let mut inks = Vec::new();
        let mut out = ctx.run_ui(input, |ui| {
            for text in ["Dim1-Dim2", "Linear", "A"] {
                let font = egui::TextStyle::Button.resolve(ui.style());
                let galley =
                    ui.painter()
                        .layout_no_wrap(text.to_owned(), font, egui::Color32::WHITE);
                let _ = galley;
                inks.push(bounding_rect_width(
                    ui,
                    &egui::TextStyle::Button.resolve(ui.style()),
                    text,
                ));
                for icon in [None, Some("cube-front")] {
                    let scope = ui.scope(|ui| {
                        fusion_combo(ui, text, None, icon.map(ComboIcon::Named), text, |_| {})
                    });
                    widths.push(scope.response.rect.width());
                }
            }
        });
        out.textures_delta.clear();
        for (i, ink) in inks.iter().enumerate() {
            assert!(
                (widths[2 * i] - (ink + 30.0)).abs() < 0.01,
                "{widths:?} {inks:?}"
            );
            assert!(
                (widths[2 * i + 1] - (ink + 50.0)).abs() < 0.01,
                "{widths:?}"
            );
            assert!(*ink > 0.0);
        }
    }

    /// silx's `QComboBox` under Fusion, measured on its StackView render: a
    /// 25 px tall rounded box with a `lighter(…)` top-to-bottom gradient, and
    /// the down arrow 11.5 px in from the right edge, 7 px wide.
    #[test]
    fn an_icon_combo_is_a_fusion_box_with_a_dropdown_arrow() {
        let items = [("cube-front", "Dim1-Dim2".to_owned())];
        let ctx = Context::default();
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(400.0, 200.0))),
            ..Default::default()
        };
        let mut out = ctx.run_ui(input, |ui| {
            icon_combo(ui, "combo", 0, &items);
        });
        out.textures_delta.clear();
        let bounds = |m: &egui::epaint::Mesh| {
            Rect::from_points(&m.vertices.iter().map(|v| v.pos).collect::<Vec<_>>())
        };
        let meshes: Vec<Rect> = out
            .shapes
            .iter()
            .filter_map(|c| match &c.shape {
                egui::Shape::Mesh(m) if !m.vertices.is_empty() => Some(bounds(m)),
                _ => None,
            })
            .collect();
        let frame = meshes
            .iter()
            .copied()
            .max_by(|a, b| a.area().total_cmp(&b.area()))
            .expect("a framed box");
        // Qt's button rectangle is `adjusted(0, 1, -1, 0)`: 24 rows of a 25 px box.
        assert_eq!(frame.height(), 24.0, "{frame:?}");
        let arrow = out
            .shapes
            .iter()
            .find_map(|c| match &c.shape {
                egui::Shape::Mesh(m) if m.vertices.len() > 4 && bounds(m).width() < 12.0 => {
                    Some(bounds(m))
                }
                _ => None,
            })
            .expect("a dropdown arrow");
        // An even box height leaves the 4 rows of the arrow on whole pixels.
        assert_eq!((arrow.width(), arrow.height()), (9.0, 4.0));
        // The arrow sits on whole pixels, the frame edge need not.
        assert!((frame.max.x - arrow.center().x - 11.5).abs() <= 0.5);
        assert!(frame.contains_rect(arrow));
    }

    /// The coverage of `qt_fusion_draw_arrow`, in eighths per device pixel.
    fn arrow_coverage(rect: Rect, up: bool, ppp: f32) -> Vec<String> {
        use crate::test_util::HeadlessRun;
        let ctx = Context::default();
        ctx.set_pixels_per_point(ppp);
        let out = ctx.run_headless(egui::RawInput::default(), |ui| {
            qt_fusion_draw_arrow(ui.painter(), rect, up, Color32::from_white_alpha(255));
        });
        let mesh = out
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                egui::Shape::Mesh(mesh) => Some(mesh.clone()),
                _ => None,
            })
            .expect("an arrow");
        let bounds = mesh.calc_bounds();
        let (w, h) = (
            (bounds.width() * ppp).round(),
            (bounds.height() * ppp).round(),
        );
        let mut rows = vec![vec![b'.'; w as usize]; h as usize];
        for quad in mesh.vertices.chunks(4) {
            let at = (quad[0].pos - bounds.min) * ppp;
            let eighths = (f32::from(quad[0].color.a()) * 8.0 / 255.0).round() as u8;
            if eighths > 0 {
                rows[at.y.round() as usize][at.x.round() as usize] = b'0' + eighths;
            }
        }
        rows.into_iter()
            .map(|r| String::from_utf8(r).expect("ascii"))
            .collect()
    }

    #[test]
    fn the_fusion_arrow_covers_what_qts_does() {
        // A 19 x 25 `SC_ComboBoxArrow`: half a pixel off both ways.
        let combo = Rect::from_min_size(pos2(10.0, 10.0), vec2(19.0, 25.0));
        assert_eq!(
            arrow_coverage(combo, false, 1.0),
            [
                "144444441",
                ".4888884.",
                "..48884..",
                "...484...",
                "....2...."
            ]
        );
        // A spin box's `upRect` with the extra row.
        let up = Rect::from_min_size(pos2(10.0, 10.0), vec2(14.0, 10.0));
        let rows = ["...44...", "..4884..", ".488884.", "48888884"];
        assert_eq!(arrow_coverage(up, true, 1.0), rows);
        // Rasterized at the device resolution.
        let cell = Rect::from_min_size(pos2(10.0, 10.0), vec2(8.0, 8.0));
        let fine = arrow_coverage(cell, false, 2.0);
        assert_eq!((fine.len(), fine[0].len()), (8, 16));
        assert_eq!(fine[0], "4888888888888884");
    }

    /// `QSvgRenderer` hands an SVG's font families to the host's matching, so
    /// a host with its own bold desktop font draws the icons' text in it.
    #[test]
    fn icon_text_is_drawn_in_the_hosts_fonts() {
        // The black pixels of the "B" of `compare-mode-b` at 32 px.
        let ink = |host_bold: Option<&'static str>| {
            let mut h = egui_kittest::Harness::builder()
                .with_accessibility_check(false)
                .with_size(vec2(40.0, 40.0))
                .renderer(egui_kittest::wgpu::WgpuTestRenderer::from_render_state(
                    crate::test_util::render_state(),
                ))
                .build_ui(|ui| {
                    let at = Rect::from_min_size(pos2(4.0, 4.0), vec2(32.0, 32.0));
                    paint_icon(ui, at, "compare-mode-b", IconMode::Normal);
                });
            if let Some(face) = host_bold {
                let mut defs = egui::FontDefinitions::default();
                let bold =
                    egui::FontFamily::Name(crate::widget::plot_font::BOLD_FAMILY_NAME.into());
                defs.families.insert(bold, vec![face.into()]);
                h.ctx.set_fonts(defs);
            }
            h.run_steps(3);
            let img = h.render().expect("headless wgpu render");
            // Inside the square's black outline.
            (8..32)
                .flat_map(|y| (8..32).map(move |x| (x, y)))
                .filter(|&(x, y)| {
                    let p = img.get_pixel(x, y);
                    p[0] < 100 && p[1] < 100 && p[2] < 100
                })
                .count()
        };
        // A light face stands in for the host's bold.
        let (bundled, host) = (ink(None), ink(Some("Ubuntu-Light")));
        assert!(bundled > 40, "{bundled}");
        assert!(host > 10 && host * 3 < bundled * 2, "{host} vs {bundled}");
    }

    /// Fusion's `SP_DialogCloseButton` (a bold black X) and `SP_DialogResetButton`
    /// (a yellow-bristled brush) at 16 px, measured on Qt's pixmaps: total
    /// coverage 57.4 and 80.8 pixels, the brush 8 pixels wide.
    #[test]
    fn the_dialog_close_and_reset_icons_cover_what_qts_standard_icons_cover() {
        let bg = [239, 239, 239];
        for (name, coverage, width) in [
            ("dialog-close", 57.4, None),
            ("dialog-reset", 80.8, Some(8)),
        ] {
            let image =
                rasterize(name, 16, false, IconMode::Normal, bg, icon_options()).expect("icon");
            let alpha = |p: &Color32| f32::from(p.a()) / 255.0;
            let sum: f32 = image.pixels().iter().map(alpha).sum();
            assert!(
                (sum - coverage).abs() <= coverage * 0.12,
                "{name}: coverage {sum} vs {coverage}"
            );
            if let Some(width) = width {
                let cols = (0..16)
                    .filter(|x| (0..16).any(|y| image.pixels()[y * 16 + x].a() > 127))
                    .count();
                assert_eq!(cols, width, "{name} width");
            }
        }
        // The X sits where `standardbutton-close-16.png` puts its ink.
        let close = rasterize(
            "dialog-close",
            16,
            false,
            IconMode::Normal,
            bg,
            icon_options(),
        )
        .unwrap();
        let (mut ink, mut x, mut y) = (0.0, 0.0, 0.0);
        for (i, p) in close.pixels().iter().enumerate() {
            let a = f32::from(p.a()) / 255.0;
            ink += a;
            x += a * ((i % 16) as f32 + 0.5);
            y += a * ((i / 16) as f32 + 0.5);
        }
        let (x, y) = (x / ink, y / ink);
        assert!(
            (x - 8.62).abs() <= 0.4 && (y - 8.61).abs() <= 0.4,
            "dialog-close ink at ({x}, {y})"
        );
        // The brush's bristles are yellow, the X black.
        let reset = rasterize(
            "dialog-reset",
            16,
            false,
            IconMode::Normal,
            bg,
            icon_options(),
        )
        .unwrap();
        let bristle = reset.pixels()[12 * 16 + 8];
        assert!(bristle.r() > 180 && bristle.b() < 120, "{bristle:?}");
    }

    /// `SP_ToolBarHorizontalExtensionButton` (qcommonstyle.cpp:6052-6054) on a
    /// `QPushButton` with no text: 34x24, the 16x10 pixmap at (9, 7). The rows
    /// are Qt's pixmap alphas in tenths.
    #[test]
    fn an_icon_only_push_button_shows_qts_extension_arrows() {
        let image = rasterize(
            "toolbar-ext-h",
            16,
            false,
            IconMode::Normal,
            [239; 3],
            icon_options(),
        )
        .expect("icon");
        let qt = [
            "...470...0660...",
            "...4#60..06#4...",
            "...06#4...0792..",
            "....07#3...1991.",
            ".....1891...2980",
            ".....1891...2980",
            "....07#3...1991.",
            "...06#4...0792..",
            "...4#60..06#4...",
            "...470...0660...",
        ];
        let tenths = |c: char| match c {
            '.' => 0,
            '#' => 10,
            d => d.to_digit(10).expect("digit") as i32,
        };
        for (y, row) in image.pixels().chunks(16).enumerate() {
            for (x, p) in row.iter().enumerate() {
                let want = y
                    .checked_sub(3)
                    .and_then(|y| qt.get(y))
                    .map_or(0, |r| tenths(r.as_bytes()[x] as char));
                let got = i32::from(p.a()) * 10 / 256;
                assert!((got - want).abs() <= 2, "({x}, {y}): {got} vs {want}");
            }
        }

        let mut rects = Vec::new();
        let ctx = egui::Context::default();
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            for name in ["toolbar-ext-h", "toolbar-ext-h-flipped"] {
                rects.push(push_button(ui, "", Some(name), false, false).rect.size());
            }
        });
        out.textures_delta.clear();
        assert_eq!(rects, [vec2(34.0, 24.0); 2]);
    }

    /// An image icon takes the same 16 px box and 4 px gap as a named one, so
    /// the combo's natural width is the same.
    #[test]
    fn an_image_icon_takes_the_icon_box_of_a_named_one() {
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .with_size(vec2(300.0, 150.0))
            .build_ui(|ui| {
                let image = egui::Image::new(egui::load::SizedTexture::new(
                    egui::TextureId::Managed(0),
                    vec2(32.0, 32.0),
                ));
                fusion_combo(
                    ui,
                    0,
                    None,
                    Some(ComboIcon::Named("cube-front")),
                    "Gray",
                    |_| {},
                );
                fusion_combo(ui, 1, None, Some(image.into()), "Gray", |_| {});
                fusion_combo(ui, 2, None, None, "Gray", |_| {});
            });
        h.run();
        use egui_kittest::kittest::Queryable;
        let w: Vec<f32> = h
            .get_all_by_role(egui::accesskit::Role::ComboBox)
            .map(|n| n.rect().width())
            .collect();
        assert_eq!(w[0], w[1], "{w:?}");
        assert_eq!(w[0] - w[2], COMBO_ICON_PX + 4.0, "{w:?}");
    }

    /// Fusion's edit field starts at (4, 2) in the 242x25 box, 21 px tall; the
    /// 16 px icon is centred in its 20 px slot and in that height, so it is
    /// drawn at (6, 4) from the box's corner.
    #[test]
    fn a_combo_icon_sits_where_qts_edit_field_centres_it() {
        #[derive(Clone, Copy)]
        enum Draw {
            ComboWithIcon,
            ComboWithoutIcon,
            ImageAt64,
        }
        let render = |draw: Draw| {
            let mut h = egui_kittest::Harness::builder()
                .with_accessibility_check(false)
                .with_size(vec2(400.0, 100.0))
                .renderer(egui_kittest::wgpu::WgpuTestRenderer::from_render_state(
                    crate::test_util::render_state(),
                ))
                .build_ui(move |ui| {
                    ui.ctx()
                        .set_visuals(crate::widget::palette::fusion_visuals());
                    let origin = egui::pos2(100.0, 41.0);
                    let area = Rect::from_min_size(origin, vec2(242.0, 25.0));
                    let mut c = ui.new_child(egui::UiBuilder::new().max_rect(area));
                    let icon = ComboIcon::Named("colormap-norm-linear");
                    match draw {
                        Draw::ComboWithIcon => {
                            fusion_combo_sized(&mut c, 0, area.size(), Some(icon), "", |_| {})
                        }
                        Draw::ComboWithoutIcon => {
                            fusion_combo_sized(&mut c, 0, area.size(), None, "", |_| {})
                        }
                        Draw::ImageAt64 => {
                            let image = combo_icon(&c, "colormap-norm-linear").unwrap();
                            let at = Rect::from_min_size(origin + vec2(6.0, 4.0), vec2(16.0, 16.0));
                            image.paint_at(&c, at);
                        }
                    }
                });
            h.run();
            let img = h.render().expect("headless wgpu render");
            let w = img.width();
            let raw = img.into_raw();
            move |x: u32, y: u32| -> [i32; 3] {
                let i = ((y * w + x) * 4) as usize;
                let a = i32::from(raw[i + 3]);
                // Over the window colour: the render has no background.
                [0, 1, 2].map(|c| (i32::from(raw[i + c]) * a + 239 * (255 - a)) / 255)
            }
        };
        let (with, without, plain) = (
            render(Draw::ComboWithIcon),
            render(Draw::ComboWithoutIcon),
            render(Draw::ImageAt64),
        );
        // The icon's strong ink only, relative to what it covers: the combo's
        // gradient is lighter than the plain window.
        let strong = |a: [i32; 3], b: [i32; 3]| {
            (0..3)
                .map(|c| (a[c] - b[c]).abs() * 239 / b[c])
                .sum::<i32>()
                > 150
        };
        let bbox = |f: &dyn Fn(u32, u32) -> bool| {
            let hits: Vec<(u32, u32)> = (100..130)
                .flat_map(|x| (41..66).map(move |y| (x, y)))
                .filter(|&(x, y)| f(x, y))
                .collect();
            assert!(!hits.is_empty(), "the icon has no ink to compare");
            let min = |v: Vec<u32>| v.into_iter().min().unwrap();
            let max = |v: Vec<u32>| v.into_iter().max().unwrap();
            let (xs, ys): (Vec<u32>, Vec<u32>) = hits.into_iter().unzip();
            // Rows are exact; the faint edge columns may differ by one.
            ((min(xs.clone()) + max(xs)) / 2, min(ys.clone()), max(ys))
        };
        assert_eq!(
            bbox(&|x, y| strong(with(x, y), without(x, y))),
            bbox(&|x, y| strong(plain(x, y), [239; 3])),
        );
    }

    /// The drawn tool button is exactly `tool_button_size` for its icon.
    #[test]
    fn a_drawn_tool_button_is_its_size_hint() {
        use egui_kittest::kittest::Queryable;
        for icon_px in [FRAMED_ICON_PX, TOOLBAR_ICON_PX] {
            let mut h = egui_kittest::Harness::builder()
                .with_accessibility_check(false)
                .with_size(vec2(200.0, 100.0))
                .build_ui(move |ui| {
                    icon_button_sized(ui, "zoom-in", icon_px, false, true, "tip");
                });
            h.run();
            let rect = h.get_by_label("tip").rect();
            assert_eq!(rect.size(), tool_button_size(icon_px), "{icon_px}");
        }
    }

    /// A disabled Fusion push button draws its outline lighter and its text at
    /// the disabled 190, at full opacity rather than egui's fade.
    #[test]
    fn a_disabled_push_button_keeps_its_outline_and_draws_190_text() {
        use crate::widget::palette::FusionEnabled;
        let render = |enabled: bool| {
            let mut h = egui_kittest::Harness::builder()
                .with_accessibility_check(false)
                .with_size(vec2(120.0, 50.0))
                .renderer(egui_kittest::wgpu::WgpuTestRenderer::from_render_state(
                    crate::test_util::render_state(),
                ))
                .build_ui(move |ui| {
                    ui.ctx()
                        .set_visuals(crate::widget::palette::fusion_visuals());
                    let mut c = ui.new_child(egui::UiBuilder::new().max_rect(Rect::from_min_size(
                        egui::pos2(10.0, 10.0),
                        vec2(80.0, 25.0),
                    )));
                    c.fusion_enabled_ui(enabled, |ui| {
                        push_button(ui, "Go", None, false, false);
                    });
                });
            h.run();
            let img = h.render().expect("headless wgpu render");
            let w = img.width();
            let raw = img.into_raw();
            move |x: u32, y: u32| -> i32 {
                let i = ((y * w + x) * 4) as usize;
                let a = i32::from(raw[i + 3]);
                (i32::from(raw[i]) * a + 239 * (255 - a)) / 255
            }
        };
        let (on, off) = (render(true), render(false));
        // The left outline column, mid-height: `darker(140)` of the window,
        // `lighter(115)` of that when disabled (qfusionstyle.cpp:733).
        assert_eq!((on(10, 22), off(10, 22)), (171, 196));
        let darkest = |px: &dyn Fn(u32, u32) -> i32| {
            (14..30)
                .flat_map(|y| (30..70).map(move |x| (x, y)))
                .map(|(x, y)| px(x, y))
                .min()
                .unwrap()
        };
        let ink = darkest(&off);
        assert!((190..=200).contains(&ink), "{ink}");
    }

    /// A combo given a size (a table cell widget) is exactly that size and
    /// keeps its arrow 11.5 px from the right edge, centred vertically.
    #[test]
    fn a_sized_combo_takes_the_given_geometry() {
        use egui_kittest::kittest::Queryable;
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .with_size(vec2(200.0, 100.0))
            .build_ui(|ui| {
                fusion_combo_sized(ui, "c", vec2(99.0, 29.0), None, "FREE", |_| {});
            });
        h.run();
        let r = h.get_by_role(egui::accesskit::Role::ComboBox).rect();
        assert_eq!((r.width(), r.height()), (99.0, 29.0));
    }

    /// A click on a scroll bar's right end button scrolls by Qt's single
    /// step, and the content moves with it.
    #[test]
    fn a_scroll_bar_end_button_scrolls_one_step() {
        use egui_kittest::kittest::{NodeT, Queryable};
        let content_x = std::rc::Rc::new(std::cell::Cell::new(0.0_f32));
        let seen = content_x.clone();
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .with_size(vec2(200.0, 100.0))
            .build_ui(move |ui| {
                fusion_scroll_area(ui, "area", vec2(150.0, 60.0), None, |ui| {
                    ui.allocate_space(vec2(600.0, 20.0));
                    seen.set(ui.min_rect().min.x);
                });
            });
        h.run();
        let before = content_x.get();
        let track = h
            .get_all_by_role(egui::accesskit::Role::ScrollBar)
            .find(|n| {
                let r = n.accesskit_node().raw_bounds().unwrap();
                r.x1 - r.x0 > r.y1 - r.y0
            })
            .unwrap()
            .accesskit_node()
            .raw_bounds()
            .unwrap();
        let button = egui::pos2(
            (track.x1 + 7.0) as f32,
            ((track.y0 + track.y1) / 2.0) as f32,
        );
        h.hover_at(button);
        h.drag_at(button);
        h.run();
        h.drop_at(button);
        h.run();
        assert_eq!(before - content_x.get(), SCROLL_STEP);
    }

    /// Fusion's frame is a 1 px outline (184 over window 239) whose corner
    /// pixels the bevel join cuts to 3/4 coverage: 198, as Qt renders it.
    #[test]
    fn a_scroll_area_frame_has_qts_corner_pixels() {
        let origin = std::rc::Rc::new(std::cell::Cell::new(egui::Pos2::ZERO));
        let seen = origin.clone();
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .with_size(vec2(200.0, 100.0))
            .renderer(egui_kittest::wgpu::WgpuTestRenderer::from_render_state(
                crate::test_util::render_state(),
            ))
            .build_ui(move |ui| {
                ui.ctx()
                    .set_visuals(crate::widget::palette::fusion_visuals());
                seen.set(ui.cursor().min);
                fusion_scroll_area(ui, "area", vec2(150.0, 60.0), None, |ui| {
                    ui.allocate_space(vec2(20.0, 20.0));
                });
            });
        h.run();
        h.run();
        let at = origin.get();
        let img = h.render().expect("headless wgpu render");
        let w = img.width();
        let raw = img.into_raw();
        let px = |x: f32, y: f32| -> i32 {
            let i = (((y as u32) * w + x as u32) * 4) as usize;
            let a = i32::from(raw[i + 3]);
            (i32::from(raw[i]) * a + 239 * (255 - a)) / 255
        };
        let (x0, y0, x1, y1) = (at.x, at.y, at.x + 149.0, at.y + 59.0);
        for (x, y) in [(x0, y0), (x1, y0), (x0, y1), (x1, y1)] {
            assert_eq!(px(x, y), 198, "corner ({x}, {y})");
        }
        for (x, y) in [
            (x0 + 70.0, y0),
            (x0 + 70.0, y1),
            (x0, y0 + 30.0),
            (x1, y0 + 30.0),
        ] {
            assert_eq!(px(x, y), 184, "edge ({x}, {y})");
        }
    }

    /// A scroll bar's end button is outlined on the three sides away from
    /// the area frame; its fourth side is the frame itself, so the last row
    /// of the bar is button fill, and the arrow is 4 deep and 8 wide.
    #[test]
    fn a_scroll_bar_end_button_shares_its_frame_side_with_the_area() {
        use egui_kittest::kittest::{NodeT, Queryable};
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .with_size(vec2(200.0, 100.0))
            .renderer(egui_kittest::wgpu::WgpuTestRenderer::from_render_state(
                crate::test_util::render_state(),
            ))
            .build_ui(|ui| {
                ui.ctx()
                    .set_visuals(crate::widget::palette::fusion_visuals());
                fusion_scroll_area(ui, "area", vec2(150.0, 60.0), None, |ui| {
                    ui.allocate_space(vec2(600.0, 20.0));
                });
            });
        h.run();
        h.run();
        let track = h
            .get_all_by_role(egui::accesskit::Role::ScrollBar)
            .next()
            .unwrap()
            .accesskit_node()
            .raw_bounds()
            .unwrap();
        let img = h.render().expect("headless wgpu render");
        let w = img.width();
        let raw = img.into_raw();
        let px = |x: f64, y: f64| -> i32 {
            let i = ((y as u32 * w + x as u32) * 4) as usize;
            let a = i32::from(raw[i + 3]);
            (i32::from(raw[i]) * a + 239 * (255 - a)) / 255
        };
        let x = track.x0 - 7.0;
        // The bar's last row is fill, not outline.
        assert!(px(x, track.y1 - 1.0) > 200, "{}", px(x, track.y1 - 1.0));
        // The first row is the outline.
        assert!(px(x, track.y0) < 200, "{}", px(x, track.y0));
        // The arrow: 4 columns deep on the centre row, 8 rows tall at the base.
        let dark = |x: f64, y: f64| px(x, y) < 180;
        let base_x = track.x0 - 14.0 + 9.0;
        let cy = ((track.y0 + 1.0 + track.y1) / 2.0).ceil();
        let rows = (0..14)
            .filter(|d| dark(base_x, cy - 7.0 + f64::from(*d)))
            .count();
        let depth = (0..8).filter(|d| dark(base_x - f64::from(*d), cy)).count();
        assert_eq!((rows, depth), (8, 4));
    }

    /// silx's fit table (11 px row header, then 69 69 100 41 100 78 108 px
    /// columns) in a 393 px viewport: four columns fit from the right, so the
    /// bar scrolls 3 columns and its thumb is 4/7 of the track.
    #[test]
    fn a_table_scrolls_per_column_with_a_page_of_the_columns_that_fit() {
        let widths = [11.0, 69.0, 69.0, 100.0, 41.0, 100.0, 78.0, 108.0];
        let scroll = ColumnScroll::new(&widths, 393.0);
        assert_eq!(scroll.bar(0), (0.0, 3.0, 4.0, 7.0));
        assert_eq!(scroll.first_at(scroll.offset_of(2)), 2);
        assert_eq!(scroll.offset_of(1), 69.0);
        assert_eq!(scroll.first_at(0.0), 0);
    }

    /// The groove's and slider's pixels in Qt 6.12 offscreen `QScrollBar`
    /// renders under the light palette and a dark one (window and button 53,
    /// base 42). The two edge pixels are allowed one level: Qt's rasterizer
    /// rounds some half covered ones the other way.
    #[test]
    fn a_scroll_bar_has_qts_pixels() {
        // A line across the bar: its first two pixels, the run, its last two.
        let line = |a: u8, b: u8, run: u8, y: u8, z: u8| {
            let mut line = [run; 14];
            (line[0], line[1], line[12], line[13]) = (a, b, y, z);
            line
        };
        let light = [
            line(189, 220, 230, 229, 217),
            [
                185, 191, 192, 192, 192, 192, 191, 191, 191, 191, 191, 190, 190, 192,
            ],
            [
                186, 254, 253, 252, 251, 251, 250, 248, 247, 246, 245, 244, 244, 207,
            ],
            [
                186, 254, 253, 252, 251, 250, 249, 247, 246, 245, 244, 243, 242, 219,
            ],
            line(189, 219, 221, 220, 216),
        ];
        let dark = [
            line(44, 61, 65, 65, 62),
            line(42, 46, 47, 47, 48),
            line(43, 89, 90, 90, 75),
            line(43, 90, 68, 68, 80),
            line(44, 61, 61, 61, 62),
        ];
        for (window, base) in [(239, 255), (53, 42)] {
            for horizontal in [false, true] {
                let expected = if window == 239 { light } else { dark };
                let [groove, outline, edge, body, end] = expected;
                let ctx = Context::default();
                let mut vis = egui::Visuals::light();
                vis.panel_fill = Color32::from_gray(window);
                vis.extreme_bg_color = Color32::from_gray(base);
                ctx.set_visuals(vis);
                let input = egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(300.0, 300.0))),
                    ..Default::default()
                };
                let size = if horizontal {
                    vec2(100.0, 14.0)
                } else {
                    vec2(14.0, 100.0)
                };
                let bar = Rect::from_min_size(pos2(50.0, 50.0), size);
                let mut out = ctx.run_ui(input, |ui| {
                    let window = ui.visuals().panel_fill;
                    scroll_bar(ui, bar, horizontal, (10.0, 60.0, 40.0, 100.0), 1.0, window);
                });
                out.textures_delta.clear();
                for (along, expect) in [
                    (15.0, groove),
                    (19.0, groove),
                    (20.0, outline),
                    (21.0, edge),
                    (22.0, body),
                    (35.0, body),
                    (47.0, body),
                    (48.0, edge),
                    (49.0, outline),
                    (50.0, groove),
                    (84.0, groove),
                    (85.0, end),
                ] {
                    let got: [u8; 14] = std::array::from_fn(|t| {
                        let t = t as f32;
                        let p = if horizontal {
                            bar.min + vec2(along + 0.5, t + 0.5)
                        } else {
                            bar.min + vec2(t + 0.5, along + 0.5)
                        };
                        painted_at(&out.shapes, p).r()
                    });
                    let near = (0..14).all(|t| {
                        let slack = u8::from(t == 0 || t == 13);
                        got[t].abs_diff(expect[t]) <= slack
                    });
                    assert!(
                        near,
                        "window {window}, horizontal {horizontal}, line {along}: {got:?} != {expect:?}"
                    );
                }
            }
        }
    }

    /// Qt's hovered and held slider pixels under the light palette, and the
    /// whole groove as the slider when there is no range.
    #[test]
    fn a_scroll_bar_slider_follows_the_pointer() {
        let ctx = Context::default();
        let mut vis = egui::Visuals::light();
        vis.panel_fill = Color32::from_gray(239);
        ctx.set_visuals(vis);
        let bar = Rect::from_min_size(pos2(50.0, 50.0), vec2(14.0, 100.0));
        // Column 5 of widget row 35, the slider's body.
        let frame = |events: Vec<egui::Event>, max: f32| {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(300.0, 300.0))),
                events,
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| {
                let window = ui.visuals().panel_fill;
                scroll_bar(
                    ui,
                    bar,
                    false,
                    (10.0_f32.min(max), max, 40.0, 100.0),
                    1.0,
                    window,
                );
            });
            out.textures_delta.clear();
            painted_at(&out.shapes, bar.min + vec2(5.5, 35.5)).r()
        };
        let on = bar.min + vec2(7.0, 35.0);
        let away = bar.min + vec2(100.0, 35.0);
        let button = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::default(),
        };
        frame(vec![], 60.0);
        assert_eq!(frame(vec![], 60.0), 250, "normal");
        frame(vec![egui::Event::PointerMoved(on)], 60.0);
        assert_eq!(frame(vec![], 60.0), 248, "hovered");
        frame(vec![button(on, true)], 60.0);
        assert_eq!(frame(vec![], 60.0), 246, "held");
        frame(vec![egui::Event::PointerMoved(away)], 60.0);
        assert_eq!(frame(vec![], 60.0), 246, "held, pointer gone");
        frame(vec![button(away, false)], 60.0);
        assert_eq!(frame(vec![], 60.0), 250, "released");
        // `QScrollBar` row 70 is groove with a range and slider without.
        let low = |max| {
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
                let window = ui.visuals().panel_fill;
                scroll_bar(ui, bar, false, (0.0, max, 40.0, 100.0), 1.0, window);
            });
            out.textures_delta.clear();
            painted_at(&out.shapes, bar.min + vec2(5.5, 70.5)).r()
        };
        assert_eq!((low(60.0), low(0.0)), (230, 250), "no range");
    }

    /// A page far smaller than the range: Qt's slider keeps its 26 px
    /// minimum, rows 14 to 39 of the bar.
    #[test]
    fn a_scroll_bar_slider_is_at_least_26_long() {
        let ctx = Context::default();
        let mut vis = egui::Visuals::light();
        vis.panel_fill = Color32::from_gray(239);
        ctx.set_visuals(vis);
        let bar = Rect::from_min_size(pos2(50.0, 50.0), vec2(14.0, 100.0));
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            let window = ui.visuals().panel_fill;
            scroll_bar(ui, bar, false, (0.0, 99.0, 1.0, 100.0), 1.0, window);
        });
        out.textures_delta.clear();
        let at = |row: f32| painted_at(&out.shapes, bar.min + vec2(5.5, row)).r();
        assert_eq!([at(38.5), at(45.5)], [250, 230]);
    }

    /// `drawUpDown` (`qfusionstyle.cpp:2112`): the end buttons as Qt renders
    /// them at the top, hovered and held, and the arrow of the bottom one,
    /// transposed on a horizontal bar. Dark is Window 53, black arrows.
    #[test]
    fn a_scroll_bar_has_qts_end_buttons() {
        #[rustfmt::skip]
        let light_normal = [
            (1, [177, 237, 243, 243, 242, 242, 241, 240, 240, 239, 239, 238, 237, 232]),
            (2, [177, 243, 253, 252, 251, 250, 249, 247, 246, 245, 244, 243, 242, 236]),
            (7, [177, 243, 253, 252, 251, 250, 171, 92, 92, 168, 244, 243, 242, 236]),
            (9, [177, 243, 253, 252, 172, 93, 93, 92, 92, 91, 91, 167, 242, 236]),
            (14, [178, 185, 186, 186, 186, 186, 186, 186, 186, 186, 186, 186, 186, 185]),
            (86, [178, 188, 189, 189, 189, 189, 189, 189, 189, 189, 189, 189, 188, 187]),
            (92, [177, 243, 253, 252, 172, 93, 93, 92, 92, 91, 91, 167, 242, 236]),
        ];
        #[rustfmt::skip]
        let light_hover = [
            (1, [177, 236, 241, 241, 241, 241, 241, 241, 240, 240, 240, 240, 239, 232]),
            (7, [177, 241, 249, 249, 249, 248, 170, 92, 92, 170, 247, 246, 246, 237]),
        ];
        #[rustfmt::skip]
        let light_pressed = [
            (1, [177, 234, 237, 237, 237, 237, 237, 237, 237, 237, 237, 237, 237, 232]),
            (7, [177, 237, 241, 241, 241, 241, 165, 90, 90, 165, 241, 241, 241, 236]),
        ];
        #[rustfmt::skip]
        let dark_normal = [
            (1, [40, 87, 88, 88, 88, 88, 88, 87, 87, 87, 87, 87, 87, 87]),
            (7, [40, 89, 68, 68, 68, 67, 46, 25, 25, 45, 65, 65, 64, 87]),
        ];
        let rest = vec![];
        for (window, horizontal, pointer, rows) in [
            (239, false, 0, &light_normal[..]),
            (239, true, 0, &light_normal[..]),
            (239, false, 1, &light_hover[..]),
            (239, false, 2, &light_pressed[..]),
            (53, false, 0, &dark_normal[..]),
        ] {
            let ctx = Context::default();
            let mut vis = egui::Visuals::light();
            vis.panel_fill = Color32::from_gray(window);
            vis.extreme_bg_color = Color32::from_gray(if window == 239 { 255 } else { 42 });
            vis.override_text_color = Some(Color32::BLACK);
            ctx.set_visuals(vis);
            let size = if horizontal {
                vec2(100.0, 14.0)
            } else {
                vec2(14.0, 100.0)
            };
            let bar = Rect::from_min_size(pos2(50.0, 50.0), size);
            let on = bar.min + vec2(7.0, 5.0);
            let held = egui::Event::PointerButton {
                pos: on,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::default(),
            };
            let steps = match pointer {
                0 => vec![rest.clone(); 2],
                1 => vec![vec![], vec![egui::Event::PointerMoved(on)], vec![]],
                _ => vec![
                    vec![],
                    vec![egui::Event::PointerMoved(on)],
                    vec![held],
                    vec![],
                ],
            };
            let mut shapes = Vec::new();
            for events in steps {
                let input = egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(300.0, 300.0))),
                    events,
                    ..Default::default()
                };
                let mut out = ctx.run_ui(input, |ui| {
                    let window = ui.visuals().panel_fill;
                    scroll_bar(ui, bar, horizontal, (10.0, 60.0, 40.0, 100.0), 1.0, window);
                });
                out.textures_delta.clear();
                shapes = out.shapes;
            }
            for &(along, expect) in rows {
                let got: [u8; 14] = std::array::from_fn(|t| {
                    let (a, t) = (along as f32 + 0.5, t as f32 + 0.5);
                    let p = if horizontal { vec2(a, t) } else { vec2(t, a) };
                    painted_at(&shapes, bar.min + p).r()
                });
                // The raster engine rounds an antialiased or fixed-point span
                // one level apart between the two orientations.
                assert!(
                    (0..14).all(|t| got[t].abs_diff(expect[t]) <= 1),
                    "window {window}, horizontal {horizontal}, pointer {pointer}, line {along}: {got:?} != {expect:?}"
                );
            }
        }
    }

    /// The opaque colour of the topmost rect or colored mesh quad at `p`.
    fn painted_at(shapes: &[egui::epaint::ClippedShape], p: egui::Pos2) -> Color32 {
        shapes
            .iter()
            .rev()
            .find_map(|c| match &c.shape {
                egui::Shape::Rect(r) if r.rect.contains(p) && r.fill != Color32::TRANSPARENT => {
                    Some(r.fill)
                }
                egui::Shape::Mesh(m) => m.vertices.chunks(4).rev().find_map(|quad| {
                    let mut bounds = Rect::NOTHING;
                    quad.iter().for_each(|v| bounds.extend_with(v.pos));
                    bounds.contains(p).then(|| quad[0].color)
                }),
                _ => None,
            })
            .expect("a painted pixel")
    }

    /// Under the last row a `QTableView`'s vertical header is the empty header
    /// widget, Window 239; only the body area is Base white.
    #[test]
    fn the_row_header_column_is_window_grey_under_the_rows() {
        let ctx = Context::default();
        let mut vis = egui::Visuals::light();
        vis.panel_fill = Color32::from_gray(239);
        ctx.set_visuals(vis);
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(300.0, 200.0))),
            ..Default::default()
        };
        let widths = [20.0, 69.0, 100.0];
        let mut origin = pos2(0.0, 0.0);
        let mut out = ctx.run_ui(input, |ui| {
            origin = ui.cursor().min;
            fusion_scroll_area(ui, "t", vec2(200.0, 120.0), Some(&widths), |ui| {
                ui.allocate_space(vec2(100.0, 30.0));
            });
        });
        out.textures_delta.clear();
        let at = |p: egui::Pos2| {
            out.shapes
                .iter()
                .rev()
                .find_map(|c| match &c.shape {
                    egui::Shape::Rect(r)
                        if r.rect.contains(p) && r.fill != Color32::TRANSPARENT =>
                    {
                        Some(r.fill)
                    }
                    _ => None,
                })
                .expect("a painted pixel")
        };
        let y = origin.y + 100.0;
        assert_eq!(at(pos2(origin.x + 10.0, y)), Color32::from_gray(239));
        assert_eq!(at(pos2(origin.x + 30.0, y)), Color32::WHITE);
    }

    /// The thumb of a per-column bar is `page / (range + page)` of the track.
    #[test]
    fn a_per_column_scroll_bar_draws_a_thumb_of_page_over_count() {
        let widths = [11.0, 69.0, 69.0, 100.0, 41.0, 100.0, 78.0, 108.0];
        let ctx = Context::default();
        let mut vis = egui::Visuals::light();
        vis.panel_fill = Color32::from_gray(239);
        ctx.set_visuals(vis);
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(500.0, 200.0))),
            ..Default::default()
        };
        let mut thumb = 0.0;
        for _ in 0..3 {
            let mut out = ctx.run_ui(input.clone(), |ui| {
                fusion_scroll_area(ui, "t", vec2(405.0, 100.0), Some(&widths), |ui| {
                    ui.allocate_space(vec2(widths.iter().sum(), 20.0));
                });
            });
            out.textures_delta.clear();
            // Where the bar's third pixel row has the slider outline's 192.
            // The bar appears one frame after the content overflows.
            let outline = Color32::from_gray(192);
            let bar = out.shapes.iter().find_map(|c| match &c.shape {
                egui::Shape::Mesh(m) => {
                    Some(m.calc_bounds()).filter(|r| r.height() == SCROLL_BAR && r.width() > 100.0)
                }
                _ => None,
            });
            if let Some(bar) = bar {
                let end = (SCROLL_BAR as usize..(bar.width() - SCROLL_BAR) as usize)
                    .rev()
                    .find(|&x| {
                        let p = bar.min + vec2(x as f32 + 0.5, 2.5);
                        painted_at(&out.shapes, p) == outline
                    })
                    .expect("the outline past the slider's end");
                // The slider rests at 0, its first outline under the button.
                thumb = end as f32 + 2.0 - SCROLL_BAR;
            }
        }
        // Track: 403 px frame less two 14 px buttons. Fusion outlines the slider
        // one line before it and one past it (`qfusionstyle.cpp:2186`): silx's
        // outline spans the slider's length plus two.
        let track = 403.0 - 28.0;
        assert_eq!(thumb, (track * 4.0 / 7.0_f32).floor() + 2.0, "{thumb}");
    }

    /// A bar's outer line shows the parent under it: on silx's fit table, the
    /// tab pane's 251 rather than the 239 window (silx `FitWidget` offscreen,
    /// row 0 of its 401 px horizontal bar).
    #[test]
    fn a_scroll_bar_shows_the_backdrop_on_its_outer_line() {
        let widths = [11.0, 69.0, 69.0, 100.0, 41.0, 100.0, 78.0, 108.0];
        let ctx = Context::default();
        let mut vis = egui::Visuals::light();
        vis.panel_fill = Color32::from_gray(239);
        ctx.set_visuals(vis);
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(500.0, 200.0))),
            ..Default::default()
        };
        let mut row = Vec::new();
        for _ in 0..3 {
            let mut out = ctx.run_ui(input.clone(), |ui| {
                let pane = Color32::from_gray(251);
                fusion_scroll_area_over(ui, "t", vec2(403.0, 100.0), Some(&widths), pane, |ui| {
                    ui.allocate_space(vec2(widths.iter().sum(), 20.0));
                });
            });
            out.textures_delta.clear();
            let bar = out.shapes.iter().find_map(|c| match &c.shape {
                egui::Shape::Mesh(m) => {
                    Some(m.calc_bounds()).filter(|r| r.height() == SCROLL_BAR && r.width() > 100.0)
                }
                _ => None,
            });
            if let Some(bar) = bar {
                row = (0..bar.width() as usize)
                    .map(|x| painted_at(&out.shapes, bar.min + vec2(x as f32 + 0.5, 0.5)).r())
                    .collect();
            }
        }
        let silx: Vec<u8> = [
            (180, 1),
            (177, 12),
            (176, 1),
            (177, 1),
            (187, 212),
            (186, 1),
            (191, 159),
            (179, 1),
            (177, 13),
        ]
        .iter()
        .flat_map(|&(v, n)| std::iter::repeat_n(v, n))
        .collect();
        assert_eq!(row, silx);
    }

    /// Qt's `ScrollBarAsNeeded`: no bar for content that fits, and only the
    /// bar of the axis that overflows.
    #[test]
    fn a_scroll_area_shows_a_bar_only_for_an_overflowing_axis() {
        use egui_kittest::kittest::{NodeT, Queryable};
        // (horizontal bar, vertical bar) for content of `content` in 150 x 60.
        let bars = |content: egui::Vec2| {
            let mut h = egui_kittest::Harness::builder()
                .with_accessibility_check(false)
                .with_size(vec2(200.0, 100.0))
                .build_ui(move |ui| {
                    fusion_scroll_area(ui, "area", vec2(150.0, 60.0), None, |ui| {
                        ui.allocate_space(content);
                    });
                });
            h.run();
            h.run();
            let orient: Vec<bool> = h
                .query_all_by_role(egui::accesskit::Role::ScrollBar)
                .map(|n| {
                    let r = n.accesskit_node().raw_bounds().unwrap();
                    r.x1 - r.x0 > r.y1 - r.y0
                })
                .collect();
            (orient.contains(&true), orient.contains(&false))
        };
        assert_eq!(bars(vec2(100.0, 20.0)), (false, false));
        assert_eq!(bars(vec2(600.0, 20.0)), (true, false));
        assert_eq!(bars(vec2(100.0, 400.0)), (false, true));
        assert_eq!(bars(vec2(600.0, 400.0)), (true, true));
    }

    /// `QAbstractScrollArea` fades nothing at the viewport edge: egui's
    /// `ScrollArea` fade (a gradient over the overflowing edge) is off, so
    /// the content stays as it is up to the frame.
    #[test]
    fn a_scroll_area_paints_no_edge_fade() {
        let ctx = Context::default();
        ctx.set_visuals(egui::Visuals::light());
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(300.0, 200.0))),
            ..Default::default()
        };
        let mut fades = 0;
        for _ in 0..3 {
            let mut out = ctx.run_ui(input.clone(), |ui| {
                fusion_scroll_area(ui, "fade", vec2(150.0, 60.0), None, |ui| {
                    ui.allocate_space(vec2(600.0, 400.0));
                });
            });
            out.textures_delta.clear();
            fades = out
                .shapes
                .iter()
                .filter(|c| match &c.shape {
                    egui::Shape::Mesh(m) => m.vertices.iter().any(|v| v.color.a() == 0),
                    _ => false,
                })
                .count();
        }
        assert_eq!(fades, 0);
    }

    #[test]
    fn an_icon_combo_paints_the_icon_of_the_selected_entry() {
        let items = [
            ("cube-front", "Dim1-Dim2".to_owned()),
            ("cube-bottom", "Dim0-Dim2".to_owned()),
        ];
        let n = textured_meshes(|ui| {
            assert_eq!(icon_combo(ui, "combo", 1, &items), 1);
        });
        assert_eq!(n, 1);
    }

    /// `compare-mode-b.svg` asks for a bold "B": its stem covers whole pixels
    /// in black, which the regular face's does not.
    #[test]
    fn an_icons_bold_text_takes_the_bold_face() {
        let img = rasterize(
            "compare-mode-b",
            24,
            false,
            IconMode::Normal,
            BG,
            icon_options(),
        )
        .unwrap();
        let black = (4..18)
            .flat_map(|y| (4..17).map(move |x| (x, y)))
            .filter(|&(x, y)| {
                let p = img.pixels()[y * 24 + x];
                p.a() == 255 && p.r() < 20 && p.g() < 20
            })
            .count();
        assert!(black >= 60, "{black}");
    }

    #[test]
    fn every_icon_rasterizes_at_both_densities_and_themes() {
        for (name, _) in ICONS {
            for px in [24u32, 48] {
                for dark in [false, true] {
                    let img = rasterize(name, px, dark, IconMode::Normal, BG, icon_options())
                        .unwrap_or_else(|| panic!("{name} failed at {px}px dark={dark}"));
                    assert_eq!(img.resolution(), [px as usize, px as usize]);
                    assert!(
                        img.pixels().iter().any(|p| p.a() > 0),
                        "{name} {px}px dark={dark} is blank"
                    );
                }
            }
        }
    }

    #[test]
    fn dark_variant_differs_for_css_icons() {
        let light = rasterize("pan", 32, false, IconMode::Normal, BG, icon_options()).unwrap();
        let dark = rasterize("pan", 32, true, IconMode::Normal, BG, icon_options()).unwrap();
        assert_ne!(light.pixels(), dark.pixels());
    }

    /// The pan icon's horizontal bar covers 44/64 of rows 11 and 12 at 24 px:
    /// Qt's exact area, not a quarter of a pixel.
    #[test]
    fn icon_edges_carry_exact_area_coverage() {
        let img = rasterize("pan", 24, false, IconMode::Normal, BG, icon_options()).unwrap();
        assert_eq!([11, 12].map(|y| img.pixels()[y * 24 + 8].a()), [176, 176]);
    }

    /// Row 2 of the stroked circle at 16 px as `QSvgRenderer` draws it: Qt's
    /// stroker, then curves flattened to a quarter pixel, then exact areas.
    #[test]
    fn a_stroked_circle_matches_qt_to_the_grey_level() {
        let name = "add-shape-circle";
        let img = rasterize(name, 16, false, IconMode::Normal, BG, icon_options()).unwrap();
        let row: Vec<u8> = img.pixels()[32..48].iter().map(|p| p.a()).collect();
        assert_eq!(
            row,
            [
                0, 0, 2, 117, 249, 219, 130, 91, 94, 140, 231, 239, 91, 0, 0, 0
            ]
        );
    }

    /// `QSvgRenderer`'s rows through the shadows' `feGaussianBlur`: three box
    /// blurs of a whole-pixel width, none at all for a width of one.
    #[test]
    fn a_blurred_shadow_matches_qt_to_the_grey_level() {
        let row = |name, px: usize, y: usize| -> Vec<u8> {
            let img =
                rasterize(name, px as u32, false, IconMode::Normal, BG, icon_options()).unwrap();
            img.pixels()[y * px..][..px].iter().map(|p| p.a()).collect()
        };
        // Width one: the shadow stays hidden under the arrow.
        assert_eq!(
            row("crosshair", 24, 10),
            [
                0, 0, 0, 0, 252, 255, 255, 255, 255, 255, 255, 252, 115, 0, 0, 0, 0, 0, 0, 0, 0, 0,
                0, 0
            ]
        );
        // Wider boxes, the second under a half-opaque node.
        assert_eq!(
            row("edit-copy", 24, 18),
            [
                0, 0, 8, 41, 64, 103, 147, 188, 243, 255, 255, 255, 255, 255, 255, 255, 255, 255,
                255, 255, 255, 255, 24, 0
            ]
        );
        assert_eq!(
            row("document-open", 24, 23),
            [
                0, 0, 2, 4, 8, 13, 17, 21, 23, 23, 21, 19, 17, 15, 13, 11, 9, 7, 5, 3, 2, 1, 0, 0
            ]
        );
    }

    /// Premultiplied pixels of row 7, every other column, as `QSvgRenderer`
    /// draws a 16 px square: Qt's 1024-entry table and its span fetches.
    #[test]
    fn gradients_match_qt_to_the_grey_level() {
        let translucent = r##"<stop offset="0" stop-color="#00aeef" stop-opacity=".6"/>
            <stop offset=".6832" stop-color="#9bd1ea" stop-opacity=".5317"/>
            <stop offset="1" stop-color="#e6e7e8" stop-opacity=".5"/>"##;
        let hard = r##"<stop offset=".2" stop-color="#f00"/>
            <stop offset=".5" stop-color="#0f0" stop-opacity=".3"/>
            <stop offset=".8" stop-color="#00f"/>"##;
        let row = |gradient: &str| -> Vec<[u8; 4]> {
            let svg = format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="48" height="48">
                <defs>{gradient}</defs><path d="M0 0H48V48H0Z" fill="url(#g)"/></svg>"#
            );
            let tree = resvg::usvg::Tree::from_str(&svg, icon_options()).unwrap();
            let mut canvas = resvg::tiny_skia::Pixmap::new(16, 16).unwrap();
            svg_paint::paint(&tree, 1.0 / 3.0, &mut canvas);
            (1..16)
                .step_by(2)
                .map(|x| {
                    let p = canvas.pixels()[7 * 16 + x];
                    [p.red(), p.green(), p.blue(), p.alpha()]
                })
                .collect()
        };
        let linear = format!(
            r#"<linearGradient id="g" gradientUnits="userSpaceOnUse" x1="3" y1="5" x2="31"
            y2="22">{translucent}</linearGradient>"#
        );
        assert_eq!(
            row(&linear),
            [
                [41, 108, 134, 145],
                [59, 110, 130, 141],
                [77, 111, 126, 137],
                [93, 113, 122, 133],
                [109, 115, 118, 129],
                [115, 116, 116, 128],
                [115, 116, 116, 128],
                [115, 116, 116, 128],
            ]
        );
        let radial = |spread: &str, stops: &str| {
            format!(
                r#"<radialGradient id="g" gradientUnits="userSpaceOnUse" cx="20" cy="22"
                r="17" spreadMethod="{spread}">{stops}</radialGradient>"#
            )
        };
        assert_eq!(
            row(&radial("pad", translucent)),
            [
                [106, 114, 118, 130],
                [69, 110, 128, 139],
                [27, 107, 138, 148],
                [20, 106, 139, 149],
                [63, 110, 129, 140],
                [100, 114, 120, 131],
                [115, 116, 116, 128],
                [115, 116, 116, 128],
            ]
        );
        assert_eq!(
            row(&radial("reflect", hard)),
            [
                [0, 0, 255, 255],
                [0, 90, 22, 111],
                [243, 7, 0, 250],
                [255, 0, 0, 255],
                [0, 77, 0, 77],
                [0, 0, 255, 255],
                [0, 5, 247, 252],
                [22, 90, 0, 111],
            ]
        );
    }

    #[test]
    fn disabled_differs_from_normal_and_keeps_alpha() {
        for name in ["zoom-in", "normal"] {
            let n = rasterize(name, 48, false, IconMode::Normal, BG, icon_options()).unwrap();
            let d = rasterize(name, 48, false, IconMode::Disabled, BG, icon_options()).unwrap();
            assert_ne!(n.pixels(), d.pixels(), "{name}");
            let alpha = |i: &ColorImage| i.pixels().iter().map(|p| p.a()).collect::<Vec<_>>();
            assert_eq!(alpha(&n), alpha(&d), "{name}");
        }
    }

    #[test]
    fn disabled_ramp_matches_qt() {
        // Expected values measured against PySide6 Fusion (QIcon.Disabled).
        // (bg, gray, expected)
        let cases: [([u8; 3], i32, [u8; 3]); 9] = [
            ([239; 3], 8, [98; 3]),
            ([239; 3], 81, [145; 3]),
            ([239; 3], 163, [196; 3]),
            ([27; 3], 8, [51; 3]),
            ([27; 3], 81, [101; 3]),
            ([27; 3], 163, [155; 3]),
            ([240, 20, 20], 8, [136, 11, 11]),
            ([240, 20, 20], 81, [183, 15, 15]),
            ([240, 20, 20], 163, [234, 19, 19]),
        ];
        for (bg, gray, want) in cases {
            assert_eq!(disabled_rgb(bg, gray), want, "bg {bg:?} gray {gray}");
        }
    }

    /// Rect shapes (rect, fill, stroke colour) one icon button paints over a
    /// 239-gray panel, as Qt's Fusion palette has it.
    fn frame_rects(checked: bool) -> (Rect, Vec<(Rect, Color32, Color32)>) {
        let ctx = Context::default();
        let mut vis = egui::Visuals::light();
        vis.panel_fill = Color32::from_gray(239);
        ctx.set_visuals(vis);
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(400.0, 200.0))),
            ..Default::default()
        };
        let mut button = Rect::NOTHING;
        let mut out = ctx.run_ui(input, |ui| {
            button = icon_button(ui, "remove", checked, true, "t").rect;
        });
        out.textures_delta.clear();
        let rects = out
            .shapes
            .iter()
            .filter_map(|c| match &c.shape {
                egui::Shape::Rect(r) => Some((r.rect, r.fill, r.stroke.color)),
                _ => None,
            })
            .collect();
        (button, rects)
    }

    #[test]
    fn framed_button_rests_on_a_gradient_inside_the_outline() {
        // Measured on silx's mask dock over window 236: outline 171, fill
        // running 253 (top) to 238 (bottom).
        let ctx = Context::default();
        let mut visuals = egui::Visuals::light();
        visuals.panel_fill = Color32::from_gray(236);
        ctx.set_visuals(visuals);
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(200.0, 100.0))),
            ..Default::default()
        };
        let mut size = vec2(0.0, 0.0);
        let mut out = ctx.run_ui(input, |ui| {
            size = framed_icon_button(ui, "mask-undo", false, true, "t")
                .rect
                .size();
        });
        out.textures_delta.clear();
        assert_eq!(size, vec2(24.0, 23.0));
        let (mut outline, mut colours) = (false, Vec::new());
        for c in &out.shapes {
            match &c.shape {
                egui::Shape::Rect(r) if r.stroke.color.r().abs_diff(171) <= 3 => outline = true,
                egui::Shape::Mesh(m) if m.texture_id == egui::TextureId::default() => {
                    colours.extend(m.vertices.iter().map(|v| v.color));
                }
                _ => {}
            }
        }
        assert!(outline);
        let near = |c: Color32, v: u8| c.r().abs_diff(v) <= 1;
        assert!(colours.iter().any(|&c| near(c, 253)), "{colours:?}");
        assert!(colours.iter().any(|&c| near(c, 238)), "{colours:?}");
    }

    #[test]
    fn checked_button_frame_is_fusion_sunken() {
        // Measured on silx/Qt Fusion over window 239: 1px outline 171 on the
        // button rect, fill 219, inner 1px line 223.
        let (button, rects) = frame_rects(true);
        let gray = Color32::from_gray;
        assert!(rects.contains(&(button, gray(219), gray(171))), "{rects:?}");
        assert!(
            rects
                .iter()
                .any(|(r, _, stroke)| *r == button.shrink(1.0) && *stroke == gray(223)),
            "{rects:?}"
        );
        assert!(frame_rects(false).1.is_empty());
    }

    #[test]
    fn toolbar_separator_matches_the_silx_group_gap() {
        // silx: last button of one toolbar ends, next toolbar's first button
        // starts 17px later (1 spacing + 15 grip + 1 spacing); the grip is two
        // columns (x+8, x+11 from the 15px cell) of six 1px dots 3px apart,
        // starting 7px below the button top, each with a light 1px shadow.
        let ctx = Context::default();
        let mut vis = egui::Visuals::light();
        vis.panel_fill = Color32::from_gray(246);
        ctx.set_visuals(vis);
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(400.0, 200.0))),
            ..Default::default()
        };
        let mut rects = (Rect::NOTHING, Rect::NOTHING);
        let mut out = ctx.run_ui(input, |ui| {
            ui.spacing_mut().item_spacing.x = 1.0;
            ui.horizontal(|ui| {
                rects.0 = icon_button(ui, "remove", false, true, "t").rect;
                toolbar_separator(ui);
                rects.1 = icon_button(ui, "remove", false, true, "t").rect;
            });
        });
        out.textures_delta.clear();
        assert_eq!(rects.1.min.x - rects.0.max.x, 17.0);
        let cell_x = rects.0.max.x + 1.0;
        let dots: Vec<(egui::Pos2, Color32)> = out
            .shapes
            .iter()
            .filter_map(|c| match &c.shape {
                egui::Shape::Mesh(m) => Some(m),
                _ => None,
            })
            .flat_map(|m| m.vertices.chunks(4))
            .filter(|quad| quad[0].color.r() < 200)
            .map(|quad| (quad[0].pos, quad[0].color))
            .collect();
        // The dark pixel is 100/130 of the toolbar gradient under it.
        for dx in [8.0, 11.0] {
            for k in 0..6 {
                let row = crate::widget::high_level::TOOLBAR_BUTTON_TOP + 7.0 + 3.0 * k as f32;
                let bg =
                    crate::widget::high_level::toolbar_gradient_color(Color32::from_gray(246), row)
                        .r();
                let want = (
                    egui::pos2(cell_x + dx, rects.0.min.y + 7.0 + 3.0 * k as f32),
                    Color32::from_gray((f32::from(bg) * 100.0 / 130.0).round() as u8),
                );
                let near = dots.iter().any(|(p, c)| {
                    *p == want.0 && (i16::from(c.r()) - i16::from(want.1.r())).abs() <= 1
                });
                assert!(near, "missing dot {want:?} in {dots:?}");
            }
        }
    }

    #[test]
    fn icon_sits_at_the_qt_offset_inside_the_button() {
        // Qt centres the 24px icon in the 32x31 button with integer division:
        // offset (4, 3), not egui's (4, 3.5).
        let seen = std::cell::Cell::new(Rect::NOTHING);
        let _ = textured_meshes(|ui| {
            let r = icon_button_with(ui, TOOLBAR_ICON_PX, false, true, "t", |_, icon, _, _| {
                seen.set(icon);
            });
            seen.set(Rect::from_min_size(
                (seen.get().min - r.rect.min).to_pos2(),
                seen.get().size(),
            ));
        });
        assert_eq!(
            seen.get(),
            Rect::from_min_size(egui::pos2(4.0, 3.0), vec2(24.0, 24.0))
        );
    }

    #[test]
    fn icon_button_paints_a_texture_and_the_text_fallback_does_not() {
        assert_eq!(
            textured_meshes(|ui| {
                icon_button(ui, "remove", false, true, "t");
            }),
            1
        );
        assert_eq!(
            textured_meshes(|ui| {
                icon_button(ui, "remove", false, false, "t");
            }),
            1
        );
        assert_eq!(
            textured_meshes(|ui| {
                icon_or_text_button(ui, Some("remove"), "x", false, "t");
            }),
            1
        );
        assert_eq!(
            textured_meshes(|ui| {
                icon_or_text_button(ui, None, "x", false, "t");
            }),
            0
        );
    }

    #[test]
    fn bundled_svgs_are_exactly_the_table() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/silx-icons");
        let mut files: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .filter_map(|e| e.unwrap().file_name().into_string().ok())
            .filter_map(|f| f.strip_suffix(".svg").map(str::to_owned))
            .collect();
        let mut table: Vec<String> = ICONS.iter().map(|(n, _)| (*n).to_owned()).collect();
        files.sort();
        table.sort();
        assert_eq!(files, table);
    }

    #[test]
    fn unknown_name_is_none() {
        assert!(rasterize("nope", 24, false, IconMode::Normal, BG, icon_options()).is_none());
    }

    /// A read-only `QLineEdit` is framed as every `QLineEdit` is.
    #[test]
    fn a_read_only_line_edit_is_framed_as_a_line_edit() {
        let ctx = Context::default();
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(400.0, 200.0))),
            ..Default::default()
        };
        let mut frame = egui::Shape::Noop;
        let mut out = ctx.run_ui(input, |ui| {
            let rect = read_only_line_edit(ui, "t", 100.0).rect;
            let visuals = ui.visuals();
            frame = fusion_paint::focusable_line_edit_frame(
                rect,
                visuals.panel_fill,
                visuals.extreme_bg_color,
                false,
            );
        });
        out.textures_delta.clear();
        let shapes: Vec<&egui::Shape> = out
            .shapes
            .iter()
            .map(|c| &c.shape)
            .filter(|s| match s {
                egui::Shape::Text(_) | egui::Shape::Noop => false,
                // `TextEdit`'s own frame, which paints nothing.
                egui::Shape::Rect(r) => r.fill != Color32::TRANSPARENT || r.stroke.width > 0.0,
                _ => true,
            })
            .collect();
        assert_eq!(shapes, [&frame]);
    }

    /// The checkbox box fills with the palette's Base role, not a literal
    /// white.
    #[test]
    fn base_fill_reads_extreme_bg_color() {
        let base = Color32::from_rgb(10, 200, 30);
        let ctx = Context::default();
        let mut vis = egui::Visuals::light();
        vis.extreme_bg_color = base;
        ctx.set_visuals(vis);
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(400.0, 200.0))),
            ..Default::default()
        };
        let mut checked = false;
        let mut out = ctx.run_ui(input, |ui| {
            fusion_checkbox(ui, &mut checked, "c");
        });
        out.textures_delta.clear();
        let fills: Vec<Color32> = out
            .shapes
            .iter()
            .filter_map(|c| match &c.shape {
                egui::Shape::Rect(r) => Some(r.fill),
                _ => None,
            })
            .collect();
        assert_eq!(fills.iter().filter(|&&f| f == base).count(), 1, "{fills:?}");
        assert!(!fills.contains(&Color32::WHITE), "{fills:?}");
    }

    /// silx's disabled `QCheckBox` in Fusion: Base 239 under the gradient's
    /// 225 top line, from the disabled palette group.
    #[test]
    fn a_disabled_checkbox_draws_the_disabled_base() {
        let ctx = Context::default();
        ctx.set_visuals(crate::widget::palette::fusion_visuals());
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(400.0, 200.0))),
            ..Default::default()
        };
        let mut out = ctx.run_ui(input, |ui| {
            crate::widget::palette::fusion_disable(ui);
            fusion_checkbox(ui, &mut false, "c");
        });
        out.textures_delta.clear();
        let fills: Vec<Color32> = out
            .shapes
            .iter()
            .filter_map(|c| match &c.shape {
                egui::Shape::Rect(r) if r.fill != Color32::TRANSPARENT => Some(r.fill),
                _ => None,
            })
            .collect();
        assert_eq!(fills, [Color32::from_gray(239), Color32::from_gray(225)]);
    }
}
