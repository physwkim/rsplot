//! Display of a single 2D complex dataset with selectable visualization mode.
//!
//! Ports silx `ComplexImageView.py` (and the conversion math of
//! `silx/gui/plot/items/complex.py`, `ImageComplexData`). A
//! [`ComplexImageView`] owns a [`Plot2D`], the complex data, and the current
//! [`ComplexMode`]; switching modes recomputes the displayed image in place
//! without resetting the zoom.
//!
//! Scalar modes feed a colormapped `f32` image to the plot; the two amplitude
//! and phase modes feed an RGBA image whose colour is the phase through the
//! mode's phase colormap (default `hsv` over `[-pi, pi]`) and whose alpha is
//! the amplitude, as silx `_complex2rgbalin` / `_complex2rgbalog` do.

use egui_wgpu::RenderState;

use crate::core::backend::{ImageSpec, ItemHandle};
use crate::core::colormap::{Colormap, ColormapName};
use crate::core::plot::PlotId;
use crate::widget::high_level::{Plot2D, PlotDataError};
use crate::widget::plot_widget::PlotResponse;

// The visualization mode is the shared silx `ComplexMixIn.ComplexMode`; it lives
// in `core` so the 2D image view and the 3D `ComplexField3D` share one enum
// without `render` depending on `widget`. Re-exported here for the 2D path's
// existing call sites.
pub use crate::core::complex::ComplexMode;

/// The silx phase colormap: an `hsv` LUT over the fixed range `[-pi, pi]`.
///
/// Used by [`ComplexMode::Phase`] (and the phase channel of the composite),
/// matching silx `Colormap(name="hsv", vmin=-numpy.pi, vmax=numpy.pi)`.
pub fn phase_colormap() -> Colormap {
    Colormap::new(
        ColormapName::Hsv,
        -std::f64::consts::PI,
        std::f64::consts::PI,
    )
}

/// The colormap a scalar [`ComplexMode`] displays through: the fixed `hsv`
/// phase colormap for [`ComplexMode::Phase`], else `base` resolved per bound
/// against `scalar` — silx shares one `ColormapMixIn` colormap across the
/// non-phase scalar modes and fills only its unpinned bounds from the data
/// (`getColormapRange`). An auto default tracks the data; a user-pinned range
/// survives. Pure (no GPU), so the range derivation is unit-testable.
fn scalar_mode_colormap(base: &Colormap, scalar: &[f32]) -> Colormap {
    let data: Vec<f64> = scalar.iter().map(|&v| f64::from(v)).collect();
    base.resolve(&data)
}

/// One colormap per [`ComplexMode`] (silx `ImageComplexData._colormaps`,
/// items/complex.py:135-143): the phase modes default to the fixed hsv phase
/// map, the scalar modes to gray autoscale; each can be replaced on its own.
#[derive(Clone, Debug)]
pub(crate) struct ModeColormaps([Colormap; 8]);

impl ModeColormaps {
    pub(crate) fn index(mode: ComplexMode) -> usize {
        ComplexMode::ALL
            .iter()
            .position(|&m| m == mode)
            .expect("ComplexMode::ALL lists every mode")
    }

    pub(crate) fn get(&self, mode: ComplexMode) -> &Colormap {
        &self.0[Self::index(mode)]
    }

    pub(crate) fn set(&mut self, mode: ComplexMode, colormap: Colormap) {
        self.0[Self::index(mode)] = colormap;
    }
}

impl Default for ModeColormaps {
    fn default() -> Self {
        Self(ComplexMode::ALL.map(|m| match m {
            ComplexMode::Phase | ComplexMode::AmplitudePhase | ComplexMode::Log10AmplitudePhase => {
                phase_colormap()
            }
            _ => Colormap::autoscale(ColormapName::Gray),
        }))
    }
}

/// The image a complex item uploads: a scalar map with its resolved colormap,
/// or an RGBA composite.
pub(crate) enum ComplexRender {
    Scalar(Vec<f32>, Colormap),
    Rgba(Vec<[u8; 4]>),
}

/// The state of a complex image (silx `ImageComplexData`): the data, the mode,
/// one colormap per mode and the log-amplitude range. The displayed image is
/// derived from it here only — by [`ComplexImageView`] and by the complex items
/// of a [`PlotWidget`](crate::widget::high_level::PlotWidget) alike.
#[derive(Clone, Debug)]
pub(crate) struct ComplexImageState {
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) data: Vec<(f32, f32)>,
    pub(crate) mode: ComplexMode,
    /// One colormap per mode; settings persist across mode and data changes.
    /// A range follows silx `getColormapRange` per bound: an *auto* bound
    /// (`Colormap::autoscale`, silx `vmin`/`vmax = None`) re-derives from each
    /// scalar image, a bound the user pinned is kept. The RGBA composite modes
    /// do not use theirs.
    pub(crate) colormaps: ModeColormaps,
    /// Displayed max amplitude for [`ComplexMode::Log10AmplitudePhase`] (silx
    /// `smax`): `None` autoscales to the data max.
    pub(crate) max_amplitude: Option<f32>,
    /// Displayed range in log10 units for [`ComplexMode::Log10AmplitudePhase`]
    /// (silx `dlogs`/`delta`, default [`DEFAULT_AMPLITUDE_DELTA`]).
    pub(crate) delta: f32,
}

impl ComplexImageState {
    /// Absolute mode, silx's default colormaps and amplitude range.
    pub(crate) fn new(width: u32, height: u32, data: &[(f32, f32)]) -> Self {
        Self {
            width,
            height,
            data: data.to_vec(),
            mode: ComplexMode::Absolute,
            colormaps: ModeColormaps::default(),
            max_amplitude: None,
            delta: DEFAULT_AMPLITUDE_DELTA,
        }
    }

    /// silx `getDisplayedData` for the current mode.
    pub(crate) fn displayed(&self) -> ComplexDisplayedData {
        if self.mode.is_rgba() {
            let cm = self.colormaps.get(self.mode);
            ComplexDisplayedData::Rgba(match self.mode {
                ComplexMode::Log10AmplitudePhase => complex_to_rgba_log(
                    cm,
                    &self.data,
                    0.0,
                    f64::from(self.delta),
                    self.max_amplitude.map(f64::from),
                ),
                _ => complex_to_rgba_lin(cm, &self.data, 1.0, None),
            })
        } else {
            ComplexDisplayedData::Scalar(
                self.data
                    .iter()
                    .map(|&(re, im)| self.mode.to_scalar(re, im))
                    .collect(),
            )
        }
    }

    /// What is uploaded to draw the image: the displayed data, a scalar map
    /// with its colormap resolved against it.
    pub(crate) fn render(&self) -> ComplexRender {
        match self.displayed() {
            ComplexDisplayedData::Rgba(rgba) => ComplexRender::Rgba(rgba),
            ComplexDisplayedData::Scalar(pixels) => {
                let colormap = scalar_mode_colormap(self.colormaps.get(self.mode), &pixels);
                ComplexRender::Scalar(pixels, colormap)
            }
        }
    }
}

/// What `ComplexImageView.sigDataChanged` / `sigVisualizationModeChanged`
/// carry (ComplexImageView.py:272-280); read with
/// [`ComplexImageView::drain_events`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ComplexViewEvent {
    /// The data was replaced.
    DataChanged,
    /// The visualization mode changed to this one.
    VisualizationModeChanged(ComplexMode),
}

/// The image a [`ComplexImageView`] displays (silx `getDisplayedData`): the
/// mode's scalar map, or the RGBA composite of the two amplitude-phase modes.
#[derive(Clone, Debug, PartialEq)]
pub enum ComplexDisplayedData {
    Scalar(Vec<f32>),
    Rgba(Vec<[u8; 4]>),
}

/// `_phase2rgb`: the phase of each sample through `colormap` (silx
/// `colormap.applyToData(numpy.angle(data))`, so an autoscale colormap fits the
/// phases).
fn phase_to_rgba(colormap: &Colormap, data: &[(f32, f32)]) -> Vec<[u8; 4]> {
    let phase: Vec<f64> = data
        .iter()
        .map(|&(re, im)| f64::from(im).atan2(f64::from(re)))
        .collect();
    let cm = colormap.resolve(&phase);
    phase.iter().map(|&p| cm.color_at(p)).collect()
}

fn amplitudes(data: &[(f32, f32)], smax: Option<f64>) -> Vec<f64> {
    data.iter()
        .map(|&(re, im)| {
            let a = f64::from(re).hypot(f64::from(im));
            match smax {
                Some(m) if a > m => m,
                _ => a,
            }
        })
        .collect()
}

/// numpy `max`: NaN propagates.
fn np_max(values: &[f64]) -> f64 {
    values.iter().copied().fold(f64::NEG_INFINITY, |m, v| {
        if m.is_nan() || v.is_nan() {
            f64::NAN
        } else {
            m.max(v)
        }
    })
}

/// silx `_complex2rgbalin`: phase colours, alpha `255 * (|z| / max|z|) ** gamma`
/// (`smax` caps the amplitude first). The float-to-uint8 store truncates, and
/// a NaN (all-zero data) stores 0.
pub fn complex_to_rgba_lin(
    phase_colormap: &Colormap,
    data: &[(f32, f32)],
    gamma: f64,
    smax: Option<f64>,
) -> Vec<[u8; 4]> {
    let mut rgba = phase_to_rgba(phase_colormap, data);
    let a = amplitudes(data, smax);
    let max = np_max(&a);
    for (px, a) in rgba.iter_mut().zip(a) {
        px[3] = (255.0 * (a / max).powf(gamma)) as u8;
    }
    rgba
}

/// silx `_complex2rgbalog`: phase colours, alpha from `log10(|z| + 1e-20)`
/// shifted so the maximum sits at `dlogs` (`smax` caps the amplitude first):
/// `255 * (amin + a / dlogs * (1 - amin) * (a > 0))`, truncated to uint8.
pub fn complex_to_rgba_log(
    phase_colormap: &Colormap,
    data: &[(f32, f32)],
    amin: f64,
    dlogs: f64,
    smax: Option<f64>,
) -> Vec<[u8; 4]> {
    let mut rgba = phase_to_rgba(phase_colormap, data);
    let logs: Vec<f64> = amplitudes(data, smax)
        .iter()
        .map(|a| (a + 1e-20).log10())
        .collect();
    let shift = np_max(&logs) - dlogs;
    for (px, l) in rgba.iter_mut().zip(logs) {
        let a = l - shift;
        let gate = if a > 0.0 { 1.0 } else { 0.0 };
        px[3] = (255.0 * (amin + a / dlogs * (1.0 - amin) * gate)) as u8;
    }
    rgba
}

/// silx default displayed amplitude range in log10 units
/// (`_AmplitudeRangeDialog` `displayedRange` default `(None, 2)`,
/// `ImageComplexData._setAmplitudeRangeInfo` `delta=2`).
pub const DEFAULT_AMPLITUDE_DELTA: f32 = 2.0;

/// The maximum finite amplitude `|z|` over `data`, or `0.0` when there is no
/// finite sample. Used to seed the "Displayed Max." field when the user leaves
/// autoscale (silx autoscale is `numpy.absolute(data).max()`); non-finite
/// samples are skipped so a stray NaN/inf does not poison the seeded value.
fn data_max_amplitude(data: &[(f32, f32)]) -> f32 {
    data.iter()
        .map(|&(re, im)| re.hypot(im))
        .filter(|a| a.is_finite())
        .fold(0.0_f32, f32::max)
}

/// Render a horizontal toolbar of selectable mode buttons (one per
/// [`ComplexMode`] in silx menu order) and return the mode the user picked this
/// frame, or `None` if no button was clicked.
///
/// Pure over an [`egui::Ui`] and the `current` mode (no GPU / [`Plot2D`]), so
/// the toolbar's selection behaviour is unit-testable with a headless egui
/// context. [`ComplexImageView::show_mode_toolbar`] applies the returned mode
/// via [`ComplexImageView::set_mode`].
pub fn mode_toolbar_ui(ui: &mut egui::Ui, current: ComplexMode) -> Option<ComplexMode> {
    let mut picked = None;
    ui.horizontal(|ui| {
        for mode in ComplexMode::ALL {
            if ui.selectable_label(current == mode, mode.label()).clicked() && current != mode {
                picked = Some(mode);
            }
        }
    });
    picked
}

/// Display an image of complex data and let the user choose the visualization.
///
/// Mirrors silx `ComplexImageView`: it owns a [`Plot2D`], the complex data
/// (`(re, im)` pairs) with its width/height, and the current [`ComplexMode`].
///
/// ```ignore
/// let mut view = ComplexImageView::new(render_state, 0);
/// view.set_data(w, h, &samples)?;
///
/// // frame loop
/// view.show_mode_controls(ui);
/// view.show(ui);
/// ```
pub struct ComplexImageView {
    plot: Plot2D,
    state: ComplexImageState,
    /// Offset of the image (silx `setOrigin`), default `(0, 0)`.
    origin: (f64, f64),
    /// Pixel size (silx `setScale`), default `(1, 1)`.
    scale: (f64, f64),
    events: Vec<ComplexViewEvent>,
    image_handle: Option<ItemHandle>,
    dirty: bool,
    /// The data shape changed since the last [`Self::show`] (silx `setData`
    /// resets the zoom exactly then).
    reset_zoom: bool,
}

impl ComplexImageView {
    /// Create a complex image view backed by wgpu plot id `id`.
    ///
    /// The default mode is [`ComplexMode::Absolute`], matching silx's
    /// `ImageComplexData` default.
    pub fn new(render_state: &RenderState, id: PlotId) -> Self {
        let mut plot = Plot2D::new(render_state, id);
        // silx refits only on a shape change (`setData`), not on every update.
        plot.set_auto_reset_zoom(false);
        Self {
            plot,
            state: ComplexImageState::new(0, 0, &[]),
            origin: (0.0, 0.0),
            scale: (1.0, 1.0),
            events: Vec::new(),
            image_handle: None,
            dirty: false,
            reset_zoom: false,
        }
    }

    /// Set the complex data to display.
    ///
    /// `data` is a row-major array of `(re, im)` pairs of length
    /// `width * height`. Returns [`PlotDataError`] on a length mismatch.
    pub fn set_data(
        &mut self,
        width: u32,
        height: u32,
        data: &[(f32, f32)],
    ) -> Result<(), PlotDataError> {
        let expected = (width as usize).saturating_mul(height as usize);
        if data.len() != expected {
            return Err(PlotDataError::ImageDataLength {
                expected,
                actual: data.len(),
            });
        }
        self.reset_zoom |= (self.state.width, self.state.height) != (width, height);
        self.state.width = width;
        self.state.height = height;
        self.state.data = data.to_vec();
        self.dirty = true;
        self.events.push(ComplexViewEvent::DataChanged);
        Ok(())
    }

    /// The current visualization mode.
    pub fn mode(&self) -> ComplexMode {
        self.state.mode
    }

    /// Set the visualization mode, recomputing the displayed image on the next
    /// [`Self::show`] without resetting the zoom.
    pub fn set_mode(&mut self, mode: ComplexMode) {
        if mode != self.state.mode {
            self.state.mode = mode;
            self.dirty = true;
            self.events
                .push(ComplexViewEvent::VisualizationModeChanged(mode));
        }
    }

    /// Take the pending [`ComplexViewEvent`]s, oldest first.
    pub fn drain_events(&mut self) -> Vec<ComplexViewEvent> {
        std::mem::take(&mut self.events)
    }

    /// The image offset (silx `getOrigin`).
    pub fn origin(&self) -> (f64, f64) {
        self.origin
    }

    /// Set the image offset (silx `setOrigin`).
    pub fn set_origin(&mut self, origin: (f64, f64)) {
        if origin != self.origin {
            self.origin = origin;
            self.dirty = true;
        }
    }

    /// The pixel size (silx `getScale`).
    pub fn scale(&self) -> (f64, f64) {
        self.scale
    }

    /// Set the pixel size (silx `setScale`).
    pub fn set_scale(&mut self, scale: (f64, f64)) {
        if scale != self.scale {
            self.scale = scale;
            self.dirty = true;
        }
    }

    /// Set the displayed amplitude range for
    /// [`ComplexMode::Log10AmplitudePhase`] (silx
    /// `ImageComplexData._setAmplitudeRangeInfo`).
    ///
    /// `max_amplitude` is silx `smax` (the dialog's "Displayed Max."): `None`
    /// autoscales to the data's maximum amplitude. `delta` is silx `dlogs` (the
    /// dialog's "Displayed delta (log10 unit)", `>= 1`). Recomputes the image on
    /// the next [`Self::show`] when in the log composite mode.
    pub fn set_amplitude_range_info(&mut self, max_amplitude: Option<f32>, delta: f32) {
        if self.state.max_amplitude != max_amplitude || self.state.delta != delta {
            self.state.max_amplitude = max_amplitude;
            self.state.delta = delta;
            // Only the log composite uses this range; flagging dirty is harmless
            // for other modes (the recomputed image is identical) but avoids a
            // mode check here.
            self.dirty = true;
        }
    }

    /// The displayed amplitude range `(max, delta)` for
    /// [`ComplexMode::Log10AmplitudePhase`] (silx
    /// `ImageComplexData._getAmplitudeRangeInfo`); `max` is `None` when
    /// autoscaling to the data max.
    pub fn amplitude_range_info(&self) -> (Option<f32>, f32) {
        (self.state.max_amplitude, self.state.delta)
    }

    /// Access the underlying [`Plot2D`].
    pub fn plot(&self) -> &Plot2D {
        &self.plot
    }

    /// Mutably access the underlying [`Plot2D`].
    pub fn plot_mut(&mut self) -> &mut Plot2D {
        &mut self.plot
    }

    /// Render the complex image in `ui`, rebuilding the displayed image first
    /// if the data or mode changed.
    pub fn show(&mut self, ui: &mut egui::Ui) -> PlotResponse {
        if self.dirty && !self.state.data.is_empty() {
            self.rebuild_image();
            self.dirty = false;
            if std::mem::take(&mut self.reset_zoom) {
                self.plot.reset_zoom();
            }
        }
        self.plot.show(ui)
    }

    /// A combo box to pick the visualization mode. Returns the current mode.
    ///
    /// Call before [`Self::show`].
    pub fn show_mode_controls(&mut self, ui: &mut egui::Ui) -> ComplexMode {
        egui::ComboBox::from_label("Complex mode")
            .selected_text(self.state.mode.label())
            .show_ui(ui, |ui| {
                for mode in ComplexMode::ALL {
                    if ui
                        .selectable_label(self.state.mode == mode, mode.label())
                        .clicked()
                        && self.state.mode != mode
                    {
                        self.set_mode(mode);
                    }
                }
            });
        self.state.mode
    }

    /// A horizontal toolbar of selectable mode buttons (one per
    /// [`ComplexMode`], in silx menu order), mirroring silx's
    /// `_ComplexDataToolButton` mode menu more closely than the combo. Clicking
    /// a button activates that mode and recomputes the image on the next
    /// [`Self::show`]. Returns the current mode.
    ///
    /// Call before [`Self::show`].
    pub fn show_mode_toolbar(&mut self, ui: &mut egui::Ui) -> ComplexMode {
        if let Some(picked) = mode_toolbar_ui(ui, self.state.mode) {
            self.set_mode(picked);
        }
        self.state.mode
    }

    /// Inline controls for the displayed amplitude range used by
    /// [`ComplexMode::Log10AmplitudePhase`], mirroring silx
    /// `_AmplitudeRangeDialog` (`ComplexImageView.py:50-155`): an "autoscale"
    /// checkbox (max = `None`), a "Displayed Max." field enabled only when not
    /// autoscaling (silx validator bottom `0.0`), and a "Displayed delta (log10
    /// unit)" field clamped to `>= 1` (silx validator bottom `1.0`). Edits route
    /// through [`Self::set_amplitude_range_info`] so the composite recomputes on
    /// the next [`Self::show`]. Most useful in the log composite mode but
    /// harmless in others (the recomputed image is identical).
    ///
    /// Call before [`Self::show`].
    pub fn show_amplitude_range_controls(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            let mut autoscale = self.state.max_amplitude.is_none();
            if ui
                .checkbox(&mut autoscale, "autoscale")
                .on_hover_text("Autoscale the displayed max to the data's max amplitude")
                .changed()
            {
                // Leaving autoscale seeds the max from the data; entering it
                // clears the max to None (silx `_autoscaleCheckBoxToggled`).
                let max = (!autoscale).then(|| data_max_amplitude(&self.state.data));
                self.set_amplitude_range_info(max, self.state.delta);
            }

            ui.label("Displayed Max.:");
            let mut max_val = self
                .state
                .max_amplitude
                .unwrap_or_else(|| data_max_amplitude(&self.state.data));
            if ui
                .add_enabled(!autoscale, egui::DragValue::new(&mut max_val).speed(0.1))
                .changed()
                && !autoscale
            {
                self.set_amplitude_range_info(Some(max_val.max(0.0)), self.state.delta);
            }

            ui.label("Displayed delta (log10 unit):");
            let mut delta = self.state.delta;
            if ui
                .add(egui::DragValue::new(&mut delta).speed(0.1))
                .changed()
            {
                self.set_amplitude_range_info(self.state.max_amplitude, delta.max(1.0));
            }
        });
    }

    /// Recompute the displayed image for the current mode and update the plot
    /// in place (reusing the existing item handle so the zoom is preserved).
    fn rebuild_image(&mut self) {
        match self.state.render() {
            ComplexRender::Rgba(rgba) => self.set_rgba_image(&rgba),
            ComplexRender::Scalar(scalar, colormap) => self.set_scalar_image(&scalar, colormap),
        }
    }

    /// The displayed data for the current mode (silx `getDisplayedData`).
    pub fn displayed_data(&self) -> ComplexDisplayedData {
        self.state.displayed()
    }

    /// The complex data as `((width, height), row-major (re, im))` (silx
    /// `getData`).
    pub fn data(&self) -> ((u32, u32), &[(f32, f32)]) {
        ((self.state.width, self.state.height), &self.state.data)
    }

    /// The colormap of the current mode (silx `getColormap()`).
    pub fn colormap(&self) -> &Colormap {
        self.state.colormaps.get(self.state.mode)
    }

    /// The colormap of `mode` (silx `getColormap(mode)`).
    pub fn colormap_for_mode(&self, mode: ComplexMode) -> &Colormap {
        self.state.colormaps.get(mode)
    }

    /// Set the colormap of the current mode (silx `setColormap`); each mode
    /// keeps its own. Name / normalization / gamma / NaN color are honored;
    /// each *auto* bound re-derives from each scalar image, a pinned one is
    /// kept (silx `getColormapRange`). Unused by the RGBA composite modes.
    pub fn set_colormap(&mut self, colormap: Colormap) {
        self.set_colormap_for_mode(self.state.mode, colormap);
    }

    /// Set the colormap of a specific mode (silx `setColormap(cm, mode)`).
    pub fn set_colormap_for_mode(&mut self, mode: ComplexMode, colormap: Colormap) {
        self.state.colormaps.set(mode, colormap);
        if mode == self.state.mode {
            self.dirty = true;
        }
    }

    /// Upload or replace the scalar image, preserving the zoom on update.
    fn set_scalar_image(&mut self, scalar: &[f32], colormap: Colormap) {
        let spec = self.scalar_spec(scalar, colormap.clone());
        if let Some(handle) = self.image_handle
            && self.plot.update_image_spec(handle, spec)
        {
            return;
        }
        let spec = self.scalar_spec(scalar, colormap);
        self.image_handle = Some(self.plot.add_image_spec(spec));
    }

    /// Upload or replace the RGBA composite image, preserving the zoom on
    /// update.
    fn set_rgba_image(&mut self, rgba: &[[u8; 4]]) {
        let spec = self.rgba_spec(rgba);
        if let Some(handle) = self.image_handle
            && self.plot.update_image_spec(handle, spec)
        {
            return;
        }
        let spec = self.rgba_spec(rgba);
        self.image_handle = Some(self.plot.add_image_spec(spec));
    }

    fn scalar_spec<'a>(&self, scalar: &'a [f32], colormap: Colormap) -> ImageSpec<'a> {
        let mut spec = ImageSpec::scalar(self.state.width, self.state.height, scalar, colormap);
        spec.origin = self.origin;
        spec.scale = self.scale;
        spec
    }

    fn rgba_spec<'a>(&self, rgba: &'a [[u8; 4]]) -> ImageSpec<'a> {
        let mut spec = ImageSpec::rgba(self.state.width, self.state.height, rgba);
        spec.origin = self.origin;
        spec.scale = self.scale;
        spec
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::HeadlessRun;

    const PI: f32 = std::f32::consts::PI;

    // ── Mode toolbar selection (Item 3) ─────────────────────────────────────

    /// Capture the on-screen rect of each toolbar button by running one
    /// headless layout frame with the same widget sequence `mode_toolbar_ui`
    /// emits. Geometry is deterministic, so the rects line up with the real
    /// `mode_toolbar_ui` call on an identically-sized frame.
    fn capture_button_rects(
        ctx: &egui::Context,
        current: ComplexMode,
    ) -> Vec<(ComplexMode, egui::Rect)> {
        let mut rects = Vec::new();
        let _ = ctx.run_headless(egui::RawInput::default(), |ui| {
            ui.horizontal(|ui| {
                for mode in ComplexMode::ALL {
                    let r = ui.selectable_label(current == mode, mode.label());
                    rects.push((mode, r.rect));
                }
            });
        });
        rects
    }

    /// Run one headless frame of the real `mode_toolbar_ui` with `raw` input,
    /// returning the mode it reports as picked (if any).
    fn run_toolbar(
        ctx: &egui::Context,
        current: ComplexMode,
        raw: egui::RawInput,
    ) -> Option<ComplexMode> {
        let mut picked = None;
        let _ = ctx.run_headless(raw, |ui| {
            picked = mode_toolbar_ui(ui, current);
        });
        picked
    }

    fn click_at(point: egui::Pos2) -> egui::RawInput {
        egui::RawInput {
            events: vec![
                egui::Event::PointerMoved(point),
                egui::Event::PointerButton {
                    pos: point,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::default(),
                },
                egui::Event::PointerButton {
                    pos: point,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::default(),
                },
            ],
            ..Default::default()
        }
    }

    #[test]
    fn mode_toolbar_returns_none_without_a_click() {
        let ctx = egui::Context::default();
        // Layout frame, then an empty frame: no pointer input -> no selection.
        let _ = run_toolbar(&ctx, ComplexMode::Absolute, egui::RawInput::default());
        assert_eq!(
            run_toolbar(&ctx, ComplexMode::Absolute, egui::RawInput::default()),
            None
        );
    }

    #[test]
    fn mode_toolbar_click_selects_that_mode() {
        let ctx = egui::Context::default();
        // Current is Phase, so clicking the (non-active) Real button selects it.
        let current = ComplexMode::Phase;
        let rects = capture_button_rects(&ctx, current);
        let (_, real_rect) = rects
            .iter()
            .find(|(m, _)| *m == ComplexMode::Real)
            .copied()
            .expect("Real button present");

        // Frame 1: lay the toolbar out so widget ids/rects are registered.
        let _ = run_toolbar(&ctx, current, egui::RawInput::default());
        // Frame 2: click the captured Real-button center.
        let picked = run_toolbar(&ctx, current, click_at(real_rect.center()));
        assert_eq!(picked, Some(ComplexMode::Real));
    }

    #[test]
    fn mode_toolbar_click_on_active_mode_is_noop() {
        let ctx = egui::Context::default();
        let current = ComplexMode::Absolute;
        let rects = capture_button_rects(&ctx, current);
        let (_, active_rect) = rects
            .iter()
            .find(|(m, _)| *m == ComplexMode::Absolute)
            .copied()
            .expect("Absolute button present");

        let _ = run_toolbar(&ctx, current, egui::RawInput::default());
        // Clicking the already-active button reports no change.
        let picked = run_toolbar(&ctx, current, click_at(active_rect.center()));
        assert_eq!(picked, None);
    }

    // ── Per-mode scalar conversion at known complex values ──────────────────

    #[test]
    fn absolute_is_hypot() {
        assert_eq!(ComplexMode::Absolute.to_scalar(3.0, 4.0), 5.0);
        assert_eq!(ComplexMode::Absolute.to_scalar(0.0, 0.0), 0.0);
    }

    #[test]
    fn phase_is_atan2() {
        // atan2(im, re): real axis -> 0, +imag axis -> +pi/2, -real -> +pi.
        assert_eq!(ComplexMode::Phase.to_scalar(1.0, 0.0), 0.0);
        assert!((ComplexMode::Phase.to_scalar(0.0, 1.0) - PI / 2.0).abs() < 1e-6);
        assert!((ComplexMode::Phase.to_scalar(-1.0, 0.0) - PI).abs() < 1e-6);
        assert!((ComplexMode::Phase.to_scalar(0.0, -1.0) + PI / 2.0).abs() < 1e-6);
    }

    #[test]
    fn real_is_re() {
        assert_eq!(ComplexMode::Real.to_scalar(3.0, 4.0), 3.0);
        assert_eq!(ComplexMode::Real.to_scalar(-2.5, 9.0), -2.5);
    }

    #[test]
    fn imaginary_is_im() {
        assert_eq!(ComplexMode::Imaginary.to_scalar(3.0, 4.0), 4.0);
        assert_eq!(ComplexMode::Imaginary.to_scalar(-2.5, -9.0), -9.0);
    }

    #[test]
    fn square_amplitude_is_re2_plus_im2() {
        assert_eq!(ComplexMode::SquareAmplitude.to_scalar(3.0, 4.0), 25.0);
        assert_eq!(ComplexMode::SquareAmplitude.to_scalar(0.0, 0.0), 0.0);
    }

    #[test]
    fn log10_amplitude_is_log10_of_hypot() {
        // |z| = 100 -> log10 = 2; |z| = 1 -> 0.
        assert!((ComplexMode::Log10Amplitude.to_scalar(100.0, 0.0) - 2.0).abs() < 1e-6);
        assert_eq!(ComplexMode::Log10Amplitude.to_scalar(1.0, 0.0), 0.0);
    }

    #[test]
    fn amplitude_phase_returns_zero_scalar() {
        // No scalar representation; the RGBA path is used instead.
        assert_eq!(ComplexMode::AmplitudePhase.to_scalar(3.0, 4.0), 0.0);
    }

    // ── composites: phase colormap RGB, amplitude in alpha (silx) ───────────

    /// Reference rows from silx `_complex2rgbalin/_complex2rgbalog` with the
    /// `hsv` `[-pi, pi]` phase colormap over this data.
    fn silx_data() -> Vec<(f32, f32)> {
        vec![
            (1.0, 0.0),
            (0.0, 1.0),
            (-1.0, 0.0),
            (2.0, -2.0),
            (0.0, 0.0),
            (0.01, 0.01),
            (3.0, 4.0),
            (-0.5, -1e-9),
        ]
    }

    #[test]
    fn linear_composite_matches_silx_complex2rgbalin() {
        let rgba = complex_to_rgba_lin(&phase_colormap(), &silx_data(), 1.0, None);
        let expected: [[u8; 4]; 8] = [
            [0, 255, 246, 51],
            [114, 0, 255, 51],
            [255, 0, 24, 51],
            [0, 255, 57, 144],
            [0, 255, 246, 0],
            [0, 75, 255, 0],
            [0, 45, 255, 255],
            [255, 0, 0, 25],
        ];
        assert_eq!(rgba, expected);
        // All-zero data: 0/0 -> NaN alpha casts to 0.
        let zeros = complex_to_rgba_lin(&phase_colormap(), &[(0.0, 0.0), (0.0, 0.0)], 1.0, None);
        assert_eq!(zeros, vec![[0, 255, 246, 0]; 2]);
        assert!(complex_to_rgba_lin(&phase_colormap(), &[], 1.0, None).is_empty());
    }

    #[test]
    fn log_composite_matches_silx_complex2rgbalog() {
        let d = silx_data();
        let cm = phase_colormap();
        let two = complex_to_rgba_log(&cm, &d, 0.0, 2.0, None);
        let alphas: Vec<u8> = two.iter().map(|p| p[3]).collect();
        assert_eq!(alphas, [165, 165, 165, 223, 0, 0, 255, 127]);
        assert_eq!(two[3][..3], [0, 255, 57]);
        let capped = complex_to_rgba_log(&cm, &d, 0.0, 3.0, Some(2.0));
        let alphas: Vec<u8> = capped.iter().map(|p| p[3]).collect();
        assert_eq!(alphas, [229, 229, 229, 255, 0, 72, 255, 203]);
        // Uniform amplitude: every pixel saturates.
        let uni = complex_to_rgba_log(&cm, &[(5.0, 0.0), (5.0, 0.0)], 0.0, 2.0, None);
        assert_eq!(uni, vec![[0, 255, 246, 255]; 2]);
        assert!(complex_to_rgba_log(&cm, &[], 0.0, 2.0, None).is_empty());
    }

    #[test]
    fn log10_amplitude_phase_mode_is_rgba_with_no_scalar() {
        assert!(ComplexMode::Log10AmplitudePhase.is_rgba());
        assert_eq!(ComplexMode::Log10AmplitudePhase.to_scalar(3.0, 4.0), 0.0);
        assert!(ComplexMode::ALL.contains(&ComplexMode::Log10AmplitudePhase));
        assert_eq!(
            ComplexMode::Log10AmplitudePhase.label(),
            "Log10 Amplitude and Phase"
        );
    }

    // ── hsv LUT / phase colormap ────────────────────────────────────────────

    #[test]
    fn phase_colormap_range_is_minus_pi_to_pi() {
        let cm = phase_colormap();
        assert_eq!(cm.vmin, -std::f64::consts::PI);
        assert_eq!(cm.vmax, std::f64::consts::PI);
    }

    #[test]
    fn scalar_mode_default_colormap_tracks_the_image() {
        // The persistent default (gray autoscale) re-ranges to each scalar
        // image (silx ColormapMixIn vmin/vmax = None).
        let base = Colormap::autoscale(ColormapName::Gray);
        let cm = scalar_mode_colormap(&base, &[2.0, 8.0, 5.0]);
        assert_eq!((cm.vmin, cm.vmax), (2.0, 8.0));
        assert!(cm.is_autoscale(), "flags preserved for the next rebuild");
    }

    #[test]
    fn scalar_mode_pinned_colormap_survives_data_change() {
        // A user who pins vmin/vmax via set_colormap keeps that range across
        // data changes — silx getColormapRange fills only the None bounds.
        let base = Colormap::new(ColormapName::Viridis, 0.0, 100.0);
        let cm = scalar_mode_colormap(&base, &[3.0, 7.0]);
        assert_eq!((cm.vmin, cm.vmax), (0.0, 100.0));
        // A different image does not move the pinned range either.
        let cm2 = scalar_mode_colormap(&base, &[-50.0, 900.0]);
        assert_eq!((cm2.vmin, cm2.vmax), (0.0, 100.0));
    }

    #[test]
    fn each_mode_keeps_its_own_colormap() {
        let mut cms = ModeColormaps::default();
        // Phase defaults to the fixed hsv map over [-pi, pi]; the rest to gray.
        let phase = cms.get(ComplexMode::Phase);
        assert_eq!(
            (phase.vmin, phase.vmax),
            (-std::f64::consts::PI, std::f64::consts::PI)
        );
        assert_eq!(phase.lut, phase_colormap().lut);
        assert!(cms.get(ComplexMode::Real).is_autoscale());
        // Setting Real leaves Absolute and Phase alone.
        cms.set(
            ComplexMode::Real,
            Colormap::new(ColormapName::Viridis, 0.0, 9.0),
        );
        assert_eq!(cms.get(ComplexMode::Real).vmax, 9.0);
        assert!(cms.get(ComplexMode::Absolute).is_autoscale());
        assert_eq!(cms.get(ComplexMode::Phase).lut, phase_colormap().lut);
        // A colormap set for Phase is the one scalar_mode_colormap resolves.
        cms.set(
            ComplexMode::Phase,
            Colormap::autoscale(ColormapName::Viridis),
        );
        let cm = scalar_mode_colormap(cms.get(ComplexMode::Phase), &[1.0, 5.0]);
        assert_eq!((cm.vmin, cm.vmax), (1.0, 5.0));
    }

    #[test]
    fn data_max_amplitude_is_finite_max_modulus() {
        // The seeded "Displayed Max." is the max finite |z| over the data.
        assert_eq!(
            data_max_amplitude(&[(3.0, 4.0), (0.0, 0.0), (1.0, 1.0)]),
            5.0
        );
        // Empty data -> 0.0.
        assert_eq!(data_max_amplitude(&[]), 0.0);
        // NaN / inf amplitudes are skipped; the finite max wins.
        assert_eq!(
            data_max_amplitude(&[(f32::NAN, 0.0), (f32::INFINITY, 0.0), (6.0, 8.0)]),
            10.0
        );
    }
}
