//! Scatter mask tools, porting silx `ScatterMaskToolsWidget`.
//!
//! Unlike the image mask ([`crate::widget::mask_tools`]) which masks pixels,
//! the scatter mask selects scatter *points by index*. The mask is a 1D
//! `uint8` buffer with one entry per point: `0` is unmasked, `1..=255` are
//! mask levels. The level / invert / clear / undo semantics mirror the image
//! mask (both descend from silx `BaseMask`); only the geometric selection
//! tests differ, operating on the point coordinate arrays instead of a pixel
//! grid.
//!
//! Faithful to `silx/gui/plot/ScatterMaskToolsWidget.py` (the `ScatterMask`
//! class) and the `Polygon.is_inside` point-in-polygon test in
//! `silx/image/shapes.pyx`.

use egui::Color32;

use crate::core::colormap::Colormap;
use crate::core::scatter_viz::min_max_with_inf;

use crate::widget::interaction::{DrawEvent, DrawParams, FillMode, SelectionStyle};
use crate::widget::mask_tools::{
    MaskAction, MaskColors, MaskEvent, MaskHistory, MaskMessage, MaskPanel, MaskTool,
    MultipleMasks, ShapeDraw, Threshold, ThresholdMode, ThresholdState, column_push_button,
    display_rows, draw_tool_rows, level_row, mask_action_row, paint_pencil_preview, pencil_rows,
    pencil_steps, show_mask_message, strerror, threshold_group, unwritable,
};
#[cfg(not(target_arch = "wasm32"))]
use crate::widget::mask_tools::{MaskFilter, remove_existing, save_name};
use crate::widget::plot_widget::{PlotResponse, paint_draw_preview};

/// The scatter data the mask panel works on (silx `_data_scatter`): the
/// item's own point coordinates and values (`getXData(copy=False)`), and its
/// colormap, which the "load range" button reads (silx
/// `_loadRangeFromColormapTriggered`) and which is `None` without a data
/// scatter.
#[derive(Clone, Copy)]
pub struct ScatterPoints<'a> {
    pub x: &'a [f64],
    pub y: &'a [f64],
    pub values: &'a [f64],
    pub colormap: Option<&'a Colormap>,
}

/// Symbol size of the mask scatter: the data scatter's plus 2.0 (silx
/// `_updatePlotMask`, ScatterMaskToolsWidget.py:251-270), so the mask covers
/// the points it marks.
pub fn mask_symbol_size(data_symbol_size: f32) -> f32 {
    data_symbol_size + 2.0
}

/// Decode a mask file (silx `ScatterMaskToolsWidget.load`): `.npy` is a 1D
/// numeric array cast to `uint8`, csv/txt is `numpy.loadtxt` cast to `uint8`.
pub fn decode_scatter_mask(bytes: &[u8], format: ScatterMaskFormat) -> Result<Vec<u8>, String> {
    match format {
        ScatterMaskFormat::Npy => {
            if bytes.len() < 10 || &bytes[..6] != b"\x93NUMPY" {
                return Err("not a numpy file".into());
            }
            let hl = u16::from_le_bytes([bytes[8], bytes[9]]) as usize;
            let header = bytes
                .get(10..10 + hl)
                .and_then(|h| std::str::from_utf8(h).ok())
                .ok_or("truncated numpy header")?;
            if header.contains("'fortran_order': True") {
                return Err("Fortran order is not supported".into());
            }
            let descr = header
                .split("'descr':")
                .nth(1)
                .and_then(|r| r.split('\'').nth(1))
                .ok_or("missing numpy dtype")?;
            let shape = header
                .split("'shape':")
                .nth(1)
                .and_then(|r| r.split(')').next())
                .ok_or("missing numpy shape")?;
            // 1D only: "(N,)" holds exactly one comma-separated dimension.
            if shape.split(',').filter(|d| !d.trim().is_empty()).count() != 1 {
                return Err("mask must be a 1D array".into());
            }
            let big = descr.starts_with('>');
            let body = &bytes[10 + hl..];
            // numpy `asarray(mask, dtype=uint8)`: integers wrap, floats cast.
            fn conv<const N: usize>(body: &[u8], big: bool, f: impl Fn([u8; N]) -> u8) -> Vec<u8> {
                body.as_chunks::<N>()
                    .0
                    .iter()
                    .map(|c| {
                        let mut a = *c;
                        if big {
                            a.reverse();
                        }
                        f(a)
                    })
                    .collect()
            }
            Ok(match &descr[1..] {
                "u1" | "i1" | "b1" => body.to_vec(),
                "u2" => conv(body, big, |a| u16::from_le_bytes(a) as u8),
                "i2" => conv(body, big, |a| i16::from_le_bytes(a) as u8),
                "u4" => conv(body, big, |a| u32::from_le_bytes(a) as u8),
                "i4" => conv(body, big, |a| i32::from_le_bytes(a) as u8),
                "u8" => conv(body, big, |a| u64::from_le_bytes(a) as u8),
                "i8" => conv(body, big, |a| i64::from_le_bytes(a) as u8),
                "f4" => conv(body, big, |a| f32::from_le_bytes(a) as i64 as u8),
                "f8" => conv(body, big, |a| f64::from_le_bytes(a) as i64 as u8),
                other => return Err(format!("unsupported numpy dtype '{other}'")),
            })
        }
        ScatterMaskFormat::Csv | ScatterMaskFormat::Txt => std::str::from_utf8(bytes)
            .map_err(|e| e.to_string())?
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with('#'))
            .map(|l| {
                l.parse::<f64>()
                    .map(|v| v as u8)
                    .map_err(|e| format!("{l}: {e}"))
            })
            .collect(),
    }
}

/// A multi-level mask over scatter points, selected by point index.
///
/// Mirrors silx `ScatterMask`: a 1D `uint8` array the same length as the
/// scatter data, where `0` means unmasked and `1..=255` are the (up to 254)
/// non-overlapping mask levels.
pub struct ScatterMaskWidget {
    /// Per-point mask level: `0` is unmasked, `1..=255` is a mask level. The
    /// length equals the number of scatter points.
    pub mask: Vec<u8>,

    /// Current mask level edited by the tools (silx `levelSpinBox`,
    /// range 1..=255).
    pub level: u8,

    history: MaskHistory,

    /// Previous pencil sample `(y, x)` of the stroke in progress (silx
    /// `_lastPencilPos`); `None` between strokes.
    last_pencil: Option<(f64, f64)>,

    // --- panel state (silx `ScatterMaskToolsWidget` controls) ---
    tool: MaskTool,
    mask_state: bool,
    brush_size: u32,
    alpha: f32,
    color: Color32,
    colors: MaskColors,
    threshold: ThresholdState,
    mask_file_dir: Option<std::path::PathBuf>,
    shape_draw: Option<ShapeDraw>,
    /// Whether a pencil stroke runs. The direction is re-read from Ctrl on
    /// every event (silx `_isMasking()`, ScatterMaskToolsWidget.py:588).
    stroke_active: bool,
    /// The plot's active image scale the pencil preview is scaled by (silx
    /// `updatePencilShape` reads `getActiveImage().getScale()`), `(1, 1)`
    /// without one.
    image_scale: (f64, f64),
    /// The box Load or Save raised, shown until dismissed.
    message: Option<MaskMessage>,
    /// Pending `sigMaskChanged` / `sigMaskSaved` / `sigMaskLoaded`.
    events: Vec<MaskEvent>,
    multiple_masks: MultipleMasks,
}

/// `numpy.savetxt`'s default `%.18e` for a mask value (exponent signed and at
/// least two digits, which Rust's `{:e}` does not give).
fn savetxt_value(v: u8) -> String {
    let s = format!("{:.18e}", f64::from(v));
    let (mant, exp) = s.split_once('e').expect("{:e} always has an exponent");
    let exp: i32 = exp.parse().expect("integer exponent");
    format!("{mant}e{}{:02}", if exp < 0 { '-' } else { '+' }, exp.abs())
}

/// The Save and Load dialog filters, in silx `_saveMask` / `_loadMask` order
/// (ScatterMaskToolsWidget.py:437-440, 474-477).
#[cfg(not(target_arch = "wasm32"))]
fn scatter_mask_filters() -> Vec<MaskFilter> {
    vec![
        ("NumPy binary file", vec!["npy"]),
        ("CSV text file", vec!["csv"]),
    ]
}

/// File formats of [`ScatterMaskWidget::save`] (silx `ScatterMask.save`,
/// ScatterMaskToolsWidget.py:77-87).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScatterMaskFormat {
    /// `numpy.save` of the 1D `uint8` mask.
    Npy,
    /// `numpy.savetxt` of the mask (also used for `.txt`).
    Csv,
    /// Same bytes as [`Self::Csv`].
    Txt,
}

impl ScatterMaskWidget {
    /// Create a scatter mask for `npoints` points, all initially unmasked.
    pub fn new(npoints: usize) -> Self {
        let mask = vec![0u8; npoints];
        let history = MaskHistory::new(&mask);
        Self {
            mask,
            level: 1,
            history,
            last_pencil: None,
            tool: MaskTool::None,
            mask_state: true,
            brush_size: 1,
            alpha: 0.8,
            color: Color32::from_rgb(160, 160, 164),
            colors: MaskColors::new(),
            threshold: ThresholdState::default(),
            mask_file_dir: None,
            shape_draw: None,
            stroke_active: false,
            image_scale: (1.0, 1.0),
            message: None,
            events: Vec::new(),
            multiple_masks: MultipleMasks::Exclusive,
        }
    }

    /// Take the pending [`MaskEvent`]s, oldest first (silx `sigMaskChanged`,
    /// `sigMaskSaved`, `sigMaskLoaded`).
    pub fn drain_events(&mut self) -> Vec<MaskEvent> {
        std::mem::take(&mut self.events)
    }

    /// The directory the load/save dialogs start in (silx `maskFileDir`): the
    /// one set, else the current directory, also when the one set is not a
    /// directory.
    pub fn mask_file_directory(&self) -> std::path::PathBuf {
        match &self.mask_file_dir {
            Some(dir) if dir.is_dir() => dir.clone(),
            _ => std::env::current_dir().unwrap_or_default(),
        }
    }

    /// Set that directory (silx `setMaskFileDirectory`); `None` goes back to
    /// the current directory.
    pub fn set_mask_file_directory(&mut self, dir: Option<std::path::PathBuf>) {
        self.mask_file_dir = dir;
    }

    /// The current multiple-mask mode (silx `multipleMasks`).
    pub fn multiple_masks(&self) -> MultipleMasks {
        self.multiple_masks
    }

    /// Set the multiple-mask mode (silx `setMultipleMasks`): `Single` hides
    /// the level slider and Clear all, `Exclusive` shows them.
    pub fn set_multiple_masks(&mut self, mode: MultipleMasks) {
        self.multiple_masks = mode;
    }

    /// Number of points covered by the mask.
    pub fn len(&self) -> usize {
        self.mask.len()
    }

    /// Whether the mask covers zero points.
    pub fn is_empty(&self) -> bool {
        self.mask.is_empty()
    }

    /// Reset the mask to `npoints` points and clear it.
    ///
    /// Mirrors silx `reset(shape)`: only a length change resets the undo
    /// history; a same-length reset leaves it for the caller's `commit`.
    pub fn reset_len(&mut self, npoints: usize) {
        let changed = npoints != self.mask.len();
        self.mask = vec![0u8; npoints];
        if changed {
            self.history.reset(&self.mask);
        }
        self.events.push(MaskEvent::Changed);
    }

    // --- Whole-mask operations (silx BaseMask) ---

    /// Set all points of the current level back to `0`.
    ///
    /// Mirrors silx `BaseMask.clear(level)`.
    pub fn clear(&mut self) {
        let level = self.level;
        for cell in &mut self.mask {
            if *cell == level {
                *cell = 0;
            }
        }
        self.events.push(MaskEvent::Changed);
    }

    /// Clear every mask level (reset the whole mask to `0`).
    ///
    /// Mirrors silx `resetSelectionMask`.
    pub fn clear_all(&mut self) {
        self.mask.fill(0);
        self.events.push(MaskEvent::Changed);
    }

    /// Invert the current mask level over all points.
    ///
    /// `0` points become the current level and current-level points become
    /// `0`; points at other levels are untouched. Mirrors silx
    /// `BaseMask.invert(level)`.
    pub fn invert(&mut self) {
        let level = self.level;
        for cell in &mut self.mask {
            if *cell == 0 {
                *cell = level;
            } else if *cell == level {
                *cell = 0;
            }
        }
        self.events.push(MaskEvent::Changed);
    }

    /// Feed one pencil sample at data position `(x, y)` (silx `_plotDrawEvent`
    /// pencil branch, ScatterMaskToolsWidget.py:603-630): a line from the
    /// previous sample (when there is one) plus a disk of `brush_width / 2` at
    /// the new one, skipped when the position did not move. `finished` commits
    /// the stroke and forgets the previous sample.
    #[allow(clippy::too_many_arguments)] // positional mirror of the silx event
    pub fn pencil_step(
        &mut self,
        level: u8,
        pos: (f64, f64),
        brush_width: f64,
        finished: bool,
        px: &[f64],
        py: &[f64],
        mask: bool,
    ) {
        let (x, y) = pos;
        if self.last_pencil != Some((y, x)) {
            if let Some((ly, lx)) = self.last_pencil {
                self.update_line(level, ly, lx, y, x, brush_width, px, py, mask);
            }
            self.update_disk_with_mask(level, (x, y), brush_width / 2.0, px, py, mask);
        }
        if finished {
            self.commit();
            self.last_pencil = None;
        } else {
            self.last_pencil = Some((y, x));
        }
    }

    /// Serialize the mask (silx `ScatterMask.save`): `.npy` is a 1D `uint8`
    /// array, csv/txt is `numpy.savetxt`'s one `%.18e` value per line.
    pub fn encode(&self, format: ScatterMaskFormat) -> Vec<u8> {
        match format {
            ScatterMaskFormat::Npy => {
                let header = format!(
                    "{{'descr': '|u1', 'fortran_order': False, 'shape': ({},), }}",
                    self.mask.len()
                );
                let mut out = crate::render::save::npy_preamble_v1(&header, self.mask.len());
                out.extend_from_slice(&self.mask);
                out
            }
            ScatterMaskFormat::Csv | ScatterMaskFormat::Txt => {
                let mut s = String::new();
                for &v in &self.mask {
                    s.push_str(&savetxt_value(v));
                    s.push('\n');
                }
                s.into_bytes()
            }
        }
    }

    /// Write the mask to `path` in `format`.
    pub fn save(
        &mut self,
        path: impl AsRef<std::path::Path>,
        format: ScatterMaskFormat,
    ) -> std::io::Result<()> {
        std::fs::write(path.as_ref(), self.encode(format)).map_err(unwritable)?;
        self.events
            .push(MaskEvent::Saved(path.as_ref().to_path_buf()));
        Ok(())
    }

    // --- Panel (silx ScatterMaskToolsWidget controls) ---

    /// silx `setSelectionMask(mask)` for `npoints` scatter points: `None`
    /// resets, a mask of another length is an error (`ValueError`). The
    /// result is committed. Returns the mask length.
    pub fn set_selection_mask(
        &mut self,
        mask: Option<&[u8]>,
        npoints: usize,
    ) -> Result<usize, String> {
        match mask {
            None => self.reset_len(npoints),
            Some(m) if m.len() == npoints || npoints == 0 => self.mask = m.to_vec(),
            Some(_) => return Err("Mask does not have the same shape as the data".into()),
        }
        self.events.push(MaskEvent::Changed);
        self.commit();
        Ok(self.mask.len())
    }

    /// Overlay transparency (silx `transparencySlider`, 3..10 over a maximum
    /// of 10): `alpha` snaps to the slider's steps of `0.1` in `[0.3, 1.0]`.
    pub fn set_transparency(&mut self, alpha: f32) {
        self.alpha = (alpha * 10.0).round().clamp(3.0, 10.0) / 10.0;
    }

    /// Adapt the overlay colour to the scatter's colormap (silx
    /// `_adjustColorAndBrushSize`: `cursorColorForColormap`).
    pub fn set_overlay_color_for_colormap(&mut self, colormap: &crate::core::colormap::Colormap) {
        let [r, g, b, _] = colormap.cursor_color;
        self.color = Color32::from_rgb(r, g, b);
    }

    /// Set the overlay colour of one level, or of all levels with `None`
    /// (silx `setMaskColors`).
    pub fn set_mask_colors(&mut self, rgb: [u8; 3], level: Option<u8>) {
        self.colors.set(rgb, level);
    }

    /// Put every level back on the base colour (silx `resetMaskColors`,
    /// which resets every level for any `level` argument).
    pub fn reset_mask_colors(&mut self) {
        self.colors.reset();
    }

    /// The per-level overlay colours as RGB floats in `[0, 1]` (silx
    /// `getMaskColors`): 256 entries, black where no colour was ever given.
    pub fn mask_colors(&self) -> Vec<[f32; 3]> {
        self.colors.colors()
    }

    /// The colour of the current level (its own, else the base colour).
    pub fn current_mask_color(&self) -> Color32 {
        self.colors.color(self.level, self.color)
    }

    /// The 256-entry colormap of the mask scatter (silx `_setMaskColors`):
    /// level 0 transparent, the current level at the transparency, other
    /// levels at half. nan colours the mask scatter with it.
    pub fn overlay_lut(&self) -> [[u8; 4]; 256] {
        self.colors.lut(self.color, self.level, self.alpha)
    }

    /// The selected threshold mode (silx `thresholdActionGroup`).
    pub fn threshold_mode(&self) -> ThresholdMode {
        self.threshold.mode
    }

    /// Select the threshold mode (silx `_thresholdActionGroupTriggered`).
    pub fn set_threshold_mode(&mut self, mode: ThresholdMode) {
        self.threshold.mode = mode;
    }

    /// "Apply mask" (silx `_maskBtnClicked`): Below needs Min, Above needs
    /// Max, Between both; an empty field does nothing. Returns whether the
    /// mask was updated (and committed).
    pub fn apply_threshold(&mut self, values: &[f64]) -> bool {
        let threshold = self.threshold.threshold();
        threshold.is_some_and(|threshold| {
            self.mask_by_threshold(values, threshold);
            true
        })
    }

    /// Mask `values` by `threshold` at the current level and commit.
    fn mask_by_threshold(&mut self, values: &[f64], threshold: Threshold) {
        let level = self.level;
        match threshold {
            Threshold::Below(min) => self.update_below_threshold(level, values, min, true),
            Threshold::Between(min, max) => {
                self.update_between_thresholds(level, values, min, max, true)
            }
            Threshold::Above(max) => self.update_above_threshold(level, values, max, true),
        }
        self.commit();
    }

    /// A finished shape (silx `_plotDrawEvent` rectangle / ellipse / polygon
    /// branches): masks or unmasks the points inside at the current level and
    /// commits.
    pub fn apply_shape(&mut self, params: &DrawParams, px: &[f64], py: &[f64], do_mask: bool) {
        let level = self.level;
        match params {
            DrawParams::Rectangle {
                x,
                y,
                width,
                height,
            } => self.update_rectangle(
                level,
                (*y, *x),
                (height.abs(), width.abs()),
                px,
                py,
                do_mask,
            ),
            DrawParams::Ellipse { center, semi_axes } => self.update_ellipse(
                level,
                center.1,
                center.0,
                semi_axes.1,
                semi_axes.0,
                px,
                py,
                do_mask,
            ),
            DrawParams::Polygon { vertices } => {
                let v: Vec<(f64, f64)> = vertices.iter().map(|&(x, y)| (y, x)).collect();
                self.update_polygon(level, &v, px, py, do_mask);
            }
            _ => return,
        }
        self.commit();
    }

    /// Load a mask file chosen by extension (silx `load`): `.npy`, `.txt`,
    /// `.csv`. The length must match `npoints`.
    pub fn load(&mut self, path: &std::path::Path, npoints: usize) -> Result<(), String> {
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(str::to_lowercase)
            .unwrap_or_default();
        let format = match ext.as_str() {
            "npy" => ScatterMaskFormat::Npy,
            "csv" => ScatterMaskFormat::Csv,
            "txt" => ScatterMaskFormat::Txt,
            other => return Err(format!("Extension '{other}' is not supported.")),
        };
        let bytes = std::fs::read(path).map_err(|e| strerror(&e))?;
        let mask = decode_scatter_mask(&bytes, format)?;
        self.set_selection_mask(Some(&mask), npoints)?;
        self.events.push(MaskEvent::Loaded(path.to_path_buf()));
        Ok(())
    }

    /// The panel and, with the plot response, the on-plot drawing — the one
    /// call a scatter view makes per frame (silx `ScatterMaskToolsWidget`
    /// controls + `_plotDrawEvent`). The caller re-uploads the mask scatter
    /// with [`Self::overlay_lut`] / [`mask_symbol_size`] afterwards.
    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        points: &ScatterPoints<'_>,
        plot_response: Option<&PlotResponse>,
    ) {
        if let Some(pr) = plot_response {
            self.handle_draw(ui, pr, points);
        }
        self.show_panel(ui, points);
    }

    /// The panel in its own Qt layout (silx `ScatterMaskToolsWidget`).
    pub(crate) fn show_panel(&mut self, ui: &mut egui::Ui, points: &ScatterPoints<'_>) {
        MaskPanel::show(ui, |panel| self.show_panel_items(panel, points));
        show_mask_message(ui.ctx(), &mut self.message);
    }

    fn show_panel_items(&mut self, panel: &mut MaskPanel<'_>, points: &ScatterPoints<'_>) {
        let enabled = !points.x.is_empty();
        panel.enabled(enabled, |panel| {
            panel.group_box("Mask", |ui| {
                self.show_mask_actions(ui, points.x.len());
                if self.multiple_masks == MultipleMasks::Exclusive {
                    let mut level = self.level;
                    if level_row(ui, &mut level) {
                        self.level = level;
                    }
                }
                let mut alpha = self.alpha;
                if display_rows(ui, &mut alpha) {
                    self.set_transparency(alpha);
                }
            });
            panel.group_box("Draw tools", |ui| {
                draw_tool_rows(ui, &mut self.tool, &mut self.mask_state, true);
                if self.tool == MaskTool::Pencil {
                    pencil_rows(ui, &mut self.brush_size);
                }
            });
            self.show_threshold(panel, points);
            panel.group_box("Other tools", |ui| {
                if column_push_button(
                    ui,
                    "Mask not finite values",
                    true,
                    "Mask Not a Number and infinite values",
                ) {
                    self.mask_not_finite(points.values);
                    self.commit();
                }
            });
        });
    }

    /// The silx "Mask" group's action row: load, save, undo, redo, invert,
    /// clear, clear all.
    fn show_mask_actions(&mut self, ui: &mut egui::Ui, npoints: usize) {
        // silx `clearAction` shortcut `QKeySequence.Delete`; a focused text
        // field keeps its own Delete.
        let clear_key = !ui.ctx().egui_wants_keyboard_input()
            && !crate::widget::detached::blocked_by_modal(ui)
            && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Delete));
        let action = mask_action_row(
            ui,
            self.can_undo(),
            self.can_redo(),
            self.multiple_masks == MultipleMasks::Exclusive,
        )
        .or(clear_key.then_some(MaskAction::Clear));
        #[cfg(target_arch = "wasm32")]
        let _ = npoints;
        match action {
            #[cfg(not(target_arch = "wasm32"))]
            Some(MaskAction::Load) => self.load_dialog(npoints),
            #[cfg(not(target_arch = "wasm32"))]
            Some(MaskAction::Save) => self.save_dialog(),
            Some(MaskAction::Undo) => {
                self.undo();
            }
            Some(MaskAction::Redo) => {
                self.redo();
            }
            Some(MaskAction::Invert) => {
                self.invert();
                self.commit();
            }
            Some(MaskAction::Clear) => {
                self.clear();
                self.commit();
            }
            Some(MaskAction::ClearAll) => {
                self.clear_all();
                self.commit();
            }
            None => {}
        }
    }

    fn show_threshold(&mut self, panel: &mut MaskPanel<'_>, points: &ScatterPoints<'_>) {
        let item = points.colormap.map(|c| (c, points.values));
        if let Some(threshold) = threshold_group(panel, &mut self.threshold, true, item) {
            self.mask_by_threshold(points.values, threshold);
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn file_dialog(&self) -> rfd::FileDialog {
        scatter_mask_filters().iter().fold(
            rfd::FileDialog::new().set_directory(self.mask_file_directory()),
            |dialog, (name, exts)| dialog.add_filter(*name, exts),
        )
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn load_dialog(&mut self, npoints: usize) {
        if let Some(path) = self.file_dialog().pick_file() {
            self.load_mask_file(&path, npoints);
        }
    }

    /// silx `_loadMask` once its dialog returns `path`: load it and raise
    /// the Critical box for a failure (ScatterMaskToolsWidget.py:450-467).
    #[cfg(not(target_arch = "wasm32"))]
    fn load_mask_file(&mut self, path: &std::path::Path, npoints: usize) {
        self.mask_file_dir = path.parent().map(|p| p.to_path_buf());
        self.message = self
            .load(path, npoints)
            .err()
            .map(|e| MaskMessage::load_failed(&e));
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn save_dialog(&mut self) {
        if let Some(path) = self.file_dialog().save_file() {
            self.save_mask_file(path);
        }
    }

    /// silx `_saveMask` once its dialog returns `chosen`: name the file by
    /// [`save_name`], replace an existing file, write the mask in that
    /// filter's format and raise the Critical box for a failure
    /// (ScatterMaskToolsWidget.py:469-526).
    #[cfg(not(target_arch = "wasm32"))]
    fn save_mask_file(&mut self, chosen: std::path::PathBuf) {
        let (path, kind) = save_name(chosen, &scatter_mask_filters());
        if let Err(message) = remove_existing(&path) {
            self.message = Some(message);
            return;
        }
        self.mask_file_dir = path.parent().map(|p| p.to_path_buf());
        let format = match kind {
            "csv" => ScatterMaskFormat::Csv,
            _ => ScatterMaskFormat::Npy,
        };
        self.message = self
            .save(&path, format)
            .err()
            .map(|e| MaskMessage::save_failed(&path, &e));
    }

    /// Whether [`Self::handle_draw`] draws a polygon over the points the mask
    /// covers, so the plot's menu offers "Close the polygon"
    /// ([`PlotView::with_polygon_draw`](crate::widget::plot_widget::PlotView::with_polygon_draw)).
    pub fn draws_polygon(&self) -> bool {
        self.tool == MaskTool::Polygon && !self.mask.is_empty()
    }

    /// The scale of the plot's active image, `None` without one: the pencil
    /// preview is a circle of the pencil width in that image's pixels, an
    /// ellipse in data space (silx `DrawFreeHand.updatePencilShape`,
    /// PlotInteraction.py:1002-1017).
    pub fn set_active_image_scale(&mut self, scale: Option<(f64, f64)>) {
        self.image_scale = scale.unwrap_or((1.0, 1.0));
    }

    /// Drive the active tool from the plot pointer (silx `_plotDrawEvent`)
    /// and paint its preview.
    pub fn handle_draw(
        &mut self,
        ui: &egui::Ui,
        plot_response: &PlotResponse,
        points: &ScatterPoints<'_>,
    ) {
        if points.x.is_empty() {
            return;
        }
        match self.tool {
            MaskTool::Pencil => {
                self.shape_draw = None;
                self.handle_pencil(ui, plot_response, points);
                self.paint_brush_preview(ui, plot_response, points);
            }
            MaskTool::Rectangle | MaskTool::Polygon | MaskTool::Ellipse => {
                let mode = self.tool.draw_mode().expect("shape tool");
                let arming = (mode, self.level, self.alpha, self.current_mask_color());
                let events = ShapeDraw::drive(&mut self.shape_draw, arming, plot_response);
                for event in &events {
                    let DrawEvent::Finished { params, .. } = event else {
                        continue;
                    };
                    let ctrl = ui.input(|i| i.modifiers.command);
                    let do_mask = self.mask_state ^ ctrl;
                    self.apply_shape(params, points.x, points.y, do_mask);
                }
                if let Some(draw) = &self.shape_draw {
                    let painter = ui
                        .ctx()
                        .layer_painter(egui::LayerId::new(
                            egui::Order::Foreground,
                            egui::Id::unique("scatter-mask-shape-preview"),
                        ))
                        .with_clip_rect(plot_response.transform.area);
                    let style = SelectionStyle::new(FillMode::Hatch, self.current_mask_color());
                    paint_draw_preview(
                        &painter,
                        plot_response.response.rect,
                        &plot_response.transform,
                        draw.state(),
                        style,
                    );
                }
            }
            MaskTool::None => {
                self.shape_draw = None;
                self.last_pencil = None;
                self.stroke_active = false;
            }
        }
    }

    fn pencil_width(&self, points: &ScatterPoints<'_>) -> f64 {
        scatter_pencil_width(f64::from(self.brush_size), points.x, points.y)
    }

    fn handle_pencil(&mut self, ui: &egui::Ui, pr: &PlotResponse, points: &ScatterPoints<'_>) {
        let response = &pr.response;
        let ctx = &response.ctx;
        let events = ctx.input(|i| i.events.clone());
        let mut active = self.stroke_active;
        let steps = pencil_steps(&events, &mut active, pr.transform.area, |pos| {
            ctx.layer_id_at(pos) == Some(response.layer_id)
        });
        let width = self.pencil_width(points);
        for (pos, finished) in steps {
            let (x, y) = pr.transform.pixel_to_data(pos);
            let ctrl = ui.input(|i| i.modifiers.command);
            // silx `_isMasking()`: the Mask/Unmask state, flipped by Ctrl.
            let base = self.tool == MaskTool::Pencil && self.mask_state;
            let do_mask = base ^ ctrl;
            let level = self.level;
            self.pencil_step(level, (x, y), width, finished, points.x, points.y, do_mask);
        }
        self.stroke_active = active;
    }

    fn paint_brush_preview(&self, ui: &egui::Ui, pr: &PlotResponse, points: &ScatterPoints<'_>) {
        paint_pencil_preview(
            ui,
            pr,
            self.stroke_active,
            self.pencil_width(points),
            self.image_scale,
            self.current_mask_color(),
            "scatter-mask-brush-preview",
        );
    }

    // --- Undo / redo (silx BaseMask history) ---

    /// Commit the current mask to the undo history.
    ///
    /// Mirrors silx `BaseMask.commit`.
    pub fn commit(&mut self) {
        self.history.commit(&self.mask);
    }

    /// Restore the previous mask snapshot, if any. Returns `true` if applied.
    ///
    /// Mirrors silx `BaseMask.undo`.
    pub fn undo(&mut self) -> bool {
        if let Some(snapshot) = self.history.undo() {
            self.mask = snapshot;
            self.events.push(MaskEvent::Changed);
            true
        } else {
            false
        }
    }

    /// Restore the most recently undone snapshot, if any. Returns `true` if
    /// applied.
    ///
    /// Mirrors silx `BaseMask.redo`.
    pub fn redo(&mut self) -> bool {
        if let Some(snapshot) = self.history.redo() {
            self.mask = snapshot;
            self.events.push(MaskEvent::Changed);
            true
        } else {
            false
        }
    }

    /// Reset the undo history to the current mask as the only baseline.
    ///
    /// Mirrors silx `BaseMask.resetHistory`.
    pub fn reset_history(&mut self) {
        self.history.reset(&self.mask);
    }

    /// Whether an undo is currently possible (silx `sigUndoable`).
    pub fn can_undo(&self) -> bool {
        self.history.can_undo()
    }

    /// Whether a redo is currently possible (silx `sigRedoable`).
    pub fn can_redo(&self) -> bool {
        self.history.can_redo()
    }

    // --- Selection operations on point arrays ---

    /// Mask or unmask the points at the given `indices` at `level`.
    ///
    /// Mirrors silx `ScatterMask.updatePoints` (ScatterMaskToolsWidget.py:89):
    /// when `mask` is true the points are set to `level`; otherwise only
    /// points already at `level` and in `indices` are cleared. Indices outside
    /// the buffer are ignored.
    pub fn update_points(&mut self, level: u8, indices: &[usize], mask: bool) {
        self.events.push(MaskEvent::Changed);
        for &idx in indices {
            if idx < self.mask.len() {
                if mask {
                    self.mask[idx] = level;
                } else if self.mask[idx] == level {
                    self.mask[idx] = 0;
                }
            }
        }
    }

    /// Mask or unmask points selected by a per-point boolean stencil at
    /// `level`.
    ///
    /// Mirrors silx `BaseMask.updateStencil` (_BaseMaskToolsWidget.py:249):
    /// when `mask` is true the stencil-true points are set to `level`,
    /// otherwise only points already at `level` and stencil-true are cleared.
    /// `stencil` must be the same length as the mask.
    pub fn update_stencil(&mut self, level: u8, stencil: &[bool], mask: bool) {
        self.events.push(MaskEvent::Changed);
        for (idx, &selected) in stencil.iter().enumerate() {
            if selected && idx < self.mask.len() {
                if mask {
                    self.mask[idx] = level;
                } else if self.mask[idx] == level {
                    self.mask[idx] = 0;
                }
            }
        }
    }

    /// Mask points inside a disk of the given radius centered at
    /// `center = (cx, cy)`.
    ///
    /// Mirrors silx `ScatterMask.updateDisk` (ScatterMaskToolsWidget.py:137):
    /// the stencil is `(y - cy)^2 + (x - cx)^2 < radius^2` (strict). `x` and
    /// `y` are the point coordinate arrays (same length as the mask).
    pub fn update_disk(
        &mut self,
        level: u8,
        center: (f64, f64),
        radius: f64,
        x: &[f64],
        y: &[f64],
    ) {
        self.update_disk_with_mask(level, center, radius, x, y, true);
    }

    /// [`update_disk`] with an explicit mask/unmask flag. `center = (cx, cy)`.
    ///
    /// [`update_disk`]: Self::update_disk
    pub fn update_disk_with_mask(
        &mut self,
        level: u8,
        center: (f64, f64),
        radius: f64,
        x: &[f64],
        y: &[f64],
        mask: bool,
    ) {
        let (cx, cy) = center;
        let r2 = radius * radius;
        let stencil: Vec<bool> = x
            .iter()
            .zip(y.iter())
            .map(|(&px, &py)| {
                let dy = py - cy;
                let dx = px - cx;
                dy * dy + dx * dx < r2
            })
            .collect();
        self.update_stencil(level, &stencil, mask);
    }

    /// Mask or unmask points inside a polygon at `level`.
    ///
    /// Mirrors silx `ScatterMask.updatePolygon` (ScatterMaskToolsWidget.py:107):
    /// a `Polygon.is_inside(y, x)` test per point. `vertices` are `(y, x)`
    /// corners (matching the silx call site, which passes plot `(y, x)`); `x`
    /// and `y` are the point coordinate arrays. `Polygon` stores its vertices
    /// as float32 and `is_inside` takes C floats (image/shapes.pyx:55-59, 76),
    /// so only the inside test runs in `f32`.
    pub fn update_polygon(
        &mut self,
        level: u8,
        vertices: &[(f64, f64)],
        x: &[f64],
        y: &[f64],
        mask: bool,
    ) {
        let polygon: Vec<(f32, f32)> = vertices
            .iter()
            .map(|&(row, col)| (row as f32, col as f32))
            .collect();
        let n = x.len().min(y.len());
        let indices: Vec<usize> = (0..n)
            .filter(|&idx| point_in_polygon(&polygon, y[idx] as f32, x[idx] as f32))
            .collect();
        self.update_points(level, &indices, mask);
    }

    /// Mask or unmask points inside a rectangle at `level`.
    ///
    /// Mirrors silx `ScatterMask.updateRectangle` (ScatterMaskToolsWidget.py:124):
    /// the rectangle is built as the 4-vertex polygon
    /// `[(y, x), (y+height, x), (y+height, x+width), (y, x+width)]` then the
    /// polygon test is applied. `anchor = (y, x)` is the bottom-left corner and
    /// `size = (height, width)`; `px`/`py` are the point coordinate arrays.
    pub fn update_rectangle(
        &mut self,
        level: u8,
        anchor: (f64, f64),
        size: (f64, f64),
        px: &[f64],
        py: &[f64],
        mask: bool,
    ) {
        let (y, x) = anchor;
        let (height, width) = size;
        let vertices = [
            (y, x),
            (y + height, x),
            (y + height, x + width),
            (y, x + width),
        ];
        self.update_polygon(level, &vertices, px, py, mask);
    }

    /// Mask or unmask points inside an ellipse at `level`.
    ///
    /// Mirrors silx `ScatterMask.updateEllipse`
    /// (ScatterMaskToolsWidget.py:150-168): a point is inside when
    /// `(px - ccol)²/radius_c² + (py - crow)²/radius_r² <= 1.0` — INCLUSIVE,
    /// unlike the disk's strict `<`. `(crow, ccol)` is the center in `(y, x)`
    /// order and `radius_r`/`radius_c` the per-axis radii; `x`/`y` are the
    /// point coordinate arrays.
    #[allow(clippy::too_many_arguments)] // positional mirror of the silx signature
    pub fn update_ellipse(
        &mut self,
        level: u8,
        crow: f64,
        ccol: f64,
        radius_r: f64,
        radius_c: f64,
        x: &[f64],
        y: &[f64],
        mask: bool,
    ) {
        let n = x.len().min(y.len());
        let indices: Vec<usize> = (0..n)
            .filter(|&idx| {
                let dx = x[idx] - ccol;
                let dy = y[idx] - crow;
                dx * dx / (radius_c * radius_c) + dy * dy / (radius_r * radius_r) <= 1.0
            })
            .collect();
        self.update_points(level, &indices, mask);
    }

    /// Mask or unmask points inside a rectangle defined by a line (two end
    /// points) and a width at `level`.
    ///
    /// Mirrors silx `ScatterMask.updateLine`
    /// (ScatterMaskToolsWidget.py:170-194): the band is the 4-vertex polygon
    /// spanned by offsetting both end points by `±width/2` perpendicular to
    /// the line, with `theta = atan((y1 - y0)/(x1 - x0))` — plain `atan` of
    /// the slope, and `theta = 0` for a vertical line (silx's own rule; the
    /// polygon then degenerates to zero width, so a vertical pencil stroke
    /// masks only through its disks — kept bug-for-bug). End points are
    /// `(y, x)`-ordered rows/columns; `x`/`y` are the point coordinate arrays.
    #[allow(clippy::too_many_arguments)] // positional mirror of the silx signature
    pub fn update_line(
        &mut self,
        level: u8,
        y0: f64,
        x0: f64,
        y1: f64,
        x1: f64,
        width: f64,
        x: &[f64],
        y: &[f64],
        mask: bool,
    ) {
        let theta = if x1 != x0 {
            ((y1 - y0) / (x1 - x0)).atan()
        } else {
            0.0
        };
        let w_sin = width / 2.0 * theta.sin();
        let w_cos = width / 2.0 * theta.cos();
        let vertices = [
            (y0 - w_cos, x0 + w_sin),
            (y0 + w_cos, x0 - w_sin),
            (y1 + w_cos, x1 - w_sin),
            (y1 - w_cos, x1 + w_sin),
        ];
        self.update_polygon(level, &vertices, x, y, mask);
    }

    // --- Threshold / not-finite over the point value array ---

    /// Mask or unmask points whose value is below `threshold` at `level`.
    ///
    /// Mirrors silx `BaseMask.updateBelowThreshold` over the scatter value
    /// array (`values < threshold`).
    pub fn update_below_threshold(
        &mut self,
        level: u8,
        values: &[f64],
        threshold: f64,
        mask: bool,
    ) {
        let stencil: Vec<bool> = values.iter().map(|&v| v < threshold).collect();
        self.update_stencil(level, &stencil, mask);
    }

    /// Mask or unmask points whose value is within `[min, max]` at `level`.
    ///
    /// Mirrors silx `BaseMask.updateBetweenThresholds`
    /// (`min <= value <= max`, inclusive).
    pub fn update_between_thresholds(
        &mut self,
        level: u8,
        values: &[f64],
        min: f64,
        max: f64,
        mask: bool,
    ) {
        let stencil: Vec<bool> = values.iter().map(|&v| min <= v && v <= max).collect();
        self.update_stencil(level, &stencil, mask);
    }

    /// Mask or unmask points whose value is above `threshold` at `level`.
    ///
    /// Mirrors silx `BaseMask.updateAboveThreshold` (`value > threshold`).
    pub fn update_above_threshold(
        &mut self,
        level: u8,
        values: &[f64],
        threshold: f64,
        mask: bool,
    ) {
        let stencil: Vec<bool> = values.iter().map(|&v| v > threshold).collect();
        self.update_stencil(level, &stencil, mask);
    }

    /// Mask every point whose value is not finite (NaN or +/-infinity) at the
    /// current level.
    ///
    /// Mirrors silx `_BaseMaskToolsWidget.updateNotFinite` over the scatter
    /// value array (`~numpy.isfinite(values)`).
    pub fn mask_not_finite(&mut self, values: &[f64]) {
        let stencil: Vec<bool> = values.iter().map(|&v| !v.is_finite()).collect();
        self.update_stencil(self.level, &stencil, true);
    }
}

/// Point-in-polygon test, faithful to `silx.image.shapes.Polygon.is_inside`
/// (image/shapes.pyx:64-102).
///
/// `vertices` are `(row, col)` (equivalently `(y, x)`) corners stored as the
/// silx `Polygon` does, in `f32`. A horizontal ray crossing count (xor) gives
/// the inside test; the closing segment from the last vertex to the first is
/// included by seeding the previous point with the last vertex. Returns
/// `false` for fewer than 1 vertex.
pub fn point_in_polygon(vertices: &[(f32, f32)], row: f32, col: f32) -> bool {
    let nvert = vertices.len();
    if nvert == 0 {
        return false;
    }

    let mut is_inside = false;
    // Start the previous point at the last vertex so the closing segment is
    // visited (silx: pt1 = vertices[nvert - 1]).
    let (mut pt1y, mut pt1x) = vertices[nvert - 1];
    for &(pt2y, pt2x) in vertices {
        if ((pt1y <= row && row < pt2y) || (pt2y <= row && row < pt1y))
            // Extra (optional) condition matching silx to skip work.
            && (col <= pt1x || col <= pt2x)
        {
            let xinters = (row - pt1y) * (pt2x - pt1x) / (pt2y - pt1y) + pt1x;
            if col < xinters {
                is_inside = !is_inside;
            }
        }
        pt1y = pt2y;
        pt1x = pt2x;
    }
    is_inside
}

/// The scatter pencil width in data coordinates: the widget pencil size scaled
/// by 1% of the scatter's data extent — silx
/// `ScatterMaskToolsWidget._getPencilWidth`
/// (`width *= 0.01 * self._data_extent`, ScatterMaskToolsWidget.py:532-540)
/// with `_data_extent = max(xMax - xMin, yMax - yMin)` over the scatter's
/// coordinates (`_adjustColorAndBrushSize`, :318-327), whose silx `min_max`
/// ignores NaN and keeps infinities. Returns `base_width` unscaled when the
/// data is empty (silx `_data_extent = None` skips the scaling).
pub fn scatter_pencil_width(base_width: f64, x: &[f64], y: &[f64]) -> f64 {
    if x.is_empty() || y.is_empty() {
        return base_width;
    }
    let extent = |vals: &[f64]| {
        let (lo, hi) = min_max_with_inf(vals);
        hi - lo
    };
    let (dx, dy) = (extent(x), extent(y));
    // Python's max(dx, dy) is dy only when dy > dx, so a NaN dx stays.
    base_width * 0.01 * if dy > dx { dy } else { dx }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// silx draws the pencil and the shape being drawn in
    /// `getCurrentMaskColor()` (_BaseMaskToolsWidget.py:1126-1162): the
    /// selected level's own colour, else the default overlay colour.
    #[test]
    fn the_draw_preview_takes_the_selected_levels_colour() {
        use crate::test_util::HeadlessRun;
        use crate::widget::mask_tools::tests::stroke_colours;
        use crate::widget::plot_widget::{PlotInteractionMode, PlotView};
        let base = Color32::from_rgb(200, 30, 180);
        let own = Color32::from_rgb(12, 200, 34);
        let points = ScatterPoints {
            x: &[2.0, 18.0],
            y: &[2.0, 18.0],
            values: &[0.0, 1.0],
            colormap: None,
        };
        for tool in [MaskTool::Pencil, MaskTool::Rectangle] {
            let ctx = egui::Context::default();
            let mut plot = crate::core::plot::Plot::new(0);
            plot.limits = (0.0, 20.0, 0.0, 20.0);
            let mut w = ScatterMaskWidget::new(2);
            w.tool = tool;
            w.color = base;
            w.set_mask_colors([12, 200, 34], Some(2));
            let mut frame = |w: &mut ScatterMaskWidget, events: Vec<egui::Event>| {
                let raw = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(300.0, 300.0),
                    )),
                    events,
                    ..Default::default()
                };
                let mut area = egui::Rect::NOTHING;
                let out = ctx.run_headless(raw, |ui| {
                    let mode = PlotInteractionMode::MaskDraw;
                    let resp = PlotView::new().show_with_interaction(ui, &mut plot, mode);
                    area = resp.transform.area;
                    w.handle_draw(ui, &resp, &points);
                });
                (area, stroke_colours(&out.shapes))
            };
            let (area, _) = frame(&mut w, vec![]);
            let a = area.center() - egui::vec2(40.0, 40.0);
            let b = area.center() + egui::vec2(40.0, 40.0);
            for (level, colour) in [(2, own), (1, base)] {
                // A level change re-arms the draw, so each level starts its own.
                w.level = level;
                frame(&mut w, vec![egui::Event::PointerMoved(a), button(a, true)]);
                let (_, colours) = frame(&mut w, vec![egui::Event::PointerMoved(b)]);
                assert!(colours.contains(&colour), "{tool:?} at level {level}");
                let other = if colour == own { base } else { own };
                assert!(!colours.contains(&other), "{tool:?} at level {level}");
                frame(&mut w, vec![button(b, false)]);
            }
        }
    }

    /// The scatter pencil preview is scaled by the plot's active image
    /// scale too, read by silx's `updatePencilShape` whatever the mask
    /// widget (PlotInteraction.py:1002-1017); `None` keeps the circle.
    #[test]
    fn the_pencil_preview_is_scaled_by_the_active_image_scale() {
        use crate::test_util::HeadlessRun;
        use crate::widget::mask_tools::tests::pencil_ring_size;
        use crate::widget::plot_widget::{PlotInteractionMode, PlotView};
        let points = ScatterPoints {
            x: &[2.0, 18.0],
            y: &[2.0, 18.0],
            values: &[0.0, 1.0],
            colormap: None,
        };
        let ring = |scale: Option<(f64, f64)>| {
            let ctx = egui::Context::default();
            let mut plot = crate::core::plot::Plot::new(0);
            plot.limits = (0.0, 20.0, 0.0, 20.0);
            let mut w = ScatterMaskWidget::new(2);
            w.tool = MaskTool::Pencil;
            w.brush_size = 20;
            w.color = Color32::from_rgb(20, 20, 120);
            w.set_active_image_scale(scale);
            let mut frame = |events: Vec<egui::Event>| {
                let raw = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(300.0, 300.0),
                    )),
                    events,
                    ..Default::default()
                };
                let mut area = egui::Rect::NOTHING;
                let out = ctx.run_headless(raw, |ui| {
                    let mode = PlotInteractionMode::MaskDraw;
                    let resp = PlotView::new().show_with_interaction(ui, &mut plot, mode);
                    area = resp.transform.area;
                    w.handle_draw(ui, &resp, &points);
                });
                (area, out.shapes)
            };
            let (area, _) = frame(vec![]);
            let (_, shapes) = frame(vec![egui::Event::PointerMoved(area.center())]);
            pencil_ring_size(&shapes)
        };
        let plain = ring(None);
        assert_eq!(ring(Some((1.0, 1.0))), plain);
        let scaled = ring(Some((2.0, -0.5)));
        assert!(
            (scaled.x / plain.x - 2.0).abs() < 1e-3,
            "{plain:?} -> {scaled:?}"
        );
        assert!(
            (scaled.y / plain.y - 0.5).abs() < 1e-3,
            "{plain:?} -> {scaled:?}"
        );
    }

    fn button(pos: egui::Pos2, pressed: bool) -> egui::Event {
        egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        }
    }

    /// silx re-arms the draw mode on `_updateColors`, that is on a level,
    /// transparency or colour change (_BaseMaskToolsWidget.py:1054-1088), and
    /// re-arming cancels the polygon in progress (PlotInteraction.py:1863-1866).
    #[test]
    fn a_level_transparency_or_colour_change_drops_the_polygon_in_progress() {
        use crate::test_util::HeadlessRun;
        use crate::widget::mask_tools::tests::stroke_colours;
        use crate::widget::plot_widget::{PlotInteractionMode, PlotView};
        let base = Color32::from_rgb(200, 30, 180);
        let own = Color32::from_rgb(12, 200, 34);
        let points = ScatterPoints {
            x: &[2.0, 18.0],
            y: &[2.0, 18.0],
            values: &[0.0, 1.0],
            colormap: None,
        };
        type Change = fn(&mut ScatterMaskWidget);
        let changes: [(&str, Change); 4] = [
            ("none", |_| {}),
            ("level", |w| w.level = 2),
            ("transparency", |w| w.set_transparency(0.5)),
            ("colour", |w| w.set_mask_colors([12, 200, 34], Some(1))),
        ];
        for (name, change) in changes {
            let ctx = egui::Context::default();
            let mut plot = crate::core::plot::Plot::new(0);
            plot.limits = (0.0, 20.0, 0.0, 20.0);
            let mut w = ScatterMaskWidget::new(2);
            w.tool = MaskTool::Polygon;
            w.color = base;
            let mut frame = |w: &mut ScatterMaskWidget, events: Vec<egui::Event>| {
                let raw = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(300.0, 300.0),
                    )),
                    events,
                    ..Default::default()
                };
                let mut area = egui::Rect::NOTHING;
                let out = ctx.run_headless(raw, |ui| {
                    let mode = PlotInteractionMode::MaskDraw;
                    let resp = PlotView::new().show_with_interaction(ui, &mut plot, mode);
                    area = resp.transform.area;
                    w.handle_draw(ui, &resp, &points);
                });
                (area, stroke_colours(&out.shapes))
            };
            let (area, _) = frame(&mut w, vec![]);
            let at = |dx: f32, dy: f32| area.center() + egui::vec2(dx, dy);
            for p in [at(-40.0, -40.0), at(40.0, -40.0)] {
                frame(&mut w, vec![egui::Event::PointerMoved(p), button(p, true)]);
                frame(&mut w, vec![button(p, false)]);
            }
            let (_, colours) = frame(&mut w, vec![egui::Event::PointerMoved(at(40.0, 40.0))]);
            assert!(colours.contains(&base), "{name}: the polygon is drawn");
            change(&mut w);
            let (_, colours) = frame(&mut w, vec![egui::Event::PointerMoved(at(-40.0, 40.0))]);
            let drawn = colours.contains(&base) || colours.contains(&own);
            assert_eq!(drawn, name == "none", "{name}");
        }
    }

    #[test]
    fn ellipse_test_is_inclusive_and_per_axis() {
        // silx updateEllipse (ScatterMaskToolsWidget.py:150-168):
        // (px-ccol)²/rc² + (py-crow)²/rr² <= 1.0 — INCLUSIVE, unlike the
        // disk's strict <. Center (row 0, col 0), radius_r = 1 (y), radius_c
        // = 2 (x): (±2, 0) and (0, ±1) lie exactly on the boundary.
        let x = [0.0_f64, 2.0, 0.0, 2.0, 2.1, 0.0];
        let y = [0.0_f64, 0.0, 1.0, 1.0, 0.0, 1.1];
        let mut m = ScatterMaskWidget::new(6);
        m.update_ellipse(1, 0.0, 0.0, 1.0, 2.0, &x, &y, true);
        // (0,0) in; (2,0) on boundary in; (0,1) on boundary in;
        // (2,1) sum=2 out; (2.1,0) out; (0,1.1) out.
        assert_eq!(m.mask, vec![1, 1, 1, 0, 0, 0]);
        // Unmask only clears the level's points inside.
        m.update_ellipse(1, 0.0, 0.0, 1.0, 2.0, &x, &y, false);
        assert_eq!(m.mask, vec![0; 6]);
    }

    #[test]
    fn line_masks_a_width_band_as_a_rotated_rectangle() {
        // silx updateLine (ScatterMaskToolsWidget.py:170-194): horizontal
        // line row 0, columns 0→4, width 2 → band |row| < 1 over x ∈ (0, 4).
        let x = [1.0_f64, 3.0, 1.0, 1.0, 5.0];
        let y = [0.0_f64, 0.5, -0.5, 1.5, 0.0];
        let mut m = ScatterMaskWidget::new(5);
        m.update_line(1, 0.0, 0.0, 0.0, 4.0, 2.0, &x, &y, true);
        assert_eq!(m.mask, vec![1, 1, 1, 0, 0], "in-band in, above/past out");
    }

    #[test]
    fn vertical_line_band_degenerates_like_silx() {
        // silx sets theta = 0 for x1 == x0, so the band polygon has zero
        // width — no point is inside (a vertical pencil stroke masks only
        // through its disks). Kept bug-for-bug.
        let x = [0.0_f64, 0.5];
        let y = [1.0_f64, 1.0];
        let mut m = ScatterMaskWidget::new(2);
        m.update_line(1, 0.0, 0.0, 2.0, 0.0, 2.0, &x, &y, true);
        assert_eq!(m.mask, vec![0, 0]);
    }

    #[test]
    fn pencil_stroke_paints_disks_and_lines_and_commits_once() {
        let px = [0.0_f64, 1.0, 2.0, 3.0, 1.0];
        let py = [0.0_f64, 0.0, 0.0, 0.0, 5.0];
        let mut m = ScatterMaskWidget::new(5);
        // First sample: disk only.
        m.pencil_step(1, (0.0, 0.0), 1.0, false, &px, &py, true);
        assert_eq!(m.mask, vec![1, 0, 0, 0, 0]);
        // Same position again: nothing new.
        m.pencil_step(1, (0.0, 0.0), 1.0, false, &px, &py, true);
        assert_eq!(m.mask, vec![1, 0, 0, 0, 0]);
        // Move to x=2: the line band covers x=1, the disk covers x=2.
        m.pencil_step(1, (2.0, 0.0), 1.0, true, &px, &py, true);
        assert_eq!(m.mask, vec![1, 1, 1, 0, 0]);
        assert!(m.can_undo(), "stroke committed on finish");
        // A new stroke starts without a line from the old end.
        m.pencil_step(1, (3.0, 0.0), 1.0, true, &px, &py, true);
        assert_eq!(m.mask, vec![1, 1, 1, 1, 0]);
    }

    #[test]
    fn save_formats_match_numpy() {
        let mut m = ScatterMaskWidget::new(3);
        m.mask = vec![0, 1, 2];
        let npy = m.encode(ScatterMaskFormat::Npy);
        assert_eq!(&npy[..6], b"\x93NUMPY");
        let hl = u16::from_le_bytes([npy[8], npy[9]]) as usize;
        assert_eq!((10 + hl) % 64, 0);
        let header = std::str::from_utf8(&npy[10..10 + hl]).unwrap();
        assert!(header.contains("'shape': (3,)"), "{header}");
        assert_eq!(&npy[10 + hl..], &[0, 1, 2]);
        let txt = String::from_utf8(m.encode(ScatterMaskFormat::Csv)).unwrap();
        assert_eq!(
            txt,
            "0.000000000000000000e+00\n1.000000000000000000e+00\n2.000000000000000000e+00\n"
        );
        assert_eq!(m.encode(ScatterMaskFormat::Txt), txt.into_bytes());
        assert_eq!(savetxt_value(255), "2.550000000000000000e+02");
    }

    #[test]
    fn pencil_width_scales_by_one_percent_of_data_extent() {
        // silx _getPencilWidth: width *= 0.01 * max(xMax-xMin, yMax-yMin)
        // (ScatterMaskToolsWidget.py:532-540, extent from :318-327).
        let x = [0.0_f64, 50.0, f64::NAN];
        let y = [0.0_f64, 10.0, 0.0];
        assert_eq!(scatter_pencil_width(4.0, &x, &y), 4.0 * 0.01 * 50.0);
        // Empty data: unscaled (silx _data_extent = None).
        assert_eq!(scatter_pencil_width(4.0, &[], &[]), 4.0);
        // All-NaN x: min_max gives NaN bounds, and max(nan, dy) keeps nan.
        assert!(scatter_pencil_width(4.0, &[f64::NAN], &[0.0, 1.0]).is_nan());
        assert_eq!(scatter_pencil_width(4.0, &[0.0, 1.0], &[f64::NAN]), 0.04);
    }

    #[test]
    fn disk_selects_points_within_radius() {
        // silx updateDisk stencil: (y-cy)^2 + (x-cx)^2 < r^2, strict.
        // Center (0,0), radius 2. Points at distance 0, 1, 2 (on boundary), 3.
        let x = [0.0_f64, 1.0, 2.0, 3.0];
        let y = [0.0_f64, 0.0, 0.0, 0.0];
        let mut m = ScatterMaskWidget::new(4);
        m.update_disk(1, (0.0, 0.0), 2.0, &x, &y);
        // dist^2 = 0, 1, 4, 9; r^2 = 4. Strict <: 0 and 1 selected, 2 (==4) not.
        assert_eq!(m.mask, vec![1, 1, 0, 0]);
    }

    #[test]
    fn disk_radius_boundary_is_strict() {
        // A point exactly on the disk boundary is excluded (strict <).
        let x = [2.0_f64];
        let y = [0.0_f64];
        let mut m = ScatterMaskWidget::new(1);
        m.update_disk(1, (0.0, 0.0), 2.0, &x, &y);
        assert_eq!(m.mask, vec![0]);
    }

    #[test]
    fn polygon_selects_interior_points() {
        // Unit square with corners (y, x): (0,0),(0,4),(4,4),(4,0).
        // Interior point (2,2) inside; (5,5) outside; (0,0) on a corner edge.
        let square = [(0.0_f64, 0.0), (0.0, 4.0), (4.0, 4.0), (4.0, 0.0)];
        // points: x, y arrays
        let x = [2.0_f64, 5.0, 1.0];
        let y = [2.0_f64, 5.0, 3.0];
        let mut m = ScatterMaskWidget::new(3);
        m.update_polygon(1, &square, &x, &y, true);
        // (2,2) inside, (5,5) outside, (3,1) inside.
        assert_eq!(m.mask, vec![1, 0, 1]);
    }

    #[test]
    fn point_in_polygon_triangle_inside_vs_outside() {
        // Triangle (y, x): (0,0), (0,4), (4,0).
        let tri = [(0.0_f32, 0.0), (0.0, 4.0), (4.0, 0.0)];
        // (1,1) is inside; (3,3) is outside (beyond the hypotenuse).
        assert!(point_in_polygon(&tri, 1.0, 1.0));
        assert!(!point_in_polygon(&tri, 3.0, 3.0));
    }

    #[test]
    fn rectangle_selects_points_inside() {
        // Rectangle anchored at (y=1, x=1) with height=2, width=2 -> covers
        // y in [1,3], x in [1,3]. Build via polygon corners as silx does.
        let x = [2.0_f64, 0.0, 5.0];
        let y = [2.0_f64, 0.0, 5.0];
        let mut m = ScatterMaskWidget::new(3);
        m.update_rectangle(1, (1.0, 1.0), (2.0, 2.0), &x, &y, true);
        // (2,2) inside; (0,0) and (5,5) outside.
        assert_eq!(m.mask, vec![1, 0, 0]);
    }

    #[test]
    fn update_points_masks_and_unmasks_by_index() {
        let mut m = ScatterMaskWidget::new(4);
        m.update_points(1, &[0, 2], true);
        assert_eq!(m.mask, vec![1, 0, 1, 0]);
        // Unmask only level-1 points among the given indices.
        m.mask[2] = 2; // change index 2 to a different level
        m.update_points(1, &[0, 2], false);
        // index 0 (level 1) cleared, index 2 (level 2) untouched.
        assert_eq!(m.mask, vec![0, 0, 2, 0]);
    }

    #[test]
    fn update_points_ignores_out_of_range_indices() {
        let mut m = ScatterMaskWidget::new(2);
        m.update_points(1, &[0, 5, 99], true);
        assert_eq!(m.mask, vec![1, 0]);
    }

    #[test]
    fn clear_only_affects_current_level() {
        // silx BaseMask.clear(level): only `level` points go to 0.
        let mut m = ScatterMaskWidget::new(4);
        m.mask = vec![1, 2, 1, 0];
        m.level = 1;
        m.clear();
        assert_eq!(m.mask, vec![0, 2, 0, 0]);
    }

    #[test]
    fn clear_all_resets_every_level() {
        let mut m = ScatterMaskWidget::new(4);
        m.mask = vec![1, 2, 255, 0];
        m.clear_all();
        assert_eq!(m.mask, vec![0, 0, 0, 0]);
    }

    #[test]
    fn invert_swaps_zero_and_current_level_only() {
        // silx BaseMask.invert(level): 0 <-> level, other levels untouched.
        let mut m = ScatterMaskWidget::new(4);
        m.mask = vec![0, 1, 2, 0];
        m.level = 1;
        m.invert();
        assert_eq!(m.mask, vec![1, 0, 2, 1]);
    }

    #[test]
    fn undo_then_redo_round_trips_one_change() {
        let mut m = ScatterMaskWidget::new(4);
        m.mask = vec![1, 0, 0, 0];
        m.commit();
        assert!(m.can_undo());

        assert!(m.undo());
        assert_eq!(m.mask, vec![0, 0, 0, 0]); // back to baseline
        assert!(!m.can_undo());
        assert!(m.can_redo());

        assert!(m.redo());
        assert_eq!(m.mask, vec![1, 0, 0, 0]);
        assert!(!m.can_redo());
    }

    #[test]
    fn undo_is_noop_with_only_baseline() {
        let mut m = ScatterMaskWidget::new(4);
        assert!(!m.can_undo());
        assert!(!m.undo());
    }

    #[test]
    fn threshold_below_is_strict() {
        let mut m = ScatterMaskWidget::new(4);
        let values = [0.0_f64, 1.0, 2.0, 3.0];
        m.update_below_threshold(1, &values, 2.0, true);
        assert_eq!(m.mask, vec![1, 1, 0, 0]);
    }

    #[test]
    fn threshold_between_is_inclusive() {
        let mut m = ScatterMaskWidget::new(5);
        let values = [0.0_f64, 1.0, 2.0, 3.0, 4.0];
        m.update_between_thresholds(1, &values, 1.0, 3.0, true);
        assert_eq!(m.mask, vec![0, 1, 1, 1, 0]);
    }

    #[test]
    fn threshold_above_is_strict() {
        let mut m = ScatterMaskWidget::new(4);
        let values = [0.0_f64, 1.0, 2.0, 3.0];
        m.update_above_threshold(1, &values, 2.0, true);
        assert_eq!(m.mask, vec![0, 0, 0, 1]);
    }

    #[test]
    fn mask_not_finite_masks_nan_and_infinities_only() {
        let mut m = ScatterMaskWidget::new(5);
        m.level = 1;
        let values = [0.0_f64, f64::NAN, f64::INFINITY, f64::NEG_INFINITY, 7.0];
        m.mask_not_finite(&values);
        assert_eq!(m.mask, vec![0, 1, 1, 1, 0]);
    }

    #[test]
    fn empty_mask_selection_is_noop() {
        // Boundary: zero points. Every selection op leaves an empty buffer.
        let mut m = ScatterMaskWidget::new(0);
        assert!(m.is_empty());
        m.update_disk(1, (0.0, 0.0), 1.0, &[], &[]);
        m.update_polygon(1, &[(0.0, 0.0), (1.0, 1.0), (0.0, 1.0)], &[], &[], true);
        m.mask_not_finite(&[]);
        assert!(m.mask.is_empty());
    }

    #[test]
    fn point_in_polygon_empty_vertices_is_false() {
        assert!(!point_in_polygon(&[], 0.0, 0.0));
    }

    // --- panel pieces ---

    #[test]
    fn mask_symbol_is_two_larger_than_the_data_symbol() {
        // silx _updatePlotMask: setSymbolSize(data size + 2.0).
        assert_eq!(mask_symbol_size(6.0), 8.0);
    }

    #[test]
    fn selection_mask_round_trips_and_rejects_a_wrong_length() {
        let mut m = ScatterMaskWidget::new(3);
        m.mask = vec![0, 1, 2];
        let npy = m.encode(ScatterMaskFormat::Npy);
        let back = decode_scatter_mask(&npy, ScatterMaskFormat::Npy).unwrap();
        assert_eq!(back, vec![0, 1, 2]);
        let txt = m.encode(ScatterMaskFormat::Csv);
        assert_eq!(
            decode_scatter_mask(&txt, ScatterMaskFormat::Csv).unwrap(),
            vec![0, 1, 2]
        );
        // setSelectionMask: same length as the data, else ValueError.
        assert_eq!(m.set_selection_mask(Some(&[2, 2, 2]), 3), Ok(3));
        assert_eq!(m.mask, vec![2, 2, 2]);
        assert!(m.can_undo(), "committed");
        assert!(m.set_selection_mask(Some(&[1, 1]), 3).is_err());
        // None resets.
        assert_eq!(m.set_selection_mask(None, 3), Ok(3));
        assert_eq!(m.mask, vec![0, 0, 0]);
    }

    #[test]
    fn resetting_the_selection_mask_is_undoable() {
        // silx BaseMask.reset only calls resetHistory when the shape changed;
        // resetSelectionMask then commits, so the reset is one undo step.
        let mut m = ScatterMaskWidget::new(3);
        m.update_points(1, &[0, 2], true);
        m.commit();
        assert_eq!(m.set_selection_mask(None, 3), Ok(3));
        assert_eq!(m.mask, [0, 0, 0]);
        assert!(m.can_undo());
        assert!(m.undo());
        assert_eq!(m.mask, [1, 0, 1]);
    }

    #[test]
    fn transparency_stays_within_the_silx_slider_range() {
        // transparencySlider spans 3..10 over maximum 10: alpha 0.3..=1.0.
        let mut m = ScatterMaskWidget::new(0);
        m.level = 2;
        m.set_transparency(0.0);
        let lut = m.overlay_lut();
        assert_eq!(lut[2][3], 76); // 0.3 * 256 truncated
        assert_eq!(lut[3][3], 38); // 0.15 * 256 truncated
        m.set_transparency(7.0);
        assert_eq!(m.overlay_lut()[2][3], 255);
        // The slider only holds whole steps of 1/10.
        m.set_transparency(0.46);
        assert_eq!(m.alpha, 0.5);
    }

    fn npy(descr: &str, shape: &str, body: &[u8]) -> Vec<u8> {
        // numpy format 1.0: magic, version, u16 header length, padded header.
        let mut h = format!("{{'descr': '{descr}', 'fortran_order': False, 'shape': {shape}, }}");
        while (10 + h.len() + 1) % 64 != 0 {
            h.push(' ');
        }
        h.push('\n');
        let mut out = b"\x93NUMPY\x01\x00".to_vec();
        out.extend((h.len() as u16).to_le_bytes());
        out.extend(h.as_bytes());
        out.extend(body);
        out
    }

    #[test]
    fn load_converts_any_numeric_npy_dtype_like_asarray_uint8() {
        // silx setSelectionMask: numpy.asarray(mask, dtype=numpy.uint8).
        let f8: Vec<u8> = [0.0f64, 1.0, 2.0, 255.0]
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .collect();
        let got = decode_scatter_mask(&npy("<f8", "(4,)", &f8), ScatterMaskFormat::Npy);
        assert_eq!(got, Ok(vec![0, 1, 2, 255]));
        let i4: Vec<u8> = [3i32, 0, 7].iter().flat_map(|v| v.to_le_bytes()).collect();
        let got = decode_scatter_mask(&npy("<i4", "(3,)", &i4), ScatterMaskFormat::Npy);
        assert_eq!(got, Ok(vec![3, 0, 7]));
    }

    #[test]
    fn load_rejects_a_two_dimensional_npy() {
        // A (2, 2) mask never equals the 1D scatter shape (ValueError).
        let got = decode_scatter_mask(&npy("|u1", "(2, 2)", &[0, 1, 1, 0]), ScatterMaskFormat::Npy);
        assert!(got.is_err());
    }

    #[test]
    fn mask_events_report_changes_saves_and_loads() {
        let mut m = ScatterMaskWidget::new(2);
        assert!(m.drain_events().is_empty());
        m.update_points(1, &[1], true);
        assert_eq!(m.drain_events(), vec![MaskEvent::Changed]);
        assert!(m.drain_events().is_empty());
        let mut path = std::env::temp_dir();
        path.push(format!("rsplot_scatter_events_{}.npy", std::process::id()));
        m.save(&path, ScatterMaskFormat::Npy).unwrap();
        assert_eq!(m.drain_events(), vec![MaskEvent::Saved(path.clone())]);
        m.load(&path, 2).unwrap();
        let events = m.drain_events();
        std::fs::remove_file(&path).ok();
        assert!(events.contains(&MaskEvent::Loaded(path)));
        assert!(events.contains(&MaskEvent::Changed));
        m.undo();
        assert_eq!(m.drain_events(), vec![MaskEvent::Changed]);
    }

    /// silx re-reads `_isMasking()` on every pencil event
    /// (ScatterMaskToolsWidget.py:588), so Ctrl pressed mid-stroke flips the
    /// direction from that event on.
    #[test]
    fn ctrl_toggled_mid_stroke_flips_the_pencil_direction() {
        use crate::test_util::HeadlessRun;
        use crate::widget::plot_widget::PlotView;
        let ctx = egui::Context::default();
        let mut plot = crate::core::plot::Plot::new(0);
        plot.limits = (0.0, 20.0, 0.0, 20.0);
        let xs: Vec<f64> = (0..20)
            .flat_map(|r| (0..20).map(move |_| f64::from(r) + 0.5))
            .collect();
        let ys: Vec<f64> = (0..20)
            .flat_map(|_| (0..20).map(|c| f64::from(c) + 0.5))
            .collect();
        let vals = vec![1.0_f64; xs.len()];
        let points = ScatterPoints {
            x: &xs,
            y: &ys,
            values: &vals,
            colormap: None,
        };
        let mut w = ScatterMaskWidget::new(xs.len());
        w.tool = MaskTool::Pencil;
        w.mask_state = true;
        w.brush_size = 60;
        let screen = egui::vec2(300.0, 300.0);
        let mut frame = |w: &mut ScatterMaskWidget, mut events: Vec<egui::Event>, ctrl: bool| {
            events.insert(
                0,
                egui::Event::ModifiersChanged(if ctrl {
                    egui::Modifiers::COMMAND
                } else {
                    egui::Modifiers::NONE
                }),
            );
            let raw = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, screen)),
                events,
                ..Default::default()
            };
            let mut area = egui::Rect::NOTHING;
            let _ = ctx.run_headless(raw, |ui| {
                let resp = PlotView::new().show(ui, &mut plot);
                area = resp.transform.area;
                w.handle_pencil(ui, &resp, &points);
            });
            area
        };
        let area = frame(&mut w, vec![], false);
        let a = area.center() - egui::vec2(60.0, 60.0);
        let b = area.center() + egui::vec2(60.0, 60.0);
        let c = area.center() + egui::vec2(60.0, -60.0);
        let masked = |w: &ScatterMaskWidget| w.mask.iter().filter(|&&v| v != 0).count();
        frame(
            &mut w,
            vec![
                egui::Event::PointerMoved(a),
                egui::Event::PointerButton {
                    pos: a,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
            false,
        );
        let pressed = masked(&w);
        assert!(pressed > 0, "the press masks");
        // Ctrl down: the a -> b segment unmasks, so the press disk shrinks.
        frame(&mut w, vec![egui::Event::PointerMoved(b)], true);
        let unmasked = masked(&w);
        assert!(unmasked < pressed, "Ctrl mid-stroke unmasks");
        // Ctrl released: the b -> c segment masks again.
        frame(&mut w, vec![egui::Event::PointerMoved(c)], false);
        assert!(masked(&w) > unmasked, "releasing Ctrl masks again");
    }

    /// silx `_isMasking()` follows the Mask/Unmask state, so the pencil with
    /// Unmask selected clears the mask (ScatterMaskToolsWidget.py:588).
    #[test]
    fn pencil_in_unmask_state_unmasks() {
        use crate::test_util::HeadlessRun;
        use crate::widget::plot_widget::PlotView;
        let ctx = egui::Context::default();
        let mut plot = crate::core::plot::Plot::new(0);
        plot.limits = (0.0, 20.0, 0.0, 20.0);
        let xs: Vec<f64> = (0..20)
            .flat_map(|r| (0..20).map(move |_| f64::from(r) + 0.5))
            .collect();
        let ys: Vec<f64> = (0..20)
            .flat_map(|_| (0..20).map(|c| f64::from(c) + 0.5))
            .collect();
        let vals = vec![1.0_f64; xs.len()];
        let points = ScatterPoints {
            x: &xs,
            y: &ys,
            values: &vals,
            colormap: None,
        };
        let mut w = ScatterMaskWidget::new(xs.len());
        w.tool = MaskTool::Pencil;
        w.mask_state = false;
        w.brush_size = 60;
        w.mask.fill(1);
        let screen = egui::vec2(300.0, 300.0);
        let mut frame = |w: &mut ScatterMaskWidget, events: Vec<egui::Event>| {
            let raw = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, screen)),
                events,
                ..Default::default()
            };
            let mut area = egui::Rect::NOTHING;
            let _ = ctx.run_headless(raw, |ui| {
                let resp = PlotView::new().show(ui, &mut plot);
                area = resp.transform.area;
                w.handle_pencil(ui, &resp, &points);
            });
            area
        };
        let area = frame(&mut w, vec![]);
        let a = area.center();
        frame(
            &mut w,
            vec![
                egui::Event::PointerMoved(a),
                egui::Event::PointerButton {
                    pos: a,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
        assert!(w.mask.contains(&0), "the pencil unmasked under the cursor");
    }

    /// The mask after a pencil click of `brush_size` at data `(x, y)` on a
    /// plot showing `limits`, over the scatter `points`.
    fn pencil_click(
        points: &ScatterPoints<'_>,
        limits: (f64, f64, f64, f64),
        brush_size: u32,
        (x, y): (f64, f64),
    ) -> Vec<u8> {
        use crate::test_util::HeadlessRun;
        use crate::widget::plot_widget::PlotView;
        let ctx = egui::Context::default();
        let mut plot = crate::core::plot::Plot::new(0);
        plot.limits = limits;
        let mut w = ScatterMaskWidget::new(points.x.len());
        w.tool = MaskTool::Pencil;
        w.mask_state = true;
        w.brush_size = brush_size;
        let screen = egui::vec2(300.0, 300.0);
        let mut frame = |w: &mut ScatterMaskWidget, events: Vec<egui::Event>| {
            let raw = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, screen)),
                events,
                ..Default::default()
            };
            let mut transform = None;
            let _ = ctx.run_headless(raw, |ui| {
                let resp = PlotView::new().show(ui, &mut plot);
                transform = Some(resp.transform);
                w.handle_pencil(ui, &resp, points);
            });
            transform.expect("the plot ran")
        };
        let at = frame(&mut w, vec![]).data_to_pixel(x, y);
        frame(
            &mut w,
            vec![
                egui::Event::PointerMoved(at),
                egui::Event::PointerButton {
                    pos: at,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
        w.mask
    }

    /// The pencil disk tests the scatter's float64 coordinates
    /// (`(y - cy) ** 2 + (x - cx) ** 2 < radius**2`,
    /// ScatterMaskToolsWidget.py:137-148) with the brush scaled by their
    /// extent (:318-327, :532-540): points 3 apart at x = 1e8 stay apart.
    #[test]
    fn pencil_disk_tests_the_float64_coordinates() {
        let points = ScatterPoints {
            x: &[1e8 + 0.5, 1e8 + 3.5],
            y: &[10.0, 10.0],
            values: &[1.0, 1.0],
            colormap: None,
        };
        let limits = (1e8, 1e8 + 20.0, 0.0, 20.0);
        let mask = pencil_click(&points, limits, 60, (1e8 + 0.5, 10.0));
        assert_eq!(mask, vec![1, 0]);
    }

    /// silx measures the brush extent with `min_max`, which ignores NaN but
    /// keeps infinities (ScatterMaskToolsWidget.py:318-327, combo.pyx:289-290):
    /// an infinite x coordinate makes the pencil infinitely wide, so a click
    /// masks every point at a finite distance (:137-148, :532-540).
    #[test]
    fn pencil_extent_keeps_infinite_coordinates() {
        let points = ScatterPoints {
            x: &[0.5, 3.5, f64::INFINITY, f64::NAN],
            y: &[10.0, 10.0, 10.0, 10.0],
            values: &[1.0; 4],
            colormap: None,
        };
        let mask = pencil_click(&points, (0.0, 20.0, 0.0, 20.0), 1, (0.5, 10.0));
        assert_eq!(mask, vec![1, 1, 0, 0]);
    }

    #[test]
    fn mask_file_directory_is_where_the_file_dialog_opens() {
        let cwd = std::env::current_dir().unwrap();
        let mut m = ScatterMaskWidget::new(0);
        // silx `maskFileDir`: the current directory until set, and again
        // whenever the stored path is not a directory.
        let opens_at = |m: &ScatterMaskWidget, dir: &std::path::Path| {
            format!("{:?}", m.file_dialog()).contains(&format!("{dir:?}"))
        };
        assert!(opens_at(&m, &cwd));
        m.set_mask_file_directory(Some("/definitely/not/a/dir".into()));
        assert!(opens_at(&m, &cwd));
        m.set_mask_file_directory(Some(std::env::temp_dir()));
        assert!(opens_at(&m, &std::env::temp_dir()));
        assert!(!opens_at(&m, &cwd));
    }

    fn panel_harness(
        m: &std::rc::Rc<std::cell::RefCell<ScatterMaskWidget>>,
    ) -> egui_kittest::Harness<'static> {
        let m = m.clone();
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .with_size(egui::vec2(900.0, 700.0))
            .build_ui(move |ui| {
                let points = ScatterPoints {
                    x: &[0.0, 1.0],
                    y: &[0.0, 1.0],
                    values: &[0.0, 1.0],
                    colormap: None,
                };
                m.borrow_mut().show(ui, &points, None);
            });
        h.run();
        h
    }

    /// The public `show` lays the panel out in its own Qt layout: with the
    /// host's item spacing at 20 the Mask title sits 9 + 1 px below the host's
    /// top (Fusion's `SC_GroupBoxLabel` y), and each next title the box above's hint (142, 67, 129 in Noto
    /// Sans 9 pt) plus the layout's 6 px below it.
    #[test]
    fn show_keeps_qts_group_spacing_under_any_host_spacing() {
        use crate::widget::mask_tools::panel_hint_tests::{set_body_pt, with_noto};
        use egui_kittest::kittest::Queryable;
        let top = std::rc::Rc::new(std::cell::Cell::new(0.0f32));
        let t = top.clone();
        let mut m = ScatterMaskWidget::new(2);
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .with_size(egui::vec2(900.0, 700.0))
            .build_ui(move |ui| {
                ui.spacing_mut().item_spacing.y = 20.0;
                t.set(ui.cursor().min.y);
                let points = ScatterPoints {
                    x: &[0.0, 1.0],
                    y: &[0.0, 1.0],
                    values: &[0.0, 1.0],
                    colormap: None,
                };
                m.show(ui, &points, None);
            });
        with_noto(&h.ctx);
        set_body_pt(&h.ctx, 9.0);
        h.run();
        let y = |title: &str| h.get_by_label(title).rect().min.y;
        let titles = [y("Mask"), y("Draw tools"), y("Threshold"), y("Other tools")];
        assert_eq!(titles[0] - top.get(), 9.0 + 1.0);
        assert_eq!(
            [
                titles[1] - titles[0],
                titles[2] - titles[1],
                titles[3] - titles[2]
            ],
            [142.0 + 6.0, 67.0 + 6.0, 129.0 + 6.0]
        );
    }

    /// silx `_initDrawGroupBox`: browse, rectangle, ellipse, polygon, pencil,
    /// each with its silx tooltip.
    #[test]
    fn draw_tools_follow_the_silx_order_and_tooltips() {
        use egui_kittest::kittest::Queryable;
        let m = std::rc::Rc::new(std::cell::RefCell::new(ScatterMaskWidget::new(2)));
        let h = panel_harness(&m);
        let tips = [
            "Rectangle selection tool: (Un)Mask a rectangular region R",
            "Elipse selection tool: (Un)Mask a elipse region R",
            "Polygon selection tool: (Un)Mask a polygonal region S\n\
             Left-click to place new polygon corners\n\
             Left-click on first corner to close the polygon",
            "Pencil tool: (Un)Mask using a pencil P",
        ];
        let xs: Vec<f32> = tips
            .iter()
            .map(|t| h.get_by_label(t).rect().left())
            .collect();
        assert!(xs.windows(2).all(|p| p[0] < p[1]), "tool order: {xs:?}");
    }

    /// silx `_initMaskGroupBox`: Load, Save (icon), Undo, Redo, Invert, Clear,
    /// Clear all, with the silx Undo/Redo tooltips.
    #[test]
    fn mask_actions_follow_the_silx_order() {
        use egui_kittest::kittest::Queryable;
        let m = std::rc::Rc::new(std::cell::RefCell::new(ScatterMaskWidget::new(2)));
        let h = panel_harness(&m);
        assert!(h.query_by_label("Save...").is_none(), "Save is icon-only");
        let xs: Vec<f32> = [
            "Load mask from file",
            "Save mask to file",
            "Undo last mask change Ctrl+Z",
            "Redo last undone mask change Ctrl+Y",
            "Invert current mask (Ctrl+I)",
            "Clear current mask level (Del)",
            "Clear all mask levels",
        ]
        .iter()
        .map(|t| h.get_by_label(t).rect().left())
        .collect();
        assert!(xs.windows(2).all(|p| p[0] < p[1]), "action order: {xs:?}");
    }

    /// silx `levelSpinBox` tooltip and `_initTransparencyWidget` captions.
    #[test]
    fn level_tooltip_and_transparency_captions_are_silx() {
        use egui_kittest::kittest::Queryable;
        let m = std::rc::Rc::new(std::cell::RefCell::new(ScatterMaskWidget::new(2)));
        let mut h = panel_harness(&m);
        assert!(h.query_by_label("Transparent").is_some());
        assert!(h.query_by_label("Opaque").is_some());
        h.get_by_role_and_label(egui::accesskit::Role::SpinButton, "Mask level:")
            .hover();
        h.run();
        assert!(
            h.query_by_label(
                "Choose which mask level is edited.\nA mask can have up to 255 non-overlapping levels."
            )
            .is_some()
        );
    }

    /// silx `maskNanBtn` tooltip.
    #[test]
    fn mask_not_finite_button_has_the_silx_tooltip() {
        use egui_kittest::kittest::Queryable;
        let m = std::rc::Rc::new(std::cell::RefCell::new(ScatterMaskWidget::new(2)));
        let mut h = panel_harness(&m);
        h.get_by_label("Threshold").click();
        h.run();
        h.get_by_label("Mask not finite values").hover();
        h.run();
        assert!(
            h.query_by_label("Mask Not a Number and infinite values")
                .is_some()
        );
    }

    /// silx `BaseMask.historyDepth = 10`: ten snapshots, nine undos.
    #[test]
    fn undo_history_keeps_ten_snapshots() {
        let mut m = ScatterMaskWidget::new(30);
        for i in 0..20 {
            m.mask[i] = 1;
            m.commit();
        }
        let mut undos = 0;
        while m.undo() {
            undos += 1;
        }
        assert_eq!(undos, 9);
    }

    #[test]
    fn pencil_size_label_follows_silx() {
        use egui_kittest::kittest::Queryable;
        let m = std::rc::Rc::new(std::cell::RefCell::new(ScatterMaskWidget::new(2)));
        m.borrow_mut().tool = MaskTool::Pencil;
        let h = panel_harness(&m);
        assert!(
            h.query_all_by_label_contains("Pencil size")
                .next()
                .is_some()
        );
        assert!(h.query_all_by_label_contains("Brush size").next().is_none());
    }

    #[test]
    fn mask_and_threshold_actions_are_icon_buttons_with_the_silx_tooltips() {
        // silx `_BaseMaskToolsWidget`: every one of these is a `QToolButton`
        // whose default action has an icon, so the text lives in the tooltip.
        use egui_kittest::kittest::Queryable;
        let m = std::rc::Rc::new(std::cell::RefCell::new(ScatterMaskWidget::new(2)));
        let mut h = panel_harness(&m);
        for text in [
            "Invert",
            "Clear",
            "Clear all",
            "Load...",
            "Below",
            "Within",
            "Above",
        ] {
            assert!(h.query_by_label(text).is_none(), "{text} is icon-only");
        }
        h.get_by_label("Clear all mask levels");
        h.get_by_label("Clear current mask level (Del)");
        h.get_by_label("Load mask from file");
        h.get_by_label("Invert current mask (Ctrl+I)");
        h.get_by_label("Threshold").click();
        h.run();
        h.get_by_label("Mask image where values are above given threshold")
            .click();
        h.run();
        assert_eq!(m.borrow().threshold_mode(), ThresholdMode::Above);
    }

    #[test]
    fn the_delete_key_clears_the_current_mask_level() {
        // silx `clearAction.setShortcut(QKeySequence.Delete)`.
        let m = std::rc::Rc::new(std::cell::RefCell::new(ScatterMaskWidget::new(2)));
        m.borrow_mut().invert();
        assert!(m.borrow().mask.iter().all(|&v| v != 0));
        let mut h = panel_harness(&m);
        h.key_press(egui::Key::Delete);
        h.run();
        assert!(m.borrow().mask.iter().all(|&v| v == 0));
    }

    #[test]
    fn undo_and_redo_keys_step_the_mask_history() {
        // silx `undoAction` / `redoAction` shortcuts `QKeySequence.Undo` /
        // `.Redo` (`_BaseMaskToolsWidget.py:613-633`).
        use egui::{Key, Modifiers};
        let m = std::rc::Rc::new(std::cell::RefCell::new(ScatterMaskWidget::new(2)));
        m.borrow_mut().invert();
        m.borrow_mut().commit();
        let mut h = panel_harness(&m);
        let ctrl = Modifiers::CTRL | Modifiers::COMMAND;
        let mut press = |modifiers, key| {
            h.key_press_modifiers(modifiers, key);
            h.run();
            m.borrow().mask[0]
        };
        assert_eq!(press(ctrl, Key::Z), 0);
        assert_eq!(press(ctrl, Key::Y), 1);
        assert_eq!(press(ctrl, Key::Z), 0);
        assert_eq!(press(ctrl | Modifiers::SHIFT, Key::Z), 1);
    }

    /// silx `clearAction`'s Delete is an action of the plot window, which the
    /// modal `QMessageBox.exec()` (ScatterMaskToolsWidget.py:462-467) keeps
    /// from it.
    #[test]
    fn the_message_box_stops_the_delete_key() {
        use egui_kittest::kittest::Queryable;
        let m = std::rc::Rc::new(std::cell::RefCell::new(ScatterMaskWidget::new(2)));
        m.borrow_mut().invert();
        m.borrow_mut().commit();
        m.borrow_mut().message = Some(MaskMessage::load_failed("x"));
        let mut h = panel_harness(&m);
        h.key_press(egui::Key::Delete);
        h.run();
        assert_eq!(m.borrow().mask[0], 1);
        h.get_by_label("OK").click();
        h.run();
        h.run();
        h.key_press(egui::Key::Delete);
        h.run();
        assert_eq!(m.borrow().mask[0], 0);
    }

    /// silx `_loadMask` / `_saveMask` raise Critical message boxes
    /// (ScatterMaskToolsWidget.py:462-467, 506-518), not a line in the panel;
    /// OK closes each.
    #[test]
    fn failed_load_and_save_raise_the_critical_box() {
        use egui_kittest::kittest::Queryable;
        let m = std::rc::Rc::new(std::cell::RefCell::new(ScatterMaskWidget::new(2)));
        let dir = std::path::Path::new("/nonexistent_dir_rsplot");
        m.borrow_mut().load_mask_file(&dir.join("x.edf"), 2);
        let mut h = panel_harness(&m);
        h.get_by_label("Cannot load mask from file. Extension 'edf' is not supported.");
        h.get_by_label("OK").click();
        h.run();
        assert!(m.borrow().message.is_none());

        let npy = dir.join("x.npy");
        m.borrow_mut().save_mask_file(npy.clone());
        h.run();
        h.get_by_label("Saving mask file");
        h.get_by_label(&format!(
            "Cannot save file {}\nMask file can't be written",
            npy.display()
        ));
        h.get_by_label("OK").click();
        h.run();
        assert!(m.borrow().message.is_none());
    }

    /// silx `_saveMask`'s naming (ScatterMaskToolsWidget.py:486-492) under
    /// the filter the name implies: ".npy", the default filter's, is appended
    /// unless the name ends with ".npy" or ".csv" in any case; ".txt" is not
    /// a filter's.
    #[test]
    fn save_names_the_file_by_the_selected_filter() {
        let dir = std::env::temp_dir();
        let tag = format!("rsplot_scatter_save_{}", std::process::id());
        let mut m = ScatterMaskWidget::new(2);
        let saved = |m: &mut ScatterMaskWidget, chosen: &str, written: &str| {
            m.save_mask_file(dir.join(format!("{tag}_{chosen}")));
            let bytes = std::fs::read(dir.join(format!("{tag}_{written}")));
            let _ = std::fs::remove_file(dir.join(format!("{tag}_{written}")));
            assert!(m.message.is_none(), "{chosen}");
            bytes.unwrap()
        };
        assert!(saved(&mut m, "m", "m.npy").starts_with(b"\x93NUMPY"));
        assert!(saved(&mut m, "m.txt", "m.txt.npy").starts_with(b"\x93NUMPY"));
        assert!(saved(&mut m, "m.CSV", "m.CSV").starts_with(b"0"));
        assert!(!dir.join(format!("{tag}_m.CSV.npy")).exists());
    }

    /// silx `_saveMask` removes an existing file before saving
    /// (ScatterMaskToolsWidget.py:494-508): a hard link to another file is
    /// replaced, not written through; a directory in the way raises
    /// "Removing existing file" and leaves `maskFileDir`.
    #[test]
    fn save_replaces_an_existing_file() {
        use egui_kittest::kittest::Queryable;
        let dir = std::env::temp_dir();
        let tag = format!("rsplot_scatter_replace_{}", std::process::id());
        let other = dir.join(format!("{tag}_other.bin"));
        let path = dir.join(format!("{tag}_linked.npy"));
        std::fs::write(&other, b"old").unwrap();
        std::fs::hard_link(&other, &path).unwrap();
        let m = std::rc::Rc::new(std::cell::RefCell::new(ScatterMaskWidget::new(2)));
        m.borrow_mut().save_mask_file(path.clone());
        let (kept, written) = (std::fs::read(&other), std::fs::read(&path));
        let _ = (std::fs::remove_file(&other), std::fs::remove_file(&path));
        assert!(m.borrow().message.is_none());
        assert_eq!(kept.unwrap(), b"old");
        assert!(written.unwrap().starts_with(b"\x93NUMPY"));

        let blocked = dir.join(format!("{tag}_dir.npy"));
        std::fs::create_dir_all(&blocked).unwrap();
        let err = std::fs::remove_file(&blocked).unwrap_err();
        m.borrow_mut()
            .set_mask_file_directory(Some("/elsewhere".into()));
        m.borrow_mut().save_mask_file(blocked.clone());
        let _ = std::fs::remove_dir(&blocked);
        assert_eq!(m.borrow().mask_file_dir, Some("/elsewhere".into()));
        let mut h = panel_harness(&m);
        h.get_by_label("Removing existing file");
        h.get_by_label(&format!(
            "Cannot save.\nInput Output Error: {}",
            strerror(&err)
        ));
        h.get_by_label("OK").click();
        h.run();
        assert!(m.borrow().message.is_none());
    }

    #[test]
    fn single_mask_mode_hides_the_level_slider_and_clear_all() {
        // silx `setMultipleMasks('single')` hides the level slider and the
        // "Clear all" button; 'exclusive' (default) shows them.
        use egui_kittest::kittest::Queryable;
        let m = std::rc::Rc::new(std::cell::RefCell::new(ScatterMaskWidget::new(2)));
        {
            let h = panel_harness(&m);
            assert!(h.query_by_label("Clear all mask levels").is_some());
            assert!(
                h.query_all_by_label_contains("Mask level:")
                    .next()
                    .is_some()
            );
        }
        m.borrow_mut().set_multiple_masks(MultipleMasks::Single);
        let h = panel_harness(&m);
        assert!(h.query_by_label("Clear all mask levels").is_none());
        assert!(
            h.query_all_by_label_contains("Mask level:")
                .next()
                .is_none()
        );
        assert!(
            h.query_by_label("Clear current mask level (Del)").is_some(),
            "the per-level Clear stays"
        );
    }

    #[test]
    fn threshold_buttons_use_the_shared_silx_labels() {
        use egui_kittest::kittest::Queryable;
        let m = std::rc::Rc::new(std::cell::RefCell::new(ScatterMaskWidget::new(2)));
        let mut h = panel_harness(&m);
        h.get_by_label("Threshold").click();
        h.run();
        for mode in ThresholdMode::ALL {
            assert!(
                h.query_by_label(mode.tooltip()).is_some(),
                "{mode:?} button"
            );
        }
        assert!(h.query_by_label("Within").is_none());
        assert!(h.query_by_label("Mask below").is_some());
    }

    #[test]
    fn threshold_apply_follows_the_silx_empty_field_rules() {
        let values = [1.0_f64, 2.0, 3.0, 4.0];
        let mut m = ScatterMaskWidget::new(4);
        // Below needs Min; empty text -> nothing.
        m.threshold.mode = ThresholdMode::Below;
        m.threshold.min.clear();
        m.threshold.max = "3".into();
        assert!(!m.apply_threshold(&values));
        m.threshold.min = "3".into();
        assert!(m.apply_threshold(&values));
        assert_eq!(m.mask, vec![1, 1, 0, 0]);
        // Above uses Max (strict), ignoring Min.
        let mut m = ScatterMaskWidget::new(4);
        m.threshold.mode = ThresholdMode::Above;
        m.threshold.max = "3".into();
        assert!(m.apply_threshold(&values));
        assert_eq!(m.mask, vec![0, 0, 0, 1]);
        // Between needs both, inclusive.
        let mut m = ScatterMaskWidget::new(4);
        m.threshold.mode = ThresholdMode::Between;
        m.threshold.min = "2".into();
        m.threshold.max.clear();
        assert!(!m.apply_threshold(&values));
        m.threshold.max = "3".into();
        assert!(m.apply_threshold(&values));
        assert_eq!(m.mask, vec![0, 1, 1, 0]);
    }

    #[test]
    fn threshold_fields_start_at_zero_like_float_edit() {
        // silx minLineEdit / maxLineEdit are FloatEdit(value=0): Apply mask on
        // a fresh widget masks the values below 0.
        let mut m = ScatterMaskWidget::new(3);
        assert!(m.apply_threshold(&[-1.0, 0.0, 1.0]));
        assert_eq!(m.mask, vec![1, 0, 0]);
    }

    #[test]
    fn mask_colors_report_the_set_levels() {
        let mut m = ScatterMaskWidget::new(0);
        assert_eq!(m.mask_colors().len(), 256);
        assert_eq!(m.mask_colors()[2], [0.0, 0.0, 0.0]);
        m.set_mask_colors([255, 0, 51], Some(2));
        assert_eq!(m.mask_colors()[2], [1.0, 0.0, 0.2]);
        assert_eq!(m.mask_colors()[3], [0.0, 0.0, 0.0]);
        // silx resetMaskColors resets every level and keeps the given colours.
        m.set_mask_colors([0, 255, 0], Some(3));
        m.reset_mask_colors();
        m.level = 3;
        assert_eq!(m.current_mask_color(), Color32::from_rgb(160, 160, 164));
        assert_eq!(m.mask_colors()[2], [1.0, 0.0, 0.2]);
    }

    #[test]
    fn threshold_panel_shows_the_fields_and_button_of_the_selected_mode() {
        // silx `_thresholdActionGroupTriggered`: the apply button reads
        // "Mask below/between/above" and the unused Min/Max field is hidden.
        use egui_kittest::kittest::Queryable;
        let m = std::rc::Rc::new(std::cell::RefCell::new(ScatterMaskWidget::new(2)));
        for (mode, button, min, max) in [
            (ThresholdMode::Below, "Mask below", true, false),
            (ThresholdMode::Between, "Mask between", true, true),
            (ThresholdMode::Above, "Mask above", false, true),
        ] {
            m.borrow_mut().set_threshold_mode(mode);
            let mut h = panel_harness(&m);
            h.get_by_label("Threshold").click(); // open the collapsing group
            h.run();
            assert!(h.query_by_label(button).is_some(), "{button}");
            assert_eq!(h.query_by_label("Min:").is_some(), min, "{button}: Min");
            assert_eq!(h.query_by_label("Max:").is_some(), max, "{button}: Max");
        }
    }

    /// A panel over the scatter `values` coloured by `colormap`.
    fn threshold_panel(
        m: &std::rc::Rc<std::cell::RefCell<ScatterMaskWidget>>,
        values: &'static [f64],
        colormap: Option<Colormap>,
    ) -> egui_kittest::Harness<'static> {
        let m = m.clone();
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .with_size(egui::vec2(900.0, 700.0))
            .build_ui(move |ui| {
                let points = ScatterPoints {
                    x: &[0.0, 1.0],
                    y: &[0.0, 1.0],
                    values,
                    colormap: colormap.as_ref(),
                };
                m.borrow_mut().show(ui, &points, None);
            });
        h.run();
        h
    }

    /// The index of the panel's last line edit, the threshold group's last
    /// field.
    fn last_line_edit(h: &egui_kittest::Harness<'_>) -> usize {
        use egui_kittest::kittest::Queryable;
        h.get_all_by_role(egui::accesskit::Role::TextInput).count() - 1
    }

    /// The Min and Max texts after a click on the load range button of a
    /// panel over `values` coloured by `colormap`.
    fn loaded_range(values: &'static [f64], colormap: Option<Colormap>) -> (String, String) {
        use crate::widget::form::line_edit_keys::shown;
        use egui_kittest::kittest::Queryable;
        let m = std::rc::Rc::new(std::cell::RefCell::new(ScatterMaskWidget::new(2)));
        m.borrow_mut().set_threshold_mode(ThresholdMode::Between);
        let mut h = threshold_panel(&m, values, colormap);
        h.get_by_label("Set min and max values from current colormap range")
            .click();
        h.run();
        let max = last_line_edit(&h);
        (shown(&h, max - 1), shown(&h, max))
    }

    fn texts(min: &str, max: &str) -> (String, String) {
        (min.into(), max.into())
    }

    /// silx `_loadRangeFromColormapTriggered` sets each field's text to the
    /// `str()` of the colormap's `vmin` and `vmax`, None for an autoscaled
    /// bound (ScatterMaskToolsWidget.py:617-629).
    #[test]
    fn load_range_fills_min_and_max_texts() {
        use crate::core::colormap::ColormapName::Gray;
        let fixed = Colormap::new(Gray, 0.5, 7.0);
        assert_eq!(loaded_range(&[0.0, 1.0], Some(fixed)), texts("0.5", "7.0"));
        let mut half = Colormap::new(Gray, 0.5, 7.0);
        half.set_vmax(None).unwrap();
        assert_eq!(loaded_range(&[0.0, 1.0], Some(half)), texts("0.5", "None"));
    }

    /// An autoscale colormap (both bounds None, colors.py:598-600) loads the
    /// `numpy.nanmin` and `nanmax` of the scatter values, whatever range it
    /// renders with (ScatterMaskToolsWidget.py:622-624).
    #[test]
    fn load_range_of_an_autoscale_colormap_is_the_values_nanmin_and_nanmax() {
        use crate::core::colormap::ColormapName::Gray;
        const NAN: f64 = f64::NAN;
        const NEG_INF: f64 = f64::NEG_INFINITY;
        let auto = || Some(Colormap::autoscale(Gray));
        assert_eq!(loaded_range(&[NAN, 7.0, 0.5], auto()), texts("0.5", "7.0"));
        assert_eq!(
            loaded_range(&[NEG_INF, 1.0, NAN], auto()),
            texts("-inf", "1.0")
        );
        assert_eq!(loaded_range(&[NAN, NAN], auto()), texts("nan", "nan"));
    }

    /// Without a data scatter, or over no values, where `numpy.nanmin`
    /// raises, the button leaves the fields as they are
    /// (ScatterMaskToolsWidget.py:619-624).
    #[test]
    fn load_range_without_a_colormap_or_values_keeps_the_texts() {
        use crate::core::colormap::ColormapName::Gray;
        assert_eq!(loaded_range(&[0.0, 1.0], None), texts("0", "0"));
        let auto = Some(Colormap::autoscale(Gray));
        assert_eq!(loaded_range(&[], auto), texts("0", "0"));
    }

    /// silx's Min and Max are `FloatEdit`s (_BaseMaskToolsWidget.py:917-926):
    /// the validator turns an Invalid keystroke down, en_US grouping reads,
    /// and `_maskBtnClicked`'s `value()` reads an unfinished number as 0,
    /// which the field then shows (FloatEdit.py:62-68).
    #[test]
    fn threshold_fields_are_float_edits() {
        use crate::widget::form::line_edit_keys::{shown, type_into};
        use egui_kittest::kittest::Queryable;
        let m = std::rc::Rc::new(std::cell::RefCell::new(ScatterMaskWidget::new(3)));
        let mut h = threshold_panel(&m, &[-1.0, 999.0, 1001.0], None);
        let min = last_line_edit(&h);
        type_into(&mut h, min, "x");
        assert_eq!(shown(&h, min), "0");
        type_into(&mut h, min, "1,000");
        h.get_by_label("Mask below").click();
        h.run();
        assert_eq!(m.borrow().mask, vec![1, 1, 0]);
        m.borrow_mut().mask.fill(0);
        type_into(&mut h, min, "1e");
        h.get_by_label("Mask below").click();
        h.run();
        h.run();
        assert_eq!(shown(&h, min), "0");
        assert_eq!(m.borrow().mask, vec![1, 0, 0]);
    }

    /// silx compares the scatter's own float64 values with the threshold
    /// (`getDataValues() < threshold`, _BaseMaskToolsWidget.py:265-272): a
    /// value 1e-8 above 1 is not below 1.000000005.
    #[test]
    fn threshold_compares_the_float64_values() {
        use crate::widget::form::line_edit_keys::type_into;
        use egui_kittest::kittest::Queryable;
        let m = std::rc::Rc::new(std::cell::RefCell::new(ScatterMaskWidget::new(2)));
        let mut h = threshold_panel(&m, &[1.0, 1.00000001], None);
        let min = last_line_edit(&h);
        type_into(&mut h, min, "1.000000005");
        h.get_by_label("Mask below").click();
        h.run();
        assert_eq!(m.borrow().mask, vec![1, 0]);
    }

    /// `updateNotFinite` tests the float64 values with `numpy.isfinite`
    /// (_BaseMaskToolsWidget.py:296-304): 1e300 is finite.
    #[test]
    fn mask_not_finite_tests_the_float64_values() {
        use egui_kittest::kittest::Queryable;
        let m = std::rc::Rc::new(std::cell::RefCell::new(ScatterMaskWidget::new(2)));
        let mut h = threshold_panel(&m, &[1e300, f64::NAN], None);
        h.get_by_label("Mask not finite values").click();
        h.run();
        assert_eq!(m.borrow().mask, vec![0, 1]);
    }

    #[test]
    fn finished_shapes_mask_like_plot_draw_event() {
        use crate::widget::interaction::DrawParams;
        let px = [0.0_f64, 1.0, 2.0, 5.0];
        let py = [0.0_f64, 1.0, 0.0, 5.0];
        // Rectangle: lower-left (x, y) with positive width/height.
        let mut m = ScatterMaskWidget::new(4);
        m.apply_shape(
            &DrawParams::Rectangle {
                x: -0.5,
                y: -0.5,
                width: 3.0,
                height: 2.0,
            },
            &px,
            &py,
            true,
        );
        assert_eq!(m.mask, vec![1, 1, 1, 0]);
        // Ellipse: centre (x, y), semi-axes (x, y).
        let mut m = ScatterMaskWidget::new(4);
        m.apply_shape(
            &DrawParams::Ellipse {
                center: (1.0, 0.0),
                semi_axes: (1.0, 0.5),
            },
            &px,
            &py,
            true,
        );
        assert_eq!(m.mask, vec![1, 0, 1, 0]);
        // Polygon vertices are (x, y).
        let mut m = ScatterMaskWidget::new(4);
        m.apply_shape(
            &DrawParams::Polygon {
                vertices: vec![(-1.0, -1.0), (3.0, -1.0), (3.0, 3.0), (-1.0, 3.0)],
            },
            &px,
            &py,
            true,
        );
        assert_eq!(m.mask, vec![1, 1, 1, 0]);
        assert!(m.can_undo(), "each shape commits");
    }

    #[test]
    fn overlay_lut_selected_level_is_opaque_at_the_transparency() {
        let mut m = ScatterMaskWidget::new(0);
        m.level = 3;
        m.set_transparency(0.5);
        let lut = m.overlay_lut();
        assert_eq!(lut[0][3], 0);
        assert_eq!(lut[3][3], 128);
        assert_eq!(lut[4][3], 64);
    }
}
