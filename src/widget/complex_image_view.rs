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

use crate::widget::palette::FusionEnabled;
use egui_wgpu::RenderState;

use crate::core::backend::{ImageSpec, ItemHandle};
use crate::core::colormap::{Colormap, ColormapName};
use crate::core::plot::PlotId;
use crate::widget::colormap_dialog::ColormapSource;
use crate::widget::detached::{Modal, exec_message_box};
use crate::widget::form::{
    DoubleValidator, LineEditSpec, committed_line_edit, float_edit_text, float_edit_value,
};
use crate::widget::high_level::{Plot2D, PlotDataError, ToolbarResponse};
use crate::widget::icons;
use crate::widget::plot_widget::PlotResponse;
use crate::widget::print_dialog::{enter_presses_default, escape_rejects};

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

/// The colormap of each [`ComplexMode`] (silx `ImageComplexData._colormaps`,
/// items/complex.py:135-143): the scalar modes default to one shared gray
/// autoscale object, the three phase modes to one shared hsv phase map. Editing
/// a colormap in place ([`Self::get_mut`]) reaches every mode still sharing it;
/// [`Self::set`] swaps one mode's entry and detaches it, as `setColormap(cm,
/// mode)` does.
#[derive(Clone, Debug)]
pub(crate) struct ModeColormaps {
    cells: Vec<Colormap>,
    /// Index into `cells` of each mode, in [`ComplexMode::ALL`] order.
    slot: [usize; 8],
}

impl ModeColormaps {
    pub(crate) fn index(mode: ComplexMode) -> usize {
        ComplexMode::ALL
            .iter()
            .position(|&m| m == mode)
            .expect("ComplexMode::ALL lists every mode")
    }

    pub(crate) fn get(&self, mode: ComplexMode) -> &Colormap {
        &self.cells[self.slot[Self::index(mode)]]
    }

    /// The mode's colormap for in-place edits, shared with every mode that
    /// still uses the same object.
    pub(crate) fn get_mut(&mut self, mode: ComplexMode) -> &mut Colormap {
        let cell = self.slot[Self::index(mode)];
        &mut self.cells[cell]
    }

    pub(crate) fn set(&mut self, mode: ComplexMode, colormap: Colormap) {
        let i = Self::index(mode);
        let cell = self.slot[i];
        let shared = self
            .slot
            .iter()
            .enumerate()
            .any(|(j, &c)| j != i && c == cell);
        if shared {
            self.cells.push(colormap);
            self.slot[i] = self.cells.len() - 1;
        } else {
            self.cells[cell] = colormap;
        }
    }
}

impl Default for ModeColormaps {
    fn default() -> Self {
        Self {
            cells: vec![Colormap::autoscale(ColormapName::Gray), phase_colormap()],
            slot: ComplexMode::ALL.map(|m| match m {
                ComplexMode::Phase
                | ComplexMode::AmplitudePhase
                | ComplexMode::Log10AmplitudePhase => 1,
                _ => 0,
            }),
        }
    }
}

/// The image a complex item uploads: a scalar map or an RGBA composite, each
/// with its resolved colormap (silx `getColormap`, which the colorbar shows:
/// for a composite, the phase colormap).
pub(crate) enum ComplexRender {
    Scalar(Vec<f32>, Colormap),
    Rgba(Vec<[u8; 4]>, Colormap),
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

    /// The values the current mode's colormap applies to (silx
    /// `getColormappedData`): the displayed scalar map, or the phase for the
    /// composite modes.
    pub(crate) fn colormapped_data(&self) -> Vec<f64> {
        match self.displayed() {
            ComplexDisplayedData::Scalar(pixels) => pixels.iter().map(|&v| f64::from(v)).collect(),
            ComplexDisplayedData::Rgba(_) => phases(&self.data),
        }
    }

    /// What is uploaded to draw the image: the displayed data, a scalar map
    /// with its colormap resolved against it.
    pub(crate) fn render(&self) -> ComplexRender {
        match self.displayed() {
            ComplexDisplayedData::Rgba(rgba) => {
                let colormap = self.colormaps.get(self.mode).resolve(&phases(&self.data));
                ComplexRender::Rgba(rgba, colormap)
            }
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

fn phases(data: &[(f32, f32)]) -> Vec<f64> {
    data.iter()
        .map(|&(re, im)| f64::from(im).atan2(f64::from(re)))
        .collect()
}

/// `_phase2rgb`: the phase of each sample through `colormap` (silx
/// `colormap.applyToData(numpy.angle(data))`, so an autoscale colormap fits the
/// phases).
fn phase_to_rgba(colormap: &Colormap, data: &[(f32, f32)]) -> Vec<[u8; 4]> {
    let phase = phases(data);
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

/// `(nanmin, nanmax)` of the amplitudes — what silx
/// `_ComplexDataToolButton._triggered` hands the dialog as `dataRange`
/// (`ComplexImageView.py:236-242`). `None` for no data; `inf` stays, NaN is
/// skipped (all-NaN gives `nan`, like numpy).
fn data_amplitude_range(data: &[(f32, f32)]) -> Option<(f32, f32)> {
    if data.is_empty() {
        return None;
    }
    let mut range: Option<(f32, f32)> = None;
    for a in data
        .iter()
        .map(|&(re, im)| re.hypot(im))
        .filter(|a| !a.is_nan())
    {
        range = Some(match range {
            None => (a, a),
            Some((lo, hi)) => (lo.min(a), hi.max(a)),
        });
    }
    Some(range.unwrap_or((f32::NAN, f32::NAN)))
}

/// A float as silx `FloatEdit.setValue` prints it.
fn format_float_edit(value: f32) -> String {
    float_edit_text(f64::from(value))
}

/// Enter in a field: `QLineEdit` finishes editing and passes the key on to the
/// dialog's default button.
fn entered(ui: &egui::Ui, field: &egui::Response) -> bool {
    field.has_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter))
}

/// silx `_AmplitudeRangeDialog` (`ComplexImageView.py:50-155`), as a model plus
/// a modal egui window: the amplitude range to display for
/// [`ComplexMode::Log10AmplitudePhase`]. The line edits hold text like silx's
/// `FloatEdit`, and a value is applied only when its editing finishes.
#[derive(Debug)]
pub(crate) struct AmplitudeRangeDialog {
    modal: Modal,
    amplitude_range: Option<(f32, f32)>,
    default_range: (Option<f32>, f32),
    autoscale: bool,
    max_text: String,
    delta_text: String,
}

/// The fields' `FloatEdit` validators, bottomed at `0.0` for the max and
/// `1.0` for the delta (ComplexImageView.py:75-87).
const MAX_VALIDATOR: DoubleValidator = DoubleValidator { bottom: 0.0 };
const DELTA_VALIDATOR: DoubleValidator = DoubleValidator { bottom: 1.0 };

impl AmplitudeRangeDialog {
    pub(crate) const TITLE: &'static str = "Set Displayed Amplitude Range";

    /// silx `__init__` (`amplitudeRange`, `displayedRange`).
    pub(crate) fn new(
        amplitude_range: Option<(f32, f32)>,
        displayed_range: (Option<f32>, f32),
    ) -> Self {
        let mut dialog = Self {
            modal: Modal::open(),
            amplitude_range,
            default_range: displayed_range,
            autoscale: true,
            max_text: String::new(),
            delta_text: String::new(),
        };
        dialog.reset_to_default();
        dialog
    }

    /// silx `_resetDialogToDefault`.
    fn reset_to_default(&mut self) {
        let (max, delta) = self.default_range;
        self.max_text = match (max, self.amplitude_range) {
            (Some(max), _) => format_float_edit(max),
            (None, Some((_, data_max))) => format_float_edit(data_max),
            (None, None) => String::new(),
        };
        self.delta_text = format_float_edit(delta);
        self.autoscale = max.is_none();
    }

    /// silx "Data Amplitude Range: [{min_:g}, {max_:g}]" row.
    pub(crate) fn data_range_line(&self) -> Option<String> {
        let g = |v: f32| crate::widget::profile_window::format_g(f64::from(v));
        self.amplitude_range
            .map(|(lo, hi)| format!("Data Amplitude Range: [{}, {}]", g(lo), g(hi)))
    }

    /// silx `getRangeInfo`: `(max, delta)`, `max` `None` when autoscaling,
    /// each field read by `FloatEdit.value`, which rewrites unreadable text,
    /// an empty delta 2.
    pub(crate) fn range_info(&mut self) -> (Option<f32>, f32) {
        let max = (!self.autoscale && !self.max_text.is_empty())
            .then(|| float_edit_value(&mut self.max_text) as f32);
        let delta = if self.delta_text.is_empty() {
            DEFAULT_AMPLITUDE_DELTA
        } else {
            float_edit_value(&mut self.delta_text) as f32
        };
        (max, delta)
    }

    /// silx `_autoscaleCheckBoxToggled`.
    fn set_autoscale(&mut self, checked: bool) {
        self.autoscale = checked;
        if checked {
            self.max_text = self
                .amplitude_range
                .map(|(_, hi)| format_float_edit(hi))
                .unwrap_or_default();
        }
    }

    /// silx `_handleRejected`: back to the range the dialog opened with.
    fn reject(&mut self) -> (Option<f32>, f32) {
        self.reset_to_default();
        self.range_info()
    }

    /// Draw the dialog. Returns the range to apply when it changed and whether
    /// the dialog is finished (OK, Cancel or the window's close button).
    pub(crate) fn show(&mut self, ctx: &egui::Context) -> (Option<(Option<f32>, f32)>, bool) {
        let mut changed = false;
        let mut done = false;
        let mut open = true;
        let mut cancelled = false;
        let window = egui::Window::new(Self::TITLE)
            .collapsible(false)
            .resizable(false)
            .open(&mut open)
            .show(ctx, |ui| {
                crate::widget::palette::qwidget_defaults(ui);
                cancelled = escape_rejects(ui);
                done = enter_presses_default(ui);
                if let Some(line) = self.data_range_line() {
                    ui.label(line);
                }
                egui::Grid::new("amplitude_range_dialog").show(ui, |ui| {
                    ui.label("Displayed Max.:");
                    let id = ui.make_persistent_id("max");
                    let (field, max) = ui
                        .fusion_enabled_ui(!self.autoscale, |ui| {
                            let spec = LineEditSpec::FLOAT_EDIT.at_size_hint(ui);
                            committed_line_edit(ui, id, &self.max_text, &MAX_VALIDATOR, spec)
                        })
                        .inner;
                    done |= entered(ui, &field);
                    if let Some((text, committed)) = max {
                        self.max_text = text;
                        changed |= committed.is_some();
                    }
                    ui.end_row();

                    ui.label("");
                    let mut autoscale = self.autoscale;
                    if ui.checkbox(&mut autoscale, "autoscale").changed() {
                        self.set_autoscale(autoscale);
                        changed = true;
                    }
                    ui.end_row();

                    ui.label("Displayed delta (log10 unit):");
                    let id = ui.make_persistent_id("delta");
                    let spec = LineEditSpec::FLOAT_EDIT.at_size_hint(ui);
                    let (field, delta) =
                        committed_line_edit(ui, id, &self.delta_text, &DELTA_VALIDATOR, spec);
                    done |= entered(ui, &field);
                    if let Some((text, committed)) = delta {
                        self.delta_text = text;
                        changed |= committed.is_some();
                    }
                    ui.end_row();
                });
                ui.horizontal(|ui| {
                    if ui.button("OK").clicked() {
                        done = true;
                    }
                    if ui.button("Cancel").clicked() {
                        cancelled = true;
                    }
                });
            });
        if let Some(window) = window {
            // silx runs it with `QDialog.exec` (ComplexImageView.py:250).
            exec_message_box(ctx, self.modal.id(), &window.response);
        }
        if !open {
            cancelled = true;
        }
        if cancelled {
            return (Some(self.reject()), true);
        }
        (changed.then(|| self.range_info()), done)
    }
}

/// The silx icon of a mode in `_ComplexDataToolButton._MODES`
/// (`ComplexImageView.py:164-185`). `Log10Amplitude` has no silx entry; it
/// reuses `math-amplitude`, the nearest (a scalar amplitude map).
pub(crate) fn mode_icon(mode: ComplexMode) -> &'static str {
    match mode {
        ComplexMode::Absolute | ComplexMode::Log10Amplitude => "math-amplitude",
        ComplexMode::SquareAmplitude => "math-square-amplitude",
        ComplexMode::Phase => "math-phase",
        ComplexMode::Real => "math-real",
        ComplexMode::Imaginary => "math-imaginary",
        ComplexMode::AmplitudePhase => "math-phase-color",
        ComplexMode::Log10AmplitudePhase => "math-phase-color-log",
    }
}

/// silx `_ComplexDataToolButton._modeChanged` tooltip: `"Display the " + text.lower()`.
pub(crate) fn mode_tooltip(mode: ComplexMode) -> String {
    format!("Display the {}", mode.label().to_lowercase())
}

/// What the mode dropdown did this frame.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ModeToolbarEvent {
    /// The mode the user picked (never the current one).
    pub mode: Option<ComplexMode>,
    /// "Set Amplitude Range..." was chosen.
    pub set_amplitude_range: bool,
}

/// silx `_ComplexDataToolButton._RANGE_DIALOG_TEXT`.
pub const RANGE_DIALOG_TEXT: &str = "Set Amplitude Range...";

/// silx `_ComplexDataToolButton`: one tool button showing the current mode's
/// icon, whose popup menu lists every [`ComplexMode`] with its icon and text,
/// then "Set Amplitude Range..." (enabled only in
/// [`ComplexMode::Log10AmplitudePhase`]).
///
/// Pure over an [`egui::Ui`] and the `current` mode (no GPU / [`Plot2D`]).
/// [`ComplexImageView::show_mode_toolbar`] applies the returned event.
pub fn mode_toolbar_ui(ui: &mut egui::Ui, current: ComplexMode) -> ModeToolbarEvent {
    let background = crate::widget::palette::theme_background(ui.visuals());
    crate::widget::palette::with_plot_palette(ui, background, |ui| {
        let face =
            icons::popup_icon_button(ui, mode_icon(current), false, true, &mode_tooltip(current));
        let mut event = ModeToolbarEvent::default();
        egui::Popup::menu(&face).show(|ui| {
            for &mode in ComplexImageView::supported_complex_modes() {
                let text = mode.label();
                let entry = match icons::combo_icon(ui, mode_icon(mode)) {
                    Some(image) => egui::Button::image_and_text(image, text),
                    None => egui::Button::new(text),
                };
                let clicked = ui.add(entry).clicked();
                if clicked {
                    if mode != current {
                        event.mode = Some(mode);
                    }
                    ui.close();
                }
            }
            let range_enabled = current == ComplexMode::Log10AmplitudePhase;
            if ui
                .fusion_enabled(range_enabled, egui::Button::new(RANGE_DIALOG_TEXT))
                .clicked()
            {
                event.set_amplitude_range = true;
                ui.close();
            }
        });
        event
    })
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
    range_dialog: Option<AmplitudeRangeDialog>,
    /// The last pointer position in data coordinates (silx `PositionInfo`).
    cursor: Option<[f64; 2]>,
    /// The mode whose colormap the plot's colormap dialog last loaded; `None`
    /// while the dialog is closed.
    dialog_mode: Option<ComplexMode>,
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
            range_dialog: None,
            cursor: None,
            dialog_mode: None,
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

    /// The modes the view displays (silx `supportedComplexModes`, in the menu
    /// order). `ImageComplexData` has no scalar `log10(|z|)` mode: that one is
    /// only for the 3D field, so [`Self::set_mode`] ignores it.
    pub fn supported_complex_modes() -> &'static [ComplexMode] {
        &[
            ComplexMode::Absolute,
            ComplexMode::SquareAmplitude,
            ComplexMode::Phase,
            ComplexMode::Real,
            ComplexMode::Imaginary,
            ComplexMode::AmplitudePhase,
            ComplexMode::Log10AmplitudePhase,
        ]
    }

    /// The current visualization mode.
    pub fn mode(&self) -> ComplexMode {
        self.state.mode
    }

    /// Set the visualization mode, recomputing the displayed image on the next
    /// [`Self::show`] without resetting the zoom.
    pub fn set_mode(&mut self, mode: ComplexMode) {
        if mode != self.state.mode && Self::supported_complex_modes().contains(&mode) {
            self.state.mode = mode;
            self.dirty = true;
            // silx `setComplexMode`: VISUALIZATION_MODE, then DATA because the
            // value `getData` returns changed.
            self.events
                .push(ComplexViewEvent::VisualizationModeChanged(mode));
            self.events.push(ComplexViewEvent::DataChanged);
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
        self.state.max_amplitude = max_amplitude;
        self.state.delta = delta;
        // Only the log composite uses this range; flagging dirty is harmless
        // for other modes (the recomputed image is identical) but avoids a
        // mode check here.
        self.dirty = true;
        // silx `_setAmplitudeRangeInfo` always emits VISUALIZATION_MODE.
        self.events
            .push(ComplexViewEvent::VisualizationModeChanged(self.state.mode));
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
        if self.dirty && self.state.data.is_empty() {
            // silx: an empty array is stored and the backend draws nothing.
            if let Some(handle) = self.image_handle.take() {
                self.plot.remove_image(handle);
            }
            self.dirty = false;
        }
        if self.dirty {
            self.rebuild_image();
            self.dirty = false;
            if std::mem::take(&mut self.reset_zoom) {
                self.plot.reset_zoom();
            }
            // The toolbar drew the dialog before the new image.
            if self.plot.colormap_dialog().open {
                ui.ctx().request_repaint();
            }
        }
        let response = self.plot.show(ui);
        use crate::widget::interaction::PlotPointerEvent;
        if let Some(
            PlotPointerEvent::Moved { data, .. }
            | PlotPointerEvent::Clicked { data, .. }
            | PlotPointerEvent::DoubleClicked { data, .. },
        ) = response.pointer_event
        {
            self.cursor = Some([data.0, data.1]);
        }
        response
    }

    /// The readout of silx `Plot2D`'s position bar at `cursor`: `X`, `Y`,
    /// `Data` (the displayed mode's value under it, `-` off the image; the
    /// colour modes show the amplitude) and `Dims` (`<width>x<height>`).
    fn position_info(
        &self,
        cursor: Option<[f64; 2]>,
    ) -> crate::widget::position_info::PositionInfo {
        use crate::widget::position_info::{PositionInfo, format_value};
        let (width, height) = (i64::from(self.state.width), i64::from(self.state.height));
        let data = cursor.map_or_else(String::new, |[x, y]| {
            let column = ((x - self.origin.0) / self.scale.0).floor();
            let row = ((y - self.origin.1) / self.scale.1).floor();
            if (0.0..width as f64).contains(&column) && (0.0..height as f64).contains(&row) {
                let (re, im) = self.state.data[row as usize * width as usize + column as usize];
                let mode = match self.state.mode {
                    ComplexMode::AmplitudePhase | ComplexMode::Log10AmplitudePhase => {
                        ComplexMode::Absolute
                    }
                    mode => mode,
                };
                format_value(f64::from(mode.to_scalar(re, im)))
            } else {
                "-".to_owned()
            }
        });
        let mut info = PositionInfo::with_xy();
        info.push("Data", Box::new(move |_, _| data.clone().into()));
        info.push(
            "Dims",
            Box::new(move |_, _| format!("{width}x{height}").into()),
        );
        info
    }

    /// The position bar's strings at the last pointer position (`------`
    /// before the pointer has moved over the plot).
    pub fn position_info_values(&self) -> Vec<String> {
        self.position_info(self.cursor).values(self.cursor)
    }

    /// Draw silx `Plot2D`'s position bar below the plot. Call after
    /// [`Self::show`], which tracks the pointer.
    pub fn show_position_info(&self, ui: &mut egui::Ui) {
        self.position_info(self.cursor).ui(ui, self.cursor);
    }

    /// Draw `Plot2D`'s toolbar with the complex mode button inserted before
    /// the profile tools (silx `insertToolBar`), and its tool windows. The colormap dialog edits
    /// the displayed mode's colormap in place through [`Self::colormap_mut`]
    /// (silx's `ColormapAction` acts on the active `ImageComplexData`, whose
    /// scalar modes share one colormap). Call before [`Self::show`].
    pub fn show_toolbar(&mut self, ui: &mut egui::Ui) -> ToolbarResponse {
        let mut event = ModeToolbarEvent::default();
        let current = self.state.mode;
        let out = self
            .plot
            .show_toolbar_without_colormap_dialog(ui, &mut |ui| {
                event = mode_toolbar_ui(ui, current);
            });
        self.apply_mode_event(ui, event);
        let mut dialog = std::mem::take(self.plot.colormap_dialog_mut());
        if dialog.poll_open() {
            if dialog.opening() || self.dialog_mode != Some(self.state.mode) {
                dialog.set_colormap(self.colormap());
                self.dialog_mode = Some(self.state.mode);
            }
            let pixels = self.state.colormapped_data();
            let mut source = ColormapSource {
                pixels: Some(&pixels),
                image_width: self.state.width as usize,
                points: None,
                stats_range: None,
                visible_bounds: None,
                revision: self
                    .image_handle
                    .and_then(|h| self.plot.item_data_revision(h))
                    .unwrap_or(0),
            };
            let (x0, x1) = self.plot.get_graph_x_limits();
            source.visible_bounds = self
                .plot
                .get_graph_y_limits(crate::YAxis::Left)
                .map(|(y0, y1)| (x0.min(x1), x0.max(x1), y0.min(y1), y0.max(y1)));
            let mut colormap = self.colormap().clone();
            dialog.follow(&colormap);
            if dialog.show_colormap(ui.ctx(), &mut colormap, &source) {
                *self.colormap_mut() = colormap;
            }
        }
        *self.plot.colormap_dialog_mut() = dialog;
        out
    }

    /// The values the colormap dialog bins: the displayed scalar map, or the
    /// phase the hsv colormap of the composite modes is applied to.
    /// A combo box to pick the visualization mode. Returns the current mode.
    ///
    /// Call before [`Self::show`].
    pub fn show_mode_controls(&mut self, ui: &mut egui::Ui) -> ComplexMode {
        egui::ComboBox::from_label("Complex mode")
            .selected_text(self.state.mode.label())
            .show_ui(ui, |ui| {
                for &mode in ComplexImageView::supported_complex_modes() {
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

    /// silx's `_ComplexDataToolButton` (see [`mode_toolbar_ui`]): a dropdown
    /// button of the modes plus "Set Amplitude Range...", which opens the
    /// amplitude range dialog drawn here too. A picked mode recomputes the image
    /// on the next [`Self::show`]. Returns the current mode.
    ///
    /// Call before [`Self::show`].
    pub fn show_mode_toolbar(&mut self, ui: &mut egui::Ui) -> ComplexMode {
        let background = self.plot.themed_background(ui.visuals());
        let mode = self.state.mode;
        let event = crate::widget::palette::with_plot_palette(ui, background, |ui| {
            mode_toolbar_ui(ui, mode)
        });
        self.apply_mode_event(ui, event);
        self.state.mode
    }

    fn apply_mode_event(&mut self, ui: &egui::Ui, event: ModeToolbarEvent) {
        if let Some(picked) = event.mode {
            self.set_mode(picked);
        }
        if event.set_amplitude_range {
            self.open_amplitude_range_dialog();
        }
        self.show_amplitude_range_dialog(ui.ctx());
    }

    /// Open silx's "Set Displayed Amplitude Range" dialog
    /// (`_ComplexDataToolButton._triggered`, `ComplexImageView.py:232-251`),
    /// seeded with the data's amplitude range and the displayed range. Draw it
    /// with [`Self::show_amplitude_range_dialog`].
    pub fn open_amplitude_range_dialog(&mut self) {
        let mut dialog = AmplitudeRangeDialog::new(
            data_amplitude_range(&self.state.data),
            (self.state.max_amplitude, self.state.delta),
        );
        // Opening the open dialog again keeps its place in the modal stack.
        if let Some(open) = self.range_dialog.take() {
            dialog.modal = open.modal;
        }
        self.range_dialog = Some(dialog);
    }

    /// Whether the amplitude range dialog is open.
    pub fn amplitude_range_dialog_is_open(&self) -> bool {
        self.range_dialog.is_some()
    }

    /// Draw the amplitude range dialog when open, applying each range it
    /// reports through [`Self::set_amplitude_range_info`].
    pub fn show_amplitude_range_dialog(&mut self, ctx: &egui::Context) {
        let Some(dialog) = self.range_dialog.as_mut() else {
            return;
        };
        let (range, done) = dialog.show(ctx);
        if done {
            self.range_dialog = None;
        }
        if let Some((max, delta)) = range {
            self.set_amplitude_range_info(max, delta);
        }
    }

    /// Recompute the displayed image for the current mode and update the plot
    /// in place (reusing the existing item handle so the zoom is preserved).
    fn rebuild_image(&mut self) {
        match self.state.render() {
            ComplexRender::Rgba(rgba, phase) => {
                let handle = self.set_rgba_image(&rgba);
                self.plot.set_composite_colormap(handle, Some(phase));
            }
            ComplexRender::Scalar(scalar, colormap) => {
                let handle = self.set_scalar_image(&scalar, colormap);
                self.plot.set_composite_colormap(handle, None);
            }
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

    /// The current mode's colormap for in-place edits (silx
    /// `getColormap().setVRange(..)`): the scalar modes share one object, so
    /// the edit reaches all of them.
    pub fn colormap_mut(&mut self) -> &mut Colormap {
        self.dirty = true;
        self.state.colormaps.get_mut(self.state.mode)
    }

    /// Set the colormap of the current mode (silx `setColormap`), replacing
    /// that mode's entry only. Name / normalization / gamma / NaN color are honored;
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
    fn set_scalar_image(&mut self, scalar: &[f32], colormap: Colormap) -> ItemHandle {
        let spec = self.scalar_spec(scalar, colormap.clone());
        if let Some(handle) = self.image_handle
            && self.plot.update_image_spec(handle, spec)
        {
            return handle;
        }
        let spec = self.scalar_spec(scalar, colormap);
        let handle = self.plot.add_image_spec(spec);
        self.image_handle = Some(handle);
        handle
    }

    /// Upload or replace the RGBA composite image, preserving the zoom on
    /// update.
    fn set_rgba_image(&mut self, rgba: &[[u8; 4]]) -> ItemHandle {
        let spec = self.rgba_spec(rgba);
        if let Some(handle) = self.image_handle
            && self.plot.update_image_spec(handle, spec)
        {
            return handle;
        }
        let spec = self.rgba_spec(rgba);
        let handle = self.plot.add_image_spec(spec);
        self.image_handle = Some(handle);
        handle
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

    const PI: f32 = std::f32::consts::PI;

    #[test]
    fn every_mode_has_a_bundled_silx_icon_and_tooltip() {
        let expected = [
            (ComplexMode::Absolute, "math-amplitude"),
            (ComplexMode::SquareAmplitude, "math-square-amplitude"),
            (ComplexMode::Phase, "math-phase"),
            (ComplexMode::Real, "math-real"),
            (ComplexMode::Imaginary, "math-imaginary"),
            (ComplexMode::AmplitudePhase, "math-phase-color"),
            (ComplexMode::Log10AmplitudePhase, "math-phase-color-log"),
        ];
        for (mode, name) in expected {
            assert_eq!(mode_icon(mode), name);
        }
        for mode in ComplexMode::ALL {
            assert!(
                crate::widget::icons::svg_source(mode_icon(mode)).is_some(),
                "{mode:?} icon {} is not bundled",
                mode_icon(mode)
            );
        }
        assert_eq!(mode_tooltip(ComplexMode::Real), "Display the real part");
        assert_eq!(
            mode_tooltip(ComplexMode::Log10AmplitudePhase),
            "Display the log10(amp.) and phase"
        );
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
            "Log10(Amp.) and Phase"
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
    fn scalar_modes_share_one_colormap_until_one_is_replaced() {
        let mut cms = ModeColormaps::default();
        // Phase defaults to the fixed hsv map over [-pi, pi]; the rest to gray.
        let phase = cms.get(ComplexMode::Phase);
        assert_eq!(
            (phase.vmin, phase.vmax),
            (-std::f64::consts::PI, std::f64::consts::PI)
        );
        assert_eq!(phase.lut, phase_colormap().lut);
        // silx `_colormaps`: Absolute, Real, Imaginary and SquareAmplitude are
        // one object, so editing it in place reaches all four ...
        cms.get_mut(ComplexMode::Absolute).set_vrange(1.0, 9.0);
        for mode in [
            ComplexMode::Real,
            ComplexMode::Imaginary,
            ComplexMode::SquareAmplitude,
        ] {
            assert_eq!((cms.get(mode).vmin, cms.get(mode).vmax), (1.0, 9.0));
        }
        // ... and not the phase modes, which share their own.
        assert_eq!(cms.get(ComplexMode::Phase).lut, phase_colormap().lut);
        assert_eq!(
            cms.get(ComplexMode::AmplitudePhase).vmax,
            std::f64::consts::PI
        );
        // `setColormap(cm, REAL)` swaps that mode's entry only: Real is detached.
        cms.set(
            ComplexMode::Real,
            Colormap::new(ColormapName::Viridis, 0.0, 5.0),
        );
        cms.get_mut(ComplexMode::Absolute).set_vrange(2.0, 3.0);
        assert_eq!(cms.get(ComplexMode::Real).vmax, 5.0);
        assert_eq!(cms.get(ComplexMode::Imaginary).vmax, 3.0);
        // A colormap set for Phase is the one scalar_mode_colormap resolves.
        cms.set(
            ComplexMode::Phase,
            Colormap::autoscale(ColormapName::Viridis),
        );
        let cm = scalar_mode_colormap(cms.get(ComplexMode::Phase), &[1.0, 5.0]);
        assert_eq!((cm.vmin, cm.vmax), (1.0, 5.0));
        assert_eq!(
            cms.get(ComplexMode::AmplitudePhase).vmax,
            std::f64::consts::PI
        );
    }

    #[test]
    fn data_amplitude_range_is_nanmin_nanmax_with_inf_kept() {
        assert_eq!(
            data_amplitude_range(&[(3.0, 4.0), (0.0, 0.0), (1.0, 1.0)]),
            Some((0.0, 5.0))
        );
        assert_eq!(data_amplitude_range(&[]), None);
        // numpy nanmax keeps inf and skips NaN.
        assert_eq!(
            data_amplitude_range(&[(f32::NAN, 0.0), (f32::INFINITY, 0.0), (6.0, 8.0)]),
            Some((10.0, f32::INFINITY))
        );
    }

    #[test]
    fn range_dialog_opens_as_silx_reset_dialog_to_default() {
        // Autoscale: the disabled max shows the data max.
        let mut d = AmplitudeRangeDialog::new(Some((0.5, 5.0)), (None, 2.0));
        assert_eq!(
            d.data_range_line().as_deref(),
            Some("Data Amplitude Range: [0.5, 5]")
        );
        assert_eq!((d.autoscale, d.max_text.as_str()), (true, "5"));
        assert_eq!(d.range_info(), (None, 2.0));
        // inf is shown as silx's %g shows it.
        let d = AmplitudeRangeDialog::new(Some((0.0, f32::INFINITY)), (None, 2.0));
        assert_eq!(
            d.data_range_line().as_deref(),
            Some("Data Amplitude Range: [0, inf]")
        );
        assert_eq!(d.max_text, "inf");
        // A pinned max wins over the data and clears autoscale.
        let mut d = AmplitudeRangeDialog::new(Some((0.5, 5.0)), (Some(3.0), 4.0));
        assert_eq!((d.autoscale, d.max_text.as_str()), (false, "3"));
        assert_eq!(d.range_info(), (Some(3.0), 4.0));
        // No data: no range line, empty max.
        let d = AmplitudeRangeDialog::new(None, (None, 2.0));
        assert_eq!((d.data_range_line(), d.max_text.as_str()), (None, ""));
    }

    #[test]
    fn range_dialog_autoscale_and_cancel_follow_silx() {
        let mut d = AmplitudeRangeDialog::new(Some((0.5, 5.0)), (None, 2.0));
        d.set_autoscale(false);
        assert_eq!(d.range_info(), (Some(5.0), 2.0));
        d.max_text = "3".into();
        d.delta_text = "4".into();
        assert_eq!(d.range_info(), (Some(3.0), 4.0));
        // Re-checking autoscale refills the max from the data.
        d.set_autoscale(true);
        assert_eq!(d.range_info(), (None, 4.0));
        assert_eq!(d.max_text, "5");
        // An empty delta reads as 2.
        d.delta_text.clear();
        assert_eq!(d.range_info().1, 2.0);
        // Cancel restores what the dialog opened with.
        d.set_autoscale(false);
        d.max_text = "9".into();
        assert_eq!(d.reject(), (None, 2.0));
        assert_eq!((d.autoscale, d.max_text.as_str()), (true, "5"));
    }

    /// Both fields are silx's `FloatEdit` (ComplexImageView.py:75-90).
    /// silx `FloatEdit.value` shows the 0 it reads from unreadable text
    /// (FloatEdit.py:62-68).
    #[test]
    fn range_info_rewrites_unreadable_text_to_zero() {
        let mut d = AmplitudeRangeDialog::new(Some((0.5, 5.0)), (None, 2.0));
        d.set_autoscale(false);
        d.max_text = "abc".into();
        d.delta_text = "-".into();
        assert_eq!(d.range_info(), (Some(0.0), 0.0));
        assert_eq!((d.max_text.as_str(), d.delta_text.as_str()), ("0", "0"));
        // Neither an empty field nor inf is read as 0.
        d.max_text.clear();
        d.delta_text = "inf".into();
        assert_eq!(d.range_info(), (None, f32::INFINITY));
        assert_eq!((d.max_text.as_str(), d.delta_text.as_str()), ("", "inf"));
    }

    #[test]
    fn range_dialog_fields_are_float_edit_boxes() {
        use egui_kittest::kittest::Queryable;
        let noto = crate::test_util::NOTO_SANS;
        let mut d = AmplitudeRangeDialog::new(Some((0.5, 5.0)), (None, 2.0));
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .build_ui(|ui| {
                d.show(ui.ctx());
            });
        let mut defs = egui::FontDefinitions::default();
        defs.font_data.insert(
            "noto".into(),
            std::sync::Arc::new(egui::FontData::from_static(noto)),
        );
        defs.families
            .get_mut(&egui::FontFamily::Proportional)
            .unwrap()
            .insert(0, "noto".into());
        h.ctx.set_fonts(defs);
        h.ctx.global_style_mut(|s| {
            for style in [egui::TextStyle::Body, egui::TextStyle::Button] {
                s.text_styles.get_mut(&style).unwrap().size = 12.0;
            }
        });
        h.run();
        let sizes: Vec<egui::Vec2> = h
            .get_all_by_role(egui::accesskit::Role::TextInput)
            .map(|n| n.rect().size())
            .collect();
        assert_eq!(sizes, [egui::vec2(108.0, 25.0); 2]);
    }

    /// The dialog and every `(range, done)` its `show` returned.
    type RangeDialogRun = (
        AmplitudeRangeDialog,
        Vec<(Option<(Option<f32>, f32)>, bool)>,
    );

    fn range_dialog_harness(
        dialog: AmplitudeRangeDialog,
    ) -> egui_kittest::Harness<'static, RangeDialogRun> {
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .build_ui_state(
                |ui, (dialog, shown): &mut RangeDialogRun| {
                    let out = dialog.show(ui.ctx());
                    if out != (None, false) {
                        shown.push(out);
                    }
                },
                (dialog, Vec::new()),
            );
        h.run();
        h
    }

    /// silx `_rangeUpdated` emits `getRangeInfo` on each field's
    /// `editingFinished`, `FloatEdit.value` reading the text in en_US.
    #[test]
    fn range_dialog_fields_commit_typed_values() {
        use crate::widget::form::line_edit_keys::{shown, type_into};
        use egui_kittest::kittest::Queryable;
        let mut h = range_dialog_harness(AmplitudeRangeDialog::new(Some((0.5, 5.0)), (None, 2.0)));
        h.get_by_label("autoscale").click();
        h.run();
        type_into(&mut h, 0, "1,000");
        h.key_press(egui::Key::Enter);
        h.run();
        type_into(&mut h, 1, "3");
        h.key_press(egui::Key::Enter);
        h.run();
        assert_eq!(
            h.state().1,
            [
                (Some((Some(5.0), 2.0)), false),
                (Some((Some(1000.0), 2.0)), true),
                (Some((Some(1000.0), 3.0)), true)
            ]
        );
        assert_eq!(
            (h.state().0.max_text.as_str(), shown(&h, 0)),
            ("1,000", "1,000".into())
        );
        assert_eq!(h.state_mut().0.range_info(), (Some(1000.0), 3.0));
    }

    #[test]
    fn range_dialog_labels_are_not_selectable() {
        use egui_kittest::kittest::Queryable;
        let mut h = range_dialog_harness(AmplitudeRangeDialog::new(Some((0.5, 5.0)), (None, 2.0)));
        h.get_by_label("Displayed Max.:").hover();
        h.run();
        assert_eq!(
            h.output().platform_output.cursor_icon,
            egui::CursorIcon::Default
        );
    }

    /// The delta's validator bottom is 1: an Invalid keystroke is undone, and
    /// `0.5` commits nothing on Enter or focus-out, which keeps it for
    /// `getRangeInfo` to read.
    #[test]
    fn range_dialog_field_rejects_an_invalid_entry() {
        use crate::widget::form::line_edit_keys::{shown, type_into};
        use egui_kittest::kittest::Queryable;
        let mut h = range_dialog_harness(AmplitudeRangeDialog::new(Some((0.5, 5.0)), (None, 2.0)));
        type_into(&mut h, 1, "x");
        assert_eq!(shown(&h, 1), "2");
        type_into(&mut h, 1, "0.5");
        h.key_press(egui::Key::Enter);
        h.run();
        assert_eq!(shown(&h, 1), "0.5");
        h.get_by_label("OK").click();
        h.run();
        h.run();
        // Enter presses Ok too, committing nothing.
        assert_eq!(h.state().1, [(None, true), (None, true)]);
        assert_eq!(
            (h.state().0.delta_text.as_str(), shown(&h, 1)),
            ("0.5", "0.5".into())
        );
        assert_eq!(h.state_mut().0.range_info(), (None, 0.5));
    }

    /// The dialog after `key`, and the last range it reported. `focus` clicks
    /// the max field first.
    fn press_in_range_dialog(key: egui::Key, focus: bool) -> (Option<(Option<f32>, f32)>, bool) {
        use egui_kittest::kittest::Queryable;
        let d = AmplitudeRangeDialog::new(Some((0.5, 5.0)), (Some(4.0), 2.0));
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .build_ui_state(
                |ui, state: &mut (AmplitudeRangeDialog, Option<(Option<f32>, f32)>, bool)| {
                    if !state.2 {
                        let (range, done) = state.0.show(ui.ctx());
                        state.1 = range.or(state.1);
                        state.2 = done;
                    }
                },
                (d, None, false),
            );
        h.run();
        h.state_mut().0.delta_text = "3".to_owned();
        if focus {
            h.get_all_by_role(egui::accesskit::Role::TextInput)
                .next()
                .unwrap()
                .click();
            h.run();
        }
        h.key_press(key);
        h.run();
        (h.state().1, h.state().2)
    }

    /// `QDialog.exec` (ComplexImageView.py:250): Escape rejects, which restores
    /// the range the dialog opened with (:127-130).
    #[test]
    fn escape_rejects_the_range_dialog() {
        for focus in [false, true] {
            assert_eq!(
                press_in_range_dialog(egui::Key::Escape, focus),
                (Some((Some(4.0), 2.0)), true),
                "focus={focus}"
            );
        }
    }

    /// The application is modal to it, so what reads input beside it gets
    /// none, in the dialog's own viewport too.
    #[test]
    fn the_open_range_dialog_keeps_keys_from_the_dialog_below() {
        let dialog = AmplitudeRangeDialog::new(Some((0.5, 5.0)), (None, 2.0));
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .build_ui_state(
                |ui, (dialog, below, done): &mut (AmplitudeRangeDialog, u32, bool)| {
                    *below += u32::from(crate::widget::print_dialog::escape_rejects(ui));
                    *below += u32::from(crate::widget::print_dialog::enter_presses_default(ui));
                    *done = *done || dialog.show(ui.ctx()).1;
                },
                (dialog, 0, false),
            );
        for key in [egui::Key::Escape, egui::Key::Enter] {
            h.run();
            h.key_press(key);
            h.run();
            assert_eq!((h.state().1, h.state().2), (0, true), "{key:?}");
            h.state_mut().2 = false;
        }
    }

    /// Enter presses Ok (ComplexImageView.py:92-97), from a field too.
    #[test]
    fn enter_accepts_the_range_dialog() {
        for focus in [false, true] {
            assert!(
                press_in_range_dialog(egui::Key::Enter, focus).1,
                "focus={focus}"
            );
        }
    }

    /// `QDialog.exec` is modal: until the dialog finishes, a click on the
    /// widgets around it does nothing.
    #[test]
    fn the_open_range_dialog_blocks_the_widgets_below() {
        use egui_kittest::kittest::Queryable;
        let dialog = Some(AmplitudeRangeDialog::new(Some((0.5, 5.0)), (None, 2.0)));
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .with_step_dt(1.0 / 60.0)
            .build_ui_state(
                |ui, (dialog, clicks): &mut (Option<AmplitudeRangeDialog>, u32)| {
                    ui.add_space(500.0);
                    *clicks += u32::from(ui.button("Below").clicked());
                    if dialog.as_mut().is_some_and(|d| d.show(ui.ctx()).1) {
                        *dialog = None;
                    }
                },
                (dialog, 0),
            );
        h.run();
        let click = |h: &mut egui_kittest::Harness<(Option<AmplitudeRangeDialog>, u32)>,
                     label: &str| {
            let at = h.get_by_label(label).rect().center();
            h.hover_at(at);
            for pressed in [true, false] {
                h.event(egui::Event::PointerButton {
                    pos: at,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                });
            }
            h.run();
        };
        // A second click, on the backdrop the first one raised, too.
        for _ in 0..2 {
            click(&mut h, "Below");
        }
        assert_eq!(h.state().1, 0);
        click(&mut h, "OK");
        assert!(h.state().0.is_none(), "OK closes the dialog");
        click(&mut h, "Below");
        assert_eq!(h.state().1, 1);
    }

    /// Each mode is one `QAction` with its icon, none checkable
    /// (ComplexImageView.py:200-206).
    #[test]
    fn a_click_on_a_menu_entry_icon_picks_its_mode() {
        use egui_kittest::kittest::{NodeT, Queryable};
        let mut picked = None;
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .build_ui(|ui| {
                picked = mode_toolbar_ui(ui, ComplexMode::Absolute).mode.or(picked);
            });
        h.get_by_label(&mode_tooltip(ComplexMode::Absolute)).click();
        h.run();
        let entry = h.get_by_label(ComplexMode::Phase.label()).rect();
        let current = h.get_by_label(ComplexMode::Absolute.label());
        assert_ne!(
            current.accesskit_node().toggled(),
            Some(egui::accesskit::Toggled::True)
        );
        // The icon column starts at the menu's left edge, in every entry's row.
        let left = h.get_by_label(RANGE_DIALOG_TEXT).rect().left();
        let icon = egui::pos2(left + 8.0, entry.center().y);
        h.hover_at(icon);
        for pressed in [true, false] {
            h.event(egui::Event::PointerButton {
                pos: icon,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            });
        }
        h.run();
        drop(h);
        assert_eq!(picked, Some(ComplexMode::Phase));
    }
}
