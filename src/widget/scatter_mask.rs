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

use crate::widget::icons;
use crate::widget::interaction::{DrawEvent, DrawParams, DrawState, FillMode, SelectionStyle};
use crate::widget::mask_tools::{
    MaskEvent, MaskHistory, MaskTool, MultipleMasks, PENCIL_PREVIEW_SEGMENTS, ThresholdMode,
    pencil_preview_circle, pencil_preview_cursor, pencil_steps,
};
use crate::widget::plot_widget::{
    PlotResponse, feed_draw_state, paint_draw_preview, preview_outline_shapes,
};

/// The scatter data the mask panel works on (silx `_data_scatter`): point
/// coordinates and values, plus the colormap range the "load range" button
/// copies (`None` autoscales to the value min/max, silx
/// `_loadRangeFromColormapTriggered`).
#[derive(Clone, Copy)]
pub struct ScatterPoints<'a> {
    pub x: &'a [f32],
    pub y: &'a [f32],
    pub values: &'a [f32],
    pub colormap_range: Option<(f32, f32)>,
}

/// Symbol size of the mask scatter: the data scatter's plus 2.0 (silx
/// `_updatePlotMask`, ScatterMaskToolsWidget.py:251-270), so the mask covers
/// the points it marks.
pub fn mask_symbol_size(data_symbol_size: f32) -> f32 {
    data_symbol_size + 2.0
}

/// The threshold group box (silx `_initThresholdGroupBox`): Below / Between /
/// Above and the Min / Max `FloatEdit` texts (empty = unset).
struct ThresholdState {
    mode: ThresholdMode,
    min: String,
    max: String,
}

impl Default for ThresholdState {
    fn default() -> Self {
        Self {
            mode: ThresholdMode::Below,
            // FloatEdit(value=0): the fields start as "0", not empty.
            min: "0".into(),
            max: "0".into(),
        }
    }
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
    last_pencil: Option<(f32, f32)>,

    // --- panel state (silx `ScatterMaskToolsWidget` controls) ---
    tool: MaskTool,
    mask_state: bool,
    brush_size: u32,
    alpha: f32,
    color: Color32,
    overrides: Vec<Option<[u8; 3]>>,
    threshold: ThresholdState,
    mask_file_dir: Option<std::path::PathBuf>,
    shape_draw: Option<DrawState>,
    /// Whether a pencil stroke runs. The direction is re-read from Ctrl on
    /// every event (silx `_isMasking()`, ScatterMaskToolsWidget.py:588).
    stroke_active: bool,
    /// Last load/save failure, shown under the toolbar (silx `QMessageBox`).
    status: Option<String>,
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
            overrides: vec![None; 256],
            threshold: ThresholdState::default(),
            mask_file_dir: None,
            shape_draw: None,
            stroke_active: false,
            status: None,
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
        pos: (f32, f32),
        brush_width: f32,
        finished: bool,
        px: &[f32],
        py: &[f32],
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
        std::fs::write(path.as_ref(), self.encode(format))?;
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

    /// Per-level overlay colour override, or all levels with `None`
    /// (silx `setMaskColors`).
    pub fn set_mask_colors(&mut self, rgb: [u8; 3], level: Option<u8>) {
        match level {
            None => self.overrides.iter_mut().for_each(|c| *c = Some(rgb)),
            Some(l) => self.overrides[l as usize] = Some(rgb),
        }
    }

    /// Drop the override of a level, or of all (silx `resetMaskColors`).
    pub fn reset_mask_colors(&mut self, level: Option<u8>) {
        match level {
            None => self.overrides.iter_mut().for_each(|c| *c = None),
            Some(l) => self.overrides[l as usize] = None,
        }
    }

    /// The per-level overlay colours as RGB floats in `[0, 1]` (silx
    /// `getMaskColors`): 256 entries, black where no colour was set.
    pub fn mask_colors(&self) -> Vec<[f32; 3]> {
        self.overrides
            .iter()
            .map(|o| o.map_or([0.0; 3], |c| c.map(|v| f32::from(v) / 255.0)))
            .collect()
    }

    /// The colour of the current level (override, else the base colour).
    pub fn current_mask_color(&self) -> Color32 {
        match self.overrides[self.level as usize] {
            Some([r, g, b]) => Color32::from_rgb(r, g, b),
            None => self.color,
        }
    }

    /// The 256-entry colormap of the mask scatter (silx `_setMaskColors`):
    /// level 0 transparent, the current level at the transparency, other
    /// levels at half. nan colours the mask scatter with it.
    pub fn overlay_lut(&self) -> [[u8; 4]; 256] {
        let f = |c: [u8; 3]| c.map(|v| f32::from(v) / 255.0);
        let base = [self.color.r(), self.color.g(), self.color.b()];
        let overrides: Vec<Option<[f32; 3]>> = self.overrides.iter().map(|o| o.map(f)).collect();
        crate::core::colormap::mask_overlay_lut(f(base), &overrides, self.level, self.alpha)
    }

    /// Fill Min / Max from the colormap range (silx
    /// `_loadRangeFromColormapTriggered`).
    pub fn load_threshold_range(&mut self, range: (f32, f32)) {
        self.threshold.min = range.0.to_string();
        self.threshold.max = range.1.to_string();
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
    pub fn apply_threshold(&mut self, values: &[f32]) -> bool {
        let min = self.threshold.min.trim().parse::<f32>().ok();
        let max = self.threshold.max.trim().parse::<f32>().ok();
        let level = self.level;
        match (self.threshold.mode, min, max) {
            (ThresholdMode::Below, Some(min), _) => {
                self.update_below_threshold(level, values, min, true)
            }
            (ThresholdMode::Between, Some(min), Some(max)) => {
                self.update_between_thresholds(level, values, min, max, true)
            }
            (ThresholdMode::Above, _, Some(max)) => {
                self.update_above_threshold(level, values, max, true)
            }
            _ => return false,
        }
        self.commit();
        true
    }

    /// A finished shape (silx `_plotDrawEvent` rectangle / ellipse / polygon
    /// branches): masks or unmasks the points inside at the current level and
    /// commits.
    pub fn apply_shape(&mut self, params: &DrawParams, px: &[f32], py: &[f32], do_mask: bool) {
        let level = self.level;
        match params {
            DrawParams::Rectangle {
                x,
                y,
                width,
                height,
            } => self.update_rectangle(
                level,
                (*y as f32, *x as f32),
                (height.abs() as f32, width.abs() as f32),
                px,
                py,
                do_mask,
            ),
            DrawParams::Ellipse { center, semi_axes } => self.update_ellipse(
                level,
                center.1 as f32,
                center.0 as f32,
                semi_axes.1 as f32,
                semi_axes.0 as f32,
                px,
                py,
                do_mask,
            ),
            DrawParams::Polygon { vertices } => {
                let v: Vec<(f32, f32)> = vertices
                    .iter()
                    .map(|&(x, y)| (y as f32, x as f32))
                    .collect();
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
        let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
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

    fn tool_button(
        &mut self,
        ui: &mut egui::Ui,
        tool: MaskTool,
        icon: Option<&'static str>,
        text: &str,
        tip: &str,
    ) {
        if icons::icon_or_text_button(ui, icon, text, self.tool == tool, tip).clicked() {
            self.tool = tool;
        }
    }

    fn show_panel(&mut self, ui: &mut egui::Ui, points: &ScatterPoints<'_>) {
        let enabled = !points.x.is_empty();
        ui.add_enabled_ui(enabled, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label("Mask:");
                self.tool_button(ui, MaskTool::None, Some("pan"), "○", "Disable masking");
                self.tool_button(
                    ui,
                    MaskTool::Rectangle,
                    Some("shape-rectangle"),
                    "Rectangle",
                    "Rectangle selection tool: (Un)Mask a rectangular region R",
                );
                self.tool_button(
                    ui,
                    MaskTool::Ellipse,
                    Some("shape-ellipse"),
                    "Ellipse",
                    "Elipse selection tool: (Un)Mask a elipse region R",
                );
                self.tool_button(
                    ui,
                    MaskTool::Polygon,
                    Some("shape-polygon"),
                    "Polygon",
                    "Polygon selection tool: (Un)Mask a polygonal region S\n\
                     Left-click to place new polygon corners\n\
                     Left-click on first corner to close the polygon",
                );
                self.tool_button(
                    ui,
                    MaskTool::Pencil,
                    Some("draw-pencil"),
                    "Pencil",
                    "Pencil tool: (Un)Mask using a pencil P",
                );
                // No silx counterpart: silx erases with the Unmask radio.
                self.tool_button(
                    ui,
                    MaskTool::Eraser,
                    None,
                    "Eraser",
                    "Erase mask (hold Ctrl to draw)",
                );
                ui.separator();
                ui.selectable_value(&mut self.mask_state, true, "Mask")
                    .on_hover_text("Drawing masks with current level. Press Ctrl to unmask");
                ui.selectable_value(&mut self.mask_state, false, "Unmask")
                    .on_hover_text("Drawing unmasks with current level. Press Ctrl to mask");
                ui.end_row();
                if self.multiple_masks == MultipleMasks::Exclusive {
                    ui.add(egui::Slider::new(&mut self.level, 1..=255).text("Mask level:"))
                        .on_hover_text(
                            "Choose which mask level is edited.\n\
                             A mask can have up to 255 non-overlapping levels.",
                        );
                }
                let mut c = self.current_mask_color();
                if ui
                    .color_edit_button_srgba(&mut c)
                    .on_hover_text("Overlay color for the current mask level")
                    .changed()
                {
                    let [r, g, b, _] = c.to_srgba_unmultiplied();
                    self.set_mask_colors([r, g, b], Some(self.level));
                }
                if ui.button("Reset color").clicked() {
                    self.reset_mask_colors(Some(self.level));
                }
                ui.end_row();
                let mut alpha = self.alpha;
                if ui
                    .add(egui::Slider::new(&mut alpha, 0.3..=1.0).text("Display:"))
                    .on_hover_text("Set the transparency of the mask display")
                    .changed()
                {
                    self.set_transparency(alpha);
                }
                ui.end_row();
                ui.label(egui::RichText::new("Transparent").small().strong());
                ui.label(egui::RichText::new("Opaque").small().strong());
                if self.tool != MaskTool::None {
                    ui.end_row();
                    ui.add(egui::Slider::new(&mut self.brush_size, 1..=50).text("Pencil size"));
                    ui.add(egui::DragValue::new(&mut self.brush_size).range(1..=1024));
                }
                if icons::icon_button(ui, "document-open", false, true, "Load mask from file")
                    .clicked()
                {
                    self.load_dialog(points.x.len());
                }
                if icons::icon_button(ui, "document-save", false, true, "Save mask to file")
                    .clicked()
                {
                    self.save_dialog();
                }
                if ui
                    .add_enabled(self.can_undo(), egui::Button::new("Undo"))
                    .on_hover_text("Undo last mask change Ctrl+Z")
                    .on_disabled_hover_text("Undo last mask change Ctrl+Z")
                    .clicked()
                {
                    self.undo();
                }
                if ui
                    .add_enabled(self.can_redo(), egui::Button::new("Redo"))
                    .on_hover_text("Redo last undone mask change Ctrl+Y")
                    .on_disabled_hover_text("Redo last undone mask change Ctrl+Y")
                    .clicked()
                {
                    self.redo();
                }
                let invert_key =
                    ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::I));
                if icons::icon_button(
                    ui,
                    "mask-invert",
                    false,
                    true,
                    "Invert current mask (Ctrl+I)",
                )
                .clicked()
                    || invert_key
                {
                    self.invert();
                    self.commit();
                }
                // silx `clearAction` shortcut `QKeySequence.Delete`; a focused text
                // field keeps its own Delete.
                let clear_key = !ui.ctx().egui_wants_keyboard_input()
                    && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Delete));
                if icons::icon_button(
                    ui,
                    "mask-clear",
                    false,
                    true,
                    "Clear current mask level (Del)",
                )
                .clicked()
                    || clear_key
                {
                    self.clear();
                    self.commit();
                }
                if self.multiple_masks == MultipleMasks::Exclusive
                    && icons::icon_button(
                        ui,
                        "mask-clear-all",
                        false,
                        true,
                        "Clear all mask levels",
                    )
                    .clicked()
                {
                    self.clear_all();
                    self.commit();
                }
            });
            self.show_threshold(ui, points);
        });
        if let Some(msg) = &self.status {
            ui.colored_label(egui::Color32::LIGHT_RED, msg);
        }
    }

    fn show_threshold(&mut self, ui: &mut egui::Ui, points: &ScatterPoints<'_>) {
        ui.collapsing("Threshold", |ui| {
            ui.horizontal(|ui| {
                for mode in ThresholdMode::ALL {
                    if icons::icon_button(
                        ui,
                        mode.icon(),
                        self.threshold.mode == mode,
                        true,
                        mode.tooltip(),
                    )
                    .clicked()
                    {
                        self.threshold.mode = mode;
                    }
                }
                if ui
                    .button("Set min-max from colormap")
                    .on_hover_text("Set min and max values from current colormap range")
                    .clicked()
                {
                    let range = points
                        .colormap_range
                        .unwrap_or_else(|| value_min_max(points.values));
                    self.load_threshold_range(range);
                }
            });
            ui.horizontal(|ui| {
                let mode = self.threshold.mode;
                if mode != ThresholdMode::Above {
                    ui.label("Min:");
                    ui.text_edit_singleline(&mut self.threshold.min);
                }
                if mode != ThresholdMode::Below {
                    ui.label("Max:");
                    ui.text_edit_singleline(&mut self.threshold.max);
                }
            });
            ui.horizontal(|ui| {
                if ui.button(self.threshold.mode.apply_label()).clicked() {
                    self.apply_threshold(points.values);
                }
                if ui
                    .button("Mask not finite values")
                    .on_hover_text("Mask Not a Number and infinite values")
                    .clicked()
                {
                    self.mask_not_finite(points.values);
                    self.commit();
                }
            });
        });
    }

    fn file_dialog(&self) -> rfd::FileDialog {
        rfd::FileDialog::new()
            .add_filter("NumPy binary file", &["npy"])
            .add_filter("CSV text file", &["csv"])
            .set_directory(self.mask_file_directory())
    }

    fn load_dialog(&mut self, npoints: usize) {
        let Some(path) = self.file_dialog().pick_file() else {
            return;
        };
        self.mask_file_dir = path.parent().map(|p| p.to_path_buf());
        self.status = self
            .load(&path, npoints)
            .err()
            .map(|e| format!("Cannot load mask from file. {e}"));
    }

    fn save_dialog(&mut self) {
        let Some(mut path) = self.file_dialog().save_file() else {
            return;
        };
        self.mask_file_dir = path.parent().map(|p| p.to_path_buf());
        let format = match path.extension().and_then(|e| e.to_str()) {
            Some("csv") => ScatterMaskFormat::Csv,
            Some("txt") => ScatterMaskFormat::Txt,
            Some("npy") => ScatterMaskFormat::Npy,
            _ => {
                path.set_extension("npy");
                ScatterMaskFormat::Npy
            }
        };
        self.status = self
            .save(&path, format)
            .err()
            .map(|e| format!("Cannot save file {}\n{e}", path.display()));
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
            MaskTool::Pencil | MaskTool::Eraser => {
                self.shape_draw = None;
                self.handle_pencil(ui, plot_response, points);
                self.paint_brush_preview(ui, plot_response, points);
            }
            MaskTool::Rectangle | MaskTool::Polygon | MaskTool::Ellipse => {
                let mode = self.tool.draw_mode().expect("shape tool");
                if !matches!(&self.shape_draw, Some(d) if d.mode() == mode) {
                    self.shape_draw = Some(DrawState::new(mode));
                }
                let draw = self.shape_draw.as_mut().expect("armed above");
                let events =
                    feed_draw_state(draw, &plot_response.response, &plot_response.transform);
                for event in &events {
                    let DrawEvent::Finished { params, .. } = event else {
                        continue;
                    };
                    let ctrl = ui.input(|i| i.modifiers.command);
                    let do_mask = self.mask_state ^ ctrl;
                    self.apply_shape(params, points.x, points.y, do_mask);
                    self.shape_draw = Some(DrawState::new(mode));
                }
                if let Some(draw) = &self.shape_draw {
                    let painter = ui
                        .ctx()
                        .layer_painter(egui::LayerId::new(
                            egui::Order::Foreground,
                            egui::Id::new("scatter-mask-shape-preview"),
                        ))
                        .with_clip_rect(plot_response.transform.area);
                    let style = SelectionStyle::new(FillMode::Hatch, self.color);
                    paint_draw_preview(
                        &painter,
                        plot_response.response.rect,
                        &plot_response.transform,
                        draw,
                        events.last(),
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

    fn pencil_width(&self, points: &ScatterPoints<'_>) -> f32 {
        scatter_pencil_width(self.brush_size as f32, points.x, points.y)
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
            // silx `_isMasking()`: the Mask/Unmask state, flipped by Ctrl. The
            // Eraser is an rsplot tool, always unmasking.
            let base = self.tool == MaskTool::Pencil && self.mask_state;
            let do_mask = base ^ ctrl;
            let level = self.level;
            self.pencil_step(
                level,
                (x as f32, y as f32),
                width,
                finished,
                points.x,
                points.y,
                do_mask,
            );
        }
        self.stroke_active = active;
    }

    fn paint_brush_preview(&self, ui: &egui::Ui, pr: &PlotResponse, points: &ScatterPoints<'_>) {
        let response = &pr.response;
        let pointer = response.hover_pos().or_else(|| {
            self.stroke_active
                .then(|| response.ctx.input(|i| i.pointer.latest_pos()))
                .flatten()
        });
        let Some(cursor) = pencil_preview_cursor(pointer, pr.transform.area, self.stroke_active)
        else {
            return;
        };
        let center = pr.transform.pixel_to_data(cursor);
        let radius = f64::from(self.pencil_width(points)) / 2.0;
        let mut outline: Vec<egui::Pos2> =
            pencil_preview_circle(center, radius, PENCIL_PREVIEW_SEGMENTS)
                .iter()
                .map(|&(x, y)| pr.transform.data_to_pixel(x, y))
                .collect();
        if let Some(&first) = outline.first() {
            outline.push(first);
        }
        let painter = ui
            .ctx()
            .layer_painter(egui::LayerId::new(
                egui::Order::Foreground,
                egui::Id::new("scatter-mask-brush-preview"),
            ))
            .with_clip_rect(pr.transform.area);
        for shape in preview_outline_shapes(&outline, self.color) {
            painter.add(shape);
        }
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
        center: (f32, f32),
        radius: f32,
        x: &[f32],
        y: &[f32],
    ) {
        self.update_disk_with_mask(level, center, radius, x, y, true);
    }

    /// [`update_disk`] with an explicit mask/unmask flag. `center = (cx, cy)`.
    ///
    /// [`update_disk`]: Self::update_disk
    pub fn update_disk_with_mask(
        &mut self,
        level: u8,
        center: (f32, f32),
        radius: f32,
        x: &[f32],
        y: &[f32],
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
    /// and `y` are the point coordinate arrays.
    pub fn update_polygon(
        &mut self,
        level: u8,
        vertices: &[(f32, f32)],
        x: &[f32],
        y: &[f32],
        mask: bool,
    ) {
        let n = x.len().min(y.len());
        let indices: Vec<usize> = (0..n)
            .filter(|&idx| point_in_polygon(vertices, y[idx], x[idx]))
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
        anchor: (f32, f32),
        size: (f32, f32),
        px: &[f32],
        py: &[f32],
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
        crow: f32,
        ccol: f32,
        radius_r: f32,
        radius_c: f32,
        x: &[f32],
        y: &[f32],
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
        y0: f32,
        x0: f32,
        y1: f32,
        x1: f32,
        width: f32,
        x: &[f32],
        y: &[f32],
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
        values: &[f32],
        threshold: f32,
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
        values: &[f32],
        min: f32,
        max: f32,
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
        values: &[f32],
        threshold: f32,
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
    pub fn mask_not_finite(&mut self, values: &[f32]) {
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

fn value_min_max(values: &[f32]) -> (f32, f32) {
    values
        .iter()
        .filter(|v| !v.is_nan())
        .fold((f32::INFINITY, f32::NEG_INFINITY), |(lo, hi), &v| {
            (lo.min(v), hi.max(v))
        })
}

/// The scatter pencil width in data coordinates: the widget pencil size scaled
/// by 1% of the scatter's data extent — silx
/// `ScatterMaskToolsWidget._getPencilWidth`
/// (`width *= 0.01 * self._data_extent`, ScatterMaskToolsWidget.py:532-540)
/// with `_data_extent = max(xMax - xMin, yMax - yMin)` over the scatter's
/// coordinates (`_adjustColorAndBrushSize`, :318-327; silx `min_max` ignores
/// NaN). Returns `base_width` unscaled when the data is empty or has no finite
/// coordinate (silx `_data_extent = None` skips the scaling).
pub fn scatter_pencil_width(base_width: f32, x: &[f32], y: &[f32]) -> f32 {
    let finite_extent = |vals: &[f32]| -> Option<f32> {
        let mut range: Option<(f32, f32)> = None;
        for &v in vals {
            if v.is_finite() {
                let (lo, hi) = range.get_or_insert((v, v));
                *lo = lo.min(v);
                *hi = hi.max(v);
            }
        }
        range.map(|(lo, hi)| hi - lo)
    };
    match (finite_extent(x), finite_extent(y)) {
        (Some(dx), Some(dy)) => base_width * 0.01 * dx.max(dy),
        _ => base_width,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ellipse_test_is_inclusive_and_per_axis() {
        // silx updateEllipse (ScatterMaskToolsWidget.py:150-168):
        // (px-ccol)²/rc² + (py-crow)²/rr² <= 1.0 — INCLUSIVE, unlike the
        // disk's strict <. Center (row 0, col 0), radius_r = 1 (y), radius_c
        // = 2 (x): (±2, 0) and (0, ±1) lie exactly on the boundary.
        let x = [0.0_f32, 2.0, 0.0, 2.0, 2.1, 0.0];
        let y = [0.0_f32, 0.0, 1.0, 1.0, 0.0, 1.1];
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
        let x = [1.0_f32, 3.0, 1.0, 1.0, 5.0];
        let y = [0.0_f32, 0.5, -0.5, 1.5, 0.0];
        let mut m = ScatterMaskWidget::new(5);
        m.update_line(1, 0.0, 0.0, 0.0, 4.0, 2.0, &x, &y, true);
        assert_eq!(m.mask, vec![1, 1, 1, 0, 0], "in-band in, above/past out");
    }

    #[test]
    fn vertical_line_band_degenerates_like_silx() {
        // silx sets theta = 0 for x1 == x0, so the band polygon has zero
        // width — no point is inside (a vertical pencil stroke masks only
        // through its disks). Kept bug-for-bug.
        let x = [0.0_f32, 0.5];
        let y = [1.0_f32, 1.0];
        let mut m = ScatterMaskWidget::new(2);
        m.update_line(1, 0.0, 0.0, 2.0, 0.0, 2.0, &x, &y, true);
        assert_eq!(m.mask, vec![0, 0]);
    }

    #[test]
    fn pencil_stroke_paints_disks_and_lines_and_commits_once() {
        let px = [0.0_f32, 1.0, 2.0, 3.0, 1.0];
        let py = [0.0_f32, 0.0, 0.0, 0.0, 5.0];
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
        let x = [0.0_f32, 50.0, f32::NAN];
        let y = [0.0_f32, 10.0, 0.0];
        assert_eq!(scatter_pencil_width(4.0, &x, &y), 4.0 * 0.01 * 50.0);
        // Empty or non-finite data: unscaled (silx _data_extent = None).
        assert_eq!(scatter_pencil_width(4.0, &[], &[]), 4.0);
        assert_eq!(scatter_pencil_width(4.0, &[f32::NAN], &[f32::NAN]), 4.0);
    }

    #[test]
    fn disk_selects_points_within_radius() {
        // silx updateDisk stencil: (y-cy)^2 + (x-cx)^2 < r^2, strict.
        // Center (0,0), radius 2. Points at distance 0, 1, 2 (on boundary), 3.
        let x = [0.0_f32, 1.0, 2.0, 3.0];
        let y = [0.0_f32, 0.0, 0.0, 0.0];
        let mut m = ScatterMaskWidget::new(4);
        m.update_disk(1, (0.0, 0.0), 2.0, &x, &y);
        // dist^2 = 0, 1, 4, 9; r^2 = 4. Strict <: 0 and 1 selected, 2 (==4) not.
        assert_eq!(m.mask, vec![1, 1, 0, 0]);
    }

    #[test]
    fn disk_radius_boundary_is_strict() {
        // A point exactly on the disk boundary is excluded (strict <).
        let x = [2.0_f32];
        let y = [0.0_f32];
        let mut m = ScatterMaskWidget::new(1);
        m.update_disk(1, (0.0, 0.0), 2.0, &x, &y);
        assert_eq!(m.mask, vec![0]);
    }

    #[test]
    fn polygon_selects_interior_points() {
        // Unit square with corners (y, x): (0,0),(0,4),(4,4),(4,0).
        // Interior point (2,2) inside; (5,5) outside; (0,0) on a corner edge.
        let square = [(0.0_f32, 0.0), (0.0, 4.0), (4.0, 4.0), (4.0, 0.0)];
        // points: x, y arrays
        let x = [2.0_f32, 5.0, 1.0];
        let y = [2.0_f32, 5.0, 3.0];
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
        let x = [2.0_f32, 0.0, 5.0];
        let y = [2.0_f32, 0.0, 5.0];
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
        let values = [0.0_f32, 1.0, 2.0, 3.0];
        m.update_below_threshold(1, &values, 2.0, true);
        assert_eq!(m.mask, vec![1, 1, 0, 0]);
    }

    #[test]
    fn threshold_between_is_inclusive() {
        let mut m = ScatterMaskWidget::new(5);
        let values = [0.0_f32, 1.0, 2.0, 3.0, 4.0];
        m.update_between_thresholds(1, &values, 1.0, 3.0, true);
        assert_eq!(m.mask, vec![0, 1, 1, 1, 0]);
    }

    #[test]
    fn threshold_above_is_strict() {
        let mut m = ScatterMaskWidget::new(4);
        let values = [0.0_f32, 1.0, 2.0, 3.0];
        m.update_above_threshold(1, &values, 2.0, true);
        assert_eq!(m.mask, vec![0, 0, 0, 1]);
    }

    #[test]
    fn mask_not_finite_masks_nan_and_infinities_only() {
        let mut m = ScatterMaskWidget::new(5);
        m.level = 1;
        let values = [0.0_f32, f32::NAN, f32::INFINITY, f32::NEG_INFINITY, 7.0];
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
        let xs: Vec<f32> = (0..20)
            .flat_map(|r| (0..20).map(move |_| r as f32 + 0.5))
            .collect();
        let ys: Vec<f32> = (0..20)
            .flat_map(|_| (0..20).map(|c| c as f32 + 0.5))
            .collect();
        let vals = vec![1.0_f32; xs.len()];
        let points = ScatterPoints {
            x: &xs,
            y: &ys,
            values: &vals,
            colormap_range: None,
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
        let xs: Vec<f32> = (0..20)
            .flat_map(|r| (0..20).map(move |_| r as f32 + 0.5))
            .collect();
        let ys: Vec<f32> = (0..20)
            .flat_map(|_| (0..20).map(|c| c as f32 + 0.5))
            .collect();
        let vals = vec![1.0_f32; xs.len()];
        let points = ScatterPoints {
            x: &xs,
            y: &ys,
            values: &vals,
            colormap_range: None,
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
            .with_size(egui::vec2(900.0, 700.0))
            .build_ui(move |ui| {
                let points = ScatterPoints {
                    x: &[0.0, 1.0],
                    y: &[0.0, 1.0],
                    values: &[0.0, 1.0],
                    colormap_range: None,
                };
                m.borrow_mut().show(ui, &points, None);
            });
        h.run();
        h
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
        let mut h = panel_harness(&m);
        assert!(h.query_by_label("Save...").is_none(), "Save is icon-only");
        let xs: Vec<f32> = [
            "Load mask from file",
            "Save mask to file",
            "Undo",
            "Redo",
            "Invert current mask (Ctrl+I)",
            "Clear current mask level (Del)",
            "Clear all mask levels",
        ]
        .iter()
        .map(|t| h.get_by_label(t).rect().left())
        .collect();
        assert!(xs.windows(2).all(|p| p[0] < p[1]), "action order: {xs:?}");
        for (button, tip) in [
            ("Undo", "Undo last mask change Ctrl+Z"),
            ("Redo", "Redo last undone mask change Ctrl+Y"),
        ] {
            h.get_by_label(button).hover();
            h.run();
            assert!(h.query_by_label(tip).is_some(), "{button}");
        }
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
        let values = [1.0_f32, 2.0, 3.0, 4.0];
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

    #[test]
    fn load_range_fills_min_and_max_texts() {
        let mut m = ScatterMaskWidget::new(0);
        m.load_threshold_range((0.5, 7.0));
        assert_eq!(
            (m.threshold.min.as_str(), m.threshold.max.as_str()),
            ("0.5", "7")
        );
    }

    #[test]
    fn finished_shapes_mask_like_plot_draw_event() {
        use crate::widget::interaction::DrawParams;
        let px = [0.0_f32, 1.0, 2.0, 5.0];
        let py = [0.0_f32, 1.0, 0.0, 5.0];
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
