//! Shared item vocabulary used by both the GPU data layer and the egui overlay
//! layer: line stroke styles, curve symbols, filled-curve baselines, and error
//! bars.
//!
//! These types live in `core` (not `render`) so the `core::Plot` model — which
//! stores overlay items (markers, shapes) carrying a [`LineStyle`] — and the
//! backend API can name curve styling without `core` depending on `render`
//! (`doc/design.md` §9 `core/items.rs`).

use crate::core::curve_pick::scale_array;
use crate::core::transform::Scale;

/// Line stroke style (silx `linestyle`). Dash lengths are silx's: the named
/// styles are lengths in points (`--` 3.7/1.6, `-.` 6.4/1.6/1/1.6, `:` 1/1.65)
/// multiplied by the line width, and a [`LineStyle::Custom`] pattern is scaled
/// the same way (`BackendOpenGL.py:898-924`, `GLPlotCurve.py:425-431`); there is
/// no minimum width. `LineStyle::dash_lengths` is the single source of the
/// pattern for both the GPU curve and the egui painter paths.
#[derive(Clone, Debug, PartialEq)]
pub enum LineStyle {
    /// No line drawn (markers only, if any). silx `' '` / `''`.
    None,
    /// Continuous line. silx `'-'`.
    Solid,
    /// Dashed line. silx `'--'`.
    Dashed,
    /// Dash-dot line. silx `'-.'`.
    DashDot,
    /// Dotted line. silx `':'`.
    Dotted,
    /// Custom dash pattern: alternating on/off lengths (`on, off, on, off`), with
    /// `offset` the starting phase. silx `(offset, (dash pattern))`.
    Custom { offset: f32, pattern: Vec<f32> },
}

impl LineStyle {
    /// The style for a silx line-style string (`LineMixIn._SUPPORTED_LINESTYLE`:
    /// `""` and `" "` no line, `"-"`, `"--"`, `"-."`, `":"`), or `None` if
    /// unsupported.
    pub fn from_code(code: &str) -> Option<LineStyle> {
        Some(match code {
            "" | " " => LineStyle::None,
            "-" => LineStyle::Solid,
            "--" => LineStyle::Dashed,
            "-." => LineStyle::DashDot,
            ":" => LineStyle::Dotted,
            _ => return None,
        })
    }

    /// The silx string of a constant style, or `None` for [`LineStyle::Custom`].
    pub fn code_str(&self) -> Option<&'static str> {
        match self {
            LineStyle::None => Some(" "),
            LineStyle::Solid => Some("-"),
            LineStyle::Dashed => Some("--"),
            LineStyle::DashDot => Some("-."),
            LineStyle::Dotted => Some(":"),
            LineStyle::Custom { .. } => None,
        }
    }

    /// silx `LineMixIn.isValidLineStyle`: a constant style, or a custom pattern
    /// of none, two or four dash lengths.
    pub fn is_valid(&self) -> bool {
        match self {
            LineStyle::Custom { pattern, .. } => matches!(pattern.len(), 0 | 2 | 4),
            _ => true,
        }
    }

    /// Whether this style draws a line at all (false only for [`LineStyle::None`]).
    pub(crate) fn draws_line(&self) -> bool {
        !matches!(self, LineStyle::None)
    }

    /// silx's dash pattern scaled to pixels: `(offset, [on, off, on, off])`, or
    /// `None` for a solid or undashed line. `unit_px` is the line width in the
    /// caller's pixels (`width / 72 * dpi`, `GLPlotCurve.py:425`): logical px on
    /// the painter path, framebuffer px (times `pixels_per_point`) on the GPU path.
    /// A 2-length custom pattern is doubled; at most four lengths are used.
    pub(crate) fn dash_lengths(&self, unit_px: f32) -> Option<(f32, [f32; 4])> {
        let (offset, pattern): (f32, [f32; 4]) = match self {
            LineStyle::None | LineStyle::Solid => return None,
            LineStyle::Dashed => (0.0, [3.7, 1.6, 3.7, 1.6]),
            LineStyle::DashDot => (0.0, [6.4, 1.6, 1.0, 1.6]),
            LineStyle::Dotted => (0.0, [1.0, 1.65, 1.0, 1.65]),
            LineStyle::Custom { offset, pattern } => {
                let g = |i: usize| pattern.get(i).copied().unwrap_or(0.0);
                let p = if pattern.len() == 2 {
                    [g(0), g(1), g(0), g(1)]
                } else {
                    [g(0), g(1), g(2), g(3)]
                };
                (*offset, p)
            }
        };
        // No on-length or no off-length (or an empty period) is just a solid line.
        let on = pattern[0] + pattern[2];
        let off = pattern[1] + pattern[3];
        if on <= 0.0 || off <= 0.0 {
            return None;
        }
        Some((offset * unit_px, pattern.map(|v| v * unit_px)))
    }

    /// Dash and gap lengths plus the phase offset for egui's
    /// [`egui::Shape::dashed_line_with_offset`], or `None` for a solid (un-dashed)
    /// line: [`Self::dash_lengths`] split into the arrays egui cycles. `width` is
    /// the line width in logical px.
    pub(crate) fn painter_dashes(&self, width: f32) -> Option<(Vec<f32>, Vec<f32>, f32)> {
        let (offset, p) = self.dash_lengths(width)?;
        // A second on/off pair with no length is dropped so egui sees no zero spans.
        if p[2] + p[3] > 0.0 {
            Some((vec![p[0], p[2]], vec![p[1], p[3]], offset))
        } else {
            Some((vec![p[0]], vec![p[1]], offset))
        }
    }
}

/// Default symbol size in points of curves, scatters and the symbol toolbar
/// (silx `config.DEFAULT_PLOT_SYMBOL_SIZE`).
pub const DEFAULT_PLOT_SYMBOL_SIZE: f32 = 6.0;

/// Marker symbol drawn at each curve vertex (silx `addCurve` `symbol`). The
/// catalog mirrors silx's full GL-backend symbol set (`silx.gui.plot.items.core`
/// `SymbolMixIn._SUPPORTED_SYMBOLS`), including the `'♥'` [`Symbol::Heart`]
/// glyph; [`Symbol::Triangle`] is an egui extra silx has no code for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Symbol {
    /// Circle marker. silx `'o'`.
    Circle,
    /// Square marker. silx `'s'`.
    Square,
    /// Diagonal "x" marker. silx `'x'`.
    Cross,
    /// Upright "+" marker. silx `'+'`.
    Plus,
    /// Upward-pointing triangle marker (egui extra; not a silx symbol).
    Triangle,
    /// Diamond (rotated square) marker. silx `'d'`.
    Diamond,
    /// Small filled circle. silx `'.'`.
    Point,
    /// Single-pixel square. silx `','`.
    Pixel,
    /// Vertical line stroke. silx `'|'`.
    VerticalLine,
    /// Horizontal line stroke. silx `'_'`.
    HorizontalLine,
    /// Leftward (left half) tick stroke. silx `'tickleft'`.
    TickLeft,
    /// Rightward (right half) tick stroke. silx `'tickright'`.
    TickRight,
    /// Upward (top half) tick stroke. silx `'tickup'`.
    TickUp,
    /// Downward (bottom half) tick stroke. silx `'tickdown'`.
    TickDown,
    /// Left-pointing open caret. silx `'caretleft'`.
    CaretLeft,
    /// Right-pointing open caret. silx `'caretright'`.
    CaretRight,
    /// Up-pointing open caret. silx `'caretup'`.
    CaretUp,
    /// Down-pointing open caret. silx `'caretdown'`.
    CaretDown,
    /// Heart glyph. silx `'♥'` (U+2665).
    Heart,
}

/// silx's fallback when there is no screen (`OpenGLWidget.getDotsPerInch`,
/// `96 * devicePixelRatio`), in logical pixels.
pub(crate) const DEFAULT_DOTS_PER_INCH: f32 = 96.0;

#[derive(Clone, Copy)]
struct DotsPerInch(f32);

/// Set the plot DPI of the plots drawn in `ctx`: the logical pixels (egui
/// points) per inch of the screen they are shown on. silx reads it per widget
/// from its screen's `physicalDotsPerInch` (`OpenGLWidget.py:354`), and sizes
/// in points (`size / 72 * dpi`: text, line widths, symbols) and the tick
/// count (`1.3 * length / dpi`) both follow it. egui cannot see a monitor's
/// physical size, so the host sets it; the default is 96. As silx, a value
/// below 55 is taken as 72 and one above 1000 as 96. For a screen of
/// `width_px` over `width_mm`, pass `width_px / (width_mm / 25.4)` divided by
/// `pixels_per_point`.
pub fn set_dots_per_inch(ctx: &egui::Context, dpi: f32) {
    let dpi = if dpi < 55.0 {
        72.0
    } else if dpi > 1000.0 {
        96.0
    } else {
        dpi
    };
    ctx.data_mut(|d| d.insert_temp(egui::Id::NULL, DotsPerInch(dpi)));
}

/// The plot DPI [`set_dots_per_inch`] set on `ctx` (96 until it is called).
pub fn dots_per_inch(ctx: &egui::Context) -> f32 {
    ctx.data(|d| d.get_temp::<DotsPerInch>(egui::Id::NULL))
        .map_or(DEFAULT_DOTS_PER_INCH, |d| d.0)
}

/// Convert a size in points to logical pixels at `dpi` (silx `size / 72 * dpi`).
pub(crate) fn points_to_px(points: f32, dpi: f32) -> f32 {
    points / 72.0 * dpi
}

impl Symbol {
    /// Shader symbol code (must match the `switch` in `markers.wgsl`).
    pub(crate) fn code(self) -> u32 {
        match self {
            Symbol::Circle => 0,
            Symbol::Square => 1,
            Symbol::Cross => 2,
            Symbol::Plus => 3,
            Symbol::Triangle => 4,
            Symbol::Diamond => 5,
            Symbol::Point => 6,
            Symbol::Pixel => 7,
            Symbol::VerticalLine => 8,
            Symbol::HorizontalLine => 9,
            Symbol::TickLeft => 10,
            Symbol::TickRight => 11,
            Symbol::TickUp => 12,
            Symbol::TickDown => 13,
            Symbol::CaretLeft => 14,
            Symbol::CaretRight => 15,
            Symbol::CaretUp => 16,
            Symbol::CaretDown => 17,
            Symbol::Heart => 18,
        }
    }

    /// The logical-pixel size (full extent) this symbol is drawn at, given the
    /// requested `marker_size` **in points**. Mirrors silx
    /// `GLPlotCurve.SymbolPoints.render` (GLPlotCurve.py:891-897): the per-symbol
    /// override first, then [`points_to_px`]:
    ///
    /// - [`Symbol::Pixel`] is a 1 pt symbol.
    /// - [`Symbol::Point`] shrinks to `ceil(0.5 * size) + 1` pt, the small dot
    ///   matplotlib draws for `'.'`.
    /// - The 1-px strokes ([`Symbol::Plus`], the lines, and the ticks) round the
    ///   converted size down to an even number plus one, so the stroke straddles
    ///   a pixel center.
    ///
    /// The only place symbol sizes become pixels: every drawing and picking
    /// consumer goes through here (or [`points_to_px`] for silx's override-free
    /// pick offset).
    pub(crate) fn render_size_px(self, marker_size: f32, dpi: f32, pixels_per_point: f32) -> f32 {
        let pt = match self {
            Symbol::Pixel => 1.0,
            Symbol::Point => (0.5 * marker_size).ceil() + 1.0,
            _ => marker_size,
        };
        let px = points_to_px(pt, dpi) * pixels_per_point;
        match self {
            Symbol::Plus
            | Symbol::VerticalLine
            | Symbol::HorizontalLine
            | Symbol::TickLeft
            | Symbol::TickRight
            | Symbol::TickUp
            | Symbol::TickDown => (px / 2.0).floor() * 2.0 + 1.0,
            _ => px,
        }
    }

    /// The silx symbol code for this symbol, or `None` for [`Symbol::Triangle`]
    /// (an egui extra silx has no code for). The inverse of the codes accepted by
    /// [`Symbol::from_code`]; matches the keys of silx
    /// `SymbolMixIn._SUPPORTED_SYMBOLS`.
    pub fn code_str(self) -> Option<&'static str> {
        Some(match self {
            Symbol::Circle => "o",
            Symbol::Diamond => "d",
            Symbol::Square => "s",
            Symbol::Plus => "+",
            Symbol::Cross => "x",
            Symbol::Point => ".",
            Symbol::Pixel => ",",
            Symbol::VerticalLine => "|",
            Symbol::HorizontalLine => "_",
            Symbol::TickLeft => "tickleft",
            Symbol::TickRight => "tickright",
            Symbol::TickUp => "tickup",
            Symbol::TickDown => "tickdown",
            Symbol::CaretLeft => "caretleft",
            Symbol::CaretRight => "caretright",
            Symbol::CaretUp => "caretup",
            Symbol::CaretDown => "caretdown",
            Symbol::Heart => "\u{2665}",
            Symbol::Triangle => return None,
        })
    }

    /// Parse a silx symbol code or human-readable name into a [`Symbol`], or
    /// `None` if unrecognized. Mirrors silx `SymbolMixIn.setSymbol`: a code from
    /// `_SUPPORTED_SYMBOLS` matches first, otherwise the human-readable name is
    /// matched case-insensitively (so `'♥'` or `"heart"` both give
    /// [`Symbol::Heart`]). silx's empty-string ("None") symbol is not
    /// representable here, so it returns `None`. [`Symbol::Triangle`] has no
    /// silx code and is reachable only by its name `"triangle"`.
    pub fn from_code(s: &str) -> Option<Symbol> {
        let symbol = match s {
            "o" => Symbol::Circle,
            "d" => Symbol::Diamond,
            "s" => Symbol::Square,
            "+" => Symbol::Plus,
            "x" => Symbol::Cross,
            "." => Symbol::Point,
            "," => Symbol::Pixel,
            "|" => Symbol::VerticalLine,
            "_" => Symbol::HorizontalLine,
            "tickleft" => Symbol::TickLeft,
            "tickright" => Symbol::TickRight,
            "tickup" => Symbol::TickUp,
            "tickdown" => Symbol::TickDown,
            "caretleft" => Symbol::CaretLeft,
            "caretright" => Symbol::CaretRight,
            "caretup" => Symbol::CaretUp,
            "caretdown" => Symbol::CaretDown,
            "\u{2665}" => Symbol::Heart,
            // Not a silx code: case-insensitive match on the human-readable name.
            _ => {
                return match s.to_ascii_lowercase().as_str() {
                    "circle" => Some(Symbol::Circle),
                    "diamond" => Some(Symbol::Diamond),
                    "square" => Some(Symbol::Square),
                    "plus" => Some(Symbol::Plus),
                    "cross" => Some(Symbol::Cross),
                    "point" => Some(Symbol::Point),
                    "pixel" => Some(Symbol::Pixel),
                    "vertical line" => Some(Symbol::VerticalLine),
                    "horizontal line" => Some(Symbol::HorizontalLine),
                    "tick left" => Some(Symbol::TickLeft),
                    "tick right" => Some(Symbol::TickRight),
                    "tick up" => Some(Symbol::TickUp),
                    "tick down" => Some(Symbol::TickDown),
                    "caret left" => Some(Symbol::CaretLeft),
                    "caret right" => Some(Symbol::CaretRight),
                    "caret up" => Some(Symbol::CaretUp),
                    "caret down" => Some(Symbol::CaretDown),
                    "heart" => Some(Symbol::Heart),
                    "triangle" => Some(Symbol::Triangle),
                    _ => None,
                };
            }
        };
        Some(symbol)
    }

    /// Human-readable name for this symbol, matching the values of silx
    /// `SymbolMixIn._SUPPORTED_SYMBOLS` (silx `getSymbolName`).
    /// [`Symbol::Triangle`] (an egui extra silx lacks) is named `"Triangle"`.
    /// The returned name round-trips through [`Symbol::from_code`].
    pub fn name(self) -> &'static str {
        match self {
            Symbol::Circle => "Circle",
            Symbol::Diamond => "Diamond",
            Symbol::Square => "Square",
            Symbol::Plus => "Plus",
            Symbol::Cross => "Cross",
            Symbol::Point => "Point",
            Symbol::Pixel => "Pixel",
            Symbol::VerticalLine => "Vertical line",
            Symbol::HorizontalLine => "Horizontal line",
            Symbol::TickLeft => "Tick left",
            Symbol::TickRight => "Tick right",
            Symbol::TickUp => "Tick up",
            Symbol::TickDown => "Tick down",
            Symbol::CaretLeft => "Caret left",
            Symbol::CaretRight => "Caret right",
            Symbol::CaretUp => "Caret up",
            Symbol::CaretDown => "Caret down",
            Symbol::Heart => "Heart",
            Symbol::Triangle => "Triangle",
        }
    }

    /// The symbol menu as silx lists it (`getSupportedSymbols`): [`Symbol::ALL`]
    /// followed by `None` (silx's empty symbol `""`, named "None"), which hides
    /// the markers.
    pub const MENU: [Option<Symbol>; 20] = {
        let mut menu = [None; 20];
        let mut i = 0;
        while i < 19 {
            menu[i] = Some(Symbol::ALL[i]);
            i += 1;
        }
        menu
    };

    /// The menu label of an entry of [`Symbol::MENU`] (silx
    /// `getSupportedSymbolNames`).
    pub fn menu_name(symbol: Option<Symbol>) -> &'static str {
        match symbol {
            Some(symbol) => symbol.name(),
            None => "None",
        }
    }

    /// Every supported symbol, ordered to match silx `_SUPPORTED_SYMBOLS`
    /// (silx `getSupportedSymbols`) with [`Symbol::Triangle`] — an egui extra
    /// silx lacks — appended last. silx's empty "None" symbol is not
    /// representable here and so is absent (see [`Symbol::from_code`]). Used to
    /// build the silx `SymbolToolButton` menu.
    pub const ALL: [Symbol; 19] = [
        Symbol::Circle,
        Symbol::Diamond,
        Symbol::Square,
        Symbol::Plus,
        Symbol::Cross,
        Symbol::Point,
        Symbol::Pixel,
        Symbol::VerticalLine,
        Symbol::HorizontalLine,
        Symbol::TickLeft,
        Symbol::TickRight,
        Symbol::TickUp,
        Symbol::TickDown,
        Symbol::CaretLeft,
        Symbol::CaretRight,
        Symbol::CaretUp,
        Symbol::CaretDown,
        Symbol::Heart,
        Symbol::Triangle,
    ];
}

/// Where a filled curve's area extends to (silx `baseline`). The fill is the
/// band between the curve and this baseline.
#[derive(Clone, Debug, PartialEq)]
pub enum Baseline {
    /// Fill down to a constant y value (silx scalar baseline; `0.0` by default).
    Scalar(f64),
    /// Fill to a per-vertex y value (silx array baseline), one entry per vertex.
    PerPoint(Vec<f64>),
}

impl Baseline {
    /// The baseline y values for an `n`-vertex curve as silx GL fills to them
    /// (GLPlotCurve.py:1209-1220, `_Fill2D`): a scalar broadcast, scaled by
    /// the `scale` y axis, at -38 for a value at or below 0 on a log10 one,
    /// relative to the f64 origin `y_offset` in float32.
    pub(crate) fn values(&self, n: usize, scale: Scale, y_offset: f64) -> Vec<f32> {
        let stored = |v: f64| {
            let s = if scale == Scale::Log10 && v <= 0.0 {
                -38.0
            } else {
                scale_array(scale, v)
            };
            (s - y_offset) as f32
        };
        match self {
            Baseline::Scalar(v) => vec![stored(*v); n],
            Baseline::PerPoint(vs) => vs.iter().map(|&v| stored(v)).collect(),
        }
    }
}

/// A per-pixel validity mask for a scalar image, applied at the CPU data-prep
/// stage (silx `ImageDataBase` `getMaskData` / `setMaskData` / `getValueData`,
/// `image.py:209-284`).
///
/// silx stores a 2D mask alongside the scalar data; [`getValueData`] returns the
/// data with masked pixels set to NaN (`data[mask != 0] = numpy.nan`). The egui
/// port has no place to hang state on the render-layer `ImageData`, so masking is
/// modeled as this standalone, GPU-free value type: build it with a mask, then
/// call [`ScalarMask::apply`] to get the masked scalar field to hand to
/// `ImageData::new`. Masked pixels become `f32::NAN`, which the existing scalar
/// pipeline renders via its `nan_color` — no shader edit needed.
///
/// [`getValueData`]: ScalarMask::apply
/// [`getMaskData`]: ScalarMask::get_mask_data
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScalarMask {
    /// Image width in pixels (number of columns); rows are `width` wide.
    width: usize,
    /// Image height in pixels (number of rows).
    height: usize,
    /// Row-major per-pixel mask, length `width * height`. A pixel is masked
    /// (invalid) where the entry is non-zero, matching silx's `mask != 0`.
    mask: Vec<u8>,
}

impl ScalarMask {
    /// An all-valid (empty) mask for a `width * height` scalar image: every pixel
    /// is unmasked. Mirrors silx's `_mask is None` initial state via an explicit
    /// zero mask, so [`ScalarMask::apply`] is a no-op until [`set_mask_data`] is
    /// called.
    ///
    /// [`set_mask_data`]: ScalarMask::set_mask_data
    pub fn new(width: usize, height: usize) -> Self {
        Self {
            width,
            height,
            mask: vec![0; width.saturating_mul(height)],
        }
    }

    /// Image width (columns).
    pub fn width(&self) -> usize {
        self.width
    }

    /// Image height (rows).
    pub fn height(&self) -> usize {
        self.height
    }

    /// Set the validity mask (silx `setMaskData`). A pixel is masked where its
    /// entry is non-zero. If `mask` does not match the image shape it is clipped
    /// or zero-extended to `width * height` by copying the overlapping top-left
    /// region, mirroring silx's lazy clip/extend in `getMaskData`
    /// (`image.py:215-226`): the new mask is `width` columns wide, and only the
    /// rows/columns present in the supplied mask are copied.
    ///
    /// `src_width` is the column count of the supplied `mask` (its row stride);
    /// its row count is inferred as `mask.len() / src_width` (the trailing partial
    /// row, if any, is ignored). A `src_width` of zero is treated as a single row.
    pub fn set_mask_data(&mut self, mask: &[u8], src_width: usize) {
        if src_width == self.width && mask.len() == self.width * self.height {
            // Exact shape match: take it verbatim (silx `mask.shape == shape`).
            self.mask.clear();
            self.mask.extend_from_slice(mask);
            return;
        }

        // Clip/extend: build a zero mask of the image shape and copy the
        // overlapping top-left rectangle (silx
        // `newMask[:m_h, :m_w] = mask[:h, :w]`).
        let src_width = src_width.max(1);
        let src_height = mask.len() / src_width;
        let copy_w = src_width.min(self.width);
        let copy_h = src_height.min(self.height);

        let mut new_mask = vec![0u8; self.width * self.height];
        for row in 0..copy_h {
            let dst = row * self.width;
            let src = row * src_width;
            new_mask[dst..dst + copy_w].copy_from_slice(&mask[src..src + copy_w]);
        }
        self.mask = new_mask;
    }

    /// The current row-major mask (silx `getMaskData`), length `width * height`.
    /// A pixel is masked where its entry is non-zero.
    pub fn get_mask_data(&self) -> &[u8] {
        &self.mask
    }

    /// Whether pixel `(col, row)` is masked (non-zero in the mask). Out-of-bounds
    /// indices are reported as unmasked.
    pub fn is_masked(&self, col: usize, row: usize) -> bool {
        if col >= self.width || row >= self.height {
            return false;
        }
        self.mask[row * self.width + col] != 0
    }

    /// Apply the mask to a scalar field (silx `getValueData`): every masked pixel
    /// becomes `f32::NAN`, every unmasked value is passed through unchanged. The
    /// result is the row-major field to hand to `ImageData::new`, where the scalar
    /// pipeline's `nan_color` renders the masked pixels.
    ///
    /// `data` must have one value per pixel (`width * height`); a length mismatch
    /// panics, matching the construction-time contract of `ImageData::new`.
    pub fn apply(&self, data: &[f32]) -> Vec<f32> {
        assert_eq!(
            data.len(),
            self.width * self.height,
            "data length must equal width * height"
        );
        data.iter()
            .zip(&self.mask)
            .map(|(&v, &m)| if m != 0 { f32::NAN } else { v })
            .collect()
    }
}

/// Per-point uncertainty drawn as error bars (silx `xerror` / `yerror`).
#[derive(Clone, Debug, PartialEq)]
pub enum ErrorBars {
    /// The same `+/-` error for every point (silx scalar error).
    Symmetric(f64),
    /// A per-point symmetric `+/-` error (silx 1D error array).
    PerPoint(Vec<f64>),
    /// Per-point asymmetric error: `lower` extends below/left, `upper`
    /// above/right (silx `(2, N)` error array).
    Asymmetric { lower: Vec<f64>, upper: Vec<f64> },
}

/// Clip a negative error magnitude to `0`, preserving `NaN` and `+inf` — silx
/// `_filterNegativeValues` (`items/core.py:1585-1596`, `numpy.clip(v, 0, None)`;
/// numpy `clip` leaves `NaN` untouched). `v < 0.0` is `false` for `NaN`, so a
/// `NaN` magnitude passes through.
fn clip_negative_error(v: f64) -> f64 {
    if v < 0.0 { 0.0 } else { v }
}

impl ErrorBars {
    /// The `(lower, upper)` error magnitudes at point `i` in `f64`, with negative
    /// magnitudes clipped to `0` (silx `_filterNegativeValues`,
    /// `items/core.py:1585-1596`: `numpy.clip(error, 0, None)` is applied
    /// unconditionally to both error arrays, feeding the draw path *and*
    /// `__minMaxDataWithError` bounds). A `NaN` magnitude is preserved (numpy
    /// `clip` leaves `NaN`), so a caller wanting silx's "NaN error ⇒ no error on
    /// that side" (`__minMaxDataWithError`, `:1642-1655`) must map `NaN` to the
    /// bare data value itself.
    pub(crate) fn magnitudes(&self, i: usize) -> (f64, f64) {
        let (lower, upper) = match self {
            ErrorBars::Symmetric(e) => (*e, *e),
            ErrorBars::PerPoint(es) => (es[i], es[i]),
            ErrorBars::Asymmetric { lower, upper } => (lower[i], upper[i]),
        };
        (clip_negative_error(lower), clip_negative_error(upper))
    }

    /// Panic if a per-point/asymmetric array does not match the vertex count.
    pub(crate) fn check_len(&self, n: usize) {
        match self {
            ErrorBars::Symmetric(_) => {}
            ErrorBars::PerPoint(es) => {
                assert_eq!(
                    es.len(),
                    n,
                    "per-point error must have one entry per vertex"
                );
            }
            ErrorBars::Asymmetric { lower, upper } => {
                assert_eq!(
                    lower.len(),
                    n,
                    "asymmetric error `lower` must have one entry per vertex"
                );
                assert_eq!(
                    upper.len(),
                    n,
                    "asymmetric error `upper` must have one entry per vertex"
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {

    #[test]
    fn symbol_menu_matches_silx_supported_symbol_names() {
        // Oracle: silx SymbolMixIn.getSupportedSymbolNames() (venv), with the
        // egui-only Triangle kept before the trailing "None".
        let names: Vec<_> = Symbol::MENU.iter().map(|s| Symbol::menu_name(*s)).collect();
        assert_eq!(
            names,
            [
                "Circle",
                "Diamond",
                "Square",
                "Plus",
                "Cross",
                "Point",
                "Pixel",
                "Vertical line",
                "Horizontal line",
                "Tick left",
                "Tick right",
                "Tick up",
                "Tick down",
                "Caret left",
                "Caret right",
                "Caret up",
                "Caret down",
                "Heart",
                "Triangle",
                "None"
            ]
        );
        assert_eq!(Symbol::MENU[19], None);
    }
    use super::*;

    #[test]
    fn error_bounds_clip_negative_magnitudes_to_zero() {
        // silx `_filterNegativeValues` clips error < 0 to 0 (numpy.clip(v, 0, None)).
        assert_eq!(ErrorBars::Symmetric(-0.5).magnitudes(0), (0.0, 0.0));
        assert_eq!(
            ErrorBars::PerPoint(vec![-0.1, 0.3]).magnitudes(0),
            (0.0, 0.0)
        );
        assert_eq!(
            ErrorBars::PerPoint(vec![-0.1, 0.3]).magnitudes(1),
            (0.3, 0.3)
        );
        // Asymmetric: only the negative side is clipped; the other passes through.
        assert_eq!(
            ErrorBars::Asymmetric {
                lower: vec![-2.0],
                upper: vec![4.0],
            }
            .magnitudes(0),
            (0.0, 4.0)
        );
    }

    #[test]
    fn error_bounds_preserve_nan_and_inf() {
        // numpy.clip leaves NaN as NaN and +inf as +inf.
        let (lo, hi) = ErrorBars::Asymmetric {
            lower: vec![f64::NAN],
            upper: vec![f64::INFINITY],
        }
        .magnitudes(0);
        assert!(lo.is_nan());
        assert_eq!(hi, f64::INFINITY);
    }

    #[test]
    fn draws_line_false_only_for_none() {
        assert!(!LineStyle::None.draws_line());
        assert!(LineStyle::Solid.draws_line());
        assert!(LineStyle::Dashed.draws_line());
        assert!(LineStyle::DashDot.draws_line());
        assert!(LineStyle::Dotted.draws_line());
    }

    #[test]
    fn painter_dashes_solid_and_none_are_undashed() {
        assert_eq!(LineStyle::Solid.painter_dashes(1.0), None);
        assert_eq!(LineStyle::None.painter_dashes(1.0), None);
    }

    /// Every silx symbol code and its corresponding [`Symbol`]; the canonical
    /// set used to check the code mapping in both directions.
    const SILX_CODES: &[(&str, Symbol)] = &[
        ("o", Symbol::Circle),
        ("d", Symbol::Diamond),
        ("s", Symbol::Square),
        ("+", Symbol::Plus),
        ("x", Symbol::Cross),
        (".", Symbol::Point),
        (",", Symbol::Pixel),
        ("|", Symbol::VerticalLine),
        ("_", Symbol::HorizontalLine),
        ("tickleft", Symbol::TickLeft),
        ("tickright", Symbol::TickRight),
        ("tickup", Symbol::TickUp),
        ("tickdown", Symbol::TickDown),
        ("caretleft", Symbol::CaretLeft),
        ("caretright", Symbol::CaretRight),
        ("caretup", Symbol::CaretUp),
        ("caretdown", Symbol::CaretDown),
        ("\u{2665}", Symbol::Heart),
    ];

    #[test]
    fn line_style_codes_follow_silx_supported_line_styles() {
        // silx `LineMixIn._SUPPORTED_LINESTYLE`: "", " ", "-", "--", "-.", ":".
        assert_eq!(LineStyle::from_code(""), Some(LineStyle::None));
        assert_eq!(LineStyle::from_code(" "), Some(LineStyle::None));
        assert_eq!(LineStyle::from_code("-"), Some(LineStyle::Solid));
        assert_eq!(LineStyle::from_code("--"), Some(LineStyle::Dashed));
        assert_eq!(LineStyle::from_code("-."), Some(LineStyle::DashDot));
        assert_eq!(LineStyle::from_code(":"), Some(LineStyle::Dotted));
        assert_eq!(LineStyle::from_code("dashed"), None);
        for code in ["-", "--", "-.", ":"] {
            assert_eq!(LineStyle::from_code(code).unwrap().code_str(), Some(code));
        }
        assert_eq!(LineStyle::None.code_str(), Some(" "));
    }

    #[test]
    fn custom_line_style_needs_two_or_four_dash_lengths() {
        // silx `isValidLineStyle`: `(offset, ())`, or 2 or 4 numbers.
        let custom = |pattern: Vec<f32>| LineStyle::Custom {
            offset: 0.0,
            pattern,
        };
        assert!(custom(vec![]).is_valid());
        assert!(custom(vec![2.0, 1.0]).is_valid());
        assert!(custom(vec![2.0, 1.0, 3.0, 1.0]).is_valid());
        assert!(!custom(vec![2.0]).is_valid());
        assert!(!custom(vec![2.0, 1.0, 3.0]).is_valid());
        assert!(LineStyle::Dashed.is_valid());
        assert_eq!(custom(vec![2.0, 1.0]).code_str(), None);
    }

    #[test]
    fn from_code_maps_every_silx_code() {
        for &(code, symbol) in SILX_CODES {
            assert_eq!(Symbol::from_code(code), Some(symbol), "code {code:?}");
        }
    }

    #[test]
    fn code_str_round_trips_every_coded_symbol() {
        for &(code, symbol) in SILX_CODES {
            assert_eq!(symbol.code_str(), Some(code), "reverse of {symbol:?}");
            assert_eq!(
                Symbol::from_code(symbol.code_str().unwrap()),
                Some(symbol),
                "round-trip of {symbol:?}"
            );
        }
    }

    #[test]
    fn from_code_matches_human_names_case_insensitively() {
        // Each silx human-readable name (case-insensitive), one per symbol.
        assert_eq!(Symbol::from_code("Circle"), Some(Symbol::Circle));
        assert_eq!(Symbol::from_code("DIAMOND"), Some(Symbol::Diamond));
        assert_eq!(Symbol::from_code("square"), Some(Symbol::Square));
        assert_eq!(Symbol::from_code("Plus"), Some(Symbol::Plus));
        assert_eq!(Symbol::from_code("Cross"), Some(Symbol::Cross));
        assert_eq!(Symbol::from_code("Point"), Some(Symbol::Point));
        assert_eq!(Symbol::from_code("Pixel"), Some(Symbol::Pixel));
        assert_eq!(
            Symbol::from_code("Vertical line"),
            Some(Symbol::VerticalLine)
        );
        assert_eq!(
            Symbol::from_code("Horizontal line"),
            Some(Symbol::HorizontalLine)
        );
        assert_eq!(Symbol::from_code("Tick left"), Some(Symbol::TickLeft));
        assert_eq!(Symbol::from_code("Tick right"), Some(Symbol::TickRight));
        assert_eq!(Symbol::from_code("Tick up"), Some(Symbol::TickUp));
        assert_eq!(Symbol::from_code("Tick down"), Some(Symbol::TickDown));
        assert_eq!(Symbol::from_code("Caret left"), Some(Symbol::CaretLeft));
        assert_eq!(Symbol::from_code("Caret right"), Some(Symbol::CaretRight));
        assert_eq!(Symbol::from_code("Caret up"), Some(Symbol::CaretUp));
        assert_eq!(Symbol::from_code("Caret down"), Some(Symbol::CaretDown));
        assert_eq!(Symbol::from_code("Heart"), Some(Symbol::Heart));
    }

    #[test]
    fn triangle_has_a_name_but_no_silx_code() {
        // egui extra: reachable by name, but silx has no code for it.
        assert_eq!(Symbol::from_code("triangle"), Some(Symbol::Triangle));
        assert_eq!(Symbol::from_code("Triangle"), Some(Symbol::Triangle));
        assert_eq!(Symbol::Triangle.code_str(), None);
    }

    #[test]
    fn from_code_rejects_unsupported_codes() {
        // silx None symbol (empty string) and any garbage.
        assert_eq!(Symbol::from_code(""), None);
        assert_eq!(Symbol::from_code("nope"), None);
    }

    #[test]
    fn heart_is_supported_by_glyph_name_and_code() {
        // silx '♥' (U+2665) is the last entry in `_SUPPORTED_SYMBOLS`.
        assert_eq!(Symbol::from_code("\u{2665}"), Some(Symbol::Heart));
        assert_eq!(Symbol::from_code("heart"), Some(Symbol::Heart));
        assert_eq!(Symbol::from_code("Heart"), Some(Symbol::Heart));
        assert_eq!(Symbol::Heart.code_str(), Some("\u{2665}"));
        assert_eq!(Symbol::Heart.code(), 18);
        assert_eq!(Symbol::Heart.name(), "Heart");
    }

    #[test]
    fn all_catalog_covers_every_variant_with_unique_round_tripping_names() {
        // `ALL` lists every variant exactly once (18 silx symbols + Triangle).
        assert_eq!(Symbol::ALL.len(), 19);
        let mut names: Vec<&str> = Symbol::ALL.iter().map(|s| s.name()).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), 19, "symbol names must be unique");
        // Every catalog name parses back to the same symbol (silx getSymbolName /
        // setSymbol round-trip), so the tool-button labels are valid codes.
        for symbol in Symbol::ALL {
            assert_eq!(
                Symbol::from_code(symbol.name()),
                Some(symbol),
                "{} name must round-trip",
                symbol.name()
            );
        }
        // silx order: the first five are o, d, s, +, x.
        assert_eq!(
            &Symbol::ALL[..5],
            &[
                Symbol::Circle,
                Symbol::Diamond,
                Symbol::Square,
                Symbol::Plus,
                Symbol::Cross
            ]
        );
    }

    #[test]
    fn render_size_px_overrides_per_symbol() {
        // Sizes are points; 96 dpi logical -> x96/72 (silx `size / 72 * dpi`).
        let px = |pt| points_to_px(pt, 96.0);
        // Pixel is a 1 pt symbol regardless of the requested size.
        assert_eq!(Symbol::Pixel.render_size_px(7.0, 96.0, 1.0), px(1.0));
        assert_eq!(Symbol::Pixel.render_size_px(20.0, 96.0, 1.0), px(1.0));

        // Point shrinks to ceil(0.5 * size) + 1 points *before* the conversion.
        assert_eq!(Symbol::Point.render_size_px(7.0, 96.0, 1.0), px(5.0));
        assert_eq!(Symbol::Point.render_size_px(8.0, 96.0, 1.0), px(5.0));

        // The 1px strokes round the converted size to the next odd integer:
        // 7 pt -> 9.33 px -> 9; 8 pt -> 10.67 px -> 11.
        for s in [
            Symbol::Plus,
            Symbol::VerticalLine,
            Symbol::HorizontalLine,
            Symbol::TickLeft,
            Symbol::TickRight,
            Symbol::TickUp,
            Symbol::TickDown,
        ] {
            assert_eq!(s.render_size_px(7.0, 96.0, 1.0), 9.0);
            assert_eq!(s.render_size_px(8.0, 96.0, 1.0), 11.0);
        }

        // The odd rounding happens in framebuffer pixels (silx rounds `size / 72 * dpi`):
        // 6 pt is 8 px at 1x -> 9, and 16 px at 2x -> 17 (not 2 * 9).
        assert_eq!(Symbol::Plus.render_size_px(6.0, 96.0, 1.0), 9.0);
        assert_eq!(Symbol::Plus.render_size_px(6.0, 96.0, 2.0), 17.0);

        // Every other symbol is the plain points-to-pixels conversion.
        for s in [
            Symbol::Circle,
            Symbol::Square,
            Symbol::Cross,
            Symbol::Triangle,
            Symbol::Diamond,
            Symbol::CaretLeft,
            Symbol::CaretRight,
            Symbol::CaretUp,
            Symbol::CaretDown,
        ] {
            assert_eq!(s.render_size_px(7.0, 96.0, 1.0), px(7.0));
            assert_eq!(s.render_size_px(8.0, 96.0, 1.0), px(8.0));
        }
    }

    #[test]
    fn painter_dashes_follow_silx_styles_at_every_width_and_ppp() {
        // silx lengths are points x the line width in px: BackendOpenGL.py:898-900,
        // scale = width / 72 * dpi (GLPlotCurve.py:425). `unit` is that width in px.
        let near = |a: &[f32], b: &[f32]| {
            a.len() == b.len() && a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-4)
        };
        for width_pt in [1.0_f32, 2.0] {
            for ppp in [1.0_f32, 2.0] {
                let u = points_to_px(width_pt, 96.0) * ppp;
                let cases = [
                    (LineStyle::Dashed, vec![3.7, 3.7], vec![1.6, 1.6]),
                    (LineStyle::DashDot, vec![6.4, 1.0], vec![1.6, 1.6]),
                    (LineStyle::Dotted, vec![1.0, 1.0], vec![1.65, 1.65]),
                ];
                for (style, on, off) in cases {
                    let (d, g, o) = style.painter_dashes(u).expect("dashed");
                    let on: Vec<f32> = on.iter().map(|v| v * u).collect();
                    let off: Vec<f32> = off.iter().map(|v| v * u).collect();
                    assert!(near(&d, &on), "{style:?} w{width_pt} ppp{ppp}: on {d:?}");
                    assert!(near(&g, &off), "{style:?} w{width_pt} ppp{ppp}: off {g:?}");
                    assert_eq!(o, 0.0);
                }
            }
        }
    }

    #[test]
    fn painter_dashes_have_no_minimum_width() {
        // silx scales by width itself, with no max(width, 1) (GLPlotCurve.py:425).
        let (d, _, _) = LineStyle::Dashed.painter_dashes(0.5).unwrap();
        assert!((d[0] - 1.85).abs() < 1e-5, "{d:?}");
    }

    #[test]
    fn custom_dash_pattern_and_offset_scale_with_width() {
        let style = LineStyle::Custom {
            offset: 1.0,
            pattern: vec![2.0, 3.0],
        };
        // A 2-length pattern is doubled (BackendOpenGL.py:922-923).
        let (d, g, o) = style.painter_dashes(4.0).unwrap();
        assert_eq!((d, g, o), (vec![8.0, 8.0], vec![12.0, 12.0], 4.0));
    }

    #[test]
    fn dots_per_inch_is_96_until_set() {
        let ctx = egui::Context::default();
        assert_eq!(dots_per_inch(&ctx), 96.0);
        assert_eq!(points_to_px(72.0, dots_per_inch(&ctx)), 96.0);
    }

    /// silx `getDotsPerInch`: the screen's DPI, 72 below 55 and 96 above 1000,
    /// per widget; text, line widths and symbols (`points_to_px`) follow it.
    #[test]
    fn dots_per_inch_is_per_context_and_clamped_as_silx() {
        let ctx = egui::Context::default();
        let other = egui::Context::default();
        set_dots_per_inch(&ctx, 101.6);
        assert_eq!(dots_per_inch(&ctx), 101.6);
        assert_eq!(dots_per_inch(&other), 96.0);
        assert_eq!(
            crate::widget::plot_font::text_px(dots_per_inch(&ctx)),
            10.0 / 72.0 * 101.6
        );
        set_dots_per_inch(&ctx, 54.0);
        assert_eq!(dots_per_inch(&ctx), 72.0);
        set_dots_per_inch(&ctx, 1001.0);
        assert_eq!(dots_per_inch(&ctx), 96.0);
    }

    #[test]
    fn scalar_mask_new_is_all_valid() {
        // An untouched mask leaves every value unchanged (silx `_mask is None`).
        let m = ScalarMask::new(2, 2);
        let data = vec![1.0, 2.0, 3.0, 4.0];
        assert_eq!(m.apply(&data), data);
        assert!(m.get_mask_data().iter().all(|&v| v == 0));
    }

    #[test]
    fn scalar_mask_sets_masked_pixels_to_nan_and_keeps_others() {
        // 2x2 image; mask the (col 1, row 0) and (col 0, row 1) pixels.
        let mut m = ScalarMask::new(2, 2);
        m.set_mask_data(&[0, 1, 1, 0], 2);
        let out = m.apply(&[10.0, 20.0, 30.0, 40.0]);
        assert_eq!(out[0], 10.0); // unmasked
        assert!(out[1].is_nan()); // masked
        assert!(out[2].is_nan()); // masked
        assert_eq!(out[3], 40.0); // unmasked
        assert!(m.is_masked(1, 0));
        assert!(m.is_masked(0, 1));
        assert!(!m.is_masked(0, 0));
    }

    #[test]
    fn scalar_mask_any_nonzero_value_masks() {
        // silx masks where `mask != 0`, not only where mask == 1.
        let mut m = ScalarMask::new(3, 1);
        m.set_mask_data(&[0, 7, 255], 3);
        let out = m.apply(&[1.0, 2.0, 3.0]);
        assert_eq!(out[0], 1.0);
        assert!(out[1].is_nan());
        assert!(out[2].is_nan());
    }

    #[test]
    fn scalar_mask_clips_oversized_mask_to_image_shape() {
        // Supplied mask is 3x3 but the image is 2x2: copy the top-left 2x2 block
        // (silx clip), so the row-2 / col-2 entries are dropped.
        let mut m = ScalarMask::new(2, 2);
        #[rustfmt::skip]
        let big = [
            1, 0, 9,
            0, 1, 9,
            9, 9, 9,
        ];
        m.set_mask_data(&big, 3);
        // Top-left 2x2 = [[1,0],[0,1]] row-major.
        assert_eq!(m.get_mask_data(), &[1, 0, 0, 1]);
        let out = m.apply(&[5.0, 6.0, 7.0, 8.0]);
        assert!(out[0].is_nan());
        assert_eq!(out[1], 6.0);
        assert_eq!(out[2], 7.0);
        assert!(out[3].is_nan());
    }

    #[test]
    fn scalar_mask_zero_extends_undersized_mask() {
        // Supplied mask is 1x1 but the image is 2x2: copy the single pixel into
        // the top-left, zero-fill the rest (silx extend).
        let mut m = ScalarMask::new(2, 2);
        m.set_mask_data(&[1], 1);
        assert_eq!(m.get_mask_data(), &[1, 0, 0, 0]);
    }

    #[test]
    fn scalar_mask_extends_when_only_height_differs() {
        // Same width (2) but only one source row for a 2x2 image: the second row
        // stays unmasked. This exercises the `src_width == self.width` clip path
        // where lengths still differ.
        let mut m = ScalarMask::new(2, 2);
        m.set_mask_data(&[1, 1], 2);
        assert_eq!(m.get_mask_data(), &[1, 1, 0, 0]);
    }

    #[test]
    #[should_panic(expected = "data length must equal width * height")]
    fn scalar_mask_apply_rejects_length_mismatch() {
        let m = ScalarMask::new(2, 2);
        m.apply(&[1.0, 2.0, 3.0]);
    }

    #[test]
    fn painter_dashes_custom_splits_on_off_and_keeps_offset() {
        let style = LineStyle::Custom {
            offset: 2.0,
            pattern: vec![3.0, 1.0, 2.0, 4.0],
        };
        assert_eq!(
            style.painter_dashes(1.0),
            Some((vec![3.0, 2.0], vec![1.0, 4.0], 2.0))
        );
        // A dash with no gap is solid (no usable period).
        let no_gap = LineStyle::Custom {
            offset: 0.0,
            pattern: vec![3.0],
        };
        assert_eq!(no_gap.painter_dashes(1.0), None);
        // An empty pattern is solid.
        let empty = LineStyle::Custom {
            offset: 0.0,
            pattern: vec![],
        };
        assert_eq!(empty.painter_dashes(1.0), None);
    }
}
