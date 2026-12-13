//! Print-preview page editor (silx `PrintPreviewDialog` /
//! `PrintPreviewToolButton`).
//!
//! silx's print preview lets the user drop the plot onto a printable page and
//! interactively MOVE and RESIZE it (a `QGraphicsScene` holding a movable,
//! corner-resizable item) before printing. [`PrintPreview`] is the rsplot
//! analogue: a detachable window showing a white page on a gray backdrop, onto
//! which a plot snapshot (any RGBA8 image, e.g. from
//! [`crate::render::save::render_plot_rgba`]) is placed via
//! [`PrintPreview::add_plot_image`] (or [`PrintPreview::add_image`] at its own size). Each item can be dragged to reposition and
//! resized from its bottom-right handle (keep-aspect by default, silx
//! `_GraphicsResizeRectItem`); a toolbar offers Clear All, Remove,
//! Zoom +/- (silx `_zoomPlus`/`_zoomMinus`), Print, and Setup, which opens
//! silx's printer dialog for the page and the output file, plus rsplot's
//! keep-aspect toggle for the selected items.
//! A click on an item's title or comment edits it there.
//!
//! Deviation: silx's final step renders the scene to a `QPrinter` device.
//! That OS print path is not portable, so rsplot's one printer is Qt's "Print to
//! File (PDF)": "Print" composes the arranged page ([`compose_page`]) and writes
//! it to the output file as a PDF. System-printer submission stays with the separate
//! [`crate::widget::print_dialog::PrintDialog`] (silx `PrintAction`).

use std::sync::Arc;

use egui::{Color32, Pos2, Rect, Vec2, pos2, vec2};

use crate::widget::detached::{
    DetachedWindow, Modal, blocked_by_modal, exec_message_box, show_detached,
};
use crate::widget::form::TextHistory;
use crate::widget::icons::{fusion_scroll_area, push_button, push_button_width};
use crate::widget::print_dialog::{
    PrintGeometry, enter_presses_default, escape_rejects, print_view_box,
};
use crate::widget::print_setup::{PageLayout, Paper, PrintOptions, PrintSetup, PrinterSetup};
use crate::widget::qt_font_metrics::{natural_text_width, text_font, text_width};

/// Comment-text alignment under a page item (silx `commentPosition`). An
/// image added at its own size ([`PrintPreview::add_image`]) knows only left
/// and centred, as silx `addPixmap`.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum CommentPosition {
    /// Left-aligned under the item.
    Left,
    /// Centered under the item (silx default).
    #[default]
    Center,
    /// Right-aligned under a plot snapshot; centred under an image.
    Right,
}

macro_rules! page_presets {
    ($($name:ident $label:literal $width:literal $height:literal
        $width_in:literal $height_in:literal $width_mm:literal $height_mm:literal,)*) => {
        /// Paper sizes offered by the page setup: `QPageSize`'s, in the order of
        /// the combo in the `QPrintDialog` silx `Setup` opens.
        #[derive(Clone, Copy, PartialEq, Eq, Debug)]
        pub enum PagePreset {
            $($name,)*
        }

        impl PagePreset {
            pub const ALL: [PagePreset; [$(Self::$name,)*].len()] = [$(Self::$name,)*];

            pub fn label(self) -> &'static str {
                match self {
                    $(Self::$name => $label,)*
                }
            }

            /// `QPageSize::size(QPageSize::Millimeter)`.
            pub(crate) fn millimeters(self) -> [f64; 2] {
                match self {
                    $(Self::$name => [$width_mm, $height_mm],)*
                }
            }

            /// `QPageSize::size(QPageSize::Inch)`.
            pub(crate) fn inches(self) -> [f64; 2] {
                match self {
                    $(Self::$name => [$width_in, $height_in],)*
                }
            }

            /// `QPageSize::sizePoints`.
            pub(crate) fn points(self) -> (u32, u32) {
                match self {
                    $(Self::$name => ($width, $height),)*
                }
            }
        }
    };
}

#[rustfmt::skip]
page_presets! {
    Letter "Letter / ANSI A" 612 792 8.5 11.0 215.9 279.4,
    Legal "Legal" 612 1008 8.5 14.0 215.9 355.6,
    Executive "Executive (7.5 x 10 in)" 540 720 7.5 10.0 190.5 254.0,
    A0 "A0" 2384 3370 33.11 46.81 841.0 1189.0,
    A1 "A1" 1684 2384 23.39 33.11 594.0 841.0,
    A2 "A2" 1191 1684 16.54 23.39 420.0 594.0,
    A3 "A3" 842 1191 11.69 16.54 297.0 420.0,
    A4 "A4" 595 842 8.27 11.69 210.0 297.0,
    A5 "A5" 420 595 5.83 8.27 148.0 210.0,
    A6 "A6" 297 420 4.13 5.83 105.0 148.0,
    A7 "A7" 210 297 2.91 4.13 74.0 105.0,
    A8 "A8" 148 210 2.05 2.91 52.0 74.0,
    A9 "A9" 105 148 1.46 2.05 37.0 52.0,
    A10 "A10" 73 105 1.02 1.46 26.0 37.0,
    B0 "B0" 2835 4008 39.37 55.67 1000.0 1414.0,
    B1 "B1" 2004 2835 27.83 39.37 707.0 1000.0,
    B2 "B2" 1417 2004 19.68 27.83 500.0 707.0,
    B3 "B3" 1001 1417 13.9 19.68 353.0 500.0,
    B4 "B4" 709 1001 9.84 13.9 250.0 353.0,
    B5 "B5" 499 709 6.9 9.8 176.0 250.0,
    B6 "B6" 354 499 4.92 6.93 125.0 176.0,
    B7 "B7" 249 354 3.46 4.92 88.0 125.0,
    B8 "B8" 176 249 2.44 3.46 62.0 88.0,
    B9 "B9" 125 176 1.73 2.44 44.0 62.0,
    B10 "B10" 88 125 1.22 1.73 31.0 44.0,
    C5e "Envelope C5" 459 649 6.38 9.02 162.0 229.0,
    Comm10e "Envelope US 10" 297 684 4.12 9.5 104.8 241.3,
    Dle "Envelope DL" 312 624 4.33 8.66 110.0 220.0,
    Folio "Folio (8.27 x 13 in)" 595 935 8.27 13.0 210.0 330.0,
    Ledger "Ledger / ANSI B" 1224 792 17.0 11.0 431.8 279.4,
    Tabloid "Tabloid / ANSI B" 792 1224 11.0 17.0 279.4 431.8,
    A3Extra "A3 Extra" 913 1262 12.67 17.52 322.0 445.0,
    A4Extra "A4 Extra" 667 914 9.27 12.69 235.5 322.3,
    A4Plus "A4 Plus" 595 936 8.27 13.0 210.0 330.0,
    A4Small "A4 Small" 595 842 8.27 11.69 210.0 297.0,
    A5Extra "A5 Extra" 492 668 6.85 9.25 174.0 235.0,
    B5Extra "B5 Extra" 570 782 7.9 10.8 201.0 276.0,
    JisB0 "JIS B0" 2920 4127 40.55 57.32 1030.0 1456.0,
    JisB1 "JIS B1" 2064 2920 28.66 40.55 728.0 1030.0,
    JisB2 "JIS B2" 1460 2064 20.28 28.66 515.0 728.0,
    JisB3 "JIS B3" 1032 1460 14.33 20.28 364.0 515.0,
    JisB4 "JIS B4" 729 1032 10.12 14.33 257.0 364.0,
    JisB5 "JIS B5" 516 729 7.17 10.12 182.0 257.0,
    JisB6 "JIS B6" 363 516 5.04 7.17 128.0 182.0,
    JisB7 "JIS B7" 258 363 3.58 5.04 91.0 128.0,
    JisB8 "JIS B8" 181 258 2.52 3.58 64.0 91.0,
    JisB9 "JIS B9" 127 181 1.77 2.52 45.0 64.0,
    JisB10 "JIS B10" 91 127 1.26 1.77 32.0 45.0,
    AnsiC "ANSI C" 1224 1584 17.0 22.0 431.8 558.8,
    AnsiD "ANSI D" 1584 2448 22.0 34.0 558.8 863.6,
    AnsiE "ANSI E" 2448 3168 34.0 44.0 863.6 1118.0,
    LegalExtra "Legal Extra" 684 1080 9.5 15.0 241.3 381.0,
    LetterExtra "Letter Extra" 684 864 9.5 12.0 241.3 304.8,
    LetterPlus "Letter Plus" 612 914 8.5 12.69 215.9 322.3,
    LetterSmall "Letter Small" 612 792 8.5 11.0 215.9 279.4,
    TabloidExtra "Tabloid Extra" 864 1296 12.0 18.0 304.8 457.2,
    ArchA "Architect A" 648 864 9.0 12.0 228.6 304.8,
    ArchB "Architect B" 864 1296 12.0 18.0 304.8 457.2,
    ArchC "Architect C" 1296 1728 18.0 24.0 457.2 609.6,
    ArchD "Architect D" 1728 2592 24.0 36.0 609.6 914.4,
    ArchE "Architect E" 2592 3456 36.0 48.0 914.4 1219.0,
    Imperial7x9 "7 x 9 in" 504 648 7.0 9.0 177.8 228.6,
    Imperial8x10 "8 x 10 in" 576 720 8.0 10.0 203.2 254.0,
    Imperial9x11 "9 x 11 in" 648 792 9.0 11.0 228.6 279.4,
    Imperial9x12 "9 x 12 in" 648 864 9.0 12.0 228.6 304.8,
    Imperial10x11 "10 x 11 in" 720 792 10.0 11.0 254.0 279.4,
    Imperial10x13 "10 x 13 in" 720 936 10.0 13.0 254.0 330.2,
    Imperial10x14 "10 x 14 in" 720 1008 10.0 14.0 254.0 355.6,
    Imperial12x11 "12 x 11 in" 864 792 12.0 11.0 304.8 279.4,
    Imperial15x11 "15 x 11 in" 1080 792 15.0 11.0 381.0 279.4,
    ExecutiveStandard "Executive (7.25 x 10.5 in)" 522 756 7.25 10.5 184.2 266.7,
    Note "Note" 612 792 8.5 11.0 215.9 279.4,
    Quarto "Quarto" 610 780 8.5 10.83 215.9 275.1,
    Statement "Statement" 396 612 5.5 8.5 139.7 215.9,
    SuperA "Super A" 643 1009 8.94 14.0 227.0 356.0,
    SuperB "Super B" 864 1380 12.0 19.17 305.0 487.0,
    Postcard "Postcard" 284 419 3.94 5.83 100.0 148.0,
    DoublePostcard "Double Postcard" 567 419 7.87 5.83 200.0 148.0,
    Prc16K "PRC 16K" 414 610 5.75 8.5 146.0 215.0,
    Prc32K "PRC 32K" 275 428 3.82 5.95 97.0 151.0,
    Prc32KBig "PRC 32K Big" 275 428 3.82 5.95 97.0 151.0,
    FanFoldUS "Fan-fold US (14.875 x 11 in)" 1071 792 14.875 11.0 377.8 279.4,
    FanFoldGerman "Fan-fold German (8.5 x 12 in)" 612 864 8.5 12.0 215.9 304.8,
    FanFoldGermanLegal "Fan-fold German Legal (8.5 x 13 in)" 612 936 8.5 13.0 215.9 330.0,
    EnvelopeB4 "Envelope B4" 708 1001 9.84 13.9 250.0 353.0,
    EnvelopeB5 "Envelope B5" 499 709 6.9 9.8 176.0 250.0,
    EnvelopeB6 "Envelope B6" 499 354 6.9 4.9 176.0 125.0,
    EnvelopeC0 "Envelope C0" 2599 3676 36.1 51.06 917.0 1297.0,
    EnvelopeC1 "Envelope C1" 1837 2599 25.51 36.1 648.0 917.0,
    EnvelopeC2 "Envelope C2" 1298 1837 18.03 25.51 458.0 648.0,
    EnvelopeC3 "Envelope C3" 918 1296 12.75 18.03 324.0 458.0,
    EnvelopeC4 "Envelope C4" 649 918 9.02 12.75 229.0 324.0,
    EnvelopeC6 "Envelope C6" 323 459 4.49 6.38 114.0 162.0,
    EnvelopeC65 "Envelope C65" 324 648 4.5 9.0 114.0 229.0,
    EnvelopeC7 "Envelope C7" 230 323 3.19 4.49 81.0 114.0,
    Envelope9 "Envelope US 9" 279 639 3.875 8.875 98.4 225.4,
    Envelope11 "Envelope US 11" 324 747 4.5 10.375 114.3 263.5,
    Envelope12 "Envelope US 12" 342 792 4.75 11.0 120.7 279.4,
    Envelope14 "Envelope US 14" 360 828 5.0 11.5 127.0 292.1,
    EnvelopeMonarch "Envelope Monarch" 279 540 3.875 7.5 98.43 190.5,
    EnvelopePersonal "Envelope Personal" 261 468 3.625 6.5 92.08 165.1,
    EnvelopeChou3 "Envelope Chou 3" 340 666 4.72 9.25 120.0 235.0,
    EnvelopeChou4 "Envelope Chou 4" 255 581 3.54 8.0 90.0 205.0,
    EnvelopeInvite "Envelope Invite" 624 624 8.66 8.66 220.0 220.0,
    EnvelopeItalian "Envelope Italian" 312 652 4.33 9.0 110.0 230.0,
    EnvelopeKaku2 "Envelope Kaku 2" 680 941 9.45 13.0 240.0 332.0,
    EnvelopeKaku3 "Envelope Kaku 3" 612 785 8.5 10.9 216.0 277.0,
    EnvelopePrc1 "Envelope PRC 1" 289 468 4.0 6.5 102.0 165.0,
    EnvelopePrc2 "Envelope PRC 2" 289 499 4.0 6.9 102.0 176.0,
    EnvelopePrc3 "Envelope PRC 3" 354 499 4.9 6.9 125.0 176.0,
    EnvelopePrc4 "Envelope PRC 4" 312 590 4.33 8.2 110.0 208.0,
    EnvelopePrc5 "Envelope PRC 5" 312 624 4.33 8.66 110.0 220.0,
    EnvelopePrc6 "Envelope PRC 6" 340 652 4.7 9.0 120.0 230.0,
    EnvelopePrc7 "Envelope PRC 7" 454 652 6.3 9.0 160.0 230.0,
    EnvelopePrc8 "Envelope PRC 8" 340 876 4.7 12.2 120.0 309.0,
    EnvelopePrc9 "Envelope PRC 9" 649 918 9.0 12.75 229.0 324.0,
    EnvelopePrc10 "Envelope PRC 10" 918 1298 12.75 18.0 324.0 458.0,
}

impl PagePreset {
    /// Where `QPageSetupDialog`'s combo lists "Custom", after this many sizes:
    /// at `QPageSize::Custom`'s place among the ids.
    pub(crate) const BEFORE_CUSTOM: usize = 31;

    /// Page size in pixels at 96 dpi, portrait or landscape (the size's own
    /// sides, or those swapped): Qt's size in points scaled and floored
    /// (`QPageSize::sizePixels`, qpagesize.cpp:542).
    pub fn size_px(self, landscape: bool) -> (u32, u32) {
        let (w, h) = self.points();
        let (w, h) = (w * 96 / 72, h * 96 / 72);
        if landscape { (h, w) } else { (w, h) }
    }
}

/// Side length of the bottom-right resize handle on an item as placed (silx
/// 40px).
const RESIZE_HANDLE: f32 = 40.0;
/// A4 portrait at 96 dpi — the default page (silx uses the live `QPrinter` page).
const DEFAULT_PAGE: Vec2 = vec2(793.0, 1122.0);
/// Height of silx's `QStatusBar`.
const STATUS_BAR: f32 = 22.0;
/// Fusion's `QSizeGrip`: 13 px and `CT_SizeGrip`'s 4.
const SIZE_GRIP: f32 = 17.0;
/// The area silx `_updatePrinter` fits the page in: the viewport of a
/// `QGraphicsView` not laid out yet (640x480 less its frame and scroll bar
/// reserve, 624x464), less `fitInView`'s 2 px margin on each side.
const FIT_AREA: Vec2 = vec2(620.0, 460.0);
/// 2^24, past which `f32` skips whole pixels: how far a zoom takes the longer
/// side of the page, and the inverse of the smallest scale. silx sets no limit.
const ZOOM_REACH: f32 = 16_777_216.0;
/// The largest font a page text is laid out in; a larger one is scaled up, so
/// the glyph atlas holds it.
const TEXT_PX_MAX: f32 = 256.0;

/// Resize `rect` by a bottom-right-handle drag of `delta` (page units), keeping
/// the top-left corner fixed. Faithful to silx `_GraphicsResizeRectItem`: with
/// `keep_ratio` the smaller of the x/y growth ratios drives a uniform scale (so
/// the item follows whichever axis grew least, preserving the aspect ratio);
/// otherwise each axis scales independently. As silx there is no minimum: a
/// drag past the far side gives a negative size, which mirrors the item.
pub fn resize_item_rect(rect: Rect, delta: Vec2, keep_ratio: bool) -> Rect {
    let w = rect.width();
    let h = rect.height();
    let (nw, nh) = if keep_ratio && w != 0.0 && h != 0.0 {
        let ratio = w / h;
        let r1 = (w + delta.x) / w;
        let r2 = (h + delta.y) / h;
        if r1 < r2 {
            let nw = w + delta.x;
            (nw, nw / ratio)
        } else {
            let nh = h + delta.y;
            (nh * ratio, nh)
        }
    } else {
        (w + delta.x, h + delta.y)
    };
    Rect::from_min_size(rect.min, vec2(nw, nh))
}

/// The area a rectangle of a mirrored item covers, its `min` and `max` in
/// order.
fn upright(r: Rect) -> Rect {
    Rect::from_two_pos(r.min, r.max)
}

/// silx `fitInView(page, KeepAspectRatio)` in [`FIT_AREA`].
fn fit_scale(page: Vec2) -> f32 {
    (FIT_AREA / page).min_elem()
}

/// The page item's outline: `QPen`'s default 1 unit of black along `page`'s
/// edges. Qt's aliased raster draws a pen thinner than a pixel one pixel wide,
/// with `int(256 * width)` as its opacity (qcosmeticstroker.cpp:261) applied to
/// the full coverage as `coverage * opacity >> 8` (qcosmeticstroker.cpp:138).
/// The painter's transform carries the device ratio, so `scale` is in device
/// pixels (`txscale`, qpaintengine_raster.cpp:483) and the width in whole ones.
fn page_outline(page: Rect, scale: f32, pixels_per_point: f32) -> egui::Shape {
    let scale = scale * pixels_per_point;
    let width = scale.round().max(1.0) / pixels_per_point;
    let opacity = (scale * 256.0).min(256.0) as u32;
    let color = Color32::from_black_alpha(((255 * opacity) >> 8).min(255) as u8);
    let outer = Rect::from_min_size(page.min, page.size() + Vec2::splat(width));
    let inner = outer.shrink(width);
    let mut mesh = egui::Mesh::default();
    for side in [
        Rect::from_min_max(outer.min, pos2(outer.max.x, inner.min.y)),
        Rect::from_min_max(pos2(outer.min.x, inner.max.y), outer.max),
        Rect::from_min_max(
            pos2(outer.min.x, inner.min.y),
            pos2(inner.min.x, inner.max.y),
        ),
        Rect::from_min_max(
            pos2(inner.max.x, inner.min.y),
            pos2(outer.max.x, inner.max.y),
        ),
    ] {
        mesh.add_colored_rect(side, color);
    }
    mesh.into()
}

/// `qt_graphicsItem_highlightSelected` (qgraphicsitem.cpp:7499) along the
/// screen rectangle `r`: a cosmetic white pen, then the black window-text pen
/// dashed 4 on 2 off, the dashes running clockwise from the top left corner.
///
/// The pixels are those of Qt's aliased `QCosmeticStroker` (`drawLine`,
/// qcosmeticstroker.cpp:710): corners in 26.6 fixed point, each side on the
/// floor of its own coordinate and between the rounded ends, a corner pixel
/// never drawn twice and a diagonal step between two sides filled in.
fn selection_outline(r: Rect, pixels_per_point: f32, clip: Rect) -> egui::Shape {
    let mut mesh = egui::Mesh::default();
    for ((x, y), color) in selection_pixels(r, pixels_per_point, clip) {
        let min = pos2(x as f32, y as f32) / pixels_per_point;
        let pixel = Rect::from_min_size(min, Vec2::splat(1.0 / pixels_per_point));
        mesh.add_colored_rect(pixel, color);
    }
    mesh.into()
}

/// The device pixels of [`selection_outline`] in `clip` and their colours: a
/// zoomed page's sides run far past it.
fn selection_pixels(r: Rect, pixels_per_point: f32, clip: Rect) -> Vec<((i64, i64), Color32)> {
    let fixed = |v: f32| (v * pixels_per_point * 64.0) as i64;
    let (l, t) = (fixed(r.min.x), fixed(r.min.y));
    let (right, bottom) = (fixed(r.max.x), fixed(r.max.y));
    let floor = |v: i64| v >> 6;
    let round = |v: i64| (v + 32) >> 6;
    let (x0, x1) = (round(l), round(right));
    let (y0, y1) = (round(t), round(bottom));
    let edge = |v: f32| (v * pixels_per_point).floor() as i64;
    let seen_x = edge(clip.min.x)..=edge(clip.max.x);
    let seen_y = edge(clip.min.y)..=edge(clip.max.y);
    // Each side in drawing order: its first pixel, the step to the next and
    // how many there are.
    let sides = [
        ((x0, floor(t)), (1, 0), x1 - x0),
        ((floor(right), y0), (0, 1), y1 - y0),
        ((x1 - 1, floor(bottom)), (-1, 0), x1 - x0),
        ((floor(l), y1 - 1), (0, -1), y1 - y0),
    ];
    // The path is closed: the first side follows the left side's end.
    let mut last = (floor(l), y0);
    let mut drawn = 0;
    let mut pixels = Vec::new();
    for (mut first, step, mut n) in sides {
        if n <= 0 {
            continue;
        }
        let end: (i64, i64) = (first.0 + (n - 1) * step.0, first.1 + (n - 1) * step.1);
        let (dx, dy) = ((first.0 - last.0).abs(), (first.1 - last.1).abs());
        if first == last {
            first = (first.0 + step.0, first.1 + step.1);
            n -= 1;
        } else if (dx != 0 && dy != 0) || dx > 1 || dy > 1 {
            first = (first.0 - step.0, first.1 - step.1);
            n += 1;
        }
        last = end;
        // The pixels of this side in `clip`, by their place along it.
        let (from, d, across, along, fixed_axis) = if step.1 == 0 {
            (first.0, step.0, first.1, &seen_x, &seen_y)
        } else {
            (first.1, step.1, first.0, &seen_y, &seen_x)
        };
        if fixed_axis.contains(&across) {
            // An unbounded clip saturates the casts above.
            let place = |edge: &i64| edge.saturating_sub(from).saturating_mul(d);
            let (a, b) = (place(along.start()), place(along.end()));
            for k in a.min(b).max(0)..a.max(b).saturating_add(1).min(n) {
                let color = if (drawn + k) % 6 < 4 {
                    Color32::BLACK
                } else {
                    Color32::WHITE
                };
                pixels.push(((first.0 + k * step.0, first.1 + k * step.1), color));
            }
        }
        drawn += n;
    }
    pixels
}

/// A `QSizeGrip` filling `rect`, the bottom right corner of a window: Fusion's
/// `CE_SizeGrip` dots (qfusionstyle.cpp:909), and a drag resizes the window.
fn size_grip(ui: &egui::Ui, rect: Rect) {
    let resp = ui
        .interact(rect, ui.scope_id().with("size_grip"), egui::Sense::drag())
        .on_hover_and_drag_cursor(egui::CursorIcon::ResizeNwSe);
    // An embedded viewport has no window of its own to resize.
    if resp.drag_started() && !ui.ctx().embed_viewports() {
        let direction = egui::ResizeDirection::SouthEast;
        ui.ctx()
            .send_viewport_cmd(egui::ViewportCommand::BeginResize(direction));
    }
    let mut mesh = egui::Mesh::default();
    let centre = rect.min + Vec2::splat((SIZE_GRIP / 2.0).floor());
    let steps = || (-6i8..12).step_by(3);
    for (i, j) in steps().flat_map(|i| steps().map(move |j| (i, j))) {
        if i > -j {
            let at = centre + vec2(i.into(), j.into());
            let light = Rect::from_min_size(at, Vec2::splat(2.0));
            mesh.add_colored_rect(light, Color32::from_white_alpha(90));
            let dark = Rect::from_min_size(at, Vec2::splat(1.0));
            mesh.add_colored_rect(dark, Color32::from_black_alpha(60));
        }
    }
    ui.painter().with_clip_rect(rect).add(mesh);
}

/// `geometry`'s view box on `page` for an image of pixel size `img`.
fn placement(geometry: &PrintGeometry, page: Vec2, img: Vec2) -> Result<Rect, String> {
    let aspect = if img.x > 0.0 { img.y / img.x } else { 1.0 };
    print_view_box(geometry, (96.0, 96.0), (page.x, page.y), aspect)
}

/// One item to composite onto the page: its destination rectangle in page
/// pixels and its source RGBA8 snapshot (`src_w × src_h`, tightly packed).
pub struct PagePlacement<'a> {
    /// Destination rectangle on the page, in page pixels.
    pub dst: Rect,
    /// Source image width in pixels.
    pub src_w: u32,
    /// Source image height in pixels.
    pub src_h: u32,
    /// Source RGBA8 pixels, tightly packed `src_w * src_h * 4`.
    pub rgba: &'a [u8],
}

/// Composite `items` onto a white `page_w × page_h` page, returning tightly
/// packed RGBA8. Each item's snapshot is nearest-neighbor scaled into its
/// destination rectangle (clipped to the page) and src-over composited on white.
/// This is the no-dep substitute for silx's `QPrinter` scene render — the
/// analogue of its print-to-file path.
pub fn compose_page(page_w: u32, page_h: u32, items: &[PagePlacement]) -> Vec<u8> {
    let mut page = vec![255u8; (page_w as usize) * (page_h as usize) * 4];
    for it in items {
        blit_nearest(&mut page, page_w, page_h, it);
    }
    page
}

/// Nearest-neighbor blit of one placement onto the page buffer, src-over white.
fn blit_nearest(page: &mut [u8], pw: u32, ph: u32, it: &PagePlacement) {
    let dx = it.dst.min.x;
    let dy = it.dst.min.y;
    let dw = it.dst.width();
    let dh = it.dst.height();
    // A negative size mirrors the source.
    if dw == 0.0 || dh == 0.0 || it.src_w == 0 || it.src_h == 0 {
        return;
    }
    if it.rgba.len() < (it.src_w as usize) * (it.src_h as usize) * 4 {
        return;
    }
    let area = upright(it.dst);
    let x0 = area.min.x.floor().max(0.0) as i64;
    let y0 = area.min.y.floor().max(0.0) as i64;
    let x1 = area.max.x.ceil().clamp(0.0, pw as f32) as i64;
    let y1 = area.max.y.ceil().clamp(0.0, ph as f32) as i64;
    for py in y0..y1 {
        for px in x0..x1 {
            let u = (((px as f32 + 0.5 - dx) / dw) * it.src_w as f32).floor() as i64;
            let v = (((py as f32 + 0.5 - dy) / dh) * it.src_h as f32).floor() as i64;
            if u < 0 || v < 0 || u >= it.src_w as i64 || v >= it.src_h as i64 {
                continue;
            }
            let s = ((v * it.src_w as i64 + u) * 4) as usize;
            let d = ((py * pw as i64 + px) * 4) as usize;
            let sa = it.rgba[s + 3] as f32 / 255.0;
            for c in 0..3 {
                let sc = it.rgba[s + c] as f32;
                let dc = page[d + c] as f32;
                page[d + c] = (sc * sa + dc * (1.0 - sa)).round() as u8;
            }
            page[d + 3] = 255;
        }
    }
}

/// What the in-progress pointer drag is doing to a page item.
enum DragKind {
    /// Translating the whole item.
    Move,
    /// Dragging the item's title: [`PageItem`]'s text, with the selected
    /// items when it is a snapshot's.
    Title,
    /// Dragging the item's comment, as [`Self::Title`].
    Comment,
    /// Resizing from the bottom-right handle: the handle's total displacement
    /// since the press (silx `pos() - _point0`).
    Resize { total: Vec2 },
}

/// A drag in progress on a specific item.
struct Drag {
    item: usize,
    kind: DragKind,
}

/// How a page text takes the keyboard focus.
#[derive(Clone, Copy)]
enum Focus {
    /// A left press, the caret going to this page point.
    At(Pos2),
    /// A right press or its menu: the text's own caret and selection.
    Kept,
}

/// The text of an item being edited on the page.
struct Editing {
    item: usize,
    /// 0 the title, 1 the comment.
    which: usize,
    /// Set while the text has yet to take the keyboard focus.
    focus: Option<Focus>,
    /// The menu entry the text has yet to carry out.
    action: Option<TextAction>,
}

impl Editing {
    /// What a left press at page point `p` on `hit` focuses.
    fn at(hit: &Option<(usize, DragKind)>, p: Pos2) -> Option<Self> {
        let (item, which) = match hit {
            Some((item, DragKind::Title)) => (*item, 0),
            Some((item, DragKind::Comment)) => (*item, 1),
            _ => return None,
        };
        let focus = Some(Focus::At(p));
        Some(Self {
            item,
            which,
            focus,
            action: None,
        })
    }
}

/// `QWidgetTextControl::createStandardContextMenu` on a page text, `None` for
/// its separators.
const TEXT_MENU: [Option<(TextAction, &str, &str)>; 9] = [
    Some((TextAction::Undo, "Undo", "Ctrl+Z")),
    Some((TextAction::Redo, "Redo", "Ctrl+Y")),
    None,
    Some((TextAction::Cut, "Cut", "Ctrl+X")),
    Some((TextAction::Copy, "Copy", "Ctrl+C")),
    Some((TextAction::Paste, "Paste", "Ctrl+V")),
    Some((TextAction::Delete, "Delete", "")),
    None,
    Some((TextAction::SelectAll, "Select All", "Ctrl+A")),
];

#[derive(Clone, Copy)]
enum TextAction {
    Undo,
    Redo,
    Cut,
    Copy,
    Paste,
    Delete,
    SelectAll,
}

/// The context menu of a page text, from the right press on it.
struct TextMenu {
    item: usize,
    /// As [`Editing::which`].
    which: usize,
    /// Where on screen the menu opens, once the button is released.
    screen: Pos2,
    open: bool,
    /// `QWidgetTextControl::canPaste` as the menu opened.
    can_paste: bool,
}

/// `canInsertFromMimeData` (qwidgettextcontrol.cpp:2681-2691) for the plain
/// text a page text takes: whether the clipboard holds some. A clipboard that
/// cannot be asked is left to the paste itself.
#[cfg(not(target_arch = "wasm32"))]
fn system_clipboard_has_text() -> bool {
    match arboard::Clipboard::new().and_then(|mut clipboard| clipboard.get_text()) {
        Ok(text) => !text.is_empty(),
        Err(e) => !matches!(e, arboard::Error::ContentNotAvailable),
    }
}

/// eframe's web backend drops the `RequestPaste` the Paste entry sends, so it
/// stays disabled there; Ctrl+V still arrives as the browser's paste event.
#[cfg(target_arch = "wasm32")]
fn system_clipboard_has_text() -> bool {
    false
}

/// The `TextEdit` of the text being edited in the page `ui`.
fn text_edit_id(ui: &egui::Ui) -> egui::Id {
    ui.scope_id().with("print_page_text")
}

/// What `QWidgetTextControl` keeps beside a page text.
#[derive(Clone, Default)]
struct TextControl {
    /// The caret and selection.
    state: egui::text_edit::TextEditState,
    /// The undo and redo stacks, holding the text alone.
    history: TextHistory,
}

impl TextControl {
    /// Undo, or `redo`, on `text`, leaving the caret after the change.
    fn step(&mut self, text: &mut String, redo: bool) {
        if let Some(caret) = self.history.step(text, redo) {
            let range = egui::text::CCursorRange::one(caret);
            self.state.cursor.set_char_range(Some(range));
        }
    }

    /// Take the keys of Undo and Redo from `TextEdit`, which has a history of
    /// its own.
    fn take_history_keys(&mut self, ctx: &egui::Context, text: &mut String) {
        if let Some(caret) = self.history.take_keys(ctx, text) {
            let range = egui::text::CCursorRange::one(caret);
            self.state.cursor.set_char_range(Some(range));
        }
    }
}

/// Carry out `action` on the focused `TextEdit` of `text`, as the input it
/// knows where there is one.
fn perform(ctx: &egui::Context, control: &mut TextControl, text: &mut String, action: TextAction) {
    let event = match action {
        TextAction::Undo | TextAction::Redo => {
            control.step(text, matches!(action, TextAction::Redo));
            return;
        }
        TextAction::Cut => egui::Event::Cut,
        TextAction::Copy => egui::Event::Copy,
        TextAction::Delete => egui::Event::Key {
            key: egui::Key::Delete,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        },
        // The clipboard comes back as an `Event::Paste`.
        TextAction::Paste => {
            ctx.send_viewport_cmd(egui::ViewportCommand::RequestPaste);
            return;
        }
        TextAction::SelectAll => {
            let end = egui::text::CCursor::new(text.chars().count());
            let all = egui::text::CCursorRange::two(egui::text::CCursor::default(), end);
            control.state.cursor.set_char_range(Some(all));
            return;
        }
    };
    ctx.input_mut(|i| i.events.push(event));
}

/// Which silx method placed an item, deciding where its texts go.
#[derive(Clone, Copy)]
enum TextLayout {
    /// silx `addPixmap`: page-sized text outside the pixmap.
    Pixmap,
    /// silx `addSvgItem`: text scaled with the item's width.
    Svg,
}

/// silx's text items: the 9 pt application font in px at 96 dpi, and the
/// `QTextDocument` margin around it.
const TEXT_PX: f32 = 12.0;
const TEXT_MARGIN: f32 = 4.0;

/// The width of `text`'s widest line in the 12 px font: the float advance
/// `QTextLine::naturalTextWidth` lays a `QTextDocument` out by.
fn text_block_width(ctx: &egui::Context, text: &str) -> f32 {
    let font = egui::FontId::proportional(TEXT_PX);
    text.lines()
        .map(|line| natural_text_width(ctx, &font, line))
        .fold(0.0, f32::max)
}

/// Scale a laid-out galley, glyph metrics included, by `factor` per axis.
fn scale_galley(galley: &mut Arc<egui::Galley>, factor: Vec2) {
    let galley = Arc::make_mut(galley);
    let point = |p: &mut Pos2| *p = (p.to_vec2() * factor).to_pos2();
    let rect = |r: &mut Rect| {
        point(&mut r.min);
        point(&mut r.max);
    };
    for placed in &mut galley.rows {
        point(&mut placed.pos);
        let row = Arc::make_mut(&mut placed.row);
        row.size = row.size * factor;
        rect(&mut row.visuals.mesh_bounds);
        for v in &mut row.visuals.mesh.vertices {
            point(&mut v.pos);
        }
        for glyph in &mut row.glyphs {
            point(&mut glyph.pos);
            glyph.advance_width *= factor.x;
            for height in [
                &mut glyph.line_height,
                &mut glyph.font_ascent,
                &mut glyph.font_height,
                &mut glyph.font_face_ascent,
                &mut glyph.font_face_height,
            ] {
                *height *= factor.y;
            }
        }
    }
    rect(&mut galley.rect);
    rect(&mut galley.mesh_bounds);
}

/// Mirror a galley within its own rectangle along the `flip`ped axes.
fn mirror_galley(galley: &mut Arc<egui::Galley>, flip: [bool; 2]) {
    let galley = Arc::make_mut(galley);
    let span = galley.rect.min.to_vec2() + galley.rect.max.to_vec2();
    let in_galley = |r: &mut Rect| {
        let (min, max) = (r.min, r.max);
        if flip[0] {
            (r.min.x, r.max.x) = (span.x - max.x, span.x - min.x);
        }
        if flip[1] {
            (r.min.y, r.max.y) = (span.y - max.y, span.y - min.y);
        }
    };
    in_galley(&mut galley.mesh_bounds);
    for placed in &mut galley.rows {
        let row = Arc::make_mut(&mut placed.row);
        let size = row.size;
        if flip[0] {
            placed.pos.x = span.x - placed.pos.x - size.x;
        }
        if flip[1] {
            placed.pos.y = span.y - placed.pos.y - size.y;
        }
        let point = |p: &mut Pos2| {
            if flip[0] {
                p.x = size.x - p.x;
            }
            if flip[1] {
                p.y = size.y - p.y;
            }
        };
        for v in &mut row.visuals.mesh.vertices {
            point(&mut v.pos);
        }
        let bounds = &mut row.visuals.mesh_bounds;
        let (min, max) = (bounds.min, bounds.max);
        if flip[0] {
            (bounds.min.x, bounds.max.x) = (size.x - max.x, size.x - min.x);
        }
        if flip[1] {
            (bounds.min.y, bounds.max.y) = (size.y - max.y, size.y - min.y);
        }
        for glyph in &mut row.glyphs {
            if flip[0] {
                glyph.pos.x = size.x - glyph.pos.x - glyph.advance_width;
            }
            if flip[1] {
                glyph.pos.y = size.y - glyph.pos.y;
            }
        }
    }
}

/// `QTextLine::ascent` of the 12 px font, in Qt's 26.6 fixed point. Qt scales
/// this layout with the view, while egui rounds the ascent at the scaled size.
fn text_ascent(ctx: &egui::Context) -> f32 {
    let font = text_font(ctx, &egui::FontId::proportional(TEXT_PX));
    let galley = ctx.fonts_mut(|f| f.layout_no_wrap("X".to_owned(), font, Color32::BLACK));
    (galley.rows[0].glyphs[0].font_ascent * 64.0).floor() / 64.0
}

/// Where one of an item's text blocks goes: its top-left corner in page
/// units, `scale` times 12 px along each axis, lines aligned by `align` (0
/// left, 1 right), wrapped to the width of `wrap_to` when given
/// (`QGraphicsTextItem.setTextWidth`).
#[derive(Clone)]
struct TextPlace {
    at: Pos2,
    scale: Vec2,
    align: f32,
    wrap_to: Option<String>,
}

impl TextPlace {
    /// `text` as a galley on a view zoomed by `view_scale`, and the offset in
    /// view units from [`Self::at`] it is painted at.
    fn layout(
        &self,
        ctx: &egui::Context,
        view_scale: f32,
        text: &str,
    ) -> (Vec2, Arc<egui::Galley>) {
        let scale = self.scale;
        // egui lays out no font below a pixel: a smaller one is shrunk from
        // that.
        let px = TEXT_PX * scale.y * view_scale;
        // Not `clamp`: a NaN size is laid out at 1 px.
        let size = px.abs();
        let laid = if size > 1.0 {
            size.min(TEXT_PX_MAX)
        } else {
            1.0
        };
        let font = text_font(ctx, &egui::FontId::proportional(laid));
        let stretch = size / laid;
        // Measured in the font laid out here, whose widths do not scale
        // exactly.
        let width = self.wrap_to.as_deref().map(|placed| {
            placed
                .split('\n')
                .map(|line| text_width(ctx, &font, line))
                .fold(0.0, f32::max)
        });
        let mut job = egui::text::LayoutJob::simple(
            text.to_owned(),
            font,
            Color32::BLACK,
            width.map_or(f32::INFINITY, |w| w + 0.5),
        );
        job.keep_trailing_whitespace = true;
        let mut galley = ctx.fonts_mut(|f| f.layout_job(job));
        let width = width.unwrap_or(galley.size().x);
        let edit = Arc::make_mut(&mut galley);
        for row in &mut edit.rows {
            row.pos.x = (width - row.size.x) * self.align;
        }
        edit.rect.max.x = edit.rect.min.x + width;
        let factor = vec2((scale.x / scale.y).abs(), 1.0) * stretch;
        if (factor - Vec2::splat(1.0)).abs().max_elem() > 1e-3 {
            scale_galley(&mut galley, factor);
        }
        let ascent = text_ascent(ctx) * scale.y.abs() * view_scale;
        let glyph = galley.rows.iter().find_map(|row| row.glyphs.first());
        let shift = glyph.map_or(0.0, |g| ascent - g.pos.y);
        let mut offset = vec2(0.0, shift);
        let mirrored = self.mirrored();
        if mirrored != [false; 2] {
            // The text's place mirrored about `at`, and the text within it.
            if mirrored[0] {
                offset.x = -galley.rect.max.x;
            }
            if mirrored[1] {
                offset.y = -(offset.y + galley.rect.max.y);
            }
            mirror_galley(&mut galley, mirrored);
        }
        (offset, galley)
    }

    /// Which axes of the item the text belongs to are mirrored.
    fn mirrored(&self) -> [bool; 2] {
        [self.scale.x < 0.0, self.scale.y < 0.0]
    }
}

/// Draw `text` at `place` into the page buffer in black, from the glyphs
/// `ctx` lays out.
fn blit_text(
    page: &mut [u8],
    (pw, ph): (u32, u32),
    ctx: &egui::Context,
    (place, text): (&TextPlace, &str),
) {
    // Layout first: it adds the glyphs to the atlas.
    let (offset, galley) = place.layout(ctx, 1.0, text);
    let atlas = ctx.fonts(|f| f.image());
    let [aw, ah] = atlas.resolution();
    let coverage = |x: i64, y: i64| {
        let x = x.clamp(0, aw as i64 - 1) as usize;
        let y = y.clamp(0, ah as i64 - 1) as usize;
        f32::from(atlas.pixels()[y * aw + x].a()) / 255.0
    };
    for placed in &galley.rows {
        let origin = place.at + offset + placed.pos.to_vec2();
        let mesh = &placed.row.visuals.mesh;
        // One quad per glyph, its `uv` in atlas texels.
        for quad in mesh.indices.as_chunks::<6>().0 {
            let mut dst = Rect::NOTHING;
            let mut src = Rect::NOTHING;
            for &i in quad {
                let v = &mesh.vertices[i as usize];
                dst.extend_with(origin + v.pos.to_vec2());
                src.extend_with(v.uv);
            }
            let columns = dst.min.x.floor().max(0.0) as u32..dst.max.x.ceil() as u32;
            for py in dst.min.y.floor().max(0.0) as u32..(dst.max.y.ceil() as u32).min(ph) {
                for px in columns.start..columns.end.min(pw) {
                    let centre = pos2(px as f32 + 0.5, py as f32 + 0.5);
                    if !dst.contains(centre) {
                        continue;
                    }
                    let mut t = (centre - dst.min) / dst.size();
                    // A mirrored quad reads the atlas from its far side.
                    let [flip_x, flip_y] = place.mirrored();
                    if flip_x {
                        t.x = 1.0 - t.x;
                    }
                    if flip_y {
                        t.y = 1.0 - t.y;
                    }
                    let uv = src.min + t * src.size() - Vec2::splat(0.5);
                    let (x, y) = (uv.x.floor() as i64, uv.y.floor() as i64);
                    let (fx, fy) = (uv.x - uv.x.floor(), uv.y - uv.y.floor());
                    let row = |y| coverage(x, y) * (1.0 - fx) + coverage(x + 1, y) * fx;
                    let alpha = row(y) * (1.0 - fy) + row(y + 1) * fy;
                    let d = (py as usize * pw as usize + px as usize) * 4;
                    for c in &mut page[d..d + 3] {
                        *c = (f32::from(*c) * (1.0 - alpha)).round() as u8;
                    }
                }
            }
        }
    }
}

/// The `boundingRect` of a text item whose text of `size` starts at `at`, in
/// units `unit` times the page's.
fn text_box(at: Pos2, place: &TextPlace, size: Vec2, unit: f32) -> Rect {
    let [flip_x, flip_y] = place.mirrored().map(|m| if m { -1.0 } else { 1.0 });
    let far = at + size * unit * vec2(flip_x, flip_y);
    Rect::from_two_pos(at, far).expand2(TEXT_MARGIN * place.scale.abs() * unit)
}

/// The focused `QGraphicsTextItem` (silx `TextEditorInteraction`): `text`
/// edited where it is painted with its own caret, selection and history in
/// `control`, `focus` set on the first draw and `action` carried out, `menu` its
/// context menu being up. Returns the text's size on screen and whether it
/// keeps the focus.
fn edit_text(
    ui: &mut egui::Ui,
    (place, at, view_scale): (&TextPlace, Pos2, f32),
    (text, control): (&mut String, &mut TextControl),
    (focus, action, menu): (Option<Focus>, Option<TextAction>, bool),
) -> (Vec2, bool) {
    let id = text_edit_id(ui);
    let ctx = ui.ctx().clone();
    let (offset, galley) = place.layout(&ctx, view_scale, text);
    if let Some(Focus::At(p)) = focus {
        let cursor = galley.cursor_from_pos(p - at - offset);
        let range = egui::text::CCursorRange::one(cursor);
        control.state.cursor.set_char_range(Some(range));
    }
    // The menu leaves the `QTextCursor` alone, while `TextEdit` takes its
    // right click and Escape to itself.
    let selection = menu.then(|| control.state.cursor.char_range()).flatten();
    if focus.is_some() || action.is_some() {
        ui.memory_mut(|m| m.request_focus(id));
    }
    let time = ui.input(|i| i.time);
    control.history.feed(time, text);
    if ui.memory(|m| m.has_focus(id)) {
        control.take_history_keys(&ctx, text);
    }
    if let Some(action) = action {
        perform(&ctx, control, text, action);
        ctx.request_repaint();
    }
    // The texts share the id: it holds the state of the one being edited.
    control.state.clone().store(&ctx, id);
    let kept = control.state.cursor.char_range();
    let rect = Rect::from_min_size(at + offset, galley.size() + vec2(2.0, 0.0));
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect));
    child.visuals_mut().text_cursor.stroke = egui::Stroke::new(1.0, Color32::BLACK);
    let mut layouter = |ui: &egui::Ui, text: &dyn egui::TextBuffer, _: f32| {
        place.layout(ui.ctx(), view_scale, text.as_str()).1
    };
    let edit = egui::TextEdit::multiline(text)
        .id(id)
        .frame(egui::Frame::NONE)
        .margin(egui::Margin::ZERO)
        .desired_width(rect.width())
        .desired_rows(1)
        .lock_focus(true)
        // A new `QTextCursor` is at the start.
        .cursor_at_end(false)
        .layouter(&mut layouter)
        .show(&mut child);
    if edit.response.changed() {
        ctx.request_repaint();
    }
    // `QGraphicsTextItem` sets no cursor, where `TextEdit` takes the I-beam.
    if edit.response.hovered() {
        ctx.set_cursor_icon(egui::CursorIcon::Default);
    }
    control.history.feed(time, text);
    control.state = edit.state;
    // `QTextCursor` outlives the focus, where `TextEdit` collapses an
    // unfocused selection.
    if !edit.response.has_focus() {
        control.state.cursor.set_char_range(kept);
    }
    if selection.is_some() {
        control.state.cursor.set_char_range(selection);
    }
    let focused = focus.is_some() || action.is_some() || edit.response.has_focus();
    (edit.galley.size(), focused)
}

/// One placed snapshot on the page: its source pixels + current page rectangle.
struct PageItem {
    /// Source pixel dimensions (defines the aspect ratio).
    orig: Vec2,
    /// Current rectangle in page coordinates (after moves/resizes).
    rect: Rect,
    /// The size the item was placed at. The texts are laid out around that
    /// and scale from there with the item, as the children of a transformed
    /// `QGraphicsItem`.
    base: Vec2,
    /// Where the texts go.
    layout: TextLayout,
    /// Preserve aspect ratio on resize (silx `keepRatio`).
    keep_ratio: bool,
    /// Whether the item is selected (`QGraphicsItem.isSelected`).
    selected: bool,
    /// Title drawn (centered) above the item, editable on the page.
    title: String,
    /// Comment drawn below the item, editable on the page.
    comment: String,
    /// The title's and the comment's.
    controls: [TextControl; 2],
    /// The title and comment the texts were placed around; editing them
    /// moves neither.
    placed: [String; 2],
    /// Alignment of the comment under the item.
    comment_pos: CommentPosition,
    /// Where the user dragged the title / comment from their default spot
    /// (in the unscaled item's units; silx moves each text item separately).
    title_offset: Vec2,
    comment_offset: Vec2,
    /// Page-space boxes of the texts as last drawn, document margin included
    /// (hit-testing).
    title_rect: Rect,
    comment_rect: Rect,
    /// Source RGBA8 pixels, kept for the page-to-PNG composite.
    rgba: Vec<u8>,
    /// Lazily-created display texture (built on the first `show`).
    texture: Option<egui::TextureHandle>,
}

/// Print-preview page editor; see the module docs.
pub struct PrintPreview {
    /// The printer's page layout.
    layout: PageLayout,
    /// silx's `QPrintDialog`, while open.
    setup: Option<PrintSetup>,
    /// Printable page size in page pixels.
    page_size: Vec2,
    /// Placed items, drawn bottom (first) to top (last).
    items: Vec<PageItem>,
    /// The item whose resize handle the pointer is over (silx
    /// `_GraphicsResizeRectItem.hoverEnterEvent`).
    hovered_handle: Option<usize>,
    /// On-screen zoom of the page view (silx `_viewScale`).
    view_scale: f32,
    /// The file the page was last saved to (silx `printer.outputFileName()`).
    output_file: Option<std::path::PathBuf>,
    /// The printer's colour mode, as the print dialog last gave it.
    grayscale: bool,
    /// What the print dialog's "Options" were left at.
    print_options: PrintOptions,
    /// "Print" opened the print dialog, to print once it is accepted.
    print_after_setup: bool,
    /// The text of the "ERROR" message box, while it is shown.
    error: Option<(String, Modal)>,
    /// Centre the view on the page on the next draw (`fitInView`).
    recentre: bool,
    /// The page point at the viewport's centre
    /// (`QGraphicsView`'s `lastCenterPoint`).
    view_centre: Pos2,
    /// While non-zero, scrolling to `view_centre`; counts down the draws the
    /// view has stood still.
    anchoring: u8,
    /// Scroll offset, viewport size and zoom of the last draw.
    last_view: Option<(Vec2, Vec2, f32)>,
    /// Whether the window is open.
    open: bool,
    /// The context of the last draw, whose fonts the saved page uses.
    ctx: Option<egui::Context>,
    /// The egui pass [`Self::show`] last drew in.
    last_shown_pass: Option<u64>,
    /// Detached-window placement state.
    win: DetachedWindow,
    /// Pointer drag in progress.
    drag: Option<Drag>,
    /// The page text holding the keyboard focus.
    editing: Option<Editing>,
    /// The item and text that last held it (`lastFocusItem`).
    last_text: Option<(usize, usize)>,
    text_menu: Option<TextMenu>,
    /// Asked as the text menu opens.
    clipboard_has_text: fn() -> bool,
    /// Set once the page was printed: the items are cleared the next time the
    /// preview is opened or an item is added (silx `_toBeCleared`).
    to_be_cleared: bool,
}

impl PageItem {
    /// An unselected, keep-ratio item; `None` for a zero-sized or
    /// length-mismatched buffer. An empty title or comment is silx's `None`:
    /// a line of spaces to click into (PrintPreview.py:234-237, 316-319).
    fn new(
        rgba: Vec<u8>,
        (width, height): (u32, u32),
        rect: Rect,
        (title, comment, comment_pos): (String, String, CommentPosition),
        layout: TextLayout,
    ) -> Option<Self> {
        if width == 0 || height == 0 || rgba.len() != (width as usize) * (height as usize) * 4 {
            return None;
        }
        let spaces = match layout {
            TextLayout::Pixmap => [88, 88],
            TextLayout::Svg => [50, 80],
        };
        let mut placed = [title, comment];
        for (text, n) in placed.iter_mut().zip(spaces) {
            if text.is_empty() {
                *text = " ".repeat(n);
            }
        }
        let [title, comment] = placed.clone();
        Some(Self {
            orig: vec2(width as f32, height as f32),
            rect,
            base: rect.size(),
            layout,
            keep_ratio: true,
            selected: false,
            title,
            comment,
            controls: Default::default(),
            placed,
            comment_pos,
            title_offset: Vec2::ZERO,
            comment_offset: Vec2::ZERO,
            title_rect: Rect::NOTHING,
            comment_rect: Rect::NOTHING,
            rgba,
            texture: None,
        })
    }
}

impl PageItem {
    /// The transform a resize has set on the item.
    fn scale(&self) -> Vec2 {
        self.rect.size() / self.base
    }

    /// Where a selected item's outline runs, in page units: silx `addPixmap`
    /// selects a rect item at (1, 1) whose pixmap child paints over it, and
    /// `_GraphicsSvgRectItem.paint` (PrintPreview.py:565) draws no selection.
    fn selection_rect(&self) -> Option<Rect> {
        matches!(self.layout, TextLayout::Pixmap).then(|| self.rect.translate(self.scale()))
    }

    /// silx's parent item `boundingRect` in page units: the 1 px pen around
    /// the rect item at (1, 1) or around the SVG view box (PrintPreview.py:202).
    fn bounding_rect(&self) -> Rect {
        let origin = match self.layout {
            TextLayout::Pixmap => 0.5,
            TextLayout::Svg => -0.5,
        };
        let min = self.rect.min + origin * self.scale();
        Rect::from_min_size(min, (self.base + Vec2::splat(1.0)) * self.scale())
    }

    /// The title (0) or the comment (1).
    fn text(&self, which: usize) -> &str {
        [&self.title, &self.comment][which]
    }

    /// Where the title and the comment are drawn.
    fn texts(&self, ctx: &egui::Context) -> [TextPlace; 2] {
        // The item as placed, and how far it has been scaled since.
        let r = Rect::from_min_size(self.rect.min, self.base);
        let item_scale = self.scale();
        let scaled = |at: Pos2| r.min + (at - r.min) * item_scale;
        // The text scale, and the document's top for each text.
        let (text_scale, title_y, comment_y) = match self.layout {
            TextLayout::Pixmap => (1.0, r.top() - 20.0, r.bottom() + 20.0),
            TextLayout::Svg => {
                let dummy = text_block_width(ctx, &"1".repeat(80));
                let s = r.width() / (dummy + 2.0 * TEXT_MARGIN);
                (s, r.top(), r.bottom())
            }
        };
        let margin = TEXT_MARGIN * text_scale;
        let [placed_title, placed_comment] = &self.placed;
        let title_width = text_block_width(ctx, placed_title) * text_scale;
        let title = pos2(r.center().x - title_width / 2.0, title_y + margin);
        let width = text_block_width(ctx, placed_comment);
        // silx `addPixmap` sets no block alignment and no text width;
        // `addSvgItem` does.
        let align = match (self.layout, self.comment_pos) {
            (TextLayout::Pixmap, _) | (_, CommentPosition::Left) => 0.0,
            (TextLayout::Svg, CommentPosition::Center) => 0.5,
            (TextLayout::Svg, CommentPosition::Right) => 1.0,
        };
        let x = match (self.layout, self.comment_pos) {
            (TextLayout::Pixmap, CommentPosition::Left) => r.left() + 1.0 + margin,
            (TextLayout::Pixmap, _) => r.center().x - width / 2.0,
            (TextLayout::Svg, CommentPosition::Left) => r.left() + margin,
            // silx centres the document by its width before scaling.
            (TextLayout::Svg, _) => {
                r.left() + (r.width() - width - 2.0 * TEXT_MARGIN) / 2.0 + margin
            }
        };
        let wrap_to = matches!(self.layout, TextLayout::Svg).then(|| placed_comment.clone());
        [
            TextPlace {
                at: scaled(title + self.title_offset),
                scale: item_scale * text_scale,
                align: 0.0,
                wrap_to: None,
            },
            TextPlace {
                at: scaled(pos2(x, comment_y + margin) + self.comment_offset),
                scale: item_scale * text_scale,
                align,
                wrap_to,
            },
        ]
    }

    /// Where a handle drag of `total` page units takes the bounding rect: the
    /// preview silx draws, and applies on release (PrintPreview.py:620-686).
    fn resize_preview(&self, total: Vec2) -> Rect {
        resize_item_rect(self.bounding_rect(), total, self.keep_ratio)
    }
}

impl Default for PrintPreview {
    fn default() -> Self {
        Self::new()
    }
}

impl PrintPreview {
    /// A closed, empty preview with an A4-portrait page.
    pub fn new() -> Self {
        Self {
            page_size: DEFAULT_PAGE,
            layout: PageLayout::new(Paper::Preset(PagePreset::A4), false),
            setup: None,
            items: Vec::new(),
            hovered_handle: None,
            view_scale: fit_scale(DEFAULT_PAGE),
            output_file: None,
            grayscale: false,
            print_options: PrintOptions::default(),
            print_after_setup: false,
            error: None,
            recentre: true,
            view_centre: Pos2::ZERO,
            anchoring: 0,
            last_view: None,
            open: false,
            ctx: None,
            last_shown_pass: None,
            win: DetachedWindow::new(egui::Id::unique("rsplot_print_preview"), vec2(560.0, 500.0)),
            drag: None,
            editing: None,
            last_text: None,
            text_menu: None,
            clipboard_has_text: system_clipboard_has_text,
            to_be_cleared: false,
        }
    }

    /// Use a custom page size in pixels (default A4 portrait @96 dpi).
    pub fn with_page_size(mut self, width: u32, height: u32) -> Self {
        self.set_page_size(width, height);
        self
    }

    /// Change the page (silx `_updatePrinter` after a printer setup); placed
    /// items keep their rectangles and the view is fitted to the new page.
    pub fn set_page_size(&mut self, width: u32, height: u32) {
        let (paper, landscape) = Paper::of((width.max(1), height.max(1)));
        self.layout = PageLayout::new(paper, landscape);
        self.resize_page((width, height));
    }

    /// Take the accepted print dialog's state: silx `setup` then makes the
    /// page the whole paper (`setFullPage`), whatever the margins.
    fn apply_setup(&mut self, setup: PrinterSetup) {
        self.layout = setup.layout;
        self.layout.set_full_page();
        self.output_file = Some(setup.output);
        self.grayscale = setup.grayscale;
        if let Some(keep) = setup.keep_ratio {
            for it in self.items.iter_mut().filter(|it| it.selected) {
                it.keep_ratio = keep;
            }
        }
        self.resize_page(self.layout.size_px());
    }

    /// The print dialog, while open.
    fn setup_dialog_ui(&mut self, ctx: &egui::Context) {
        let Some(setup) = self.setup.as_mut() else {
            return;
        };
        let Some(result) = setup.show(ctx) else {
            return;
        };
        self.print_options = setup.options_left(result.is_some());
        self.setup = None;
        let print = std::mem::take(&mut self.print_after_setup);
        if let Some(setup) = result {
            self.apply_setup(setup);
            if print {
                self.print();
            }
        }
    }

    /// silx `_print`: render to the printer's file. "If the printer is not
    /// setup, do it first."
    fn print(&mut self) {
        match self.output_file.clone() {
            Some(path) => self.save_page_reporting(&path),
            None => {
                self.open_setup();
                self.print_after_setup = true;
            }
        }
    }

    /// silx `setup`: open the print dialog on the printer as it is.
    fn open_setup(&mut self) {
        let selected = || self.items.iter().filter(|it| it.selected);
        let keep = selected()
            .next()
            .map(|_| selected().all(|it| it.keep_ratio));
        let output = self.output_file.as_deref();
        let options = self.print_options;
        self.setup = Some(PrintSetup::new(self.layout, output, keep, options));
    }

    fn resize_page(&mut self, (width, height): (u32, u32)) {
        self.page_size = vec2(width.max(1) as f32, height.max(1) as f32);
        self.view_scale = fit_scale(self.page_size);
        self.recentre = true;
    }

    /// Whether the window is currently open.
    pub fn is_open(&self) -> bool {
        self.open
    }

    /// Open or close the window.
    pub fn set_open(&mut self, open: bool) {
        if open && self.to_be_cleared {
            self.clear_all();
        }
        self.open = open;
    }

    /// Whether item `index` keeps its aspect ratio when resized.
    pub fn item_keeps_ratio(&self, index: usize) -> bool {
        self.items.get(index).is_some_and(|it| it.keep_ratio)
    }

    /// The page size in pixels.
    pub fn page_size(&self) -> (u32, u32) {
        (self.page_size.x as u32, self.page_size.y as u32)
    }

    /// Number of items currently placed on the page.
    pub fn item_count(&self) -> usize {
        self.items.len()
    }

    /// Add an RGBA8 image (`width × height`, tightly packed `width*height*4`)
    /// at its own size, 20 px right and 40 px down from the page corner, and
    /// unselected (silx `addImage` / `addPixmap`). `title` is drawn above and
    /// `comment` (aligned per `comment_pos`) below. A zero-sized or
    /// length-mismatched buffer is ignored.
    pub fn add_image(
        &mut self,
        rgba: Vec<u8>,
        width: u32,
        height: u32,
        title: impl Into<String>,
        comment: impl Into<String>,
        comment_pos: CommentPosition,
    ) {
        let rect = Rect::from_min_size(pos2(20.0, 40.0), vec2(width as f32, height as f32));
        self.push_item(PageItem::new(
            rgba,
            (width, height),
            rect,
            (title.into(), comment.into(), comment_pos),
            TextLayout::Pixmap,
        ));
    }

    /// [`Self::add_image`] for a plot snapshot (silx `addSvgItem`): placed in
    /// `geometry`'s view box with its `keep_aspect_ratio` (what
    /// `PrintPreviewToolButton` passes as `viewBox` and `keepRatio`). A
    /// geometry the page does not fit is an `Err` with silx's `ValueError`
    /// text and nothing is added.
    pub fn add_plot_image(
        &mut self,
        rgba: Vec<u8>,
        width: u32,
        height: u32,
        (title, comment, comment_pos): (String, String, CommentPosition),
        geometry: &PrintGeometry,
    ) -> Result<(), String> {
        let rect = placement(geometry, self.page_size, vec2(width as f32, height as f32))?;
        let texts = (title, comment, comment_pos);
        let mut item = PageItem::new(rgba, (width, height), rect, texts, TextLayout::Svg);
        if let Some(item) = item.as_mut() {
            item.keep_ratio = geometry.keep_aspect_ratio;
        }
        self.push_item(item);
        Ok(())
    }

    /// Whether `geometry` fits the page (silx `_getViewBox` raising
    /// `ValueError`); the error is the text silx shows.
    pub fn check_print_geometry(&self, geometry: &PrintGeometry) -> Result<(), String> {
        placement(geometry, self.page_size, vec2(1.0, 1.0)).map(|_| ())
    }

    /// Place `item`, first clearing a printed page (silx `addPixmap`); a
    /// snapshot the buffer does not match is dropped.
    fn push_item(&mut self, item: Option<PageItem>) {
        let Some(item) = item else {
            return;
        };
        if self.to_be_cleared {
            self.clear_all();
        }
        self.items.push(item);
    }

    /// Remove every item, keeping the page (silx `_clearAll`).
    pub fn clear_all(&mut self) {
        self.to_be_cleared = false;
        self.items.clear();
        self.drag = None;
        self.editing = None;
        self.last_text = None;
        self.text_menu = None;
    }

    /// Remove the selected items (silx `_remove`).
    pub fn remove_selected(&mut self) {
        self.last_text = self.last_text.and_then(|(item, which)| {
            let kept = |it: &&PageItem| !it.selected;
            let before = self.items[..item].iter().filter(kept).count();
            kept(&&self.items[item]).then_some((before, which))
        });
        self.items.retain(|it| !it.selected);
        self.drag = None;
        self.editing = None;
        self.text_menu = None;
    }

    /// Zoom the page view in (silx `_zoomPlus`, ×1.2).
    pub fn zoom_in(&mut self) {
        self.zoom_by(1.2);
    }

    /// Zoom the page view out (silx `_zoomMinus`, ×0.8).
    pub fn zoom_out(&mut self) {
        self.zoom_by(0.8);
    }

    fn zoom_by(&mut self, factor: f32) {
        let largest = ZOOM_REACH / self.page_size.max_elem();
        self.view_scale = (self.view_scale * factor).clamp(ZOOM_REACH.recip(), largest);
    }

    /// Compose the arranged page to a PNG byte stream — the no-dep substitute for
    /// silx's `QPrinter` render (its print-to-file path).
    pub fn take_page_png(&self) -> Result<Vec<u8>, png::EncodingError> {
        let (page, pw, ph) = self.compose();
        crate::render::save::encode_png(&page, pw, ph)
    }

    /// The composed page as a single-page PDF of the paper's size, the page
    /// filling it from the top left with its aspect ratio kept, as silx
    /// `_print` renders the scene.
    fn page_pdf(&self) -> Vec<u8> {
        let (page, pw, ph) = self.compose();
        let (w, h) = self.layout.points();
        let (w, h) = (f64::from(w), f64::from(h));
        let scale = (w / f64::from(pw)).min(h / f64::from(ph));
        let (iw, ih) = (f64::from(pw) * scale, f64::from(ph) * scale);
        let (size, place) = ((pw, ph), [0.0, h - ih, iw, ih]);
        if self.grayscale {
            let gray: Vec<u8> = page
                .as_chunks::<4>()
                .0
                .iter()
                .map(|p| {
                    let [r, g, b] = [0, 1, 2].map(|c| u16::from(p[c]));
                    // `qGray`.
                    ((r * 11 + g * 16 + b * 5) / 32) as u8
                })
                .collect();
            return crate::render::save::encode_pdf_gray(&gray, size, (w, h), place);
        }
        crate::render::save::encode_pdf(&page, size, (w, h), place)
    }

    /// The page's RGBA pixels with every item on it, and its size.
    fn compose(&self) -> (Vec<u8>, u32, u32) {
        let (pw, ph) = self.page_size();
        // The fonts of the last draw; a preview never shown lays out in a
        // context of its own.
        let ctx = self.ctx.clone().unwrap_or_else(|| {
            let ctx = egui::Context::default();
            ctx.run_ui(egui::RawInput::default(), |_| {})
                .textures_delta
                .clear();
            ctx
        });
        let mut page = compose_page(pw, ph, &[]);
        for it in &self.items {
            // Under the item's pixmap, as on the screen.
            if let Some(r) = it.selection_rect().filter(|_| it.selected) {
                let sheet = Rect::from_min_size(Pos2::ZERO, vec2(pw as f32, ph as f32));
                for ((x, y), color) in selection_pixels(r, 1.0, sheet) {
                    if (0..i64::from(pw)).contains(&x) && (0..i64::from(ph)).contains(&y) {
                        let d = (y as usize * pw as usize + x as usize) * 4;
                        page[d..d + 4].copy_from_slice(&color.to_array());
                    }
                }
            }
            let placement = PagePlacement {
                dst: it.rect,
                src_w: it.orig.x as u32,
                src_h: it.orig.y as u32,
                rgba: &it.rgba,
            };
            blit_nearest(&mut page, pw, ph, &placement);
            for (k, place) in it.texts(&ctx).iter().enumerate() {
                blit_text(&mut page, (pw, ph), &ctx, (place, it.text(k)));
            }
        }
        (page, pw, ph)
    }

    /// [`Self::save_page_to`], keeping a failure for the message box silx
    /// `_print` shows.
    fn save_page_reporting(&mut self, path: &std::path::Path) {
        if let Err(e) = self.save_page_to(path) {
            self.error = Some((format!("Printing problem:\n {e}"), Modal::open()));
        }
    }

    /// The "ERROR" message box, while there is a failure to show.
    fn error_box_ui(&mut self, ui: &egui::Ui) {
        let Some((text, modal)) = &self.error else {
            return;
        };
        let mut open = true;
        let mut accepted = false;
        let window = egui::Window::new("ERROR")
            .open(&mut open)
            .collapsible(false)
            .show(ui.ctx(), |ui| {
                crate::widget::palette::qwidget_defaults(ui);
                let key = escape_rejects(ui) || enter_presses_default(ui);
                ui.label(text);
                accepted = ui.button("OK").clicked() || key;
            });
        if let Some(window) = window {
            exec_message_box(ui.ctx(), modal.id(), &window.response);
        }
        if !open || accepted {
            self.error = None;
        }
    }

    /// silx `setOutputFileName`: the file the status bar names and a print
    /// writes; nothing is written here.
    pub fn set_output_file_name(&mut self, path: &std::path::Path) {
        self.output_file = Some(path.to_owned());
    }

    /// Print the composed page to the PDF file `path`, whatever its name, then
    /// hide the preview and mark it to be cleared on next use, as silx `_print` does after rendering to the
    /// printer.
    pub fn save_page_to(&mut self, path: &std::path::Path) -> std::io::Result<()> {
        std::fs::write(path, self.page_pdf())?;
        self.output_file = Some(path.to_owned());
        self.open = false;
        self.to_be_cleared = true;
        Ok(())
    }

    /// The resize handle: the bottom-right corner of `item`'s bounding rect,
    /// scaled with it as the child of a transformed `QGraphicsItem`
    /// (PrintPreview.py:581, 682).
    fn handle_rect(item: &PageItem) -> Rect {
        let max = item.bounding_rect().max;
        Rect::from_two_pos(max - RESIZE_HANDLE * item.scale(), max)
    }

    /// Track the pointer over the page (page-space `p`, `None` when it left).
    fn set_hover(&mut self, p: Option<Pos2>) {
        self.hovered_handle = p.and_then(|p| {
            (0..self.items.len())
                .rev()
                .find(|&i| Self::handle_rect(&self.items[i]).contains(p))
        });
        // silx `hoverEnterEvent`: the item the handle belongs to is deselected.
        if let Some(i) = self.hovered_handle {
            self.items[i].selected = false;
        }
    }

    /// What a press at page-space `p` lands on, in the topmost item there.
    /// The texts sit above their item (silx z-value 2 / 1) and the resize
    /// handle above its body.
    fn hit(&self, p: Pos2) -> Option<(usize, DragKind)> {
        self.items.iter().enumerate().rev().find_map(|(i, it)| {
            let kind = if it.title_rect.contains(p) {
                DragKind::Title
            } else if it.comment_rect.contains(p) {
                DragKind::Comment
            } else if Self::handle_rect(it).contains(p) {
                DragKind::Resize { total: Vec2::ZERO }
            } else if upright(it.rect).contains(p) {
                DragKind::Move
            } else {
                return None;
            };
            Some((i, kind))
        })
    }

    fn clear_selection(&mut self) {
        for it in &mut self.items {
            it.selected = false;
        }
    }

    /// A click at page-space `p`, as `QGraphicsScene` selects: an item alone,
    /// or toggled with Ctrl. A text takes the keyboard focus, with the caret
    /// there, and leaves the selection as it is.
    fn click(&mut self, p: Pos2, ctrl: bool) {
        let hit = self.hit(p);
        self.editing = Editing::at(&hit, p);
        match hit {
            Some((_, DragKind::Title | DragKind::Comment)) => {}
            // silx's handle press clears the scene selection.
            Some((_, DragKind::Resize { .. })) => self.clear_selection(),
            Some((i, DragKind::Move)) if ctrl => self.items[i].selected ^= true,
            Some((i, DragKind::Move)) => {
                self.clear_selection();
                self.items[i].selected = true;
            }
            None if !ctrl => self.clear_selection(),
            None => {}
        }
    }

    /// Show the preview window (when open).
    pub fn show(&mut self, ctx: &egui::Context) {
        // Several tool buttons share one singleton preview: draw it once per pass.
        let pass = ctx.cumulative_pass_nr();
        if !self.open || self.last_shown_pass == Some(pass) {
            return;
        }
        self.last_shown_pass = Some(pass);
        let pos = self.win.position(ctx);
        let id = self.win.id();
        let size = self.win.size();
        let signals = show_detached(ctx, id, "Print Preview", size, pos, |ui| self.ui(ui));
        let mut open = self.open;
        self.win.apply_signals(&signals, &mut open);
        self.open = open;
    }

    /// Toolbar + page view, rendered into the detached window's `ui`.
    fn ui(&mut self, ui: &mut egui::Ui) {
        self.ctx = Some(ui.ctx().clone());
        // The message box takes the keys before the preview.
        self.error_box_ui(ui);
        self.setup_dialog_ui(ui.ctx());
        // "Hide" is the default button. A modal dialog or an open menu takes
        // the keys.
        let keys = !blocked_by_modal(ui) && self.text_menu.is_none();
        if keys && (escape_rejects(ui) || enter_presses_default(ui)) {
            self.set_open(false);
        }
        ui.spacing_mut().item_spacing.y = 0.0;
        ui.horizontal(|ui| self.toolbar_ui(ui));
        let size = ui.available_size() - vec2(0.0, STATUS_BAR);
        // silx's `QGraphicsView`; the page is centred in the width inside the
        // frame even when a vertical scroll bar narrows the viewport.
        fusion_scroll_area(ui, "print_preview_view", size, None, |ui| {
            self.page_ui(ui, size.x - 2.0)
        });
        self.status_ui(ui);
    }

    /// silx `_buildStatusBar`: the label naming the print output, the file
    /// set up or last saved, and the status bar's size grip.
    fn status_ui(&self, ui: &mut egui::Ui) {
        let (bar, _) =
            ui.allocate_exact_size(vec2(ui.available_width(), STATUS_BAR), egui::Sense::hover());
        let grip = Rect::from_min_max(bar.max - Vec2::splat(SIZE_GRIP), bar.max);
        size_grip(ui, grip);
        if let Some(path) = &self.output_file {
            let end = pos2(grip.left() - 1.0, bar.bottom());
            let label = Rect::from_min_max(bar.min + vec2(2.0, 3.0), end);
            ui.new_child(egui::UiBuilder::new().max_rect(label))
                .label(format!("File:{}", path.display()));
        }
    }

    /// silx `_buildToolbar`: `QPushButton`s without spacing, the zoom pair at
    /// the right edge.
    fn toolbar_ui(&mut self, ui: &mut egui::Ui) {
        ui.spacing_mut().item_spacing.x = 0.0;
        let button = |ui: &mut egui::Ui, text| push_button(ui, text, None, false, false);
        // A QDialog opens with its first push button as the default one.
        if push_button(ui, "Hide", None, false, true)
            .on_hover_text("Hide print preview dialog")
            .clicked()
        {
            self.set_open(false);
        }
        if button(ui, "Print")
            .on_hover_text("Print page and close print preview")
            .clicked()
        {
            self.print();
        }
        if button(ui, "Clear All")
            .on_hover_text("Remove all items")
            .clicked()
        {
            self.clear_all();
        }
        let remove =
            button(ui, "Remove").on_hover_text("Remove selected item (use left click to select)");
        if remove.clicked() {
            self.remove_selected();
        }
        if button(ui, "Setup")
            .on_hover_text("Select and configure a printer")
            .clicked()
        {
            self.open_setup();
        }
        ui.add_space((ui.available_width() - 2.0 * push_button_width(0.0)).max(0.0));
        if button(ui, "Zoom +").clicked() {
            self.zoom_in();
        }
        if button(ui, "Zoom -").clicked() {
            self.zoom_out();
        }
    }

    /// `QGraphicsView`'s default `AnchorViewCenter` (qgraphicsview.cpp:320):
    /// a zoom keeps the page point at the viewport's centre there, while
    /// scrolling or resizing the viewport picks a new one.
    fn anchor_view(&mut self, ui: &egui::Ui, (content, origin): (Pos2, Pos2), view: Vec2) {
        let port = ui.clip_rect();
        let now = (port.min - content, port.size(), self.view_scale);
        let recentre = std::mem::take(&mut self.recentre);
        if recentre {
            // The scene rect includes the outline pen.
            self.view_centre = ((view + Vec2::splat(1.0)) / (2.0 * now.2)).to_pos2();
        }
        let moved = self.last_view != Some(now);
        let zoomed = self.last_view.is_some_and(|last| last.2 != now.2);
        self.last_view = Some(now);
        // A scroll takes effect on the next draw, and the scroll bars resize
        // the viewport a draw late.
        if recentre || zoomed || (self.anchoring > 0 && moved) {
            self.anchoring = 2;
        } else if self.anchoring > 0 {
            self.anchoring -= 1;
        } else if moved {
            self.view_centre = ((port.center() - origin) / now.2).to_pos2();
        }
        if self.anchoring > 0 {
            // `centerOn` rounds the scroll position (qgraphicsview.cpp:1887).
            let centre = origin - content + self.view_centre.to_vec2() * now.2;
            let offset = (centre - port.size() / 2.0).round();
            ui.scroll_to_rect_animation(
                Rect::from_center_size(port.center() + (offset - now.0), Vec2::ZERO),
                Some(egui::Align::Center),
                egui::style::ScrollAnimation::none(),
            );
            ui.ctx().request_repaint();
        }
    }

    /// The page area: backdrop, page, items, and pointer interaction.
    fn page_ui(&mut self, ui: &mut egui::Ui, frame_width: f32) {
        let scale = self.view_scale;
        let view = (self.page_size * scale).round();
        let port = ui.available_size().floor();
        let (resp, painter) = ui.allocate_painter(
            (view + Vec2::splat(1.0)).max(port),
            egui::Sense::click_and_drag(),
        );
        // `recalculateContentIndents` (qgraphicsview.cpp:409): the unrounded
        // page on half the widest viewport, truncated (:582).
        let page = self.page_size * scale;
        let margin = vec2(
            ((frame_width / 2.0).floor() - page.x / 2.0).min(port.x - view.x),
            (port.y / 2.0).floor() - page.y / 2.0,
        );
        let origin = resp.rect.min + margin.max(Vec2::ZERO).floor();
        self.anchor_view(ui, (resp.rect.min, origin), view);
        let to_screen = |p: Pos2| origin + (p.to_vec2() * scale);
        // silx `setBackgroundBrush(Qt.lightGray)`.
        painter.rect_filled(resp.rect, egui::CornerRadius::ZERO, Color32::from_gray(192));
        let page = Rect::from_min_size(origin, view);
        painter.rect_filled(page, egui::CornerRadius::ZERO, Color32::WHITE);
        painter.add(page_outline(page, scale, ui.ctx().pixels_per_point()));

        // `QGraphicsScene::focusInEvent`: a view that takes the keyboard focus
        // gives it back to the text that last had it.
        if resp.gained_focus()
            && self.editing.is_none()
            && let Some((item, which)) = self.last_text
        {
            // The Tab that brought it here is not the text's to insert.
            let tab = |e: &egui::Event| {
                matches!(
                    e,
                    egui::Event::Key {
                        key: egui::Key::Tab,
                        ..
                    }
                )
            };
            ui.input_mut(|i| i.events.retain(|e| !tab(e)));
            let focus = Some(Focus::Kept);
            self.editing = Some(Editing {
                item,
                which,
                focus,
                action: None,
            });
        }

        // Before the texts are drawn: the one pressed keeps its focus.
        self.open_text_menu(ui, (resp.rect, origin));

        // Upload each item's texture lazily on its first frame.
        for it in &mut self.items {
            if it.texture.is_none() {
                let img = egui::ColorImage::from_rgba_unmultiplied(
                    [it.orig.x as usize, it.orig.y as usize],
                    &it.rgba,
                );
                it.texture = Some(ui.ctx().load_texture(
                    "rsplot_print_item",
                    img,
                    egui::TextureOptions::LINEAR,
                ));
            }
        }

        let uv = Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0));
        for (i, it) in self.items.iter_mut().enumerate() {
            let on_screen = |r: Rect| Rect::from_two_pos(to_screen(r.min), to_screen(r.max));
            if let Some(r) = it.selection_rect().filter(|_| it.selected) {
                let outline = on_screen(r);
                let ppp = ui.ctx().pixels_per_point();
                painter.add(selection_outline(outline, ppp, painter.clip_rect()));
            }
            if let Some(tex) = &it.texture {
                let mut uv = uv;
                if it.rect.width() < 0.0 {
                    std::mem::swap(&mut uv.min.x, &mut uv.max.x);
                }
                if it.rect.height() < 0.0 {
                    std::mem::swap(&mut uv.min.y, &mut uv.max.y);
                }
                painter.image(tex.id(), on_screen(it.rect), uv, Color32::WHITE);
            }
            for (k, place) in it.texts(ui.ctx()).into_iter().enumerate() {
                let edited = self.editing.take_if(|e| e.item == i && e.which == k);
                let at = to_screen(place.at);
                let size = if let Some(mut editing) = edited {
                    let focus = editing.focus.take().map(|focus| match focus {
                        Focus::At(p) => Focus::At(to_screen(p)),
                        Focus::Kept => Focus::Kept,
                    });
                    let action = editing.action.take();
                    let text = if k == 0 {
                        &mut it.title
                    } else {
                        &mut it.comment
                    };
                    let menu = self.text_menu.as_ref();
                    let menu = menu.is_some_and(|m| m.item == i && m.which == k);
                    let input = (focus, action, menu);
                    let edited = (text, &mut it.controls[k]);
                    let (size, focused) = edit_text(ui, (&place, at, scale), edited, input);
                    let outline = text_box(at, &place, size / scale, scale);
                    let ppp = ui.ctx().pixels_per_point();
                    painter.add(selection_outline(outline, ppp, painter.clip_rect()));
                    if focused || menu {
                        self.editing = Some(editing);
                        self.last_text = Some((i, k));
                    }
                    size
                } else {
                    let (offset, galley) = place.layout(ui.ctx(), scale, it.text(k));
                    let size = galley.size();
                    painter.galley(at + offset, galley, Color32::BLACK);
                    size
                };
                let drawn = text_box(place.at, &place, size / scale, 1.0);
                *[&mut it.title_rect, &mut it.comment_rect][k] = drawn;
            }
            let resize = match self.drag {
                Some(Drag {
                    item,
                    kind: DragKind::Resize { total },
                }) if item == i => Some(total),
                _ => None,
            };
            if let Some(total) = resize {
                let r = it.resize_preview(total);
                let preview = Rect::from_two_pos(to_screen(r.min), to_screen(r.max));
                painter.add(page_outline(
                    preview,
                    it.scale().x.abs() * scale,
                    ui.ctx().pixels_per_point(),
                ));
            }
            if self.hovered_handle == Some(i) || resize.is_some() {
                let h = Self::handle_rect(it).translate(resize.unwrap_or_default());
                let hs = Rect::from_two_pos(to_screen(h.min), to_screen(h.max));
                painter.rect_filled(hs, egui::CornerRadius::ZERO, Color32::YELLOW);
                ui.ctx().set_cursor_icon(if it.keep_ratio {
                    egui::CursorIcon::ResizeNwSe
                } else {
                    egui::CursorIcon::AllScroll
                });
            }
        }

        if self.drag.is_none() {
            let hover = resp.hover_pos().map(|sp| ((sp - origin) / scale).to_pos2());
            self.set_hover(hover);
        }
        // Qt's ControlModifier, Command on macOS.
        let ctrl = ui.input(|i| i.modifiers.command);
        let left = egui::PointerButton::Primary;
        // A movable item takes the left button only; another one pressed on
        // the empty page reaches the scene, which clears the selection.
        let other = ui.input(|i| {
            let pressed = i.pointer.button_pressed(egui::PointerButton::Secondary)
                || i.pointer.button_pressed(egui::PointerButton::Middle);
            i.pointer
                .interact_pos()
                .filter(|_| pressed && !i.pointer.primary_down())
        });
        if let Some(sp) = other.filter(|_| resp.contains_pointer())
            && !ctrl
            && self.hit(((sp - origin) / scale).to_pos2()).is_none()
        {
            self.clear_selection();
        }
        if resp.drag_started_by(left) {
            // egui calls it a drag only some pixels on from the press.
            let press = ui.input(|i| i.pointer.press_origin());
            if let Some((press, sp)) = press.zip(resp.interact_pointer_pos()) {
                self.begin_drag(((press - origin) / scale).to_pos2(), ctrl);
                self.apply_drag((sp - press) / scale);
            }
        } else if resp.dragged_by(left) && self.drag.is_some() {
            self.apply_drag(resp.drag_delta() / scale);
        } else if resp.drag_stopped_by(left) {
            self.end_drag();
        } else if resp.clicked_by(left)
            && let Some(sp) = resp.interact_pointer_pos()
        {
            self.click(((sp - origin) / scale).to_pos2(), ctrl);
        }
        self.text_menu_ui(ui);
    }

    /// A right press on a page text focuses it and readies its menu, which
    /// opens with the click.
    fn open_text_menu(&mut self, ui: &egui::Ui, (view, origin): (Rect, Pos2)) {
        let button = egui::PointerButton::Secondary;
        let (pressed, clicked, down, pos) = ui.input(|i| {
            let p = &i.pointer;
            (
                p.button_pressed(button),
                p.button_clicked(button),
                p.button_down(button),
                p.interact_pos(),
            )
        });
        if pressed && let Some(screen) = pos.filter(|_| ui.rect_contains_pointer(view)) {
            let at = ((screen - origin) / self.view_scale).to_pos2();
            let text = Editing::at(&self.hit(at), at);
            self.text_menu = text.as_ref().map(|text| TextMenu {
                item: text.item,
                which: text.which,
                screen,
                open: false,
                can_paste: false,
            });
            if let Some(text) = text {
                let focus = Some(Focus::Kept);
                self.editing = Some(Editing { focus, ..text });
            }
        }
        if let Some(menu) = &mut self.text_menu
            && !menu.open
        {
            if clicked {
                menu.open = true;
                menu.can_paste = (self.clipboard_has_text)();
            } else if !down {
                self.text_menu = None;
            }
        }
    }

    /// The open text menu; the entry chosen goes to its text.
    fn text_menu_ui(&mut self, ui: &egui::Ui) {
        let Some(menu) = self.text_menu.as_ref().filter(|m| m.open) else {
            return;
        };
        let (item, which, screen) = (menu.item, menu.which, menu.screen);
        let can_paste = menu.can_paste;
        let Some(it) = self.items.get(item) else {
            self.text_menu = None;
            return;
        };
        let control = &it.controls[which];
        let selected = control.state.cursor.char_range();
        let selected = selected.is_some_and(|range| !range.is_empty());
        let text = it.text(which).to_owned();
        let undo = control.history.has_undo(&text);
        let redo = control.history.has_redo(&text);
        let enabled = |action| match action {
            TextAction::Undo => undo,
            TextAction::Redo => redo,
            TextAction::Cut | TextAction::Copy | TextAction::Delete => selected,
            TextAction::Paste => can_paste,
            TextAction::SelectAll => true,
        };
        let mut open = true;
        let mut chosen = None;
        let id = ui.scope_id().with("print_text_menu");
        egui::Popup::new(id, ui.ctx().clone(), screen, ui.layer_id())
            .kind(egui::PopupKind::Menu)
            .layout(egui::Layout::top_down_justified(egui::Align::Min))
            .style(egui::containers::menu::menu_style)
            .gap(0.0)
            .open_bool(&mut open)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| {
                for entry in TEXT_MENU {
                    let Some((action, label, keys)) = entry else {
                        ui.separator();
                        continue;
                    };
                    let button = egui::Button::new(label).shortcut_text(keys);
                    if ui.add_enabled(enabled(action), button).clicked() {
                        chosen = Some(action);
                    }
                }
            });
        if open && chosen.is_none() {
            return;
        }
        self.text_menu = None;
        if let Some(action) = chosen {
            self.editing = Some(Editing {
                item,
                which,
                focus: Some(Focus::Kept),
                action: Some(action),
            });
        } else if self
            .editing
            .as_ref()
            .is_some_and(|e| e.item == item && e.which == which)
        {
            ui.memory_mut(|m| m.request_focus(text_edit_id(ui)));
        }
        ui.ctx().request_repaint();
    }

    /// Begin a move/resize on what page-space `p` hits. A drag of an
    /// unselected item selects it, alone unless Ctrl is held.
    fn begin_drag(&mut self, p: Pos2, ctrl: bool) {
        let hit = self.hit(p);
        self.editing = Editing::at(&hit, p);
        match hit {
            Some((_, DragKind::Title | DragKind::Comment)) => {}
            Some((_, DragKind::Resize { .. })) => self.clear_selection(),
            Some((i, DragKind::Move)) => {
                if !self.items[i].selected {
                    if !ctrl {
                        self.clear_selection();
                    }
                    self.items[i].selected = true;
                }
            }
            None if !ctrl => self.clear_selection(),
            None => {}
        }
        self.drag = hit.map(|(item, kind)| Drag { item, kind });
    }

    /// Apply a per-frame page-space `delta` to the dragged item.
    fn apply_drag(&mut self, delta: Vec2) {
        let Some(drag) = &mut self.drag else {
            return;
        };
        let i = drag.item;
        if i >= self.items.len() {
            self.drag = None;
            return;
        }
        match &mut drag.kind {
            // Every selected item moves with the one dragged.
            DragKind::Move => {
                for it in self.items.iter_mut().filter(|it| it.selected) {
                    it.rect = it.rect.translate(delta);
                }
            }
            DragKind::Title | DragKind::Comment => {
                // silx makes a snapshot's texts movable (PrintPreview.py:331-377),
                // so `QGraphicsItem` drags the selected items with one, and a
                // child of a selected item only rides along. A pixmap's texts
                // are not movable there; here they move alone.
                let snapshot = matches!(self.items[i].layout, TextLayout::Svg);
                let rides = snapshot && self.items[i].selected;
                if snapshot {
                    for it in self.items.iter_mut().filter(|it| it.selected) {
                        it.rect = it.rect.translate(delta);
                    }
                }
                if !rides {
                    let it = &mut self.items[i];
                    let local = delta / it.scale();
                    match drag.kind {
                        DragKind::Title => it.title_offset += local,
                        _ => it.comment_offset += local,
                    }
                }
                // A caret still to be placed stays on its letter.
                if let Some(Editing {
                    focus: Some(Focus::At(caret)),
                    ..
                }) = &mut self.editing
                {
                    *caret += delta;
                }
            }
            DragKind::Resize { total } => *total += delta,
        }
    }

    /// Release the drag, scaling a resized item.
    fn end_drag(&mut self) {
        let Some(Drag {
            item,
            kind: DragKind::Resize { total },
        }) = self.drag.take()
        else {
            return;
        };
        if let Some(it) = self.items.get_mut(item) {
            let grown = it.resize_preview(total).size() / it.bounding_rect().size();
            // An item flattened to no width or height has nothing to scale.
            if grown.is_finite() {
                it.rect = Rect::from_min_size(it.rect.min, it.rect.size() * grown);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::HeadlessRun;

    fn approx(a: f32, b: f32) {
        assert!((a - b).abs() < 1e-3, "expected {b}, got {a}");
    }

    #[test]
    fn resize_keep_ratio_scales_uniformly_by_smaller_growth() {
        // 100×50 (ratio 2.0), drag (+40,+40): r1=1.40 (width) < r2=1.80 (height)
        // -> width-driven: new = (140, 70), aspect preserved.
        let r = resize_item_rect(
            Rect::from_min_size(pos2(10.0, 20.0), vec2(100.0, 50.0)),
            vec2(40.0, 40.0),
            true,
        );
        approx(r.min.x, 10.0);
        approx(r.min.y, 20.0);
        approx(r.width(), 140.0);
        approx(r.height(), 70.0);
        approx(r.width() / r.height(), 2.0);
    }

    #[test]
    fn resize_free_scales_each_axis_independently() {
        let r = resize_item_rect(
            Rect::from_min_size(pos2(0.0, 0.0), vec2(100.0, 50.0)),
            vec2(40.0, 40.0),
            false,
        );
        approx(r.width(), 140.0);
        approx(r.height(), 90.0);
    }

    #[test]
    fn the_error_box_text_is_not_selectable() {
        use egui_kittest::kittest::Queryable;
        let mut preview = PrintPreview::new();
        preview.error = Some(("Printing problem".to_owned(), Modal::open()));
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .build_ui_state(
                |ui, preview: &mut PrintPreview| preview.error_box_ui(ui),
                preview,
            );
        h.run();
        h.get_by_label("Printing problem").hover();
        h.run();
        assert_eq!(
            h.output().platform_output.cursor_icon,
            egui::CursorIcon::Default
        );
    }

    /// A `QGraphicsTextItem` scales with its transform however small it gets.
    #[test]
    fn a_text_under_a_pixel_is_laid_out_at_its_size() {
        let ctx = egui::Context::default();
        ctx.run_ui(Default::default(), |_| {})
            .textures_delta
            .clear();
        let place = TextPlace {
            at: Pos2::ZERO,
            scale: Vec2::splat(1.0),
            align: 0.0,
            wrap_to: None,
        };
        // Of a 1 px, a half and a quarter pixel font.
        let [one, half, quarter] =
            [1.0, 0.5, 0.25].map(|px| place.layout(&ctx, px / TEXT_PX, "Title\nsecond line"));
        for (factor, (shift, galley)) in [(0.5, &half), (0.25, &quarter)] {
            let near = |a: f32, b: f32| assert!((a - factor * b).abs() < 1e-3, "{a} of {b}");
            near(galley.size().x, one.1.size().x);
            near(galley.size().y, one.1.size().y);
            near(galley.mesh_bounds.width(), one.1.mesh_bounds.width());
            near(galley.mesh_bounds.height(), one.1.mesh_bounds.height());
            let row = &galley.rows[1];
            let of = &one.1.rows[1];
            near(row.pos.y, of.pos.y);
            near(row.glyphs[3].pos.x, of.glyphs[3].pos.x);
            near(shift.y + row.glyphs[0].pos.y, one.0.y + of.glyphs[0].pos.y);
        }
    }

    /// `_GraphicsResizeRectItem` sets no minimum (PrintPreview.py:620-686):
    /// offscreen, a handle dragged past the far corner gives the item a
    /// negative scale.
    #[test]
    fn a_resize_shrinks_and_mirrors_an_item_without_a_minimum() {
        let rect = Rect::from_min_size(pos2(0.0, 0.0), vec2(101.0, 61.0));
        let size = |dx, dy, keep| resize_item_rect(rect, vec2(dx, dy), keep).size();
        assert_eq!(size(-98.0, -58.0, false), vec2(3.0, 3.0));
        assert_eq!(size(-202.0, -61.0, false), vec2(-101.0, 0.0));
        // Kept ratio: the smaller growth, here -1 against 0.
        let kept = size(-202.0, -61.0, true);
        approx(kept.x, -101.0);
        approx(kept.y, -61.0);
    }

    /// An item dragged 100 units wide the wrong way is drawn, saved and hit
    /// mirrored about its left edge, its texts with it.
    #[test]
    fn a_mirrored_item_is_drawn_saved_and_hit_where_it_shows() {
        let mut pv = PrintPreview::new();
        let halves = [[200, 0, 0, 255].repeat(150), [0, 0, 200, 255].repeat(150)];
        let rgba = halves.concat().repeat(200);
        pv.add_image(rgba, 300, 200, "Title", "", CommentPosition::Center);
        pv.items[0].keep_ratio = false;
        pv.items[0].rect = pv.items[0].rect.translate(vec2(400.0, 0.0));
        pv.view_scale = 1.0;
        let handle = pv.items[0].bounding_rect().max - vec2(5.0, 5.0);
        pv.begin_drag(handle, false);
        // The bounding rect is 301 wide.
        pv.apply_drag(vec2(-401.0, 0.0));
        pv.end_drag();
        let rect = pv.items[0].rect;
        assert!(
            (rect.width() + 300.0 * 100.0 / 301.0).abs() < 1e-3,
            "{rect:?}"
        );
        assert_eq!(rect.min, pos2(420.0, 40.0));

        let png = pv.take_page_png().expect("page PNG");
        let mut reader = png::Decoder::new(std::io::Cursor::new(png))
            .read_info()
            .expect("PNG header");
        let mut buf = vec![0; reader.output_buffer_size().expect("PNG size")];
        reader.next_frame(&mut buf).expect("PNG frame");
        let width = pv.page_size().0 as usize;
        let at = |x: usize, y: usize| &buf[(y * width + x) * 4..][..3];
        assert_eq!(at(330, 140), [0, 0, 200], "the right half, on the left");
        assert_eq!(at(410, 140), [200, 0, 0]);
        assert_eq!(at(430, 140), [255, 255, 255]);
        // The title, centred on the mirrored item.
        let dark =
            |xs: std::ops::Range<usize>| (24..40).any(|y| xs.clone().any(|x| at(x, y)[0] < 64));
        assert!(dark(340..400));
        assert!(!dark(430..700));

        pv.click(pos2(370.0, 140.0), false);
        assert_eq!(selection(&pv), [true]);
        let handle = PrintPreview::handle_rect(&pv.items[0]);
        let corner = pos2(handle.max.x, handle.max.y);
        pv.set_hover(Some(corner.lerp(handle.min, 0.5)));
        assert_eq!(pv.hovered_handle, Some(0));

        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .with_size(vec2(900.0, 700.0))
            .build_ui_state(|ui, pv: &mut PrintPreview| pv.ui(ui), pv);
        h.run();
        let title = h.state().items[0].title_rect;
        assert!(title.is_positive() && title.right() < 420.0, "{title:?}");
        h.state_mut().click(title.center(), false);
        h.run();
        let editing = h.state().editing.as_ref().map(|e| (e.item, e.which));
        assert_eq!(editing, Some((0, 0)));
    }

    #[test]
    fn placement_fits_wide_and_tall_images_keeping_aspect() {
        // Wide image (aspect 0.5): width-bound at 90% page width.
        let r = placement(
            &PrintGeometry::default(),
            vec2(800.0, 1000.0),
            vec2(200.0, 100.0),
        )
        .unwrap();
        approx(r.min.x, 80.0);
        approx(r.min.y, 100.0);
        approx(r.width(), 720.0);
        approx(r.height(), 360.0);
        // Tall image (aspect 4.0): height-bound at 90% page height.
        let r = placement(
            &PrintGeometry::default(),
            vec2(800.0, 1000.0),
            vec2(100.0, 400.0),
        )
        .unwrap();
        approx(r.width(), 225.0);
        approx(r.height(), 900.0);
    }

    #[test]
    fn compose_page_blits_item_over_white_background() {
        // 4×4 white page; a 1×1 opaque red source scaled into the top-left 2×2.
        let red = vec![255u8, 0, 0, 255];
        let placements = [PagePlacement {
            dst: Rect::from_min_size(pos2(0.0, 0.0), vec2(2.0, 2.0)),
            src_w: 1,
            src_h: 1,
            rgba: &red,
        }];
        let page = compose_page(4, 4, &placements);
        let px = |x: usize, y: usize| {
            let i = (y * 4 + x) * 4;
            [page[i], page[i + 1], page[i + 2], page[i + 3]]
        };
        // Top-left 2×2 is red...
        for y in 0..2 {
            for x in 0..2 {
                assert_eq!(px(x, y), [255, 0, 0, 255], "({x},{y}) should be red");
            }
        }
        // ...the rest stays white.
        assert_eq!(px(3, 3), [255, 255, 255, 255]);
        assert_eq!(px(2, 0), [255, 255, 255, 255]);
    }

    #[test]
    fn compose_page_alpha_composites_over_white() {
        // 50% red over white -> ~ (255, 128, 128).
        let half_red = vec![255u8, 0, 0, 128];
        let placements = [PagePlacement {
            dst: Rect::from_min_size(pos2(0.0, 0.0), vec2(1.0, 1.0)),
            src_w: 1,
            src_h: 1,
            rgba: &half_red,
        }];
        let page = compose_page(1, 1, &placements);
        assert_eq!(page[0], 255);
        assert!((page[1] as i32 - 128).abs() <= 2, "g={}", page[1]);
        assert!((page[2] as i32 - 128).abs() <= 2, "b={}", page[2]);
        assert_eq!(page[3], 255);
    }

    /// On a 2x display Qt's painter transform carries the device ratio, so
    /// the page pen is `0.8` device pixels: one pixel wide at opacity 208
    /// (qcosmeticstroker.cpp:261), not the 1x pen doubled. Values from
    /// silx's 600x700 dialog grab at devicePixelRatio 2.
    #[test]
    fn the_page_pen_is_one_device_pixel_on_a_2x_display() {
        use egui_kittest::wgpu::WgpuTestRenderer;
        let rs = crate::test_util::render_state();
        let pv = PrintPreview::new().with_page_size(793, 1122);
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .with_size(vec2(600.0, 700.0))
            .with_pixels_per_point(2.0)
            .renderer(WgpuTestRenderer::from_render_state(rs))
            .build_ui_state(|ui, pv: &mut PrintPreview| pv.ui(ui), pv);
        h.ctx.set_visuals(crate::widget::palette::fusion_visuals());
        h.run();
        let img = h.render().expect("render");
        let at = |x: u32, y: u32| img.get_pixel(x, y).0[0];
        for (x, want) in [
            (273, 192),
            (274, 47),
            (275, 255),
            (923, 255),
            (924, 35),
            (925, 192),
        ] {
            let got = at(x, 1000);
            assert!(got.abs_diff(want) <= 2, "x {x}: {got} {want}");
        }
        for (y, want) in [
            (241, 192),
            (242, 47),
            (243, 255),
            (1161, 255),
            (1162, 35),
            (1163, 192),
        ] {
            let got = at(600, y);
            assert!(got.abs_diff(want) <= 2, "y {y}: {got} {want}");
        }
    }

    /// `QGraphicsTextItem.boundingRect().width()` less the document's two
    /// 4 px margins is `QTextLine::naturalTextWidth`, a float: silx centres a
    /// title and a comment by half of it, not of a whole pixel count. Noto
    /// Sans at 12 px under Fusion, measured offscreen: 65.703125 and 23.953125.
    #[test]
    fn a_text_block_is_as_wide_as_qts_natural_text_width() {
        let bytes = crate::test_util::NOTO_SANS;
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .build_ui(|_| {});
        let mut defs = egui::FontDefinitions::default();
        defs.font_data
            .insert("noto".into(), egui::FontData::from_static(bytes).into());
        defs.families
            .get_mut(&egui::FontFamily::Proportional)
            .unwrap()
            .insert(0, "noto".into());
        h.ctx.set_fonts(defs);
        h.run();
        h.run();
        for (text, want) in [("A comment", 65.703125), ("Title", 23.953125)] {
            assert_eq!(text_block_width(&h.ctx, text), want, "{text}");
        }
    }

    fn add_plot(pv: &mut PrintPreview, rgba: Vec<u8>, w: u32, h: u32, title: &str, comment: &str) {
        pv.add_plot_image(
            rgba,
            w,
            h,
            (title.into(), comment.into(), CommentPosition::Center),
            &PrintGeometry::default(),
        )
        .unwrap();
    }

    fn send(pv: &mut PrintPreview, g: &PrintGeometry) -> Result<(), String> {
        pv.add_plot_image(
            vec![0; 16],
            2,
            2,
            (String::new(), String::new(), CommentPosition::Center),
            g,
        )
    }

    #[test]
    fn plot_images_follow_the_given_print_geometry() {
        let mut pv = PrintPreview::new().with_page_size(800, 1000);
        let g = PrintGeometry {
            x_offset: 0.0,
            y_offset: 0.0,
            width: Some(0.5),
            height: Some(0.5),
            units: crate::widget::print_dialog::PrintUnits::Page,
            keep_aspect_ratio: false,
        };
        send(&mut pv, &g).unwrap();
        let it = &pv.items[0];
        assert_eq!(
            it.rect,
            Rect::from_min_size(pos2(0.0, 0.0), vec2(400.0, 500.0))
        );
        assert!(!it.keep_ratio);
    }

    #[test]
    fn a_geometry_the_page_no_longer_fits_is_refused() {
        use crate::widget::print_dialog::PrintUnits;
        let mut pv = PrintPreview::new().with_page_size(800, 1000);
        let inch = PrintGeometry {
            x_offset: 0.0,
            y_offset: 0.0,
            width: Some(8.0),
            height: Some(10.0),
            units: PrintUnits::Inch,
            keep_aspect_ratio: false,
        };
        assert!(pv.check_print_geometry(&inch).is_ok());
        pv.set_page_size(400, 500);
        let err = pv.check_print_geometry(&inch).unwrap_err();
        assert!(err.starts_with("Available width"), "{err}");
        assert_eq!(send(&mut pv, &inch), Err(err));
        assert_eq!(pv.item_count(), 0, "silx raises ValueError, nothing added");
    }

    /// No comparison with nan is true, so silx `_getViewBox` lets a nan size
    /// and a `-inf` offset through, onto an item with nothing to show.
    #[test]
    fn a_non_finite_geometry_adds_an_item_the_page_can_draw_and_save() {
        for v in [f32::NAN, f32::NEG_INFINITY] {
            let mut pv = PrintPreview::new().with_page_size(80, 100);
            let g = PrintGeometry {
                x_offset: v,
                width: Some(v),
                ..PrintGeometry::default()
            };
            send(&mut pv, &g).unwrap();
            pv.set_open(true);
            let ctx = egui::Context::default();
            for _ in 0..2 {
                let events = vec![egui::Event::PointerMoved(pos2(100.0, 100.0))];
                let input = egui::RawInput {
                    events,
                    ..Default::default()
                };
                let out = ctx.run_headless(input, |ui| pv.show(ui.ctx()));
                ctx.tessellate(out.shapes, out.pixels_per_point);
            }
            assert_eq!(pv.item_count(), 1, "{v}");
            pv.take_page_png().unwrap();
        }
    }

    #[test]
    fn add_image_rejects_zero_size_and_mismatched_buffer() {
        let mut pv = PrintPreview::new();
        add_plot(&mut pv, vec![0; 4], 0, 1, "", "");
        add_plot(&mut pv, vec![0; 3], 1, 1, "", ""); // wrong length
        assert_eq!(pv.item_count(), 0);
        add_plot(&mut pv, vec![1, 2, 3, 4], 1, 1, "t", "c");
        assert_eq!(pv.item_count(), 1);
    }

    #[test]
    fn add_image_leaves_the_new_item_unselected() {
        // silx addPixmap never selects the rect item, so Remove right after an
        // add removes nothing.
        let mut pv = PrintPreview::new();
        add_plot(&mut pv, vec![1, 2, 3, 4], 1, 1, "", "");
        pv.remove_selected();
        assert_eq!(pv.item_count(), 1);
    }

    /// silx `_GraphicsResizeRectItem.mouseMoveEvent` sizes the item from the
    /// press-time rectangle and the total handle displacement, so the result
    /// does not depend on the path the pointer took.
    /// silx `addPixmap` puts the pixmap at its own size, 20 px right and 40 px
    /// down from the page corner: its `QGraphicsPixmapItem` spans
    /// (20, 40, 300, 100) offscreen; only the selection rectangle is at (1, 1)
    /// inside it.
    #[test]
    fn add_image_places_the_pixmap_at_its_natural_size() {
        let mut pv = PrintPreview::new();
        pv.add_image(
            vec![0; 300 * 100 * 4],
            300,
            100,
            "",
            "",
            CommentPosition::Center,
        );
        assert_eq!(
            pv.items[0].rect,
            Rect::from_min_size(pos2(20.0, 40.0), vec2(300.0, 100.0))
        );
    }

    #[test]
    fn a_resize_depends_on_the_total_drag_not_its_path() {
        let mut pv = PrintPreview::new();
        add_plot(&mut pv, vec![0; 400 * 200 * 4], 400, 200, "", "");
        let start = pv.items[0].rect;
        let corner = start.max - vec2(5.0, 5.0);
        pv.begin_drag(corner, false);
        pv.apply_drag(vec2(50.0, 0.0));
        pv.apply_drag(vec2(0.0, 100.0));
        pv.end_drag();
        let by_path = pv.items[0].rect;
        pv.items[0].rect = start;
        pv.begin_drag(corner, false);
        pv.apply_drag(vec2(50.0, 100.0));
        pv.end_drag();
        assert_eq!(pv.items[0].rect, by_path);
    }

    /// silx `_GraphicsResizeRectItem.hoverEnterEvent` deselects the item and
    /// lights the handle; leaving hides it again.
    #[test]
    fn hovering_the_resize_handle_deselects_and_lights_it() {
        let mut pv = PrintPreview::new();
        add_plot(&mut pv, vec![0; 16], 2, 2, "", "");
        let rect = pv.items[0].rect;
        pv.begin_drag(rect.center(), false);
        pv.end_drag();
        assert_eq!(selection(&pv), [true]);
        pv.set_hover(Some(rect.max - vec2(5.0, 5.0)));
        assert_eq!(pv.hovered_handle, Some(0));
        assert_eq!(selection(&pv), [false]);
        pv.set_hover(Some(rect.center()));
        assert_eq!(pv.hovered_handle, None);
    }

    /// The darkest red in the page PNG between rows `y0` and `y1`.
    fn darkest(pv: &PrintPreview, y0: usize, y1: usize) -> u8 {
        let png = pv.take_page_png().expect("page PNG");
        let mut reader = png::Decoder::new(std::io::Cursor::new(png))
            .read_info()
            .expect("PNG header");
        let mut buf = vec![0; reader.output_buffer_size().expect("PNG size")];
        reader.next_frame(&mut buf).expect("PNG frame");
        let stride = pv.page_size().0 as usize * 4;
        buf[y0 * stride..y1 * stride]
            .iter()
            .step_by(4)
            .copied()
            .min()
            .unwrap()
    }

    /// silx renders the whole scene to the printer (PrintPreview.py:479-492):
    /// the title and the comment are on the page, shown or not.
    #[test]
    fn the_saved_page_carries_the_title_and_the_comment() {
        let mut pv = PrintPreview::new();
        let white = vec![255; 300 * 200 * 4];
        pv.add_image(white, 300, 200, "Title", "Comment", CommentPosition::Center);
        // Title box y 20..45, image y 40..240, comment box y 260..285.
        for (y0, y1, what) in [(24, 40, "title"), (264, 281, "comment")] {
            assert!(darkest(&pv, y0, y1) < 64, "{what}");
        }
        assert_eq!(darkest(&pv, 48, 232), 255);
        // The same after a draw, on that context's fonts.
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .build_ui(|ui| pv.ui(ui));
        h.run();
        drop(h);
        assert!(darkest(&pv, 24, 40) < 64);
        assert!(darkest(&pv, 264, 281) < 64);
    }

    /// silx `_print` renders the scene as it stands (PrintPreview.py:479-492),
    /// so a selected rect item prints its selection outline. Pixels from that
    /// render of a 300 x 200 white pixmap: the right and bottom sides, the
    /// rest under the pixmap.
    #[test]
    fn the_saved_page_carries_the_selection_outline() {
        let mut pv = PrintPreview::new();
        let white = vec![255; 300 * 200 * 4];
        pv.add_image(white, 300, 200, "", "", CommentPosition::Center);
        let page = |pv: &PrintPreview| {
            let png = pv.take_page_png().expect("page PNG");
            let mut reader = png::Decoder::new(std::io::Cursor::new(png))
                .read_info()
                .expect("PNG header");
            let mut buf = vec![0; reader.output_buffer_size().expect("PNG size")];
            reader.next_frame(&mut buf).expect("PNG frame");
            buf
        };
        let width = pv.page_size().0 as usize;
        let line = |buf: &[u8], pixels: &mut dyn Iterator<Item = (usize, usize)>| -> String {
            pixels
                .map(|(x, y)| match buf[(y * width + x) * 4] {
                    0 => '#',
                    255 => '.',
                    _ => '+',
                })
                .collect()
        };
        assert!(page(&pv).iter().all(|&c| c == 255), "unselected");

        pv.items[0].selected = true;
        let buf = page(&pv);
        let bottom = line(&buf, &mut (19..35).map(|x| (x, 241)));
        assert_eq!(bottom, "..##..####..####");
        let right = line(&buf, &mut (39..52).map(|y| (321, y)));
        assert_eq!(right, "...####..####");
        assert_eq!(line(&buf, &mut (19..24).map(|x| (x, 240))), "..#..");
        assert_eq!(
            line(&buf, &mut (19..35).map(|x| (x, 40))),
            "................"
        );

        // `_GraphicsSvgRectItem.paint` (PrintPreview.py:565) draws none.
        let mut pv = PrintPreview::new();
        add_plot(&mut pv, vec![255; 16], 2, 2, "", "");
        pv.items[0].selected = true;
        assert!(page(&pv).iter().all(|&c| c == 255), "plot image");
    }

    /// `pv`'s single item after a draw at 100 % in Qt's desktop font.
    fn drawn(mut pv: PrintPreview) -> (Rect, Rect, Rect) {
        pv.view_scale = 1.0;
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .build_ui(|ui| pv.ui(ui));
        let mut defs = egui::FontDefinitions::default();
        defs.font_data.insert(
            "noto".into(),
            egui::FontData::from_static(crate::test_util::NOTO_SANS).into(),
        );
        defs.families
            .entry(egui::FontFamily::Proportional)
            .or_default()
            .insert(0, "noto".into());
        h.ctx.set_fonts(defs);
        h.run();
        drop(h);
        let it = &pv.items[0];
        (it.rect, it.title_rect, it.comment_rect)
    }

    fn assert_near(got: f32, want: f32, what: &str) {
        assert!((got - want).abs() <= 1.0, "{what}: {got} {want}");
    }

    /// silx `addPixmap`: 9 pt text items (12 px, 4 px document margin, 17 px
    /// line) with the title document 20 px above the pixmap and the comment's
    /// 20 px below it, scaled with the view. Offscreen, a 300x200 image has
    /// its title box at y 20..45 and its comment box at y 260..285.
    #[test]
    fn add_image_texts_sit_where_silx_add_pixmap_puts_them() {
        // PrintPreview.py:262-265: anything but "LEFT" is centred.
        for pos in [
            CommentPosition::Center,
            CommentPosition::Left,
            CommentPosition::Right,
        ] {
            let mut pv = PrintPreview::new();
            pv.add_image(vec![0; 300 * 200 * 4], 300, 200, "Title", "Comment", pos);
            let (item, title, comment) = drawn(pv);
            assert_near(title.top(), 20.0, "title top");
            assert_near(title.center().x, item.center().x, "title centre");
            assert_near(title.height(), 25.0, "title box");
            assert_near(comment.top(), 260.0, "comment top");
            if pos == CommentPosition::Left {
                assert_near(comment.left(), 21.0, "comment left");
            } else {
                assert_near(comment.center().x, item.center().x, "comment centre");
            }
        }
    }

    /// The screen x of each painted text row reading one of `lines`.
    fn line_lefts(mut pv: PrintPreview, lines: [&str; 2]) -> [f32; 2] {
        pv.view_scale = 1.0;
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .build_ui(|ui| pv.ui(ui));
        h.run();
        lines.map(|line| {
            h.output()
                .shapes
                .iter()
                .find_map(|s| match &s.shape {
                    egui::Shape::Text(t) => t
                        .galley
                        .rows
                        .iter()
                        .find(|row| row.text() == line)
                        .map(|row| t.pos.x + row.pos.x),
                    _ => None,
                })
                .expect(line)
        })
    }

    /// silx `addPixmap` only moves the comment item: its lines stay flush left
    /// in the document, however the item is placed (PrintPreview.py:258-265).
    #[test]
    fn add_image_comment_lines_are_flush_left_in_their_box() {
        for pos in [CommentPosition::Center, CommentPosition::Right] {
            let mut pv = PrintPreview::new();
            let comment = "a long first line\nx";
            pv.add_image(vec![0; 16], 2, 2, "", comment, pos);
            let [long, short] = line_lefts(pv, ["a long first line", "x"]);
            assert_eq!(long, short, "{pos:?}");
        }
    }

    /// A silx resize is a transform of the item, so its text children scale
    /// and move with it (PrintPreview.py `_GraphicsResizeRectItem
    /// .mouseReleaseEvent`). Offscreen at 1.5, the 300x200 item at (20, 40)
    /// has its title text from y 16 and its comment text from y 376.
    #[test]
    fn item_texts_scale_with_the_resized_item() {
        for (sx, sy) in [(1.5, 1.5), (2.0, 1.0)] {
            let resized = |dragged: Vec2| {
                let mut pv = PrintPreview::new();
                let pos = CommentPosition::Left;
                pv.add_image(vec![0; 300 * 200 * 4], 300, 200, "Title", "Comment", pos);
                let rect = pv.items[0].rect;
                pv.items[0].rect = Rect::from_min_size(rect.min, rect.size() * vec2(sx, sy));
                pv.items[0].title_rect = Rect::from_min_size(Pos2::ZERO, vec2(5.0, 5.0));
                pv.begin_drag(pos2(1.0, 1.0), false);
                pv.apply_drag(dragged);
                pv.end_drag();
                drawn(pv)
            };
            let (item, title, comment) = resized(Vec2::ZERO);
            assert_near(title.top(), item.top() - 20.0 * sy, "title top");
            assert_near(title.center().x, item.center().x, "title centre");
            assert_near(title.height(), 25.0 * sy, "title box");
            assert_near(comment.top(), item.top() + 220.0 * sy, "comment top");
            assert_near(comment.left(), item.left() + sx, "comment left");
            let unscaled = {
                let mut pv = PrintPreview::new();
                pv.add_image(vec![0; 16], 2, 2, "Title", "", CommentPosition::Left);
                drawn(pv).1.width()
            };
            assert_near(title.width(), unscaled * sx, "title width");
            // A drag moves a text by the pointer's displacement at any scale.
            let moved = resized(vec2(30.0, 12.0)).1;
            assert_near(moved.left(), title.left() + 30.0, "dragged x");
            assert_near(moved.top(), title.top() + 12.0, "dragged y");
        }
    }

    /// Qt lays the text out at 12 px and scales it with the view, so the
    /// baseline is that ascent times the view scale under the document margin.
    /// In silx's grab of a 560x500 dialog "Title" inks rows 32..=35 and
    /// "Comment" rows 130..=133.
    #[test]
    fn page_texts_sit_on_qts_scaled_baselines() {
        let bytes = crate::test_util::NOTO_SANS;
        let mut pv = PrintPreview::new();
        let image = vec![0; 300 * 200 * 4];
        pv.add_image(image, 300, 200, "Title", "Comment", Default::default());
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .with_size(vec2(560.0, 500.0))
            .with_pixels_per_point(1.0)
            .build_ui(|ui| {
                let r = ui.ctx().content_rect();
                ui.scope_builder(egui::UiBuilder::new().max_rect(r), |ui| pv.ui(ui));
            });
        let mut defs = egui::FontDefinitions::default();
        defs.font_data
            .insert("noto".into(), egui::FontData::from_static(bytes).into());
        defs.families
            .entry(egui::FontFamily::Proportional)
            .or_default()
            .insert(0, "noto".into());
        h.ctx.set_fonts(defs);
        h.ctx.all_styles_mut(|s| {
            for (style, font) in s.text_styles.iter_mut() {
                if matches!(style, egui::TextStyle::Body | egui::TextStyle::Button) {
                    font.size = 12.0;
                }
            }
        });
        h.run_steps(4);
        let baseline = |text: &str| {
            let shapes = h.output().shapes.iter();
            shapes
                .filter_map(|s| match &s.shape {
                    egui::Shape::Text(t) if t.galley.text() == text => {
                        let row = &t.galley.rows[0];
                        Some(t.pos.y + row.pos.y + row.glyphs[0].pos.y)
                    }
                    _ => None,
                })
                .next()
                .expect("painted")
        };
        for (text, want) in [("Title", 36.0), ("Comment", 134.0)] {
            let got = baseline(text);
            assert!((got - want).abs() <= 0.5, "{text}: {got}");
        }
    }

    /// silx `addSvgItem`: both texts are scaled so that 80 "1"s span the
    /// item, the title inside its top edge and the comment under its bottom.
    #[test]
    fn plot_image_texts_scale_with_the_item_as_silx_add_svg_item() {
        let mut pv = PrintPreview::new();
        add_plot(
            &mut pv,
            vec![0; 400 * 200 * 4],
            400,
            200,
            "Title",
            "Comment",
        );
        let (item, title, comment) = drawn(pv);
        // 80 digits of about 7 px and the two margins.
        let scale = item.width() / 568.0;
        assert_near(title.top(), item.top(), "title top");
        assert_near(title.center().x, item.center().x, "title centre");
        // egui does not round the ascent and descent at 12 px before scaling.
        let line = title.height() / scale;
        assert!((line - 25.0).abs() <= 1.5, "title box: {line}");
        assert_near(comment.top(), item.bottom(), "comment top");
        // The comment box is centred by its unscaled width.
        let box_width = comment.width() / scale;
        assert_near(
            comment.left(),
            item.left() + (item.width() - box_width) / 2.0,
            "comment left",
        );
    }

    /// A `QGraphicsItem` moves by the pointer's whole travel from the press,
    /// and the press picks the item (PrintPreview.py:204-205, 581-590).
    #[test]
    fn a_drag_carries_an_item_by_the_whole_travel_from_the_press() {
        let mut pv = PrintPreview::new().with_page_size(400, 300);
        pv.add_image(vec![0; 100 * 50 * 4], 100, 50, "", "", Default::default());
        let rect = pv.items[0].rect;
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .build_ui_state(|ui, pv: &mut PrintPreview| pv.ui(ui), pv);
        h.run();
        let page = page_corner(&h);
        // 3 px inside the left edge, dragged away to the right in one move.
        let press = page + pos2(rect.min.x + 3.0, rect.center().y).to_vec2() * h.state().view_scale;
        let travel = vec2(30.0, 20.0);
        h.drag_at(press);
        h.step();
        h.hover_at(press - vec2(20.0, 0.0));
        h.step();
        h.hover_at(press + travel);
        h.step();
        h.drop_at(press + travel);
        h.step();
        let moved = h.state().items[0].rect.min - rect.min;
        let want = travel / h.state().view_scale;
        assert!((moved - want).length() < 0.01, "{moved:?} {want:?}");
    }

    /// silx's handle drags a preview rectangle over the item and applies the
    /// scale on release (PrintPreview.py:605-686); the handle, a movable
    /// item, follows the pointer and goes back.
    #[test]
    fn a_resize_shows_a_preview_rect_and_scales_the_item_on_release() {
        let mut pv = PrintPreview::new().with_page_size(400, 300);
        pv.add_image(vec![0; 100 * 50 * 4], 100, 50, "", "", Default::default());
        pv.view_scale = 2.0;
        let rect = pv.items[0].rect;
        let handle = PrintPreview::handle_rect(&pv.items[0]);
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .with_size(vec2(900.0, 700.0))
            .build_ui_state(|ui, pv: &mut PrintPreview| pv.ui(ui), pv);
        h.run();
        let page = page_corner(&h);
        let screen = move |p: Pos2| page + p.to_vec2() * 2.0;
        // The yellow handle and the black preview outline, if painted.
        let painted = |h: &egui_kittest::Harness<PrintPreview>| {
            let shapes = &h.output().shapes;
            let yellow = shapes.iter().find_map(|s| match &s.shape {
                egui::Shape::Rect(r) if r.fill == Color32::YELLOW => Some(r.rect),
                _ => None,
            });
            let outlines = shapes
                .iter()
                .filter_map(|s| match &s.shape {
                    egui::Shape::Mesh(m) if m.vertices.len() == 16 => Some(m.calc_bounds()),
                    _ => None,
                })
                .filter(|r| r.min != page);
            (yellow, outlines.collect::<Vec<_>>())
        };
        // 101 x 51 of bounding rect grown by a tenth of its width.
        let press = screen(handle.center());
        let travel = vec2(10.1, 10.0) * 2.0;
        h.drag_at(press);
        h.step();
        h.hover_at(press + travel);
        h.step();
        h.step();
        assert_eq!(h.state().items[0].rect, rect, "unchanged while dragging");
        let (yellow, outlines) = painted(&h);
        let yellow = yellow.expect("handle");
        assert!(
            yellow.min.distance(screen(handle.min) + travel) < 0.01,
            "{yellow:?}"
        );
        // The pen runs from the rect at (0.5, 0.5) of the item, 2 px wide.
        let preview = Rect::from_min_size(screen(rect.min + vec2(0.5, 0.5)), vec2(222.2, 112.2));
        let [outline] = outlines[..] else {
            panic!("one preview outline: {outlines:?}");
        };
        assert!(outline.min.distance(preview.min) < 0.01, "{outline:?}");
        assert!(
            outline.max.distance(preview.max + vec2(2.0, 2.0)) < 0.01,
            "{outline:?}"
        );
        h.drop_at(press + travel);
        h.step();
        h.step();
        let size = h.state().items[0].rect.size();
        assert!((size - rect.size() * 1.1).length() < 0.01, "{size:?}");
        assert!(painted(&h).1.is_empty(), "the preview is removed");
    }

    /// The page's top left corner on screen.
    fn page_corner(h: &egui_kittest::Harness<PrintPreview>) -> Pos2 {
        let size = (h.state().page_size * h.state().view_scale).round();
        h.output()
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                egui::Shape::Rect(r) if r.rect.size() == size => Some(r.rect.min),
                _ => None,
            })
            .expect("page")
    }

    /// silx makes the title and comment text items movable on their own.
    #[test]
    fn the_title_and_comment_drag_apart_from_the_item() {
        let mut pv = PrintPreview::new();
        add_plot(&mut pv, vec![0; 16], 2, 2, "t", "c");
        let rect = pv.items[0].rect;
        pv.items[0].title_rect =
            Rect::from_min_size(pos2(rect.min.x, rect.min.y - 20.0), vec2(40.0, 15.0));
        pv.items[0].comment_rect =
            Rect::from_min_size(pos2(rect.min.x, rect.max.y + 5.0), vec2(40.0, 15.0));
        pv.begin_drag(pv.items[0].title_rect.center(), false);
        pv.apply_drag(vec2(10.0, 5.0));
        pv.end_drag();
        pv.begin_drag(pv.items[0].comment_rect.center(), false);
        pv.apply_drag(vec2(-3.0, 2.0));
        pv.end_drag();
        assert_eq!(pv.items[0].title_offset, vec2(10.0, 5.0));
        assert_eq!(pv.items[0].comment_offset, vec2(-3.0, 2.0));
        assert_eq!(pv.items[0].rect, rect);
    }

    /// A snapshot's texts are movable children of an item that selects
    /// (PrintPreview.py:331-377): Qt drags the selected items with the text
    /// under the pointer, and a child of one of them only rides along.
    #[test]
    fn a_dragged_snapshot_title_moves_the_selected_items() {
        let delta = vec2(10.0, 5.0);
        // (selected items, whether each rect moves, whether the text itself does)
        for (selected, moved, text_moved) in [
            ([false, false], [false, false], true),
            ([true, false], [true, false], false),
            ([false, true], [false, true], true),
            ([true, true], [true, true], false),
        ] {
            let mut pv = PrintPreview::new();
            add_plot(&mut pv, vec![0; 16], 2, 2, "t", "");
            add_plot(&mut pv, vec![0; 16], 2, 2, "u", "");
            for (it, selected) in pv.items.iter_mut().zip(selected) {
                it.selected = selected;
                it.title_rect = Rect::NOTHING;
                it.comment_rect = Rect::NOTHING;
            }
            pv.items[0].title_rect = Rect::from_min_size(pos2(1.0, 1.0), vec2(40.0, 15.0));
            let before: Vec<Rect> = pv.items.iter().map(|it| it.rect).collect();
            pv.begin_drag(pv.items[0].title_rect.center(), false);
            pv.apply_drag(delta);
            pv.end_drag();
            for i in 0..2 {
                let by = if moved[i] { delta } else { Vec2::ZERO };
                assert_eq!(pv.items[i].rect, before[i].translate(by), "{selected:?}");
                assert_eq!(pv.items[i].selected, selected[i]);
            }
            let it = &pv.items[0];
            let own = if text_moved {
                delta / it.scale()
            } else {
                Vec2::ZERO
            };
            assert_eq!(it.title_offset, own, "{selected:?}");
        }
    }

    /// The margin around a focused text is the text item's, not its caret's:
    /// a drag there moves as above and leaves the focus in the text.
    #[test]
    fn a_drag_on_a_focused_text_margin_moves_it_and_keeps_the_focus() {
        let mut pv = PrintPreview::new();
        pv.view_scale = 1.0;
        add_plot(&mut pv, vec![0; 300 * 200 * 4], 300, 200, "Title", "");
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .with_size(vec2(900.0, 1200.0))
            .with_step_dt(1.0 / 60.0)
            .build_ui_state(|ui, pv: &mut PrintPreview| pv.ui(ui), pv);
        h.run_steps(4);
        let corner = page_corner(&h);
        let button = |h: &mut egui_kittest::Harness<PrintPreview>, pos: Pos2, pressed| {
            h.event(egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            });
        };
        let drag = |h: &mut egui_kittest::Harness<PrintPreview>, from: Pos2, by: Vec2| {
            h.hover_at(from);
            button(h, from, true);
            for step in 1..=4 {
                h.hover_at(from + by * step as f32 / 4.0);
                h.run_steps(2);
            }
            button(h, from + by, false);
            h.run_steps(4);
        };
        let title = h.state().items[0].title_rect;
        let rect = h.state().items[0].rect;
        let centre = corner + title.center().to_vec2();
        h.hover_at(centre);
        button(&mut h, centre, true);
        button(&mut h, centre, false);
        h.run_steps(4);
        h.state_mut().items[0].selected = true;

        // Inside the margin the drag selects text and moves nothing.
        drag(&mut h, centre, vec2(8.0, 0.0));
        assert_eq!(h.state().items[0].rect, rect);
        assert_eq!(h.state().items[0].title_rect.min, title.min);

        let by = vec2(30.0, 20.0);
        let margin = pos2(title.center().x, title.top() + 0.5);
        drag(&mut h, corner + margin.to_vec2(), by);
        let moved = h.state().items[0].rect;
        assert!((moved.min - rect.min - by).length() < 0.1, "{moved:?}");
        let title_now = h.state().items[0].title_rect;
        assert!((title_now.min - title.min - by).length() < 0.1);
        let len = h.state().items[0].title.len();
        h.event(egui::Event::Text("x".into()));
        h.run_steps(2);
        assert_eq!(h.state().items[0].title.len(), len + 1);
    }

    /// `QGraphicsTextItem` sets no cursor: the view's arrow stays over a text,
    /// focused or not.
    #[test]
    fn a_page_text_keeps_the_arrow_cursor() {
        let mut pv = PrintPreview::new();
        pv.view_scale = 1.0;
        add_plot(&mut pv, vec![0; 300 * 200 * 4], 300, 200, "Title", "");
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .with_size(vec2(900.0, 1200.0))
            .with_step_dt(1.0 / 60.0)
            .build_ui_state(|ui, pv: &mut PrintPreview| pv.ui(ui), pv);
        h.run_steps(4);
        let centre = page_corner(&h) + h.state().items[0].title_rect.center().to_vec2();
        for focused in [false, true] {
            h.hover_at(centre);
            h.run_steps(2);
            assert_eq!(
                h.output().platform_output.cursor_icon,
                egui::CursorIcon::Default,
                "focused: {focused}"
            );
            for pressed in [true, false] {
                h.event(egui::Event::PointerButton {
                    pos: centre,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                });
            }
            h.run_steps(4);
        }
    }

    /// `QGraphicsScene` gives the focus back to the text that last had it,
    /// with its caret, when the view takes the keyboard focus again.
    #[test]
    fn tab_back_to_the_page_refocuses_the_last_text() {
        use egui_kittest::kittest::Queryable;
        let mut pv = PrintPreview::new();
        pv.view_scale = 1.0;
        pv.open = true;
        for title in ["one", "two"] {
            add_plot(&mut pv, vec![0; 300 * 200 * 4], 300, 200, title, "");
        }
        pv.items[1].rect = pv.items[1].rect.translate(vec2(0.0, 300.0));
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .with_size(vec2(900.0, 1200.0))
            .with_step_dt(1.0 / 60.0)
            .build_ui_state(|ui, pv: &mut PrintPreview| pv.ui(ui), pv);
        h.run_steps(4);
        let corner = page_corner(&h);
        let click = |h: &mut egui_kittest::Harness<PrintPreview>, pos: Pos2| {
            h.hover_at(pos);
            for pressed in [true, false] {
                h.event(egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                });
            }
            h.run_steps(6);
        };
        let tab_back = |h: &mut egui_kittest::Harness<PrintPreview>| {
            h.get_by_label("Zoom -").focus();
            h.run_steps(2);
            h.key_press(egui::Key::Tab);
            h.run_steps(6);
        };
        let title = h.state().items[1].title_rect.center();
        click(&mut h, corner + title.to_vec2());
        h.key_press(egui::Key::Home);
        h.run_steps(2);
        // A click off the texts takes the focus from them.
        let body = h.state().items[0].rect.center();
        click(&mut h, corner + body.to_vec2());
        assert!(h.state().editing.is_none());

        tab_back(&mut h);
        h.event(egui::Event::Text("x".into()));
        h.run_steps(2);
        assert_eq!(h.state().items[1].title, "xtwo");

        // The text stays the last one as the items before it go.
        click(&mut h, corner + body.to_vec2());
        h.state_mut().remove_selected();
        h.run_steps(4);
        tab_back(&mut h);
        h.event(egui::Event::Text("y".into()));
        h.run_steps(2);
        assert_eq!(h.state().items[0].title, "xytwo");

        // None is left to take it once its item is gone.
        h.state_mut().items[0].selected = true;
        h.state_mut().remove_selected();
        h.run_steps(4);
        tab_back(&mut h);
        assert!(h.state().editing.is_none());
    }

    /// A right click on a page text opens `QWidgetTextControl`'s menu, which
    /// acts on the text's selection and leaves the preview's keys alone.
    #[test]
    fn a_right_click_on_a_page_text_opens_the_text_menu() {
        use egui_kittest::kittest::{NodeT, Queryable};
        let mut pv = PrintPreview::new();
        pv.view_scale = 1.0;
        pv.open = true;
        pv.clipboard_has_text = || true;
        add_plot(&mut pv, vec![0; 300 * 200 * 4], 300, 200, "Title", "");
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .with_size(vec2(900.0, 1200.0))
            .with_step_dt(1.0 / 60.0)
            .build_ui_state(|ui, pv: &mut PrintPreview| pv.ui(ui), pv);
        h.run_steps(4);
        let corner = page_corner(&h);
        let title = h.state().items[0].title_rect;
        let centre = corner + title.center().to_vec2();
        let margin = corner + vec2(title.center().x, title.top() + 0.5);
        let click = |h: &mut egui_kittest::Harness<PrintPreview>, pos: Pos2, button| {
            h.hover_at(pos);
            for pressed in [true, false] {
                h.event(egui::Event::PointerButton {
                    pos,
                    button,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                });
                h.run_steps(2);
            }
            h.run_steps(4);
        };
        let right = egui::PointerButton::Secondary;
        const ENTRIES: [&str; 7] = [
            "Undo",
            "Redo",
            "Cut",
            "Copy",
            "Paste",
            "Delete",
            "Select All",
        ];
        let enabled = |h: &egui_kittest::Harness<PrintPreview>| -> Vec<&str> {
            ENTRIES
                .into_iter()
                // The toolbar has no entry of these names.
                .filter(|name| {
                    let node = h.get_by_label_contains(name);
                    !node.accesskit_node().is_disabled()
                })
                .collect()
        };
        let choose = |h: &mut egui_kittest::Harness<PrintPreview>, name: &str| {
            h.get_by_label_contains(name).click();
            h.run_steps(6);
        };

        // Unfocused: nothing is selected and nothing was edited.
        click(&mut h, centre, right);
        assert_eq!(enabled(&h), ["Paste", "Select All"]);
        choose(&mut h, "Select All");
        assert!(h.query_by_label_contains("Select All").is_none());

        // A right click keeps the selection, on the margin too. A selection
        // that has settled is nothing to undo.
        h.key_press(egui::Key::ArrowRight);
        h.run_steps(90);
        click(&mut h, centre, right);
        assert_eq!(enabled(&h), ["Paste", "Select All"]);
        choose(&mut h, "Select All");
        h.run_steps(90);
        for at in [centre, margin] {
            click(&mut h, at, right);
            assert_eq!(
                enabled(&h),
                ["Cut", "Copy", "Paste", "Delete", "Select All"]
            );
            h.key_press(egui::Key::Escape);
            h.run_steps(4);
            assert!(h.query_by_label_contains("Select All").is_none());
            assert!(h.state().open, "Escape closes the menu only");
        }

        click(&mut h, centre, right);
        choose(&mut h, "Cut");
        assert_eq!(h.state().items[0].title, "");

        let blank = corner + h.state().items[0].title_rect.center().to_vec2();
        click(&mut h, blank, right);
        assert_eq!(enabled(&h), ["Undo", "Paste", "Select All"]);
        choose(&mut h, "Undo");
        assert_eq!(h.state().items[0].title, "Title");
        click(&mut h, centre, right);
        assert!(enabled(&h).contains(&"Redo"));
        choose(&mut h, "Redo");
        assert_eq!(h.state().items[0].title, "");
        click(&mut h, blank, right);
        choose(&mut h, "Undo");

        click(&mut h, centre, right);
        choose(&mut h, "Select All");
        click(&mut h, centre, right);
        choose(&mut h, "Delete");
        assert_eq!(h.state().items[0].title, "");
        // The text kept the keyboard.
        h.event(egui::Event::Text("new".into()));
        h.run_steps(2);
        assert_eq!(h.state().items[0].title, "new");
    }

    /// `canPaste`: without text on the clipboard the menu greys Paste.
    #[test]
    fn the_text_menu_enables_paste_only_with_text_on_the_clipboard() {
        use egui_kittest::kittest::{NodeT, Queryable};
        for (clipboard, has_text) in [((|| false) as fn() -> bool, false), (|| true, true)] {
            let mut pv = PrintPreview::new();
            pv.view_scale = 1.0;
            pv.open = true;
            pv.clipboard_has_text = clipboard;
            add_plot(&mut pv, vec![0; 300 * 200 * 4], 300, 200, "Title", "");
            let mut h = egui_kittest::Harness::builder()
                .with_accessibility_check(false)
                .with_size(vec2(900.0, 1200.0))
                .with_step_dt(1.0 / 60.0)
                .build_ui_state(|ui, pv: &mut PrintPreview| pv.ui(ui), pv);
            h.run_steps(4);
            let title = h.state().items[0].title_rect.center().to_vec2();
            let pos = page_corner(&h) + title;
            h.hover_at(pos);
            for pressed in [true, false] {
                h.event(egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Secondary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                });
                h.run_steps(2);
            }
            h.run_steps(4);
            let paste = h.get_by_label_contains("Paste");
            assert_eq!(!paste.accesskit_node().is_disabled(), has_text);
        }
    }

    /// Each `QGraphicsTextItem` keeps its `QTextCursor` and history: a right
    /// press focuses the text with them, a new text's caret at 0, and the
    /// menu, taken or dismissed, leaves it focused.
    #[test]
    fn a_right_press_focuses_a_text_with_its_own_caret() {
        use egui_kittest::kittest::{NodeT, Queryable};
        let mut pv = PrintPreview::new();
        pv.view_scale = 1.0;
        pv.open = true;
        pv.clipboard_has_text = || true;
        add_plot(
            &mut pv,
            vec![0; 300 * 200 * 4],
            300,
            200,
            "Title",
            "Comment",
        );
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .with_size(vec2(900.0, 1200.0))
            .with_step_dt(1.0 / 60.0)
            .build_ui_state(|ui, pv: &mut PrintPreview| pv.ui(ui), pv);
        h.run_steps(4);
        let corner = page_corner(&h);
        let title = corner + h.state().items[0].title_rect.center().to_vec2();
        let comment = corner + h.state().items[0].comment_rect.center().to_vec2();
        let click = |h: &mut egui_kittest::Harness<PrintPreview>, pos: Pos2, button| {
            h.hover_at(pos);
            for pressed in [true, false] {
                h.event(egui::Event::PointerButton {
                    pos,
                    button,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                });
                h.run_steps(2);
            }
            h.run_steps(4);
        };
        let (left, right) = (egui::PointerButton::Primary, egui::PointerButton::Secondary);
        let escape = |h: &mut egui_kittest::Harness<PrintPreview>| {
            h.key_press(egui::Key::Escape);
            h.run_steps(4);
        };
        let typed = |h: &mut egui_kittest::Harness<PrintPreview>, text: &str| {
            h.event(egui::Event::Text(text.into()));
            h.run_steps(90);
        };
        let text = |h: &egui_kittest::Harness<PrintPreview>, which| {
            h.state().items[0].text(which).to_owned()
        };

        // A new text, the menu dismissed.
        click(&mut h, title, right);
        escape(&mut h);
        typed(&mut h, "x");
        assert_eq!(text(&h, 0), "xTitle");

        // Paste lands at a new text's start.
        click(&mut h, comment, right);
        h.get_by_label_contains("Paste").click();
        h.run_steps(6);
        h.event(egui::Event::Paste("y".into()));
        h.run_steps(90);
        assert_eq!(text(&h, 1), "yComment");

        // The title's caret and history waited for it.
        click(&mut h, title, right);
        let undo = h.get_by_label_contains("Undo");
        assert!(!undo.accesskit_node().is_disabled());
        escape(&mut h);
        typed(&mut h, "z");
        assert_eq!(text(&h, 0), "xzTitle");

        // So does a selection.
        click(&mut h, title, right);
        h.get_by_label_contains("Select All").click();
        h.run_steps(6);
        click(&mut h, comment, left);
        click(&mut h, title, right);
        let cut = h.get_by_label_contains("Cut");
        assert!(!cut.accesskit_node().is_disabled());
        escape(&mut h);
        typed(&mut h, "new");
        assert_eq!(text(&h, 0), "new");
    }

    /// `QTextDocument` drops its redo stack for a new edit only, so Redo
    /// outlives caret moves; undo and redo leave the caret after the change.
    #[test]
    fn redo_outlives_a_caret_move() {
        use egui_kittest::kittest::{NodeT, Queryable};
        let mut pv = PrintPreview::new();
        pv.view_scale = 1.0;
        pv.open = true;
        add_plot(&mut pv, vec![0; 300 * 200 * 4], 300, 200, "Title", "");
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .with_size(vec2(900.0, 1200.0))
            .with_step_dt(1.0 / 60.0)
            .build_ui_state(|ui, pv: &mut PrintPreview| pv.ui(ui), pv);
        h.run_steps(4);
        let title = page_corner(&h) + h.state().items[0].title_rect.center().to_vec2();
        let right = |h: &mut egui_kittest::Harness<PrintPreview>| {
            h.hover_at(title);
            for pressed in [true, false] {
                h.event(egui::Event::PointerButton {
                    pos: title,
                    button: egui::PointerButton::Secondary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                });
                h.run_steps(2);
            }
            h.run_steps(4);
        };
        let key = |h: &mut egui_kittest::Harness<PrintPreview>, modifiers, key| {
            h.key_press_modifiers(modifiers, key);
            h.run_steps(90);
        };
        let typed = |h: &mut egui_kittest::Harness<PrintPreview>, text: &str| {
            h.event(egui::Event::Text(text.into()));
            h.run_steps(90);
        };
        let none = egui::Modifiers::NONE;
        let command = egui::Modifiers::COMMAND;
        let text = |h: &egui_kittest::Harness<PrintPreview>| h.state().items[0].title.clone();

        right(&mut h);
        key(&mut h, none, egui::Key::Escape);
        typed(&mut h, "ab");
        key(&mut h, command, egui::Key::Z);
        assert_eq!(text(&h), "Title");
        key(&mut h, none, egui::Key::ArrowRight);
        right(&mut h);
        let redo = h.get_by_label_contains("Redo");
        assert!(!redo.accesskit_node().is_disabled());
        key(&mut h, none, egui::Key::Escape);
        key(&mut h, command, egui::Key::Y);
        assert_eq!(text(&h), "abTitle");
        typed(&mut h, "c");
        assert_eq!(text(&h), "abcTitle");

        // A new edit drops it.
        key(&mut h, command, egui::Key::Z);
        assert_eq!(text(&h), "abTitle");
        typed(&mut h, "d");
        key(&mut h, command | egui::Modifiers::SHIFT, egui::Key::Z);
        assert_eq!(text(&h), "abdTitle");
        key(&mut h, command, egui::Key::Z);
        key(&mut h, command | egui::Modifiers::SHIFT, egui::Key::Z);
        assert_eq!(text(&h), "abdTitle");
    }

    /// silx zooms with `view.scale` (PrintPreview.py `_zoomPlus`), so
    /// `QGraphicsView`'s `AnchorViewCenter` keeps the scene point at the
    /// viewport's centre there, also across a zoom where the page fits.
    #[test]
    fn zooming_keeps_the_page_point_at_the_view_centre() {
        let mut pv = PrintPreview::new();
        pv.view_scale = 2.0;
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .build_ui_state(|ui, pv: &mut PrintPreview| pv.ui(ui), pv);
        h.run();
        // `fitInView` centred the page: this is the viewport's centre.
        let centre = page_corner(&h) + h.state().page_size + Vec2::splat(0.5);
        h.hover_at(centre);
        h.event(egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: vec2(-150.0, -250.0),
            phase: egui::TouchPhase::Move,
            modifiers: egui::Modifiers::default(),
            source: egui::MouseWheelSource::Wheel,
        });
        h.run();
        let under_centre = |h: &egui_kittest::Harness<PrintPreview>| {
            ((centre - page_corner(h)) / h.state().view_scale).to_pos2()
        };
        let before = under_centre(&h);
        assert!((before.x - h.state().page_size.x / 2.0).abs() > 20.0);
        let check = |h: &egui_kittest::Harness<PrintPreview>, what: &str| {
            let got = under_centre(h);
            assert!(
                (got - before).length() * h.state().view_scale <= 1.5,
                "{what}: {got:?} {before:?}"
            );
        };
        h.state_mut().zoom_in();
        h.run_steps(8);
        check(&h, "zoom in");
        h.state_mut().zoom_out();
        h.run_steps(8);
        check(&h, "zoom out");
        let scale = h.state().view_scale;
        // The scroll bars come and go: more frames to settle.
        for _ in 0..12 {
            h.state_mut().zoom_out();
            h.run_steps(8);
            assert_eq!(h.state().anchoring, 0, "settled");
        }
        while h.state().view_scale < scale {
            h.state_mut().zoom_in();
            h.run_steps(8);
            assert_eq!(h.state().anchoring, 0, "settled");
        }
        check(&h, "through a fitting zoom");
    }

    /// The handle is a child item (PrintPreview.py:581), so the transform a
    /// resize sets on its parent (PrintPreview.py:682) scales it too: 40 x 40
    /// of the item as placed, however small the item.
    #[test]
    fn the_resize_handle_scales_with_the_item() {
        let mut pv = PrintPreview::new();
        pv.add_image(vec![0; 300 * 20 * 4], 300, 20, "", "", Default::default());
        let min = pv.items[0].rect.min;
        for (size, handle) in [
            (vec2(300.0, 20.0), vec2(40.0, 40.0)),
            (vec2(600.0, 40.0), vec2(80.0, 80.0)),
            (vec2(150.0, 40.0), vec2(20.0, 80.0)),
        ] {
            pv.items[0].rect = Rect::from_min_size(min, size);
            let max = pv.items[0].rect.max + 1.5 * size / pv.items[0].base;
            let inside = max - handle + vec2(1.0, 1.0);
            pv.set_hover(Some(inside));
            assert_eq!(pv.hovered_handle, Some(0), "{size:?}");
            for outside in [vec2(-2.0, 0.0), vec2(0.0, -2.0)] {
                pv.set_hover(Some(inside + outside));
                assert_eq!(pv.hovered_handle, None, "{size:?} {outside:?}");
            }
        }
    }

    /// Handle scene rects grabbed from silx: the child covers the bottom-right
    /// 40 x 40 of the parent's `boundingRect` (PrintPreview.py:576-581), which
    /// is the rect item at (1, 1) (PrintPreview.py:202) or the SVG view box,
    /// plus half the 1 px pen.
    #[test]
    fn the_resize_handle_sits_on_the_bounding_rect() {
        for (layout, min, size, handle) in [
            (
                TextLayout::Pixmap,
                pos2(20.0, 40.0),
                vec2(300.0, 200.0),
                (281.5, 201.5, 40.0),
            ),
            (
                TextLayout::Pixmap,
                pos2(20.0, 40.0),
                vec2(150.0, 100.0),
                (150.75, 120.75, 20.0),
            ),
            (
                TextLayout::Svg,
                pos2(0.0, 0.0),
                vec2(300.0, 200.0),
                (260.5, 160.5, 40.0),
            ),
        ] {
            let mut pv = PrintPreview::new();
            pv.add_image(vec![0; 300 * 200 * 4], 300, 200, "", "", Default::default());
            pv.items[0].layout = layout;
            pv.items[0].rect = Rect::from_min_size(min, size);
            let (x, y, side) = handle;
            let want = Rect::from_min_size(pos2(x, y), Vec2::splat(side));
            assert_eq!(PrintPreview::handle_rect(&pv.items[0]), want);
            // The pointer picks it up past the item's own rect.
            pv.set_hover(Some(want.max - vec2(0.25, 0.25)));
            assert_eq!(pv.hovered_handle, Some(0), "{want:?}");
        }
    }

    /// silx takes the growth ratios against the 301 x 201 `boundingRect`, not
    /// the 300 x 200 pixmap, and scales the item by the smaller
    /// (PrintPreview.py:620-640, 674-682).
    #[test]
    fn a_resize_scales_by_the_bounding_rects_growth() {
        for (keep, delta, size) in [
            (true, vec2(30.1, 100.0), vec2(330.0, 220.0)),
            (true, vec2(100.0, 20.1), vec2(330.0, 220.0)),
            (false, vec2(30.1, 100.5), vec2(330.0, 300.0)),
        ] {
            let mut pv = PrintPreview::new();
            pv.add_image(vec![0; 300 * 200 * 4], 300, 200, "", "", Default::default());
            pv.items[0].keep_ratio = keep;
            pv.begin_drag(PrintPreview::handle_rect(&pv.items[0]).center(), false);
            pv.apply_drag(delta);
            pv.end_drag();
            let got = pv.items[0].rect.size();
            assert!((got - size).length() < 1e-3, "{keep} {delta:?}: {got:?}");
        }
    }

    #[test]
    fn pressing_the_resize_handle_deselects_the_item() {
        // silx _GraphicsResizeRectItem.mousePressEvent calls
        // scene.clearSelection(), so a resized item ends up unselected.
        let mut pv = PrintPreview::new();
        add_plot(&mut pv, vec![0; 16], 2, 2, "", "");
        let rect = pv.items[0].rect;
        pv.begin_drag(rect.center(), false); // select by pressing the body
        let handle = pv.items[0].rect.max - vec2(5.0, 5.0);
        pv.begin_drag(handle, false);
        pv.apply_drag(vec2(20.0, 20.0));
        pv.end_drag();
        assert!(pv.items[0].rect.width() > rect.width(), "item was resized");
        pv.remove_selected();
        assert_eq!(pv.item_count(), 1);
    }

    #[test]
    fn a_printed_page_is_hidden_and_cleared_on_the_next_add() {
        // silx _print hides the dialog and sets _toBeCleared; the next addPixmap
        // (or show) clears the scene first.
        let dir = std::env::temp_dir().join(format!("rsplot_pp_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("page.png");
        let mut pv = PrintPreview::new().with_page_size(8, 8);
        pv.set_open(true);
        add_plot(&mut pv, vec![1, 2, 3, 4], 1, 1, "", "");
        pv.save_page_to(&path).unwrap();
        assert!(path.exists());
        assert!(!pv.is_open(), "printing hides the dialog");
        assert_eq!(pv.item_count(), 1, "items stay until the next use");
        add_plot(&mut pv, vec![5, 6, 7, 8], 1, 1, "", "");
        assert_eq!(pv.item_count(), 1, "the printed item was cleared first");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn reopening_a_printed_page_shows_it_empty() {
        let dir = std::env::temp_dir().join(format!("rsplot_pp2_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut pv = PrintPreview::new().with_page_size(8, 8);
        add_plot(&mut pv, vec![1, 2, 3, 4], 1, 1, "", "");
        pv.save_page_to(&dir.join("p.png")).unwrap();
        pv.set_open(true);
        assert_eq!(pv.item_count(), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn clear_all_and_remove_selected_manage_items() {
        let mut pv = PrintPreview::new();
        add_plot(&mut pv, vec![1, 2, 3, 4], 1, 1, "", "");
        add_plot(&mut pv, vec![5, 6, 7, 8], 1, 1, "", "");
        assert_eq!(pv.item_count(), 2);
        // Click the second item (it sits on top of the first) to select it.
        let p = pv.items[1].rect.center();
        pv.begin_drag(p, false);
        pv.end_drag();
        pv.remove_selected();
        assert_eq!(pv.item_count(), 1);
        assert_eq!(selection(&pv), [false]);
        add_plot(&mut pv, vec![9, 9, 9, 9], 1, 1, "", "");
        pv.clear_all();
        assert_eq!(pv.item_count(), 0);
    }

    fn selection(pv: &PrintPreview) -> Vec<bool> {
        pv.items.iter().map(|it| it.selected).collect()
    }

    /// `QGraphicsScene`'s selection over silx's selectable, movable items
    /// (PrintPreview.py:240-242, 527-534), as probed offscreen: Ctrl toggles
    /// on release, a drag moves every selected item, and Remove takes all of
    /// them.
    #[test]
    fn ctrl_click_selects_several_print_items() {
        use egui_kittest::kittest::Queryable;
        let mut pv = PrintPreview::new();
        pv.view_scale = 0.5;
        for x in [40.0, 400.0] {
            add_plot(&mut pv, vec![0; 16], 2, 2, "", "");
            let it = pv.items.last_mut().unwrap();
            it.rect = Rect::from_min_size(pos2(x, 100.0), vec2(200.0, 100.0));
        }
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .with_size(vec2(900.0, 800.0))
            // A press and its release stay within egui's click duration.
            .with_step_dt(1.0 / 60.0)
            .build_ui_state(|ui, pv: &mut PrintPreview| pv.ui(ui), pv);
        h.run();
        let corner = page_corner(&h);
        let at = |x: f32, y: f32| corner + vec2(x, y) * 0.5;
        let (a, b, empty) = (at(80.0, 130.0), at(440.0, 130.0), at(300.0, 400.0));
        type H<'a> = egui_kittest::Harness<'a, PrintPreview>;
        let button = |h: &mut H, pos: Pos2, pressed: bool, modifiers: egui::Modifiers| {
            h.event(egui::Event::ModifiersChanged(modifiers));
            h.event(egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers,
            });
            h.run();
        };
        let click = |h: &mut H, pos: Pos2, modifiers| {
            h.hover_at(pos);
            h.run();
            button(h, pos, true, modifiers);
            button(h, pos, false, modifiers);
        };
        let drag = |h: &mut H, from: Pos2, by: Vec2, modifiers| {
            h.hover_at(from);
            h.run();
            button(h, from, true, modifiers);
            h.hover_at(from + by);
            h.run();
            button(h, from + by, false, modifiers);
        };
        let corners = |h: &H| {
            h.state()
                .items
                .iter()
                .map(|i| i.rect.min)
                .collect::<Vec<_>>()
        };
        let (none, ctrl) = (egui::Modifiers::NONE, egui::Modifiers::COMMAND);

        click(&mut h, a, none);
        assert_eq!(selection(h.state()), [true, false]);
        click(&mut h, b, ctrl);
        assert_eq!(selection(h.state()), [true, true]);
        click(&mut h, a, ctrl);
        assert_eq!(selection(h.state()), [false, true]);
        click(&mut h, empty, ctrl);
        assert_eq!(selection(h.state()), [false, true]);

        // A Ctrl-drag adds the item and moves the whole selection.
        drag(&mut h, a, vec2(20.0, 10.0), ctrl);
        assert_eq!(selection(h.state()), [true, true]);
        assert_eq!(corners(&h), [pos2(80.0, 120.0), pos2(440.0, 120.0)]);
        // As does a plain drag of a selected one.
        let moved = vec2(20.0, 10.0);
        drag(&mut h, a + moved, moved, none);
        assert_eq!(selection(h.state()), [true, true]);
        assert_eq!(corners(&h), [pos2(120.0, 140.0), pos2(480.0, 140.0)]);
        // A plain click on one of them leaves it alone selected.
        click(&mut h, a + moved * 2.0, none);
        assert_eq!(selection(h.state()), [true, false]);
        // A plain drag of an unselected item takes the selection over.
        drag(&mut h, b + moved * 2.0, moved, none);
        assert_eq!(selection(h.state()), [false, true]);
        assert_eq!(corners(&h), [pos2(120.0, 140.0), pos2(520.0, 160.0)]);

        click(&mut h, a + moved * 2.0, ctrl);
        // A resize handle deselects only its own item while hovered.
        let handle = PrintPreview::handle_rect(&h.state().items[0]).center();
        h.hover_at(at(handle.x, handle.y));
        h.run();
        assert_eq!(selection(h.state()), [false, true]);
        click(&mut h, a + moved * 2.0, ctrl);
        h.get_by_label("Remove").click();
        h.run();
        assert_eq!(h.state().item_count(), 0);
    }

    /// Qt's movable items take the left button only; another button on the
    /// empty page clears the selection unless Ctrl is held (probed offscreen
    /// on silx's scene).
    #[test]
    fn the_right_button_neither_moves_nor_selects_print_items() {
        let mut pv = PrintPreview::new();
        pv.view_scale = 0.5;
        add_plot(&mut pv, vec![0; 16], 2, 2, "", "");
        pv.items[0].rect = Rect::from_min_size(pos2(40.0, 100.0), vec2(200.0, 100.0));
        pv.items[0].selected = true;
        let rect = pv.items[0].rect;
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .with_size(vec2(900.0, 800.0))
            .with_step_dt(1.0 / 60.0)
            .build_ui_state(|ui, pv: &mut PrintPreview| pv.ui(ui), pv);
        h.run();
        let corner = page_corner(&h);
        let at = |x: f32, y: f32| corner + vec2(x, y) * 0.5;
        let (item, empty) = (at(80.0, 130.0), at(300.0, 400.0));
        for button in [egui::PointerButton::Secondary, egui::PointerButton::Middle] {
            let drag = |h: &mut egui_kittest::Harness<PrintPreview>, from: Pos2, modifiers| {
                h.hover_at(from);
                h.run();
                h.event(egui::Event::ModifiersChanged(modifiers));
                for (pos, pressed) in [(from, true), (from + vec2(30.0, 20.0), false)] {
                    h.hover_at(pos);
                    h.event(egui::Event::PointerButton {
                        pos,
                        button,
                        pressed,
                        modifiers,
                    });
                    h.run();
                }
            };
            h.state_mut().items[0].selected = true;
            drag(&mut h, item, egui::Modifiers::NONE);
            assert_eq!(h.state().items[0].rect, rect, "{button:?}");
            assert_eq!(selection(h.state()), [true], "{button:?}");
            drag(&mut h, empty, egui::Modifiers::COMMAND);
            assert_eq!(selection(h.state()), [true], "Ctrl {button:?}");
            drag(&mut h, empty, egui::Modifiers::NONE);
            assert_eq!(selection(h.state()), [false], "{button:?}");
            drag(&mut h, item, egui::Modifiers::NONE);
            assert_eq!(selection(h.state()), [false], "{button:?}");
        }
    }

    /// silx's title and comment are `TextEditorInteraction` text items
    /// (PrintPreview.py:251-264, 331-377): a click puts the caret in the text,
    /// Enter breaks the line, and the item stays where it was placed.
    #[test]
    fn a_click_on_a_page_text_edits_it() {
        let mut pv = PrintPreview::new();
        pv.view_scale = 1.0;
        let pos = CommentPosition::Center;
        pv.add_image(vec![0; 300 * 200 * 4], 300, 200, "Title", "", pos);
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            // Tall enough to show the whole page, unscrolled.
            .with_size(vec2(900.0, 1200.0))
            .with_step_dt(1.0 / 60.0)
            .build_ui_state(|ui, pv: &mut PrintPreview| pv.ui(ui), pv);
        h.run_steps(4);
        let corner = page_corner(&h);
        let click = |h: &mut egui_kittest::Harness<PrintPreview>, at: Pos2| {
            h.hover_at(at);
            for pressed in [true, false] {
                h.event(egui::Event::PointerButton {
                    pos: at,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                });
            }
            h.run_steps(4);
        };
        let typed = |h: &mut egui_kittest::Harness<PrintPreview>, text: &str| {
            h.event(egui::Event::Text(text.into()));
            h.run_steps(2);
        };
        let page = |h: &egui_kittest::Harness<PrintPreview>| h.state().take_page_png().unwrap();
        let (title, comment) = {
            let it = &h.state().items[0];
            (it.title_rect, it.comment_rect)
        };
        let before = page(&h);

        // The caret goes where the click was: before the first letter.
        let start = pos2(title.left() + 4.5, title.center().y);
        click(&mut h, corner + start.to_vec2());
        typed(&mut h, "My ");
        assert_eq!(h.state().items[0].title, "My Title");
        // The document stays where it was placed and grows to the right.
        let grown = h.state().items[0].title_rect;
        assert_eq!(grown.min, title.min);
        assert!(grown.right() > title.right(), "{grown:?} {title:?}");
        assert_ne!(page(&h), before);

        // A click on the empty page ends the editing.
        click(&mut h, corner + vec2(600.0, 500.0));
        typed(&mut h, "x");
        assert_eq!(h.state().items[0].title, "My Title");

        // A blank comment is a line of spaces to click on; Enter breaks it
        // and does not press the dialog's default button.
        click(&mut h, corner + comment.center().to_vec2());
        typed(&mut h, "a");
        h.key_press(egui::Key::Enter);
        h.run_steps(2);
        typed(&mut h, "b");
        assert_eq!(h.state().items[0].comment.trim(), "a\nb");
        assert!(h.state().items[0].comment_rect.height() > comment.height());
        assert_eq!(h.state().items[0].rect.min, pos2(20.0, 40.0));
    }

    #[test]
    fn take_page_png_encodes_a_page_sized_image() {
        let mut pv = PrintPreview::new().with_page_size(16, 24);
        assert_eq!(pv.page_size(), (16, 24));
        add_plot(&mut pv, vec![255, 0, 0, 255], 1, 1, "", "");
        let png = pv.take_page_png().expect("encode page png");
        // Valid PNG signature, and the IHDR width/height (big-endian at fixed
        // offsets 16..24) match the page size.
        assert_eq!(&png[..8], &[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]);
        let w = u32::from_be_bytes([png[16], png[17], png[18], png[19]]);
        let h = u32::from_be_bytes([png[20], png[21], png[22], png[23]]);
        assert_eq!((w, h), (16, 24));
    }

    /// `pv`'s dialog contents rendered at silx's 560x500.
    fn render(mut pv: PrintPreview) -> impl Fn(usize, usize) -> u8 {
        use egui_kittest::wgpu::WgpuTestRenderer;
        let rs = crate::test_util::render_state();
        let mut harness = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .with_size(vec2(560.0, 500.0))
            .with_pixels_per_point(1.0)
            .with_theme(egui::Theme::Light)
            .renderer(WgpuTestRenderer::from_render_state(rs))
            .build_ui(move |ui| {
                let r = ui.ctx().content_rect();
                ui.scope_builder(egui::UiBuilder::new().max_rect(r), |ui| {
                    ui.set_clip_rect(r);
                    ui.painter().rect_filled(r, 0.0, ui.visuals().panel_fill);
                    pv.ui(ui);
                });
            });
        harness
            .ctx
            .set_visuals(crate::widget::palette::fusion_visuals());
        harness.run();
        let img = harness.render().expect("render");
        let red: Vec<u8> = img.pixels().map(|p| p.0[0]).collect();
        move |x, y| red[y * 560 + x]
    }

    /// silx's view is a framed `QGraphicsView` on `Qt.lightGray`; the page is
    /// a white rect item with the default 1-unit black pen, which a view
    /// scaled below 1 draws one pixel wide at that opacity. Values from
    /// silx's grab of an empty A4 dialog.
    #[test]
    fn the_page_sits_centred_and_outlined_on_light_gray() {
        let at = render(PrintPreview::new());
        for (x, want) in [
            (0, 184),
            (1, 192),
            (116, 192),
            (117, 152),
            (118, 255),
            (441, 255),
            (442, 114),
            (443, 192),
        ] {
            let got = at(x, 200);
            assert!(got.abs_diff(want) <= 2, "x {x}: {got} {want}");
        }
        // The pen over white and over light gray: alpha 103, from Qt's
        // `(255 * int(256 * scale)) >> 8`.
        assert_eq!((at(117, 200), at(442, 200)), (152, 114), "the pen");
        assert_eq!(at(300, 25), 184, "the view's frame under the toolbar");
    }

    /// Qt scrolls the view by whole pixels to centre the scene rect, which
    /// includes the page's pen: in silx's grab the pixmap added at (20, 40)
    /// starts on row 37.
    #[test]
    fn the_page_is_scrolled_to_centre_it_with_its_outline() {
        let mut pv = PrintPreview::new();
        let blue = [40, 90, 200, 255].repeat(300 * 200);
        pv.add_image(blue, 300, 200, "", "", Default::default());
        let at = render(pv);
        assert_eq!((at(150, 36), at(150, 37)), (255, 40));
    }

    /// `recalculateContentIndents` (qgraphicsview.cpp:409, :582): the page is
    /// centred unrounded on half the widest viewport and the offset truncated.
    /// Outline columns and grays from silx's grabs a zoom step out and two in.
    #[test]
    fn a_zoomed_page_is_centred_where_qt_puts_it() {
        let mut pv = PrintPreview::new();
        pv.zoom_out();
        let at = render(pv);
        assert_eq!((at(148, 200), at(149, 200), at(150, 200)), (192, 173, 255));
        let mut pv = PrintPreview::new();
        pv.zoom_in();
        pv.zoom_in();
        let at = render(pv);
        assert_eq!((at(44, 200), at(45, 200), at(46, 200)), (192, 105, 255));
    }

    /// The pixels of silx's selection rectangle at two zoomed view scales,
    /// grabbed offscreen: the item rectangle in device pixels, then each side
    /// the pixmap leaves uncovered, `#` black and `.` white.
    #[test]
    fn the_selection_dashes_fall_on_qts_pixels_when_zoomed() {
        let pixels = |r: [f32; 4]| {
            let r = Rect::from_min_max(pos2(r[0], r[1]), pos2(r[2], r[3]));
            let egui::Shape::Mesh(mesh) = selection_outline(r, 1.0, Rect::EVERYTHING) else {
                panic!("a mesh");
            };
            mesh.vertices
                .chunks(4)
                .map(|quad| {
                    let at = (quad[0].pos.x as i32, quad[0].pos.y as i32);
                    let on = quad[0].color == Color32::BLACK;
                    (at, if on { '#' } else { '.' })
                })
                .collect::<std::collections::HashMap<_, _>>()
        };
        let side = |map: &std::collections::HashMap<(i32, i32), char>,
                    at: &dyn Fn(i32) -> (i32, i32),
                    from: i32,
                    n: i32| {
            (from..from + n)
                .map(|i| *map.get(&at(i)).unwrap_or(&' '))
                .collect::<String>()
        };

        // Two zoom-in steps: scale 0.5904.
        let map = pixels([57.39786, 50.205_35, 234.51016, 168.28021]);
        let right = |y| (234, y);
        let bottom = |x| (x, 168);
        assert_eq!(side(&map, &right, 50, 24), "##..####..####..####..##");
        assert_eq!(side(&map, &right, 150, 19), "####..####..####..#");
        assert_eq!(side(&map, &bottom, 57, 24), "####..####..####..####..");
        assert_eq!(side(&map, &bottom, 214, 21), "###..####..####..####");

        // One zoom-out step: scale 0.3280.
        let map = pixels([155.88771, 80.447_42, 254.28343, 146.04456]);
        let left = |y| (155, y);
        let right = |y| (254, y);
        let bottom = |x| (x, 146);
        assert_eq!(side(&map, &left, 82, 22), "####..####..####..####");
        assert_eq!(side(&map, &left, 126, 20), "##..####..####..####");
        assert_eq!(side(&map, &right, 80, 24), "##..####..####..####..##");
        assert_eq!(side(&map, &right, 126, 21), "####..####..####..###");
        assert_eq!(side(&map, &bottom, 157, 22), "####..####..####..####");
        assert_eq!(side(&map, &bottom, 234, 21), ".####..####..####..##");
    }

    /// `qt_graphicsItem_highlightSelected` (qgraphicsitem.cpp:7499): a white
    /// line under a black `DashLine` one pixel wide along the rect item, which
    /// silx sets at (1, 1) under its pixmap child (PrintPreview.py:234), so
    /// only the right and bottom sides show. Dashes from silx's grab.
    #[test]
    fn a_selected_image_shows_qts_selection_rectangle() {
        let mut pv = PrintPreview::new();
        let blue = [40, 90, 200, 255].repeat(300 * 200);
        pv.add_image(blue, 300, 200, "", "", Default::default());
        pv.items[0].selected = true;
        let at = render(pv);
        let dashed = |on: bool| if on { 0 } else { 255 };
        for y in 37..=118 {
            let on = y == 37 || (y >= 40 && (y - 40) % 6 < 4);
            assert_eq!(at(248, y), dashed(on), "right y {y}");
        }
        for x in 126..=248 {
            assert_eq!(at(x, 119), dashed((x - 126) % 6 < 4), "bottom x {x}");
        }
        assert_eq!((at(150, 37), at(150, 118)), (40, 40), "under the image");
    }

    /// `_GraphicsSvgRectItem.paint` (PrintPreview.py:565) renders the SVG
    /// alone, so a selected plot snapshot looks like any other.
    #[test]
    fn a_selected_plot_snapshot_draws_no_outline() {
        let page = |selected| {
            let mut pv = PrintPreview::new();
            let blue = [40, 90, 200, 255].repeat(300 * 200);
            add_plot(&mut pv, blue, 300, 200, "", "");
            pv.items[0].selected = selected;
            let at = render(pv);
            // The view, between the toolbar and the status bar.
            (30..470)
                .flat_map(|y| (0..560).map(move |x| (x, y)))
                .map(|(x, y)| at(x, y))
                .collect::<Vec<_>>()
        };
        let (plain, selected) = (page(false), page(true));
        let differing = plain.iter().zip(&selected).filter(|(a, b)| a != b).count();
        assert_eq!(differing, 0);
    }

    /// The first push button of a `QDialog` opens focused as its default
    /// button: silx's Hide has the darkened highlight outline.
    #[test]
    fn hide_opens_as_the_dialog_default_button() {
        let at = render(PrintPreview::new());
        let (hide, clear) = (at(40, 0), at(200, 0));
        assert!(hide < 80 && clear > 150, "{hide} {clear}");
    }

    /// The status bar's `QSizeGrip`: Fusion's `CE_SizeGrip` dots in the
    /// 17 px corner (qfusionstyle.cpp:909, 2734), values from silx's grab.
    /// Dragging it resizes the window.
    #[test]
    fn the_status_bar_ends_in_a_fusion_size_grip() {
        let at = render(PrintPreview::new());
        for (x, y) in [(557, 488), (554, 491), (548, 497), (557, 497)] {
            let dot = [at(x, y), at(x + 1, y), at(x, y + 1), at(x + 1, y + 1)];
            for (got, want) in dot.into_iter().zip([187, 245, 245, 245]) {
                assert!(got.abs_diff(want) <= 1, "({x}, {y}): {dot:?}");
            }
        }
        for (x, y) in [(545, 497), (554, 488), (557, 485), (550, 497)] {
            assert_eq!(at(x, y), 239, "({x}, {y})");
        }

        let mut pv = PrintPreview::new();
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .with_size(vec2(576.0, 516.0))
            .build_ui(|ui| pv.ui(ui));
        h.ctx.set_embed_viewports(false);
        h.run();
        let grip = h.ctx.content_rect().max - vec2(16.0, 16.0);
        h.drag_at(grip);
        // The press frame starts the drag.
        h.step();
        let resize = egui::ViewportCommand::BeginResize(egui::ResizeDirection::SouthEast);
        let sent = h.output().viewport_output.values();
        assert!(sent.flat_map(|v| &v.commands).any(|c| *c == resize));
    }

    /// silx `_buildStatusBar`: a 22 px `QStatusBar` under the view, its label
    /// at (2, 3) naming the output file.
    #[test]
    fn the_status_bar_names_the_saved_file() {
        use egui_kittest::kittest::Queryable;
        let at = render(PrintPreview::new());
        assert_eq!((at(300, 477), at(300, 478), at(300, 499)), (184, 239, 239));

        let path = std::env::temp_dir().join(format!("rsplot-preview-{}.png", std::process::id()));
        let mut pv = PrintPreview::new();
        pv.save_page_to(&path).expect("save");
        std::fs::remove_file(&path).expect("remove");
        let area = std::cell::Cell::new(Rect::NOTHING);
        let h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .with_size(vec2(576.0, 516.0))
            .build_ui(|ui| {
                area.set(ui.max_rect());
                pv.ui(ui);
            });
        let label = h.get_by_label(&format!("File:{}", path.display())).rect();
        assert_eq!(label.min, area.get().left_bottom() + vec2(2.0, -19.0));
    }

    /// silx `setOutputFileName` (PrintPreview.py:435) names the file without
    /// writing it; `_updateTargetLabel` shows it as "File:<name>".
    #[test]
    fn naming_the_output_file_shows_it_in_the_status_bar_without_writing() {
        use egui_kittest::kittest::Queryable;
        let path = std::env::temp_dir().join(format!("rsplot-named-{}.pdf", std::process::id()));
        let mut pv = PrintPreview::new();
        pv.set_output_file_name(&path);
        let h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .with_size(vec2(576.0, 516.0))
            .build_ui(|ui| pv.ui(ui));
        h.get_by_label(&format!("File:{}", path.display()));
        assert!(!path.exists());
    }

    /// silx `_updatePrinter` fits the page in the `QGraphicsView` it has just
    /// made, still 640x480: a 624x464 viewport less `fitInView`'s 2 px
    /// margin. Offscreen silx at A4: scale 0.40998 for a 793x1122 page.
    #[test]
    fn a_new_page_is_fitted_as_silx_fit_in_view() {
        let mut pv = PrintPreview::new();
        assert!(
            (pv.view_scale - 0.409_982).abs() < 1e-5,
            "{}",
            pv.view_scale
        );
        pv.zoom_in();
        pv.set_page_size(1122, 793);
        assert!((pv.view_scale - 620.0 / 1122.0).abs() < 1e-5);
        assert_eq!(PrintPreview::new().view_scale, 460.0 / 1122.0);
    }

    /// silx `_zoomPlus`/`_zoomMinus` set no limit (PrintPreview.py:495-503):
    /// offscreen, 100 presses either way take effect.
    #[test]
    fn zoom_has_no_limit_short_of_f32() {
        let fit = PrintPreview::new().view_scale;
        for (step, factor) in [
            (PrintPreview::zoom_in as fn(&mut PrintPreview), 1.2f32),
            (PrintPreview::zoom_out, 0.8),
        ] {
            let mut pv = PrintPreview::new();
            for _ in 0..30 {
                step(&mut pv);
            }
            let want = fit * factor.powi(30);
            assert!((pv.view_scale / want - 1.0).abs() < 1e-4, "{factor}");
            for _ in 0..1000 {
                step(&mut pv);
            }
            assert!(pv.view_scale.is_normal(), "{factor}: {}", pv.view_scale);
        }
    }

    /// A page far larger than the view draws what is in sight: the texts' glyphs
    /// and the selection dashes do not grow with the zoom.
    #[test]
    fn a_far_zoomed_page_draws_only_what_is_in_sight() {
        for presses in [20, 1000] {
            let mut pv = PrintPreview::new();
            let blue = [40, 90, 200, 255].repeat(300 * 200);
            pv.add_image(blue, 300, 200, "Title", "Comment", CommentPosition::Center);
            pv.items[0].selected = true;
            for _ in 0..presses {
                pv.zoom_in();
            }
            let mut h = egui_kittest::Harness::builder()
                .with_accessibility_check(false)
                .build_ui(|ui| pv.ui(ui));
            h.run_steps(4);
            let vertices: usize = h
                .output()
                .shapes
                .iter()
                .map(|s| match &s.shape {
                    egui::Shape::Mesh(mesh) => mesh.vertices.len(),
                    _ => 0,
                })
                .sum();
            assert!(vertices < 20_000, "{presses}: {vertices}");
        }
    }

    #[test]
    fn show_open_renders_the_page_without_panic() {
        // Exercises the full render path (texture upload + painter + interaction)
        // headlessly, like print_dialog's render test.
        let ctx = egui::Context::default();
        let mut pv = PrintPreview::new();
        pv.set_open(true);
        add_plot(&mut pv, vec![10, 20, 30, 255], 1, 1, "title", "comment");
        let _ = ctx.run_headless(egui::RawInput::default(), |ui| {
            pv.show(ui.ctx());
        });
        assert!(pv.is_open());
        assert_eq!(pv.item_count(), 1);
    }

    #[test]
    fn show_closed_is_a_noop() {
        let ctx = egui::Context::default();
        let mut pv = PrintPreview::new();
        let _ = ctx.run_headless(egui::RawInput::default(), |ui| {
            pv.show(ui.ctx());
        });
        assert!(!pv.is_open());
    }

    #[test]
    fn page_setup_presets_at_96_dpi_and_orientation() {
        // QPageSize::sizePixels floors the point size scaled to 96 dpi.
        assert_eq!(PagePreset::A4.size_px(false), (793, 1122));
        assert_eq!(PagePreset::A4.size_px(true), (1122, 793));
        assert_eq!(PagePreset::Letter.size_px(false), (816, 1056));
        assert_eq!(PagePreset::A3.size_px(false), (1122, 1588));
        assert_eq!(PagePreset::Legal.size_px(false), (816, 1344));
    }

    /// The page size combo of the `QPrintDialog` silx opens, offscreen: 118
    /// entries from "Letter / ANSI A" to "Envelope PRC 10", "Custom" 32nd.
    #[test]
    fn the_page_presets_are_qpagesizes_in_combo_order() {
        let all = PagePreset::ALL;
        assert_eq!(all.len(), 117);
        let at = |i: usize| (all[i].label(), all[i].size_px(false));
        assert_eq!(at(0), ("Letter / ANSI A", (816, 1056)));
        assert_eq!(at(7), ("A4", (793, 1122)));
        assert_eq!(at(29), ("Ledger / ANSI B", (1632, 1056)));
        assert_eq!(at(31), ("A3 Extra", (1217, 1682)));
        assert_eq!(all[PagePreset::BEFORE_CUSTOM - 1], PagePreset::Tabloid);
        assert_eq!(at(116), ("Envelope PRC 10", (1224, 1730)));
        // The inches a custom size starts from: A4's are its definition's, not
        // its 595 pt over 72.
        assert_eq!(PagePreset::A4.inches(), [8.27, 11.69]);
    }

    #[test]
    fn set_page_size_keeps_items_and_replaces_the_page() {
        let mut pv = PrintPreview::new();
        add_plot(&mut pv, vec![255; 16], 2, 2, "t", "c");
        pv.set_page_size(1122, 793);
        assert_eq!(pv.page_size(), (1122, 793));
        assert_eq!(pv.item_count(), 1);
        pv.set_page_size(0, 0);
        assert_eq!(pv.page_size(), (1, 1));
    }

    /// silx `_buildToolbar` (PrintPreview.py): 80x25 push buttons without
    /// spacing, Hide, Print, Clear All, Remove, Setup, a stretch, Zoom +/-.
    #[test]
    fn the_toolbar_is_silx_row_of_push_buttons() {
        use egui_kittest::kittest::Queryable;
        let mut pv = PrintPreview::new();
        let area = std::cell::Cell::new(Rect::NOTHING);
        let h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            // silx's 560 px dialog inside the harness's 8 px margin.
            .with_size(vec2(576.0, 516.0))
            .build_ui(|ui| {
                area.set(ui.max_rect());
                pv.ui(ui);
            });
        let origin = area.get().min;
        let right = area.get().width();
        for (label, x) in [
            ("Hide", 0.0),
            ("Print", 80.0),
            ("Clear All", 160.0),
            ("Remove", 240.0),
            ("Setup", 320.0),
            ("Zoom +", right - 160.0),
            ("Zoom -", right - 80.0),
        ] {
            assert_eq!(
                h.get_by_label(label).rect(),
                Rect::from_min_size(origin + vec2(x, 0.0), vec2(80.0, 25.0)),
                "{label}"
            );
        }
    }

    /// silx never disables Remove: without a selection it does nothing.
    #[test]
    fn remove_is_enabled_without_a_selection() {
        use egui_kittest::kittest::{NodeT, Queryable};
        let mut pv = PrintPreview::new();
        add_plot(&mut pv, vec![255; 16], 2, 2, "t", "c");
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .build_ui(|ui| pv.ui(ui));
        assert!(!h.get_by_label("Remove").accesskit_node().is_disabled());
        h.get_by_label("Remove").click();
        h.run();
        drop(h);
        assert_eq!(pv.item_count(), 1);
    }

    /// A preview in a harness large enough for the print dialog in it.
    fn setup_harness() -> egui_kittest::Harness<'static, PrintPreview> {
        let mut pv = PrintPreview::new();
        pv.set_open(true);
        add_plot(&mut pv, vec![255; 16], 2, 2, "t", "c");
        egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .with_size(vec2(700.0, 800.0))
            .with_max_steps(60)
            .build_ui_state(|ui, pv: &mut PrintPreview| pv.ui(ui), pv)
    }

    /// silx `setup` opens a `QPrintDialog`; rsplot prints only to a file.
    #[test]
    fn setup_opens_the_print_dialog_and_cancel_changes_nothing() {
        use egui::accesskit::Role;
        use egui_kittest::kittest::Queryable;
        let mut h = setup_harness();
        h.get_by_label("Setup").click();
        h.run();
        for label in ["Local file", "Write PDF file"] {
            h.get_by_role_and_label(Role::Label, label);
        }
        open_properties(&mut h);
        for label in ["Page size:", "Margins"] {
            h.get_by_role_and_label(Role::Label, label);
        }
        for margin in ["top margin", "left margin", "right margin", "bottom margin"] {
            h.get_by_role_and_label(Role::SpinButton, margin);
        }
        h.get_by_label("Landscape").click();
        h.run();
        h.get_by_label("OK").click();
        h.run();
        assert_eq!(h.state().page_size(), (793, 1122), "before Print");
        h.get_by_label("Cancel").click();
        h.run();
        assert!(h.query_by_label("Local file").is_none());
        assert_eq!(h.state().page_size(), (793, 1122));
        assert!(h.query_by_label_contains("File:").is_none());
        // Reopened, the dialog shows the printer as it was.
        h.get_by_label("Setup").click();
        h.run();
        dialog_print(&h).click();
        h.run();
        assert_eq!(h.state().page_size(), (793, 1122));
    }

    #[test]
    fn the_print_dialog_sets_the_page_and_the_output_file() {
        use egui_kittest::kittest::Queryable;
        let mut h = setup_harness();
        h.state_mut().items[0].selected = true;
        h.get_by_label("Setup").click();
        h.run();
        open_properties(&mut h);
        h.get_by_label("Landscape").click();
        h.run();
        h.get_by_label("OK").click();
        h.run();
        h.get_by_label("Keep aspect").click();
        h.run();
        dialog_print(&h).click();
        h.run();
        assert!(!h.state().items[0].keep_ratio);
        assert!(h.query_by_label("Local file").is_none());
        assert_eq!(h.state().page_size(), (1122, 793));
        h.get_by_label_contains("print.pdf");
        assert!(h.state().is_open());
        assert_eq!(h.state().item_count(), 1);
    }

    #[test]
    fn a_pdf_output_file_is_written_at_the_paper_size() {
        let mut pv = PrintPreview::new();
        add_plot(&mut pv, vec![255; 16], 2, 2, "t", "c");
        let path = std::env::temp_dir().join(format!("rsplot-page-{}.PDF", std::process::id()));
        pv.save_page_to(&path).expect("write the page");
        let pdf = std::fs::read(&path).expect("read it back");
        std::fs::remove_file(&path).expect("remove it");
        assert!(pdf.starts_with(b"%PDF-1.4\n"));
        let text = String::from_utf8_lossy(&pdf);
        assert!(text.contains("/MediaBox [0 0 595 842]"));
        assert!(text.contains("/Width 793 /Height 1122"));
    }

    /// `setupPrinter` gives a PDF printer the dialog's colour mode on "Print"
    /// alone, and Qt writes a gray one's page in `qGray` levels.
    #[test]
    fn a_grayscale_printer_writes_the_page_in_qgray() {
        use egui::accesskit::Role;
        use egui_kittest::kittest::Queryable;
        let mut h = setup_harness();
        add_plot(h.state_mut(), [255, 0, 0, 255].repeat(4), 2, 2, "", "");
        for accept in [false, true] {
            h.get_by_label("Setup").click();
            h.run();
            if !accept {
                h.get_by_label("Options >>").click();
                h.run();
                h.get_by_role_and_label(Role::Tab, "Options").click();
                h.run();
                h.get_by_label("Grayscale").click();
                h.run();
                h.get_by_label("Cancel").click();
            } else {
                dialog_print(&h).click();
            }
            h.run();
            let pdf = String::from_utf8(h.state().page_pdf()).expect("an ASCII PDF");
            let (_, stream) = pdf.split_once("stream\n").expect("the image");
            let (hex, _) = stream.split_once('>').expect("its end");
            let hex: Vec<u8> = hex.bytes().filter(u8::is_ascii_hexdigit).collect();
            // qpdf.cpp:2616-2622: a gray image is one byte a pixel in `DeviceGray`.
            let space = if accept { "/DeviceGray" } else { "/DeviceRGB" };
            assert!(pdf.contains(&format!("/ColorSpace {space}")), "{space}");
            let (size, color): (usize, &[u8]) = if accept { (2, b"57") } else { (6, b"FF0000") };
            assert!(hex.chunks(size).any(|p| p == color), "accepted: {accept}");
            assert_eq!(hex.len() % size, 0);
        }
        let png = h.state().take_page_png().expect("encode the page");
        let mut reader = png::Decoder::new(std::io::Cursor::new(png))
            .read_info()
            .expect("a PNG");
        let mut page = vec![0; reader.output_buffer_size().expect("a size")];
        reader.next_frame(&mut page).expect("its pixels");
        assert!(page.chunks(4).any(|p| p == [255, 0, 0, 255]));
    }

    /// silx `_print` renders to the printer, whose format its choice sets:
    /// "Print to File (PDF)" writes a PDF under any name, with no file dialog.
    #[test]
    fn print_writes_the_printers_file_as_pdf_whatever_its_name() {
        use egui_kittest::kittest::Queryable;
        let path = std::env::temp_dir().join(format!("rsplot-print-{}.v2", std::process::id()));
        let mut h = setup_harness();
        h.state_mut().output_file = Some(path.clone());
        h.run();
        h.get_by_label("Print").click();
        h.run();
        let page = std::fs::read(&path).expect("the printed file");
        std::fs::remove_file(&path).expect("remove it");
        assert!(page.starts_with(b"%PDF-1.4\n"));
        assert!(!h.state().is_open());
    }

    /// silx `_print`: "If the printer is not setup, do it first."
    #[test]
    fn print_without_a_printer_sets_it_up_first() {
        use egui_kittest::kittest::Queryable;
        let mut h = setup_harness();
        h.get_by_label("Print").click();
        h.run();
        h.get_by_label("Local file");
        h.get_by_label("Cancel").click();
        h.run();
        assert!(h.state().is_open());
        // Cancelled, a later Setup does not print.
        h.get_by_label("Setup").click();
        h.run();
        dialog_print(&h).click();
        h.run();
        assert!(h.state().is_open());
    }

    /// silx keeps one `QPrintDialog`, so what its widgets were left at is there
    /// again, accepted or not; `updateWidgets` takes the range from the printer.
    #[test]
    fn the_print_dialog_reopens_as_it_was_left() {
        use egui_kittest::kittest::{NodeT, Queryable};
        let mut h = setup_harness();
        for label in [
            "Setup",
            "Options >>",
            "Reverse",
            "Pages from",
            "Cancel",
            "Setup",
        ] {
            if label == "Pages from" {
                h.get_by_role_and_label(egui::accesskit::Role::RadioButton, label)
                    .click();
            } else {
                h.get_by_label(label).click();
            }
            h.run();
        }
        let checked = |label| {
            let node = h.get_by_role_and_label(egui::accesskit::Role::CheckBox, label);
            node.accesskit_node().toggled() == Some(egui::accesskit::Toggled::True)
        };
        assert!(checked("Reverse") && checked("Collate"));
        let all = h.get_by_role_and_label(egui::accesskit::Role::RadioButton, "Print all");
        assert_eq!(
            all.accesskit_node().toggled(),
            Some(egui::accesskit::Toggled::True)
        );
    }

    fn open_properties(h: &mut egui_kittest::Harness<'static, PrintPreview>) {
        use egui_kittest::kittest::Queryable;
        h.get_by_label("Properties").click();
        h.run();
    }

    /// silx `setup` calls `setFullPage(True)` on an accepted printer, and
    /// `QPageSetupWidget::updateWidget` then bounds no margin by the page.
    #[test]
    fn an_accepted_setup_leaves_the_margins_unbounded_by_the_page() {
        use egui::accesskit::Role;
        use egui_kittest::kittest::{NodeT, Queryable};
        let top_max = |h: &mut egui_kittest::Harness<'static, PrintPreview>| {
            h.get_by_label("Setup").click();
            h.run();
            open_properties(h);
            let spin = h.get_by_role_and_label(Role::SpinButton, "top margin");
            spin.accesskit_node().max_numeric_value()
        };
        let mut h = setup_harness();
        let path = std::env::temp_dir().join(format!("rsplot-full-{}", std::process::id()));
        h.state_mut().output_file = Some(path);
        assert!(top_max(&mut h).is_some_and(|max| max < 1000.0));
        h.key_press(egui::Key::Escape);
        h.run();
        dialog_print(&h).click();
        h.run();
        // `QDoubleSpinBox::setMaximum` rounds 9999.9999 to its 2 decimals (qspinbox.cpp:839-845).
        assert_eq!(top_max(&mut h), Some(10000.0));
    }

    /// The print dialog's "Print", below the toolbar's.
    fn dialog_print<'h>(
        h: &'h egui_kittest::Harness<'static, PrintPreview>,
    ) -> egui_kittest::Node<'h> {
        use egui::accesskit::Role;
        use egui_kittest::kittest::Queryable;
        h.get_all_by_role_and_label(Role::Button, "Print")
            .max_by(|a, b| a.rect().top().total_cmp(&b.rect().top()))
            .expect("a Print button")
    }

    /// silx `_buildToolbar`: a "Hide" button (tooltip "Hide print preview
    /// dialog") closes the preview without clearing it.
    #[test]
    fn hide_button_closes_the_preview_and_keeps_its_items() {
        use egui_kittest::kittest::Queryable;
        let mut pv = PrintPreview::new();
        add_plot(&mut pv, vec![255; 16], 2, 2, "t", "c");
        pv.set_open(true);
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .build_ui(|ui| pv.ui(ui));
        h.get_by_label("Hide").click();
        h.run();
        drop(h);
        assert!(!pv.is_open());
        assert_eq!(pv.item_count(), 1);
    }

    #[test]
    fn escape_hides_the_preview_once_its_print_dialog_is_closed() {
        use egui_kittest::kittest::Queryable;
        let mut h = setup_harness();
        h.get_by_label("Setup").click();
        h.run();
        h.key_press(egui::Key::Escape);
        h.run();
        assert!(h.query_by_label("Local file").is_none());
        assert!(h.state().is_open());
        h.key_press(egui::Key::Escape);
        h.run();
        assert!(!h.state().is_open());
    }

    #[test]
    fn enter_presses_hide_unless_another_button_has_the_focus() {
        use egui_kittest::kittest::Queryable;
        let mut pv = PrintPreview::new();
        pv.set_open(true);
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .build_ui_state(|ui, pv: &mut PrintPreview| pv.ui(ui), pv);
        let scale = h.state().view_scale;
        h.get_by_label("Zoom +").focus();
        h.run();
        h.key_press(egui::Key::Enter);
        // The zoom repaints until the view is anchored.
        h.run_steps(4);
        assert!(h.state().view_scale > scale);
        assert!(h.state().is_open());
        let focused = h.ctx.memory(|m| m.focused()).unwrap();
        h.ctx.memory_mut(|m| m.surrender_focus(focused));
        h.run();
        h.key_press(egui::Key::Enter);
        h.run();
        assert!(!h.state().is_open());
    }

    #[test]
    fn a_page_that_cannot_be_saved_says_so_and_keeps_the_preview() {
        use egui_kittest::kittest::Queryable;
        let mut pv = PrintPreview::new();
        pv.set_open(true);
        add_plot(&mut pv, vec![9, 9, 9, 9], 1, 1, "", "");
        let missing = std::env::temp_dir().join(format!("rsplot-no-dir-{}", std::process::id()));
        pv.save_page_reporting(&missing.join("page.png"));
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .build_ui_state(|ui, pv: &mut PrintPreview| pv.ui(ui), pv);
        h.get_by_label("ERROR");
        h.get_by_label_contains("Printing problem:");
        h.key_press(egui::Key::Escape);
        h.run();
        assert!(h.query_by_label("ERROR").is_none());
        assert!(h.state().is_open());
        assert_eq!(h.state().item_count(), 1);
    }
}
