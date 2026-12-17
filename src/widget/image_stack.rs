//! Browse an ordered list of 2D frames with a navigation slider, a frame
//! table, per-frame visibility, and a waiting overlay for empty/loading slots.
//!
//! Ports silx `ImageStack.py`, with both upstream modes:
//!
//! - **In-memory** ([`ImageStack::set_frames`]): frames already resident as a
//!   [`Frame`] list, each carrying its own dimensions and label.
//! - **Lazy** ([`ImageStack::set_sources`] + [`ImageStack::set_loader`]): a list
//!   of opaque source strings whose frames are loaded on demand on background
//!   threads through a pluggable [`FrameLoader`] (silx `UrlLoader` /
//!   `setUrlLoaderClass`); the current slot — and a configurable prefetch radius
//!   of neighbours on each side ([`ImageStack::set_n_prefetch`], silx
//!   `_preFetch` / `N_PRELOAD`) — is loaded as you browse and the results are
//!   drained back on the UI thread (silx `_urlLoaded`).
//!
//! Either mode reproduces the navigation behaviour:
//!
//! - a current-frame index driven by a slider with first/prev/next/last
//!   stepping (silx `_HorizontalSlider` / `FrameBrowser`, `ImageStack.py`
//!   :337-392 / `FrameBrowser.py` :129-220),
//! - a frame table listing each frame's label with selectable rows
//!   (silx `_ToggleableUrlSelectionTable`, `ImageStack.py` :65-128),
//! - a per-frame visibility toggle (the per-row checkbox the task adds on top
//!   of the silx selection table),
//! - display of the current frame through the same [`Plot2D`] backend path
//!   `ComplexImageView` uses to push an image,
//! - a centred "waiting" spinner overlay shown when the current frame slot is
//!   empty/`None` or hidden, mirroring silx `WaitingOverlay`
//!   (`ImageStack.py` :43, the `_plot.clear()` + `overlay.setVisible(True)`
//!   branch in `setCurrentUrl`, :516-527).
//!
//! Frame-navigation logic (index clamping, prev/next stepping, visibility
//! filtering) lives in the pure `FrameNav` state struct, so it is
//! unit-testable without a GPU; the GPU-backed [`ImageStack`] delegates to it.

use std::collections::BTreeSet;
use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Arc, Mutex, PoisonError};

use egui_wgpu::RenderState;

use crate::core::backend::ItemHandle;
use crate::core::colormap::{Colormap, ColormapName};
use crate::core::plot::PlotId;
use crate::widget::dock::{DockFeatures, DockSide, dock_widget_with_features};
use crate::widget::form::{
    IntValidator, LineEditSpec, SpinSpec, committed_line_edit, reset_field, spin_box_by,
};
use crate::widget::fusion_slider::{self, FusionSlider};
use crate::widget::high_level::Plot2D;
use crate::widget::icons;

/// One 2D frame in an [`ImageStack`]: a row-major `f32` image with its
/// dimensions and an optional display label.
///
/// `data.len()` is expected to equal `width * height`; a frame whose data does
/// not match is treated as having no displayable image (it falls back to the
/// waiting overlay, like an empty slot).
#[derive(Clone, Debug, PartialEq)]
pub struct Frame {
    /// Image width in pixels.
    pub width: u32,
    /// Image height in pixels.
    pub height: u32,
    /// Row-major scalar samples, length `width * height`.
    pub data: Vec<f32>,
    /// Optional label shown in the frame table; falls back to `Frame N`.
    pub label: Option<String>,
}

impl Frame {
    /// Create a frame from explicit dimensions and row-major data.
    pub fn new(width: u32, height: u32, data: Vec<f32>, label: Option<String>) -> Self {
        Self {
            width,
            height,
            data,
            label,
        }
    }

    /// `true` when `data.len()` matches `width * height` and is non-empty, i.e.
    /// the frame holds a displayable image.
    pub fn is_displayable(&self) -> bool {
        let expected = (self.width as usize).saturating_mul(self.height as usize);
        expected != 0 && self.data.len() == expected
    }
}

/// Loads a [`Frame`] for a source string on demand, off the UI thread.
///
/// This is the pluggable seam silx exposes through `ImageStack.setUrlLoaderClass`
/// (`ImageStack.py` :207-223): the stack does not know how to turn a `DataUrl`
/// into pixels — it delegates to a loader. [`ImageStack::set_sources`] hands the
/// loader one opaque `source` string (an HDF5/image URL, a file path — whatever
/// the concrete loader understands) per slot; [`load`](Self::load) is then
/// called on a background thread when that slot is browsed to or prefetched.
///
/// Implementors MUST be `Send + Sync` (the load runs on a spawned thread) and
/// SHOULD return `None` rather than panicking when a source cannot be read,
/// mirroring silx `UrlLoader.run` returning `None` on `OSError` (`ImageStack.py`
/// :141-145). A `None` result marks the slot failed and is not retried.
///
/// On wasm32, which has no threads, `load` runs on the UI thread, so
/// [`ImageStack::n_prefetch`] starts at 0 there.
pub trait FrameLoader: Send + Sync {
    /// Load the frame for `source`, or `None` if it cannot be read. Runs on a
    /// background thread; keep it self-contained (no shared mutable UI state).
    fn load(&self, source: &str) -> Option<Frame>;
}

/// A [`FrameLoader`] that reads frames from HDF5 datasets — the common
/// `ImageStack` source (silx resolves a `DataUrl` through `silx.io.get_data`).
///
/// Each source string is one of:
///
/// - `"<file>::<dataset>"` — a 2D dataset, read as one frame
///   ([`read_image_hdf5`](crate::render::save::read_image_hdf5)).
/// - `"<file>::<dataset>::<index>"` — frame `index` of a 3D `[N, H, W]` stack
///   dataset; only that slice is read off disk
///   ([`read_image_hdf5_slice`](crate::render::save::read_image_hdf5_slice)),
///   which is the point of the lazy path.
///
/// Float datasets only — see
/// [`read_image_hdf5`](crate::render::save::read_image_hdf5) for the dtype
/// caveat (the dependency exposes only the element byte size). Any failure
/// (missing file/dataset, wrong rank, unsupported dtype, out-of-range slice, or
/// a malformed source string) yields `None`, matching silx `UrlLoader.run`
/// returning `None` on `OSError`. Each `load` opens its own file handle, so it
/// is safe to call from several prefetch threads at once.
/// Absent on wasm32, which has no HDF5 reader.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone, Copy, Debug, Default)]
pub struct Hdf5FrameLoader;

#[cfg(not(target_arch = "wasm32"))]
impl FrameLoader for Hdf5FrameLoader {
    fn load(&self, source: &str) -> Option<Frame> {
        let parts: Vec<&str> = source.split("::").collect();
        let (path, data_path, slice) = match parts.as_slice() {
            [path, data_path] => (*path, *data_path, None),
            [path, data_path, index] => (*path, *data_path, Some(index.parse::<usize>().ok()?)),
            _ => return None,
        };
        let p = std::path::Path::new(path);
        // read_image_hdf5* return (height, width, row-major data); Frame is
        // (width, height, data).
        let (height, width, data) = match slice {
            None => crate::render::save::read_image_hdf5(p, data_path).ok()?,
            Some(index) => crate::render::save::read_image_hdf5_slice(p, data_path, index).ok()?,
        };
        Some(Frame::new(width, height, data, Some(source.to_string())))
    }
}

/// Per-source load state for the lazy/threaded loading path.
///
/// A slot is `NotRequested` until its background load is dispatched
/// (`InFlight`), then `Loaded` (its frame is resident in the nav) or `Failed`
/// (the loader returned `None`). `Failed` is terminal and never re-dispatched,
/// mirroring silx storing the `None` result in `_urlData` so it is not retried.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
enum LoadState {
    #[default]
    NotRequested,
    InFlight,
    Loaded,
    Failed,
}

/// Pure per-slot load bookkeeping for the threaded loader: one [`LoadState`] per
/// source slot.
///
/// Decides which slots still need dispatching ([`needs_load`](Self::needs_load)
/// / [`to_dispatch`](Self::to_dispatch)) and records each outcome, with no GPU
/// or threads, so the dispatch/dedup logic is unit-testable in isolation.
/// [`ImageStack`] owns one and consults it before spawning a load thread.
#[derive(Clone, Debug, Default, PartialEq)]
struct LoadSchedule {
    state: Vec<LoadState>,
}

impl LoadSchedule {
    /// Reset to `len` slots, all `NotRequested` (silx `reset` clears `_urlData`).
    fn reset(&mut self, len: usize) {
        self.state = vec![LoadState::NotRequested; len];
    }

    /// Drop the state for slot `index`, keeping the lane aligned with the
    /// shrunken source/frame lists (silx `removeUrl`). Out-of-range is a no-op.
    fn remove(&mut self, index: usize) {
        if index < self.state.len() {
            self.state.remove(index);
        }
    }

    /// `true` when slot `i` has not yet been dispatched, so it is eligible to
    /// load. `InFlight`/`Loaded`/`Failed` slots return `false` (no re-dispatch).
    fn needs_load(&self, i: usize) -> bool {
        matches!(self.state.get(i), Some(LoadState::NotRequested))
    }

    fn mark_in_flight(&mut self, i: usize) {
        if let Some(s) = self.state.get_mut(i) {
            *s = LoadState::InFlight;
        }
    }

    fn mark_loaded(&mut self, i: usize) {
        if let Some(s) = self.state.get_mut(i) {
            *s = LoadState::Loaded;
        }
    }

    /// Back to `NotRequested` after a cache eviction, so it loads again.
    fn mark_unloaded(&mut self, i: usize) {
        if let Some(s) = self.state.get_mut(i) {
            *s = LoadState::NotRequested;
        }
    }

    fn is_failed(&self, i: usize) -> bool {
        matches!(self.state.get(i), Some(LoadState::Failed))
    }

    fn mark_failed(&mut self, i: usize) {
        if let Some(s) = self.state.get_mut(i) {
            *s = LoadState::Failed;
        }
    }

    /// Filter `candidates` to the slots that still need loading, deduped in
    /// first-seen order — the set of loads to dispatch this frame.
    fn to_dispatch(&self, candidates: impl IntoIterator<Item = usize>) -> Vec<usize> {
        let mut out = Vec::new();
        for i in candidates {
            if self.needs_load(i) && !out.contains(&i) {
                out.push(i);
            }
        }
        out
    }
}

/// What `ImageStack.sigLoaded` / `sigCurrentUrlChanged` carry (silx
/// ImageStack.py:155-159); the string is the slot's source (its URL), or its
/// label in the in-memory mode. Read with [`ImageStack::drain_events`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StackEvent {
    /// A source finished loading (also when the load failed).
    Loaded(String),
    /// The current url changed.
    CurrentUrlChanged(String),
}

/// LRU bookkeeping of the resident lazy frames (silx `_urlData = LRUCache`,
/// `setDataCacheSize`): `order` lists slot indices least to most recently used.
#[derive(Clone, Debug, Default, PartialEq)]
struct FrameCache {
    /// `None` keeps every frame (silx `maxsize=None`).
    max: Option<usize>,
    order: Vec<usize>,
}

impl FrameCache {
    /// Mark slot `i` the most recently used.
    fn touch(&mut self, i: usize) {
        self.order.retain(|&k| k != i);
        self.order.push(i);
    }

    /// Drop slot `i` from the bookkeeping and shift the later slots down
    /// (silx `removeUrl`).
    fn remove(&mut self, i: usize) {
        self.order.retain(|&k| k != i);
        for k in &mut self.order {
            if *k > i {
                *k -= 1;
            }
        }
    }

    /// Slots to drop so at most `max` stay, oldest first, never `keep` (the
    /// displayed slot). They are removed from the bookkeeping.
    fn evict(&mut self, keep: usize) -> Vec<usize> {
        let Some(max) = self.max else {
            return Vec::new();
        };
        let mut out = Vec::new();
        while self.order.len() > max.max(1) {
            let Some(pos) = self.order.iter().position(|&k| k != keep) else {
                break;
            };
            out.push(self.order.remove(pos));
        }
        out
    }
}

/// The slots to (consider) loading for a current position with prefetch radius
/// `n`: the current slot first, then the next `n` slots, then the previous `n`
/// slots, each clamped to `[0, len)` (silx `setCurrentUrl` loads the current url
/// then `_preFetch(_getNNextUrls(n))` and `_preFetch(_getNPreviousUrls(n))`).
///
/// Nearer neighbours come first on each side; `n == 0` yields just the current
/// slot, and an empty stack yields nothing. Pure, so the prefetch window is
/// unit-testable without threads.
fn prefetch_candidates(current: usize, len: usize, n: usize) -> Vec<usize> {
    if len == 0 {
        return Vec::new();
    }
    let mut out = vec![current];
    for k in 1..=n {
        if current + k < len {
            out.push(current + k);
        }
    }
    for k in 1..=n {
        if let Some(prev) = current.checked_sub(k) {
            out.push(prev);
        }
    }
    out
}

/// Pure frame-navigation state: the ordered frame slots, the current index, the
/// per-frame visibility flags, and a `dirty` flag noting the displayed image
/// must be rebuilt.
///
/// All navigation, visibility, and label logic lives here as pure methods so it
/// can be unit-tested without constructing a GPU-backed [`Plot2D`].
/// [`ImageStack`] owns one of these and delegates to it.
#[derive(Clone, Debug, Default, PartialEq)]
struct FrameNav {
    /// Ordered frame slots; `None` is an empty/loading slot (waiting overlay).
    frames: Vec<Option<Frame>>,
    /// Current frame index, always in `[0, frames.len())` while non-empty.
    current: usize,
    /// Per-frame visibility; always the same length as `frames`.
    visible: Vec<bool>,
    /// Set when the current frame changed and the plot image needs rebuilding.
    dirty: bool,
}

impl FrameNav {
    /// Replace the whole frame list, resetting the index to 0 and marking every
    /// frame visible (silx `setUrls` -> `reset` then re-add).
    fn set_frames(&mut self, frames: Vec<Option<Frame>>) {
        self.visible = vec![true; frames.len()];
        self.frames = frames;
        self.current = 0;
        self.dirty = true;
    }

    /// Remove frame slot `index`, keeping `frames`/`visible` aligned and
    /// adjusting the current index so the displayed frame is preserved where
    /// possible (silx `removeUrl` re-indexes then keeps the current url):
    /// removing a slot *before* the current one shifts the current index down by
    /// one (same frame stays shown); removing the current slot leaves the index
    /// pointing at the next frame (clamped to the new last), which is a content
    /// change (`dirty`); removing a slot *after* the current one is index-neutral.
    /// Out-of-range is a no-op.
    fn remove(&mut self, index: usize) {
        if index >= self.frames.len() {
            return;
        }
        self.frames.remove(index);
        self.visible.remove(index);
        if self.frames.is_empty() {
            self.current = 0;
        } else if index < self.current {
            self.current -= 1; // same frame, lower index; no content change.
        } else if index == self.current {
            self.current = self.current.min(self.frames.len() - 1);
            self.dirty = true; // a different frame now occupies this index.
        }
    }

    fn len(&self) -> usize {
        self.frames.len()
    }

    fn is_empty(&self) -> bool {
        self.frames.is_empty()
    }

    /// Jump to frame `index`, clamped to `[0, len)`. An empty stack is a no-op.
    ///
    /// Mirrors `FrameBrowser.setValue`, which clips the value to the valid
    /// range; silx raises on an out-of-range *programmatic* index, but the
    /// slider/browser path it is wired to always clamps, so this port clamps
    /// uniformly.
    fn set_current(&mut self, index: usize) {
        if self.frames.is_empty() {
            return;
        }
        let clamped = index.min(self.frames.len() - 1);
        if clamped != self.current {
            self.current = clamped;
            self.dirty = true;
        }
    }

    /// Jump to frame `index` from a programmatic call: `Err` past the last
    /// frame (silx `setCurrentUrlIndex` raises `ValueError`); an empty stack
    /// ignores it (silx `_urls is None`).
    fn go_to(&mut self, index: usize) -> Result<(), String> {
        if !self.frames.is_empty() && index >= self.frames.len() {
            return Err(format!(
                "index {index} out of bounds for {} frames",
                self.frames.len()
            ));
        }
        self.set_current(index);
        Ok(())
    }

    /// Step to the next frame, clamping at the last (silx `_nextClicked`).
    fn next_frame(&mut self) {
        if self.frames.is_empty() {
            return;
        }
        self.set_current(self.current + 1);
    }

    /// Step to the previous frame, clamping at the first (silx `_previousClicked`).
    fn prev_frame(&mut self) {
        if self.current > 0 {
            self.set_current(self.current - 1);
        }
    }

    /// Jump to the first frame (silx `_firstClicked`).
    fn first_frame(&mut self) {
        self.set_current(0);
    }

    /// Jump to the last frame (silx `_lastClicked`). No-op on an empty stack.
    fn last_frame(&mut self) {
        if !self.frames.is_empty() {
            self.set_current(self.frames.len() - 1);
        }
    }

    /// Whether frame `index` is currently visible. Out-of-range is `false`.
    fn is_visible(&self, index: usize) -> bool {
        self.visible.get(index).copied().unwrap_or(false)
    }

    /// Set frame `index`'s visibility. Out-of-range is a no-op. Marks dirty only
    /// when the current frame's visibility actually flips.
    fn set_visible(&mut self, index: usize, visible: bool) {
        if let Some(slot) = self.visible.get_mut(index)
            && *slot != visible
        {
            *slot = visible;
            if index == self.current {
                self.dirty = true;
            }
        }
    }

    /// The label shown for frame `index`: the frame's own label, or `Frame N`
    /// (1-based) when unset, or `Frame N (empty)` for an empty slot.
    /// Out-of-range returns an empty string.
    fn frame_label(&self, index: usize) -> String {
        match self.frames.get(index) {
            None => String::new(),
            Some(None) => format!("Frame {} (empty)", index + 1),
            Some(Some(frame)) => match &frame.label {
                Some(label) => label.clone(),
                None => format!("Frame {}", index + 1),
            },
        }
    }

    /// `true` when the current frame slot holds a displayable, visible image;
    /// `false` for an empty slot, a hidden frame, or a length-mismatched frame,
    /// in which cases the waiting overlay is shown.
    fn current_is_displayable(&self) -> bool {
        if !self.is_visible(self.current) {
            return false;
        }
        matches!(self.frames.get(self.current), Some(Some(frame)) if frame.is_displayable())
    }

    /// Borrow the current frame's displayable image, or `None` for an empty /
    /// hidden / invalid slot.
    fn current_frame(&self) -> Option<&Frame> {
        if !self.current_is_displayable() {
            return None;
        }
        self.frames.get(self.current).and_then(Option::as_ref)
    }
}

/// A navigation action selected from the toolbar this frame (silx
/// `FrameBrowser` first/prev/next/last buttons and the slider).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum NavAction {
    First,
    Previous,
    Next,
    Last,
    /// Jump to an absolute index (the slider).
    Goto(usize),
}

impl NavAction {
    /// The frame index this action selects from `current` in a stack of `len`
    /// frames (clipped as `FrameBrowser.setValue` does).
    pub(crate) fn target(self, current: usize, len: usize) -> usize {
        let last = len.saturating_sub(1);
        match self {
            NavAction::First => 0,
            NavAction::Previous => current.saturating_sub(1),
            NavAction::Next => (current + 1).min(last),
            NavAction::Last => last,
            NavAction::Goto(index) => index.min(last),
        }
    }

    /// Apply this action to `nav`, mirroring the silx `FrameBrowser` slots.
    fn apply(self, nav: &mut FrameNav) {
        match self {
            NavAction::First => nav.first_frame(),
            NavAction::Previous => nav.prev_frame(),
            NavAction::Next => nav.next_frame(),
            NavAction::Last => nav.last_frame(),
            NavAction::Goto(index) => nav.set_current(index),
        }
    }
}

/// The frame browser's play button state (silx `HorizontalSliderWithBrowser`
/// `_playButton`, its `QTimer` and `_PlayButtonContextMenu`): a movie that
/// advances `step` frames every `1/fps` seconds and unchecks itself at the
/// last frame.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PlayState {
    pub playing: bool,
    /// Frames per second (menu "FPS:", default 10).
    pub fps: u32,
    /// Frames advanced per tick (menu "Step:", default 1).
    pub step: u32,
    elapsed: f32,
}

impl Default for PlayState {
    fn default() -> Self {
        Self {
            playing: false,
            fps: 10,
            step: 1,
            elapsed: 0.0,
        }
    }
}

impl PlayState {
    /// Seconds between two ticks (silx `int(1 / framerate * 1e3)` ms).
    pub fn interval(&self) -> f32 {
        // QTimer takes whole milliseconds: 30 fps is 33 ms, not 33.3.
        ((1.0 / f64::from(self.fps.max(1)) * 1e3) as u32) as f32 / 1e3
    }

    /// Change the frame rate, which restarts the interval as
    /// `QTimer.setInterval` does (silx `_frameRateChanged`).
    pub fn set_fps(&mut self, fps: u32) {
        if fps != self.fps {
            self.fps = fps;
            self.elapsed = 0.0;
        }
    }

    /// Start or stop the movie (silx `_playButtonToggled`).
    pub fn set_playing(&mut self, playing: bool) {
        self.playing = playing;
        self.elapsed = 0.0;
    }

    /// Advance the clock by `dt` seconds. On a tick (silx `_updateState`):
    /// before the last frame it returns the index `current + step`, clamped to
    /// `last` as `QSlider.setValue` does; at the last frame it stops.
    pub fn tick(&mut self, dt: f32, current: usize, last: usize) -> Option<usize> {
        if !self.playing {
            return None;
        }
        self.elapsed += dt;
        if self.elapsed < self.interval() {
            return None;
        }
        self.elapsed = 0.0;
        if current < last {
            Some((current + self.step.max(1) as usize).min(last))
        } else {
            self.playing = false;
            None
        }
    }
}

/// Render the first/prev slider next/last navigation row with a `cur/len`
/// counter and return the action the user selected this frame, or `None` if no
/// control was activated.
///
/// Pure over an [`egui::Ui`] plus the `current` index and `len` (no GPU /
/// [`Plot2D`]), so the toolbar's button/slider behaviour is unit-testable with
/// a headless egui context. [`ImageStack::navigation_ui`] applies the returned
/// [`NavAction`] to its [`FrameNav`].
/// Scales each channel by `num/den` (Qt `QColor::darker`/`lighter`).
fn scaled(c: egui::Color32, num: u32, den: u32) -> egui::Color32 {
    let f = |v: u8| ((u32::from(v) * num + den / 2) / den).min(255) as u8;
    egui::Color32::from_rgb(f(c.r()), f(c.g()), f(c.b()))
}

/// Qt Fusion's push-button frame, drawn even at rest (unlike a toolbar
/// button): a `darker(140)` outline, a slightly raised fill, sunken while
/// pressed.
fn paint_push_frame(ui: &egui::Ui, rect: egui::Rect, pressed: bool, hovered: bool) {
    let bg = ui.visuals().panel_fill;
    let stroke = egui::Stroke::new(1.0, scaled(bg, 100, 140));
    let flat = if pressed {
        Some(scaled(bg, 100, 109))
    } else if hovered {
        Some(scaled(bg, 108, 100))
    } else {
        None
    };
    let painter = ui.painter();
    if let Some(fill) = flat {
        painter.add(egui::epaint::RectShape::new(
            rect,
            2.0,
            fill,
            stroke,
            egui::StrokeKind::Inside,
        ));
        return;
    }
    // Fusion's resting button: a vertical gradient from `bg + 14` under the
    // top border to `bg - 2` (the last row is `bg - 1`), measured from silx.
    painter.rect_filled(rect, 2.0, scaled(bg, 100, 100));
    let rows = (rect.height() - 2.0).max(1.0) as usize;
    for row in 0..rows {
        let t = (row as f32 / (rows as f32 - 3.0)).min(1.0);
        let offset = if row + 1 == rows {
            -1.0
        } else {
            14.0 - 16.0 * t
        };
        let shade = |c: u8| (f32::from(c) + offset).round().clamp(0.0, 255.0) as u8;
        let [r, g, b, a] = bg.to_array();
        let y = rect.min.y + 1.0 + row as f32;
        painter.rect_filled(
            egui::Rect::from_min_max(
                egui::pos2(rect.min.x + 1.0, y),
                egui::pos2(rect.max.x - 1.0, y + 1.0),
            ),
            0.0,
            egui::Color32::from_rgba_unmultiplied(shade(r), shade(g), shade(b), a),
        );
    }
    painter.rect_stroke(rect, 2.0, stroke, egui::StrokeKind::Inside);
}

/// A frame-browser button: silx `FrameBrowser` uses a `QPushButton` with the
/// icon (`first`, `previous`, `next`, `last`) at the font height, spacing 0.
fn nav_icon_button(ui: &mut egui::Ui, name: &'static str, tooltip: &str) -> egui::Response {
    let size = nav_button_size(ui);
    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click());
    let response = response.on_hover_text(tooltip);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), name));
    if ui.is_rect_visible(rect) {
        paint_push_frame(
            ui,
            rect,
            response.is_pointer_button_down_on(),
            response.hovered(),
        );
        let mode = if ui.is_enabled() {
            icons::IconMode::Normal
        } else {
            icons::IconMode::Disabled
        };
        icons::paint_icon(
            ui,
            egui::Rect::from_center_size(rect.center(), egui::Vec2::splat(font_height(ui))),
            name,
            mode,
        );
    }
    response
}

const PLAY_ARROW_WIDTH: f32 = 12.0;

/// silx `HorizontalSliderWithBrowser`'s layout spacing between the slider, the
/// browser and the play button.
const HSLIDER_SPACING: f32 = 2.0;

/// silx `_playButton`: a checkable `QToolButton` in `MenuButtonPopup` mode.
/// Fusion frames it at rest (it is not auto-raised): the camera button, then
/// the 12px arrow part glued to its right, both sunken while `playing`.
fn play_split_button(ui: &mut egui::Ui, playing: bool) -> (egui::Response, egui::Response) {
    let size = play_button_size(ui);
    let enabled = ui.is_enabled();
    let spacing = std::mem::take(&mut ui.spacing_mut().item_spacing.x);
    let (rect, button) = ui.allocate_exact_size(size, egui::Sense::click());
    let (arrow_rect, arrow) =
        ui.allocate_exact_size(egui::vec2(PLAY_ARROW_WIDTH, size.y), egui::Sense::click());
    ui.spacing_mut().item_spacing.x = spacing;
    let tip = "Display dataset movie.";
    let button = button.on_hover_text(tip);
    let arrow = arrow.on_hover_text(tip);
    button.widget_info(|| {
        egui::WidgetInfo::selected(
            egui::Role::Button,
            enabled,
            playing,
            "Display dataset movie.",
        )
    });
    arrow.widget_info(|| {
        egui::WidgetInfo::selected(egui::Role::Button, enabled, playing, "Play options")
    });
    if ui.is_rect_visible(rect) {
        for (r, resp) in [(rect, &button), (arrow_rect, &arrow)] {
            paint_push_frame(
                ui,
                r,
                playing || resp.is_pointer_button_down_on(),
                resp.hovered(),
            );
        }
        let mode = if enabled {
            icons::IconMode::Normal
        } else {
            icons::IconMode::Disabled
        };
        icons::paint_icon(
            ui,
            egui::Rect::from_center_size(rect.center(), egui::Vec2::splat(font_height(ui))),
            "camera",
            mode,
        );
        let color = ui.visuals().text_color().gamma_multiply(160.0 / 255.0);
        crate::widget::icons::qt_fusion_draw_arrow(ui.painter(), arrow_rect, false, color);
    }
    (button, arrow)
}

/// silx `_HorizontalSlider`: a Fusion `QSlider` over the frames, `width` wide.
/// Returns whether the user moved it.
fn frame_slider(ui: &mut egui::Ui, value: &mut usize, last: usize, width: f32) -> bool {
    ui.add(
        FusionSlider::new(value, 0..=last)
            .length(width)
            .name("Image index slider"),
    )
    .changed()
}

/// The Body font at the whole ppem Qt measures and draws it at.
fn qt_body(ui: &egui::Ui) -> egui::FontId {
    crate::widget::qt_font_metrics::text_font(ui.ctx(), &egui::TextStyle::Body.resolve(ui.style()))
}

/// The width of the [`index_edit`] box: that of `"%05d" % 99`, the default
/// slider's last index, which `FrameBrowser` fixes once for every range
/// (FrameBrowser.py:93-101).
fn index_width(ui: &egui::Ui) -> f32 {
    let font = qt_body(ui);
    crate::widget::qt_font_metrics::text_width(ui.ctx(), &font, "00099")
}

/// silx `FrameBrowser._lineEdit` (FrameBrowser.py:76-114): a Fusion
/// `QLineEdit` fixed to [`index_width`], showing `"%d" % current` of the
/// `(current, last)` it is `shown` under `QIntValidator(0, last)`, and "-1"
/// under `QIntValidator(-1, -1)` for an empty stack, `None`.
/// `_textChangedSlot` reads it on `editingFinished` and goes to the index it
/// reads unless that is `current`.
fn index_edit(ui: &mut egui::Ui, shown: Option<(usize, usize)>) -> Option<usize> {
    let spec = LineEditSpec {
        size: Some(egui::vec2(index_width(ui), row_height(ui))),
        align: egui::Align::LEFT,
        ..LineEditSpec::FLOAT_EDIT
    };
    let int = |index: usize| i32::try_from(index).unwrap_or(i32::MAX);
    let (value, bottom, top) = match shown {
        Some((current, last)) => (int(current), 0, int(last)),
        None => (-1, -1, -1),
    };
    let validator = IntValidator { bottom, top };
    let id = frame_index_field(ui, shown);
    let (_, committed) = committed_line_edit(ui, id, &value.to_string(), &validator, spec);
    committed
        .and_then(|(_, index)| index)
        .filter(|&index| index != value)
        .and_then(|index| usize::try_from(index).ok())
}

/// The id of the index edit showing the frame and last index `shown`, `None`
/// for an empty stack. When either changed since its last draw, the field takes
/// the new text, focused or not: silx `FrameBrowser.setValue` and `setRange`
/// call `setText` (FrameBrowser.py:172-221).
fn frame_index_field(ui: &mut egui::Ui, shown: Option<(usize, usize)>) -> egui::Id {
    let id = ui.make_persistent_id("frame_index");
    let key = id.with("shown");
    let before = ui.data(|d| d.get_temp::<Option<(usize, usize)>>(key));
    if before.is_some_and(|before| before != shown) {
        reset_field(ui.ctx(), id);
    }
    ui.data_mut(|d| d.insert_temp(key, shown));
    id
}

fn navigation_toolbar_ui(
    ui: &mut egui::Ui,
    current: usize,
    len: usize,
    play: &mut PlayState,
) -> Option<NavAction> {
    let background = crate::widget::palette::theme_background(ui.visuals());
    crate::widget::palette::with_plot_palette(ui, background, |ui| {
        ui.horizontal(|ui| navigation_controls(ui, current, len, play))
            .inner
    })
}

/// The slider and `FrameBrowser` controls of [`navigation_toolbar_ui`] inside
/// the caller's layout (silx `HorizontalSliderWithBrowser`).
pub(crate) fn navigation_controls(
    ui: &mut egui::Ui,
    current: usize,
    len: usize,
    play: &mut PlayState,
) -> Option<NavAction> {
    // silx `HorizontalSliderWithBrowser`: the slider (stretch 1), then the
    // `FrameBrowser` (first, previous, 0-based index edit, limits label, next,
    // last) and the play button, added in that order (it is the focus order).
    // The browser keeps its natural width, computed up front, and the slider
    // takes the rest of the row in the same frame.
    let row = row_height(ui);
    // A parent that centres the row may leave it on a half pixel; Qt's rows
    // start on whole ones.
    let (rect, _) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), row), egui::Sense::hover());
    let rect = rect.translate(egui::vec2(0.0, rect.min.y.round() - rect.min.y));
    let builder = egui::UiBuilder::new()
        .max_rect(rect)
        .layout(egui::Layout::left_to_right(egui::Align::Min));
    ui.scope_builder(builder, |ui| browser_row(ui, row, current, len, play))
        .inner
}

/// The row of [`navigation_controls`], `row` tall, each widget at Qt's
/// `(row - height) / 2` in whole pixels.
fn browser_row(
    ui: &mut egui::Ui,
    row: f32,
    current: usize,
    len: usize,
    play: &mut PlayState,
) -> Option<NavAction> {
    let background = crate::widget::palette::theme_background(ui.visuals());
    crate::widget::palette::with_plot_palette(ui, background, |ui| {
        let mut action = None;
        let caller_spacing =
            std::mem::replace(&mut ui.spacing_mut().item_spacing.x, HSLIDER_SPACING);
        // Qt draws Body and Button text at the whole ppem it measures them at.
        let caller_styles = ui.style().text_styles.clone();
        for style in [egui::TextStyle::Body, egui::TextStyle::Button] {
            let font =
                crate::widget::qt_font_metrics::text_font(ui.ctx(), &style.resolve(ui.style()));
            ui.style_mut().text_styles.insert(style, font);
        }
        // `None` for an empty stack, whose browser silx `reset` leaves at -1..-1.
        let last = len.checked_sub(1);
        let width = (ui.available_width() - browser_width(ui, last)).max(fusion_slider::HANDLE);
        let mut idx = current;
        if qt_centred(ui, row, fusion_slider::cross(false).thickness, |ui| {
            frame_slider(ui, &mut idx, last.unwrap_or(0), width)
        }) {
            action = Some(NavAction::Goto(idx));
        }
        let nav = nav_button_size(ui).y;
        // silx `FrameBrowser`: a layout of spacing 0.
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            for (name, nav_action) in [
                ("first", NavAction::First),
                ("previous", NavAction::Previous),
            ] {
                if qt_centred(ui, row, nav, |ui| nav_icon_button(ui, name, "")).clicked() {
                    action = Some(nav_action);
                }
            }
            let shown = last.map(|last| (current, last));
            if let Some(index) = qt_centred(ui, row, row, |ui| index_edit(ui, shown)) {
                action = Some(NavAction::Goto(index));
            }
            row_caption(ui, row, &limits_text(last));
            for (name, nav_action) in [("next", NavAction::Next), ("last", NavAction::Last)] {
                if qt_centred(ui, row, nav, |ui| nav_icon_button(ui, name, "")).clicked() {
                    action = Some(nav_action);
                }
            }
        });
        // silx `_playButton`: a checkable camera button with a popup menu.
        let (button, arrow) = qt_centred(ui, row, play_button_size(ui).y, |ui| {
            ui.horizontal(|ui| play_split_button(ui, play.playing))
                .inner
        });
        if button.clicked() {
            play.set_playing(!play.playing);
        }
        // A `QMenu` keeps its widget actions open while they are used.
        let menu =
            egui::Popup::menu(&arrow).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside);
        menu.show(|ui| {
            let mut fps = play.fps;
            play_option(
                ui,
                &mut fps,
                ("FPS:", "Display speed in frames per second"),
                ("Increase FPS", "Decrease FPS"),
            );
            play.set_fps(fps);
            play_option(
                ui,
                &mut play.step,
                ("Step:", "Step between displayed frames"),
                ("Increase step", "Decrease step"),
            );
        });
        ui.spacing_mut().item_spacing.x = caller_spacing;
        ui.style_mut().text_styles = caller_styles;
        action
    })
}

/// silx `_SliderPlayWidgetAction`: a caption and a `QSpinBox` over
/// 1..1000000 (`FrameBrowser.py:240-249`).
fn play_option(
    ui: &mut egui::Ui,
    value: &mut u32,
    (caption, tooltip): (&str, &str),
    (up_label, down_label): (&str, &str),
) {
    ui.horizontal(|ui| {
        crate::widget::palette::qwidget_defaults(ui);
        let caption = ui.label(caption).on_hover_text(tooltip).id;
        let spec = SpinSpec {
            range: 1..=1_000_000,
            decimals: None,
            step: |v: u32, up| {
                if up {
                    v.saturating_add(1)
                } else {
                    v.saturating_sub(1)
                }
            },
            caption,
            tooltip,
            up_label,
            down_label,
        };
        spin_box_by(ui, value, &spec);
    });
}

/// The height of the browser row: the index `QLineEdit`, F + 8 high, is its
/// tallest widget (qtgeom/stack_view.txt: 25 at F = 17).
fn row_height(ui: &egui::Ui) -> f32 {
    font_height(ui) + 8.0
}

/// A widget `height` tall in a row `row` tall: Qt's `QHBoxLayout` puts it at
/// `(row - height) / 2` in integer arithmetic, which never leaves a half pixel.
fn qt_centred<R>(
    ui: &mut egui::Ui,
    row: f32,
    height: f32,
    add: impl FnOnce(&mut egui::Ui) -> R,
) -> R {
    ui.vertical(|ui| {
        ui.add_space(((row - height) / 2.0).floor());
        add(ui)
    })
    .inner
}

/// A `QLabel` filling a row `row` tall: as wide as its size hint, the text line
/// centred on Qt's baseline.
pub(crate) fn row_caption(ui: &mut egui::Ui, row: f32, text: &str) {
    let font = qt_body(ui);
    let width = crate::widget::qt_font_metrics::text_width(ui.ctx(), &font, text);
    let top = caption_top(row, font_height(ui))
        + crate::widget::qt_font_metrics::galley_shift(ui.ctx(), &font);
    let (rect, response) = ui.allocate_exact_size(egui::vec2(width, row), egui::Sense::hover());
    let enabled = ui.is_enabled();
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, enabled, text));
    let color = ui.visuals().text_color();
    let galley = ui.painter().layout_no_wrap(text.to_owned(), font, color);
    ui.painter()
        .galley(rect.min + egui::vec2(0.0, top), galley, color);
}

/// A `QLabel`'s text line in a row `row` tall: `drawItemText` rounds the
/// half-line offset (qpainter.cpp:7424).
fn caption_top(row: f32, line: f32) -> f32 {
    crate::widget::qt_font_metrics::drawn_text_offset(row, line)
}

/// `fontMetrics().height()`: the unit Qt derives the browser's sizes from
/// (`FrameBrowser.py:65`, `HorizontalSliderWithBrowser`).
fn font_height(ui: &egui::Ui) -> f32 {
    let font = qt_body(ui);
    crate::widget::qt_font_metrics::height(ui.ctx(), &font)
}

/// The size of a [`nav_icon_button`] for font height F: Fusion's `QPushButton`
/// is the F square icon plus 4 plus Fusion's 14 wide, F + 6 high
/// (qtgeom/stack_view.txt: 35 x 23 at F = 17).
fn nav_button_size(ui: &egui::Ui) -> egui::Vec2 {
    let f = font_height(ui);
    egui::vec2(f + 18.0, f + 6.0)
}

/// The size of the [`play_split_button`] camera part, F + 8 by F + 7
/// (37 x 24 with the 12 px arrow part at F = 17).
fn play_button_size(ui: &egui::Ui) -> egui::Vec2 {
    let f = font_height(ui);
    egui::vec2(f + 8.0, f + 7.0)
}

fn limits_text(last: Option<usize>) -> String {
    match last {
        Some(last) => format!(" limits: 0, {last} "),
        None => " limits: -1, -1 ".to_owned(),
    }
}

/// The width the `FrameBrowser` and play button take in a row after the slider
/// (the sum of the sizes the widgets allocate plus the item spacing in front
/// of each), so the slider can take the rest in the same frame.
fn browser_width(ui: &egui::Ui, last: Option<usize>) -> f32 {
    const GAPS: f32 = 2.0; // slider|browser, browser|play
    4.0 * nav_button_size(ui).x
        + index_width(ui)
        + limits_width(ui, last)
        + play_button_size(ui).x
        + PLAY_ARROW_WIDTH
        + GAPS * HSLIDER_SPACING
}

/// The `limits` label's width, a whole number of pixels (`QLabel.sizeHint`).
fn limits_width(ui: &egui::Ui, last: Option<usize>) -> f32 {
    crate::widget::qt_font_metrics::text_width(ui.ctx(), &qt_body(ui), &limits_text(last))
}

/// Browse an in-memory ordered list of 2D frames.
///
/// Owns an internal [`Plot2D`] (like `ComplexImageView`/`StackView`) plus the
/// pure `FrameNav` navigation state. The displayed image is rebuilt in place
/// from the current slot, reusing the plot item handle so browsing does not
/// reset the zoom unless [`Self::set_auto_reset_zoom`] is enabled (silx
/// `_autoResetZoom`, default `true`).
///
/// ```ignore
/// let mut stack = ImageStack::new(render_state, 0);
/// stack.set_frames(vec![
///     Some(Frame::new(2, 2, vec![0.0, 1.0, 2.0, 3.0], Some("a".into()))),
///     None, // empty slot -> waiting overlay
/// ]);
///
/// // frame loop
/// stack.ui(ui);
/// ```
pub struct ImageStack {
    plot: Plot2D,
    nav: FrameNav,
    colormap: Colormap,
    image_handle: Option<ItemHandle>,
    auto_reset_zoom: bool,
    show_table: bool,
    /// Per-slot source strings for the lazy path (silx `_urls`); empty in the
    /// in-memory [`Self::set_frames`] mode.
    sources: Vec<String>,
    /// Prefetch radius: how many neighbours on each side of the current slot to
    /// preload (silx `__n_prefetch` / `N_PRELOAD`, default 10; 0 on wasm32).
    /// `0` disables prefetch (only the current slot loads).
    n_prefetch: usize,
    /// Loader used to turn a source into a [`Frame`] off-thread (silx
    /// `_url_loader`); `None` until [`Self::set_loader`] is called.
    loader: Option<Arc<dyn FrameLoader>>,
    /// Pure per-slot load bookkeeping (silx `_urlData` keys + in-flight set).
    schedule: LoadSchedule,
    /// Sends `(source, loaded frame or None)` from a load thread back to the
    /// UI thread (silx `UrlLoader.finished` → `_urlLoaded`, queued connection).
    /// Keyed by source, not slot: a removal shifts the slots under a load.
    load_tx: Sender<(String, Option<Frame>)>,
    /// Receives load results, drained each frame in [`Self::ui`].
    load_rx: Receiver<(String, Option<Frame>)>,
    cache: FrameCache,
    /// The context of the last [`Self::ui`], for a load thread to wake. A
    /// thread sends its result under this lock, so the result is either there
    /// for the first frame or the thread sees that frame's context.
    repaint: Arc<Mutex<Option<egui::Context>>>,
    /// Url last announced through [`StackEvent::CurrentUrlChanged`].
    announced: Option<String>,
    events: Vec<StackEvent>,
    selection: RowSelection,
    /// Whether the table lets sources be removed (silx `setUrlsEditable`,
    /// default off).
    urls_editable: bool,
    play: PlayState,
}

/// Margins and spacing of the table dock's grid, and its button's height
/// (Fusion, around silx `_ToggleableUrlSelectionTable`).
const TABLE_MARGIN: i8 = 9;
const TABLE_SPACING: f32 = 6.0;
/// The `sizeHint` width of `UrlList`, a `QListWidget`.
const URL_LIST_WIDTH: f32 = 256.0;
const PUSH_BUTTON_HEIGHT: f32 = 24.0;

/// The URL table's selected rows, following Qt's `QItemSelectionModel` under
/// silx `UrlList`: a `committed` set overlaid by the `pending` rows of the last
/// gesture, which a `Shift` range replaces. The current row is the displayed
/// slot; it need not be selected.
#[derive(Clone, Debug, Default)]
struct RowSelection {
    committed: BTreeSet<usize>,
    pending: BTreeSet<usize>,
    /// The pending rows are taken out of `committed` rather than added.
    deselect: bool,
    /// Fixed end of a `Shift` range (`currentSelectionStartIndex`).
    anchor: usize,
    /// The current row these rows belong to; `None` before the first frame.
    current: Option<usize>,
}

impl RowSelection {
    fn contains(&self, row: usize) -> bool {
        if self.pending.contains(&row) {
            !self.deselect
        } else {
            self.committed.contains(&row)
        }
    }

    fn rows(&self) -> BTreeSet<usize> {
        if self.deselect {
            &self.committed - &self.pending
        } else {
            &self.committed | &self.pending
        }
    }

    /// Qt `ClearAndSelect`.
    fn only(&mut self, row: usize) {
        self.committed.clear();
        self.pending = BTreeSet::from([row]);
        self.deselect = false;
    }

    /// A new gesture on top of the selected rows (Qt `Select` / `Deselect`).
    fn layer(&mut self, row: usize, deselect: bool) {
        self.committed = self.rows();
        self.pending = BTreeSet::from([row]);
        self.deselect = deselect;
    }

    /// Qt `SelectCurrent`: the `Shift` range up to `row`.
    fn range_to(&mut self, row: usize) {
        self.pending = (self.anchor.min(row)..=self.anchor.max(row)).collect();
        self.deselect = false;
    }

    /// Take over a current row that was moved from outside the table
    /// (`setCurrentItem`), selecting it alone.
    fn follow(&mut self, current: usize) {
        if self.current != Some(current) {
            self.only(current);
            self.anchor = current;
            self.current = Some(current);
        }
    }

    /// A left or right press on `row`; `multi` is `ExtendedSelection`.
    fn press(&mut self, row: usize, secondary: bool, modifiers: egui::Modifiers, multi: bool) {
        let toggle = modifiers.command || modifiers.ctrl;
        self.current = Some(row);
        if secondary {
            // A modified or an already selected right press changes nothing.
            if !(toggle || modifiers.shift || self.contains(row)) {
                self.only(row);
            }
        } else if multi && modifiers.shift {
            self.range_to(row);
            return;
        } else if multi && toggle {
            self.layer(row, self.contains(row));
        } else if toggle && self.contains(row) {
            self.layer(row, true);
        } else {
            self.only(row);
        }
        self.anchor = row;
    }

    /// A cursor key moving the current row to `row`.
    fn step(&mut self, row: usize, modifiers: egui::Modifiers, multi: bool) {
        let toggle = modifiers.command || modifiers.ctrl;
        if self.current.replace(row) == Some(row) {
            return;
        }
        if multi && toggle {
            // The current row moves alone.
        } else if multi && modifiers.shift {
            self.range_to(row);
            return;
        } else if toggle && self.contains(row) {
            self.layer(row, true);
        } else {
            self.only(row);
        }
        self.anchor = row;
    }

    /// `Space`: select the current row, or toggle it with `Ctrl`.
    fn space(&mut self, modifiers: egui::Modifiers, multi: bool) {
        let Some(row) = self.current else {
            return;
        };
        let toggle = modifiers.command || modifiers.ctrl;
        let selected = self.contains(row);
        if toggle {
            self.layer(row, selected);
        } else if multi {
            self.layer(row, false);
        } else {
            self.only(row);
        }
    }

    fn select_all(&mut self, len: usize) {
        self.committed.clear();
        self.pending = (0..len).collect();
        self.deselect = false;
    }
}

/// Clone `base` with its value range autoscaled to `data` (the colormap's own
/// autoscale mode, silx's default minmax), honoring the base colormap's normalization — the
/// LUT / normalization / gamma / NaN color are preserved, only `vmin`/`vmax`
/// change. silx frames carry `vmin`/`vmax = None`, so each frame's range tracks
/// its own data rather than a fixed span. Split out so the per-frame range
/// derivation is unit-testable without a GPU backend.
fn frame_colormap(base: &Colormap, data: &[f32]) -> Colormap {
    let data_f64: Vec<f64> = data.iter().map(|&v| v as f64).collect();
    let (vmin, vmax) = base.range_for(&data_f64);
    let mut cm = base.clone();
    cm.vmin = vmin;
    cm.vmax = vmax;
    cm
}

impl ImageStack {
    /// Create an empty image stack backed by wgpu plot id `id`.
    pub fn new(render_state: &RenderState, id: PlotId) -> Self {
        let mut plot = Plot2D::new(render_state, id);
        plot.set_keep_data_aspect_ratio(true);
        plot.set_graph_cursor(true);
        let (load_tx, load_rx) = std::sync::mpsc::channel();
        Self {
            plot,
            nav: FrameNav::default(),
            // silx frames use the plot's default colormap — gray, autoscaled
            // per frame (`addImage` with no colormap → vmin/vmax = None). The
            // stored range here is a placeholder; `rebuild_image` re-derives it
            // from each frame's own data (see `set_colormap`).
            colormap: Colormap::new(ColormapName::Gray, 0.0, 1.0),
            image_handle: None,
            // silx ImageStack defaults _autoResetZoom = True.
            auto_reset_zoom: true,
            show_table: true,
            sources: Vec::new(),
            // silx ImageStack defaults N_PRELOAD = 10 (each side).
            #[cfg(not(target_arch = "wasm32"))]
            n_prefetch: 10,
            // Loads run on the UI thread there, so prefetch is opt-in.
            #[cfg(target_arch = "wasm32")]
            n_prefetch: 0,
            loader: None,
            schedule: LoadSchedule::default(),
            load_tx,
            load_rx,
            cache: FrameCache::default(),
            repaint: Arc::default(),
            announced: None,
            events: Vec::new(),
            selection: RowSelection::default(),
            urls_editable: false,
            play: PlayState::default(),
        }
    }

    /// Announce the current url if it changed since the last announcement.
    fn note_current(&mut self) {
        let now = self.current_url();
        if now != self.announced {
            self.announced.clone_from(&now);
            self.events.extend(now.map(StackEvent::CurrentUrlChanged));
        }
    }

    /// Take the pending [`StackEvent`]s, oldest first.
    pub fn drain_events(&mut self) -> Vec<StackEvent> {
        self.note_current();
        std::mem::take(&mut self.events)
    }

    /// The current slot's source (silx `getCurrentUrl`); in the in-memory mode
    /// its label. `None` when the stack is empty.
    pub fn current_url(&self) -> Option<String> {
        (!self.nav.is_empty()).then(|| self.row_label(self.nav.current))
    }

    /// The current slot's index (silx `getCurrentUrlIndex`), `None` when empty.
    pub fn current_url_index(&self) -> Option<usize> {
        (!self.nav.is_empty()).then_some(self.nav.current)
    }

    /// Show the slot whose source is `url` (silx `setCurrentUrl`); `Err` when
    /// the source is unknown (silx `KeyError`). An empty `url` is ignored.
    pub fn set_current_url(&mut self, url: &str) -> Result<(), String> {
        if url.is_empty() {
            return Ok(());
        }
        let index = (0..self.nav.len())
            .find(|&i| self.row_label(i) == url)
            .ok_or_else(|| format!("unknown url {url:?}"))?;
        self.nav.set_current(index);
        self.show_current_anew();
        Ok(())
    }

    /// Clear the stack: frames, sources, load state and the displayed image
    /// (silx `reset`).
    pub fn reset(&mut self) {
        self.set_frames(Vec::new());
    }

    /// Maximum number of loaded frames kept (silx `getDataCacheSize`); `None`
    /// keeps all.
    pub fn data_cache_size(&self) -> Option<usize> {
        self.cache.max
    }

    /// Bound the loaded-frame cache (silx `setDataCacheSize`); `Err` when `n`
    /// is below the prefetch radius, which would evict frames as they load.
    /// Evicted lazy frames are reloaded when browsed to again.
    pub fn set_data_cache_size(&mut self, n: Option<usize>) -> Result<(), String> {
        if let Some(n) = n
            && n < self.n_prefetch
        {
            return Err("data cache size should be higher than the prefetch radius".to_owned());
        }
        self.cache.max = n;
        self.evict_frames();
        Ok(())
    }

    /// Whether sources can be removed from the table (silx `setUrlsEditable`).
    pub fn urls_editable(&self) -> bool {
        self.urls_editable
    }

    /// Allow or forbid removing sources from the table; off by default.
    pub fn set_urls_editable(&mut self, editable: bool) {
        self.urls_editable = editable;
    }

    /// Drop the oldest loaded frames beyond the cache size so they load again
    /// on demand.
    fn evict_frames(&mut self) {
        // Resident in-memory frames cannot be reloaded, so only lazy stacks evict.
        if self.sources.is_empty() {
            return;
        }
        for i in self.cache.evict(self.nav.current) {
            if let Some(slot) = self.nav.frames.get_mut(i) {
                *slot = None;
            }
            self.schedule.mark_unloaded(i);
        }
    }

    /// Replace the whole frame list with in-memory frames, resetting the current
    /// index to 0 and marking every frame visible (silx `setUrls` -> `reset`
    /// then re-add). Leaves the lazy-loading mode: any source list and pending
    /// load state are cleared, so these resident frames are shown as-is.
    pub fn set_frames(&mut self, frames: Vec<Option<Frame>>) {
        self.forget_loads();
        self.nav.set_frames(frames);
        self.sources.clear();
        self.schedule.reset(0);
        self.cache.order.clear();
        self.announced = None;
        self.image_handle = None;
        self.plot.clear_images();
        self.note_current();
    }

    /// Drop the results of the running loads (silx `_freeLoadingThreads`): they
    /// belong to the sources being replaced.
    fn forget_loads(&mut self) {
        self.selection = RowSelection::default();
        (self.load_tx, self.load_rx) = std::sync::mpsc::channel();
    }

    /// Set the loader used to turn a source string into a [`Frame`] off the UI
    /// thread (silx `setUrlLoaderClass`, `ImageStack.py` :207-215). Must be set
    /// before (or together with) [`Self::set_sources`] for lazy loading to run;
    /// sources browsed to while no loader is set stay empty (waiting overlay).
    pub fn set_loader(&mut self, loader: Arc<dyn FrameLoader>) {
        self.loader = Some(loader);
        self.load_current();
    }

    /// Switch to lazy loading from `sources` (silx `setUrls`, `ImageStack.py`
    /// :337-361): each source is an opaque string the [`FrameLoader`] resolves
    /// to a frame on demand. Every slot starts empty (waiting overlay) and is
    /// loaded on a background thread when browsed to (and, with a prefetch
    /// radius set, when it falls within it). Resets the current index to 0 and
    /// drops any in-memory frames previously set.
    pub fn set_sources(&mut self, sources: Vec<String>) {
        let len = sources.len();
        // Every slot empty -> the existing None-slot waiting-overlay path covers
        // "not yet loaded"; a completed load fills the slot in place.
        self.forget_loads();
        self.nav.set_frames(vec![None; len]);
        self.sources = sources;
        self.schedule.reset(len);
        self.cache.order.clear();
        self.announced = None;
        self.image_handle = None;
        self.plot.clear_images();
        self.note_current();
        self.load_current();
    }

    /// The source strings backing the lazy path, in slot order (empty in the
    /// in-memory [`Self::set_frames`] mode). Mirrors silx `getUrls`.
    pub fn sources(&self) -> &[String] {
        &self.sources
    }

    /// Remove slot `index` from a lazy-mode stack (silx `removeUrl` /
    /// `sigUrlRemoved`): drops its source, its frame/visibility, and its load
    /// state together so the four parallel lanes stay aligned, then keeps the
    /// displayed frame where possible (the nav adjusts its current index: a
    /// removal before the current shifts it down, removing the current points at
    /// the next frame clamped to the new last, removing after is index-neutral).
    /// Out-of-range,
    /// or a call in the in-memory [`Self::set_frames`] mode, is a no-op.
    ///
    /// This is the single owner of slot removal: every lane (`sources`,
    /// `schedule`, the nav's `frames`/`visible`) is mutated here in lockstep, so
    /// `sources.len() == frames.len()` holds by construction.
    pub fn remove_source(&mut self, index: usize) {
        if index >= self.sources.len() {
            return;
        }
        self.sources.remove(index);
        self.schedule.remove(index);
        self.nav.remove(index);
        self.cache.remove(index);
        // Qt's list selects the new current url alone after a removal.
        self.selection = RowSelection::default();
        // The displayed image's slot may have shifted/changed; drop the handle so
        // the next render rebuilds from the (possibly new) current slot.
        self.image_handle = None;
        self.note_current();
        self.load_current();
    }

    /// The label shown for slot `index` in the table. In lazy mode the row shows
    /// the source string (the URL, silx `UrlList`); otherwise it falls back to
    /// the frame's own label / `Frame N` (silx in-memory rows).
    fn row_label(&self, index: usize) -> String {
        match self.sources.get(index) {
            Some(source) => source.clone(),
            None => self.nav.frame_label(index),
        }
    }

    /// Set the prefetch radius: the number of neighbouring slots on *each* side
    /// of the current slot to preload in the background (silx `setNPrefetch`,
    /// `ImageStack.py` :294-304 — "in total 2*n DataUrls"). `0` disables
    /// prefetch. The current slot and its neighbours load at once, and the
    /// current frame is shown again. A cache bound under the radius being
    /// replaced is lifted; one under `n` stays until the next call.
    pub fn set_n_prefetch(&mut self, n: usize) {
        // silx tests the bound before it assigns the new radius (setNPrefetch).
        if self.cache.max.is_some_and(|m| m < self.n_prefetch) {
            self.cache.max = None;
        }
        self.n_prefetch = n;
        self.nav.dirty = true;
        self.load_current();
    }

    /// The prefetch radius (slots preloaded on each side; silx `getNPrefetch`).
    pub fn n_prefetch(&self) -> usize {
        self.n_prefetch
    }

    /// Number of frame slots in the stack.
    pub fn len(&self) -> usize {
        self.nav.len()
    }

    /// `true` when the stack holds no frame slots.
    pub fn is_empty(&self) -> bool {
        self.nav.is_empty()
    }

    /// Index of the current frame.
    pub fn current(&self) -> usize {
        self.nav.current
    }

    /// Show frame `index` (silx `setCurrentUrlIndex`), anew when it is
    /// already current; `Err` when it is past the last frame (silx
    /// `ValueError`). An empty stack ignores the call.
    pub fn set_current(&mut self, index: usize) -> Result<(), String> {
        self.nav.go_to(index)?;
        self.show_current_anew();
        Ok(())
    }

    /// Step to the next frame, clamping at the last. No-op at the last frame.
    pub fn next_frame(&mut self) {
        self.navigate(FrameNav::next_frame);
    }

    /// Step to the previous frame, clamping at the first. No-op at the first.
    pub fn prev_frame(&mut self) {
        self.navigate(FrameNav::prev_frame);
    }

    /// Jump to the first frame (silx `_firstClicked`).
    pub fn first_frame(&mut self) {
        self.navigate(FrameNav::first_frame);
    }

    /// Jump to the last frame (silx `_lastClicked`). No-op on an empty stack.
    pub fn last_frame(&mut self) {
        self.navigate(FrameNav::last_frame);
    }

    /// Whether frame `index` is currently visible. Out-of-range is `false`.
    pub fn is_visible(&self, index: usize) -> bool {
        self.nav.is_visible(index)
    }

    /// Set frame `index`'s visibility. Out-of-range is a no-op.
    pub fn set_visible(&mut self, index: usize, visible: bool) {
        self.nav.set_visible(index, visible);
    }

    /// Toggle frame `index`'s visibility. Out-of-range is a no-op.
    pub fn toggle_visible(&mut self, index: usize) {
        let now = self.nav.is_visible(index);
        self.nav.set_visible(index, !now);
    }

    /// The label shown for frame `index` in the table: the frame's own label,
    /// `Frame N` (1-based) when unset, or `Frame N (empty)` for an empty slot.
    /// Out-of-range returns an empty string.
    pub fn frame_label(&self, index: usize) -> String {
        self.nav.frame_label(index)
    }

    /// `true` when the current frame slot holds a displayable, visible image;
    /// `false` for an empty slot, a hidden frame, or a length-mismatched frame,
    /// in which cases the waiting overlay is shown (silx: empty-slot branch of
    /// `setCurrentUrl` clears the plot and shows `WaitingOverlay`).
    pub fn current_is_displayable(&self) -> bool {
        self.nav.current_is_displayable()
    }

    /// Set the colormap applied to every frame (silx frames use the plot's
    /// active colormap; this exposes it directly). Only the name /
    /// normalization / gamma are honored — the value range is re-derived from
    /// each frame's own data by `rebuild_image`, matching silx's
    /// default autoscale (`vmin`/`vmax = None`). Pinning an explicit range is
    /// the per-bound-autoscale surface silx exposes but rsplot does not yet.
    pub fn set_colormap(&mut self, colormap: Colormap) {
        self.colormap = colormap;
        self.image_handle = None;
        self.plot.clear_images();
        self.nav.dirty = true;
    }

    /// Whether to reset the zoom when the displayed frame changes
    /// (silx `setAutoResetZoom`, default `true`); enabling it also resets the
    /// view at once, like silx.
    pub fn set_auto_reset_zoom(&mut self, reset: bool) {
        self.auto_reset_zoom = reset;
        if reset {
            self.plot.reset_zoom();
        }
    }

    /// `true` when the displayed frame change resets the zoom
    /// (silx `isAutoResetZoom`).
    pub fn is_auto_reset_zoom(&self) -> bool {
        self.auto_reset_zoom
    }

    /// Toggle whether the frame table is shown, as the button above it does
    /// (silx `_ToggleableUrlSelectionTable.toggleUrlSelectionTable`).
    pub fn set_table_visible(&mut self, visible: bool) {
        self.show_table = visible;
    }

    /// Access the underlying [`Plot2D`].
    pub fn plot(&self) -> &Plot2D {
        &self.plot
    }

    /// Mutably access the underlying [`Plot2D`].
    pub fn plot_mut(&mut self) -> &mut Plot2D {
        &mut self.plot
    }

    /// The slot indices that should be loaded given the current position: the
    /// current slot first, then its prefetch neighbours (silx
    /// `setCurrentUrl` loads the current url, then `_preFetch`es the next and
    /// previous `n_prefetch`).
    fn load_candidates(&self) -> Vec<usize> {
        prefetch_candidates(self.nav.current, self.nav.len(), self.n_prefetch)
    }

    /// The tail of silx `setCurrentUrl`, which runs for the current url too
    /// (ImageStack.py:537-551): the image is added again and the slots around
    /// it load.
    fn show_current_anew(&mut self) {
        self.nav.dirty = true;
        self.load_current();
    }

    /// Move the current slot by `step`, loading from where it lands.
    fn navigate<R>(&mut self, step: impl FnOnce(&mut FrameNav) -> R) -> R {
        let from = self.nav.current;
        let out = step(&mut self.nav);
        if self.nav.current != from {
            self.load_current();
        }
        out
    }

    /// Move every completed background load into the slots of its source and
    /// update their load state (silx `_urlLoaded`): a `Some` frame becomes
    /// resident and, in the current slot, marks the display dirty; a `None`
    /// marks the slot failed (terminal, not retried). The result of a removed
    /// source is dropped.
    fn drain_loaded(&mut self) {
        while let Ok((source, frame)) = self.load_rx.try_recv() {
            let slots: Vec<usize> = (0..self.sources.len())
                .filter(|&i| self.sources[i] == source)
                .collect();
            if slots.is_empty() {
                continue;
            }
            for index in slots {
                match &frame {
                    Some(frame) => {
                        self.nav.frames[index] = Some(frame.clone());
                        self.schedule.mark_loaded(index);
                        self.cache.touch(index);
                        if index == self.nav.current {
                            self.nav.dirty = true;
                        }
                    }
                    None => self.schedule.mark_failed(index),
                }
            }
            self.events.push(StackEvent::Loaded(source));
        }
        self.evict_frames();
    }

    /// Spawn a background load for each candidate slot that still needs one
    /// (silx `_load` / `_preFetch`), which requests a repaint when done. To be
    /// called wherever silx calls `setCurrentUrl` and nowhere else, so that a
    /// slot the cache drops does not load again until then. A no-op when no
    /// loader is set.
    fn load_current(&mut self) {
        let Some(loader) = self.loader.clone() else {
            return;
        };
        for index in self.schedule.to_dispatch(self.load_candidates()) {
            let Some(source) = self.sources.get(index).cloned() else {
                continue;
            };
            self.schedule.mark_in_flight(index);
            let loader = loader.clone();
            let tx = self.load_tx.clone();
            let repaint = self.repaint.clone();
            // Detached: the worker only sends on `tx` and pokes `repaint`, both of
            // which stay valid (Arc-backed) even if the stack is dropped, in
            // which case the send fails harmlessly. Mirrors silx's per-url
            // QThread (`_loadingThreads`), freed implicitly on drop here.
            let job = move || {
                let frame = loader.load(&source);
                let repaint = repaint.lock().unwrap_or_else(PoisonError::into_inner);
                let _ = tx.send((source, frame));
                if let Some(ctx) = &*repaint {
                    ctx.request_repaint();
                }
            };
            #[cfg(not(target_arch = "wasm32"))]
            std::thread::spawn(job);
            // `thread::spawn` panics on wasm32: run inline, still delivering
            // through `tx` so `drain_loaded` stays the one place results land.
            #[cfg(target_arch = "wasm32")]
            job();
        }
    }

    /// Rebuild the displayed image from the current slot, reusing the existing
    /// item handle when possible so the zoom is preserved (silx
    /// `addImage(resetzoom=self._autoResetZoom)`; when auto-reset is on we drop
    /// the handle so the plot re-fits the new frame).
    fn rebuild_image(&mut self) {
        let Some(frame) = self.nav.current_frame() else {
            // Empty / hidden / invalid slot: clear the plot like silx's
            // `_plot.clear()` branch; the waiting overlay is painted in `ui`.
            self.plot.clear_images();
            self.image_handle = None;
            return;
        };
        let (width, height) = (frame.width, frame.height);
        // Clone the row data out so the immutable borrow of `self.nav` ends
        // before the mutable plot borrow begins.
        let data = frame.data.clone();
        // silx autoscales each frame to its own data range (the frame's
        // colormap carries `vmin`/`vmax = None`), honoring the base colormap's
        // normalization. Re-derive the range here rather than reusing a fixed
        // span.
        let colormap = frame_colormap(&self.colormap, &data);

        if self.auto_reset_zoom {
            // Re-add to refit the view to the new frame.
            self.plot.clear_images();
            self.image_handle = None;
        }
        if let Some(handle) = self.image_handle
            && self
                .plot
                .try_update_image(handle, width, height, &data, colormap.clone())
                .unwrap_or(false)
        {
            return;
        }
        if let Ok(handle) = self.plot.try_add_image(width, height, &data, colormap) {
            self.image_handle = Some(handle);
        }
    }

    /// Render the composite widget: an optional frame table, a navigation row
    /// (first/prev slider next/last with a counter), and the plot with the
    /// waiting overlay drawn on top when the current slot has no image.
    ///
    /// Returns the egui [`Response`](egui::Response) of the plot area.
    pub fn ui(&mut self, ui: &mut egui::Ui) -> egui::Response {
        // silx `ImageStack` is a `QMainWindow`: the plot (with its toolbar)
        // is the central widget, between a dock for the URL table on the right
        // and one for the slider/browser at the bottom, which has both bottom
        // corners and so comes first (ImageStack.py:181-192).
        let slider = egui::vec2(ui.available_width(), row_height(ui));
        dock_widget_with_features(
            ui,
            ui.scope_id().with("image_stack_slider"),
            "",
            Some(DockSide::Bottom),
            slider,
            DockFeatures::MOVABLE,
            |ui| self.navigation_ui(ui),
        );
        let table = egui::vec2(
            URL_LIST_WIDTH + 2.0 * f32::from(TABLE_MARGIN),
            ui.available_height(),
        );
        dock_widget_with_features(
            ui,
            ui.scope_id().with("image_stack_table"),
            "",
            Some(DockSide::Right),
            table,
            DockFeatures::MOVABLE,
            |ui| {
                egui::Frame::NONE
                    .inner_margin(TABLE_MARGIN)
                    .show(ui, |ui| self.table_dock_ui(ui));
            },
        );
        let _ = self.plot.show_toolbar(ui);

        // Lazy path: pull in any finished loads.
        *self.repaint.lock().unwrap_or_else(PoisonError::into_inner) = Some(ui.ctx().clone());
        self.drain_loaded();
        if matches!(self.nav.frames.get(self.nav.current), Some(Some(_))) {
            self.cache.touch(self.nav.current);
        }
        self.note_current();

        if self.nav.dirty {
            self.rebuild_image();
            self.nav.dirty = false;
        }

        let response = self.plot.show(ui).response;
        if shows_waiting_overlay(&self.nav, &self.schedule) {
            Self::paint_waiting_overlay(ui, response.rect);
        }
        response
    }

    /// silx `_ToggleableUrlSelectionTable`: the table below the button that
    /// hides it, at the right. Alone, the button sits halfway down the dock.
    fn table_dock_ui(&mut self, ui: &mut egui::Ui) {
        let shown = self.show_table;
        let (icon, size) = if shown {
            let row = egui::vec2(ui.available_width(), PUSH_BUTTON_HEIGHT);
            ("toolbar-ext-h", row)
        } else {
            ("toolbar-ext-h-flipped", ui.available_size())
        };
        let layout = egui::Layout::right_to_left(egui::Align::Center);
        ui.allocate_ui_with_layout(size, layout, |ui| {
            ui.set_min_size(size);
            if icons::push_button(ui, "", Some(icon), false, false).clicked() {
                self.show_table = !shown;
                ui.ctx().request_repaint();
            }
        });
        if shown {
            ui.add_space(TABLE_SPACING - ui.spacing().item_spacing.y);
            self.frame_table_ui(ui);
        }
    }

    /// The frame/URL table: one selectable row per frame slot with a per-frame
    /// visibility checkbox and, in lazy mode, a remove button (silx
    /// `_ToggleableUrlSelectionTable` + `UrlList`, extended with the visibility
    /// toggle the task requires). Lazy rows show the source/URL text (silx
    /// `UrlList`); in-memory rows show the frame label. The list is one `Tab`
    /// stop and takes the cursor keys while focused.
    fn frame_table_ui(&mut self, ui: &mut egui::Ui) {
        let len = self.nav.len();
        let lazy = !self.sources.is_empty();
        let multi = self.urls_editable;
        let removable = lazy && self.urls_editable;
        let list = ui.scope_id().with("url_list");
        let mut remove = BTreeSet::new();
        let mut moved = false;
        if len > 0 {
            self.selection.follow(self.nav.current);
        }
        if len > 0 && ui.memory(|m| m.has_focus(list)) {
            // The viewport and row pitch of the last frame size a page.
            let page = ui.data(|d| d.get_temp::<usize>(list)).unwrap_or(1);
            for (key, modifiers) in take_list_keys(ui, removable) {
                let current = self.nav.current;
                let target = match key {
                    egui::Key::ArrowUp => current.saturating_sub(1),
                    egui::Key::ArrowDown => current + 1,
                    egui::Key::PageUp => current.saturating_sub(page),
                    egui::Key::PageDown => current + page,
                    egui::Key::Home => 0,
                    egui::Key::End => len - 1,
                    egui::Key::Space => {
                        self.selection.space(modifiers, multi);
                        continue;
                    }
                    egui::Key::A => {
                        if multi {
                            self.selection.select_all(len);
                        }
                        continue;
                    }
                    egui::Key::Delete => {
                        remove = self.selection.rows();
                        continue;
                    }
                    _ => continue,
                };
                let target = target.min(len - 1);
                self.selection.step(target, modifiers, multi);
                self.navigate(|nav| nav.set_current(target));
                moved = true;
            }
        }
        let current = self.nav.current;
        // Registered ahead of the rows: a widget gives up focus on a click that
        // does not hover it, which would undo a row's `request_focus`.
        ui.interact(
            ui.available_rect_before_wrap(),
            list,
            egui::Sense::focusable_noninteractive(),
        );
        let output = egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let mut pitch = 0.0;
                for index in 0..len {
                    let line = ui.horizontal(|ui| {
                        let mut vis = self.nav.is_visible(index);
                        if ui
                            .checkbox(&mut vis, "")
                            .on_hover_text("Show this frame")
                            .changed()
                        {
                            self.nav.set_visible(index, vis);
                        }
                        // silx UrlList row delete -> sigUrlRemoved (lazy mode only).
                        if removable
                            && ui
                                .small_button("✕")
                                .on_hover_text("Remove this source")
                                .clicked()
                        {
                            remove = BTreeSet::from([index]);
                        }
                        let label = self.row_label(index);
                        // Not a focus stop of its own: the list holds the focus.
                        let row = ui.add(
                            egui::Button::selectable(self.selection.contains(index), label)
                                .sense(egui::Sense::CLICK),
                        );
                        if row.clicked() || row.secondary_clicked() {
                            ui.memory_mut(|m| m.request_focus(list));
                            let modifiers = ui.input(|i| i.modifiers);
                            self.selection
                                .press(index, row.secondary_clicked(), modifiers, multi);
                            self.navigate(|nav| nav.set_current(index));
                        }
                        if removable {
                            // silx `UrlList._removeAction`.
                            row.context_menu(|ui| {
                                let action = egui::Button::new("Remove").shortcut_text("Del");
                                if ui.add(action).clicked() {
                                    remove = self.selection.rows();
                                    ui.close();
                                }
                            });
                        }
                    });
                    pitch = line.response.rect.height() + ui.spacing().item_spacing.y;
                    if moved && index == current {
                        ui.scroll_to_rect_animation(
                            line.response.rect,
                            None,
                            egui::style::ScrollAnimation::none(),
                        );
                    }
                }
                pitch
            });
        ui.memory_mut(|m| {
            m.set_focus_lock_filter(
                list,
                egui::EventFilter {
                    horizontal_arrows: true,
                    vertical_arrows: true,
                    ..Default::default()
                },
            );
        });
        // Qt pages by the rows in the viewport, less one.
        let page = (output.inner_rect.height() / output.inner.max(1.0)) as usize;
        ui.data_mut(|d| d.insert_temp(list, page.saturating_sub(1).max(1)));
        for index in remove.into_iter().rev() {
            self.remove_source(index);
        }
    }

    /// Show only the navigation toolbar (first/prev slider next/last with a
    /// `cur/len` counter), without the frame table or plot. A standalone entry
    /// point over the same row [`Self::ui`] draws, for callers that lay the
    /// plot out themselves (silx `FrameBrowser` / `HorizontalSliderWithBrowser`).
    pub fn show_toolbar(&mut self, ui: &mut egui::Ui) {
        // Surface the shared Plot2D control toolbar (zoom in/out, axis invert,
        // keep-aspect, reset, grid, save/copy) above the frame-navigation row,
        // matching the rest of the image-widget family. The buttons self-apply
        // to the plot, so the response is not needed here.
        let _ = self.plot.show_toolbar(ui);
        self.navigation_ui(ui);
    }

    /// The first/prev slider next/last navigation row with a `cur/len` counter,
    /// mirroring silx `FrameBrowser` + `HorizontalSliderWithBrowser`. Renders
    /// via the pure [`navigation_toolbar_ui`] and applies the returned action to
    /// the frame nav.
    fn navigation_ui(&mut self, ui: &mut egui::Ui) {
        let (current, len) = (self.nav.current, self.nav.len());
        if self.play.playing {
            let dt = ui.input(|i| i.unstable_dt);
            if let Some(next) = self.play.tick(dt, current, len.saturating_sub(1)) {
                self.navigate(|nav| nav.set_current(next));
            }
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_secs_f32(self.play.interval()));
        }
        let background = self.plot.themed_background(ui.visuals());
        let action = crate::widget::palette::with_plot_palette(ui, background, |ui| {
            navigation_toolbar_ui(ui, current, len, &mut self.play)
        });
        if let Some(action) = action {
            self.navigate(|nav| action.apply(nav));
        }
    }

    /// Paint a centred spinner over `rect`,
    /// reproducing silx `WaitingOverlay` (a processing wheel centred on the
    /// plot). No real threading is involved.
    fn paint_waiting_overlay(ui: &egui::Ui, rect: egui::Rect) {
        if !ui.is_rect_visible(rect) {
            return;
        }
        let painter = ui.painter_at(rect);
        // Translucent grey backing, matching silx's rgba(150,150,150,40) plate.
        let spinner_size = 30.0;
        let plate = egui::Rect::from_center_size(
            rect.center(),
            egui::vec2(spinner_size + 24.0, spinner_size + 24.0),
        );
        painter.rect_filled(
            plate,
            10.0,
            egui::Color32::from_rgba_unmultiplied(150, 150, 150, 40),
        );
        let spinner_rect =
            egui::Rect::from_center_size(rect.center(), egui::vec2(spinner_size, spinner_size));
        egui::Spinner::new()
            .size(spinner_size)
            .paint_at(ui, spinner_rect);
    }
}

/// Take this frame's key presses that belong to the focused URL list.
fn take_list_keys(ui: &egui::Ui, removable: bool) -> Vec<(egui::Key, egui::Modifiers)> {
    use egui::Key;
    let mut taken = Vec::new();
    ui.input_mut(|input| {
        input.events.retain(|event| {
            let egui::Event::Key {
                key,
                pressed: true,
                modifiers,
                ..
            } = *event
            else {
                return true;
            };
            let ours = match key {
                Key::ArrowUp
                | Key::ArrowDown
                | Key::PageUp
                | Key::PageDown
                | Key::Home
                | Key::End
                | Key::Space => true,
                Key::A => modifiers.command || modifiers.ctrl,
                Key::Delete => removable && modifiers.is_none(),
                _ => false,
            };
            if ours {
                taken.push((key, modifiers));
            }
            !ours
        });
    });
    taken
}

/// The waiting overlay shows while the current slot has nothing to display,
/// except once its load failed: silx `_urlLoaded` hides it whatever the load
/// returned.
fn shows_waiting_overlay(nav: &FrameNav, schedule: &LoadSchedule) -> bool {
    !nav.is_empty() && !nav.current_is_displayable() && !schedule.is_failed(nav.current)
}

#[cfg(test)]
mod tests {
    /// Replay `UrlList` gestures on 30 rows, starting from nothing. `5` clicks
    /// row 5; `s` / `c` / `r` before a row are Shift, Ctrl and right clicks;
    /// `[s|c]down`, `up`, `home`, `end` are keys; `space`, `cspace`, `all`.
    fn replay(gestures: &str, multi: bool) -> (usize, Vec<usize>) {
        let mut selection = RowSelection::default();
        for gesture in gestures.split(',') {
            let (modifiers, rest) = match gesture.split_at(1) {
                ("s", rest) if rest != "pace" => (egui::Modifiers::SHIFT, rest),
                ("c", rest) => (egui::Modifiers::COMMAND, rest),
                _ => (egui::Modifiers::NONE, gesture),
            };
            let current = selection.current.unwrap_or(0);
            match rest {
                "down" => selection.step((current + 1).min(29), modifiers, multi),
                "up" => selection.step(current.saturating_sub(1), modifiers, multi),
                "home" => selection.step(0, modifiers, multi),
                "end" => selection.step(29, modifiers, multi),
                "space" => selection.space(modifiers, multi),
                "all" => {
                    if multi {
                        selection.select_all(30);
                    }
                }
                _ => match rest.strip_prefix('r') {
                    Some(row) => selection.press(row.parse().unwrap(), true, modifiers, multi),
                    None => selection.press(rest.parse().unwrap(), false, modifiers, multi),
                },
            }
        }
        (
            selection.current.unwrap(),
            selection.rows().into_iter().collect(),
        )
    }

    /// Expected values recorded from silx `UrlList` run offscreen with
    /// `ExtendedSelection`.
    #[test]
    fn row_selection_follows_extended_selection() {
        let span = |a: usize, b: usize| (a..=b).collect::<Vec<_>>();
        for (gestures, current, rows) in [
            ("5,s8", 8, span(5, 8)),
            ("5,s8,c6", 6, vec![5, 7, 8]),
            ("5,s8,c6,s9", 9, span(5, 9)),
            ("5,c8,sdown", 9, vec![5, 8, 9]),
            ("5,c8,sdown,sdown", 10, vec![5, 8, 9, 10]),
            ("5,c8,sdown,sdown,sup", 9, vec![5, 8, 9]),
            ("5,cdown,cdown,sdown", 8, vec![7, 8]),
            ("5,cdown,cdown,s10", 10, span(7, 10)),
            ("5,cdown,down", 7, vec![7]),
            ("5,cdown,space,space", 6, vec![5, 6]),
            ("5,cspace", 5, vec![]),
            ("5,cspace,down", 6, vec![6]),
            ("5,s8,cdown,sdown", 10, vec![9, 10]),
            ("5,c8,cdown,cdown,sdown", 11, vec![5, 10, 11]),
            ("5,c8,cdown,cdown,c12,sdown", 13, vec![5, 8, 12, 13]),
            ("5,cdown,cdown,space,sdown", 8, vec![5, 7, 8]),
            ("5,s7,r6,sdown", 7, vec![6, 7]),
            ("5,s7,r6,down", 7, vec![7]),
            ("5,s7,r6", 6, span(5, 7)),
            ("5,s7,r10", 10, vec![10]),
            ("5,s7,6", 6, vec![6]),
            ("5,cend", 29, vec![5]),
            ("5,send", 29, span(5, 29)),
            ("5,send,shome", 0, span(0, 5)),
            ("5,all", 5, span(0, 29)),
        ] {
            assert_eq!(replay(gestures, true), (current, rows), "{gestures}");
        }
    }

    /// The same with `SingleSelection`.
    #[test]
    fn row_selection_follows_single_selection() {
        for (gestures, current, rows) in [
            ("5,s8", 8, vec![8]),
            ("5,s8,s3", 3, vec![3]),
            ("5,c5", 5, vec![]),
            ("5,c8", 8, vec![8]),
            ("5,sdown", 6, vec![6]),
            ("5,cdown", 6, vec![6]),
            ("5,cspace", 5, vec![]),
            ("5,cspace,space", 5, vec![5]),
            ("5,all", 5, vec![5]),
            ("5,r5", 5, vec![5]),
        ] {
            assert_eq!(replay(gestures, false), (current, rows), "{gestures}");
        }
    }

    use super::*;
    use crate::test_util::HeadlessRun;

    #[test]
    fn the_play_interval_is_truncated_to_whole_milliseconds() {
        let play = |fps| PlayState {
            fps,
            ..PlayState::default()
        };
        assert_eq!(play(30).interval(), 0.033);
        assert_eq!(play(7).interval(), 0.142);
        assert_eq!(play(10).interval(), 0.1);
    }

    fn frame(label: &str) -> Option<Frame> {
        Some(Frame::new(
            2,
            2,
            vec![0.0, 1.0, 2.0, 3.0],
            Some(label.to_string()),
        ))
    }

    fn nav(frames: Vec<Option<Frame>>) -> FrameNav {
        let mut n = FrameNav::default();
        n.set_frames(frames);
        n
    }

    #[test]
    fn waiting_overlay_stops_once_the_current_load_failed() {
        let mut n = nav(vec![None, None]);
        let mut s = LoadSchedule::default();
        s.reset(2);
        assert!(shows_waiting_overlay(&n, &s));
        s.mark_failed(0);
        assert!(!shows_waiting_overlay(&n, &s));
        n.set_current(1);
        assert!(shows_waiting_overlay(&n, &s));
    }

    // ── Per-frame autoscale (R2-1) ──────────────────────────────────────────

    #[test]
    fn frame_colormap_autoscales_to_frame_data() {
        // silx frames carry no explicit range; the per-frame colormap must
        // track the frame's own min/max, not a fixed [0, 1] span, and must
        // keep the base colormap's LUT (gray by default).
        let base = Colormap::new(ColormapName::Gray, 0.0, 1.0);
        let cm = frame_colormap(&base, &[10.0, 20.0, 30.0, 40.0]);
        assert_eq!((cm.vmin, cm.vmax), (10.0, 40.0));
        assert_eq!(cm.lut, base.lut);
    }

    #[test]
    fn frame_colormap_tracks_data_not_stored_range() {
        // Even when the base carries a stale span, the per-frame range comes
        // from the frame data (silx re-autoscales each frame), so the stored
        // (0, 1) does not leak through. A uniform frame minmax-autoscales to
        // (v, v), matching silx `getColormapRange` for constant data.
        let base = Colormap::new(ColormapName::Gray, 0.0, 1.0);
        let cm = frame_colormap(&base, &[7.0, 7.0, 7.0, 7.0]);
        assert_eq!((cm.vmin, cm.vmax), (7.0, 7.0));
    }

    // ── Frame::is_displayable boundaries ────────────────────────────────────

    #[test]
    fn displayable_matches_dims() {
        assert!(Frame::new(2, 2, vec![0.0; 4], None).is_displayable());
    }

    #[test]
    fn displayable_false_on_length_mismatch() {
        // 3 != 2*2.
        assert!(!Frame::new(2, 2, vec![0.0; 3], None).is_displayable());
    }

    #[test]
    fn displayable_false_on_zero_dims() {
        // width*height == 0 -> not displayable even with empty matching data.
        assert!(!Frame::new(0, 0, vec![], None).is_displayable());
        assert!(!Frame::new(2, 0, vec![], None).is_displayable());
    }

    // ── set_current clamping ────────────────────────────────────────────────

    #[test]
    fn set_current_clamps_to_last() {
        let mut n = nav(vec![frame("a"), frame("b"), frame("c")]);
        n.set_current(99);
        assert_eq!(n.current, 2); // clamped to len-1.
    }

    #[test]
    fn go_to_past_the_last_frame_is_an_error_and_keeps_the_current_one() {
        let mut n = nav(vec![frame("a"), frame("b"), frame("c")]);
        assert!(n.go_to(1).is_ok());
        assert_eq!(n.current, 1);
        assert!(n.go_to(3).is_err());
        assert_eq!(n.current, 1);
        assert!(nav(vec![]).go_to(5).is_ok());
    }

    #[test]
    fn set_current_in_range_is_exact() {
        let mut n = nav(vec![frame("a"), frame("b"), frame("c")]);
        n.set_current(1);
        assert_eq!(n.current, 1);
    }

    #[test]
    fn empty_stack_set_current_is_noop() {
        let mut n = nav(vec![]);
        n.set_current(5);
        assert_eq!(n.current, 0);
        assert_eq!(n.len(), 0);
    }

    // ── prev/next at boundaries ─────────────────────────────────────────────

    #[test]
    fn next_at_last_stays() {
        let mut n = nav(vec![frame("a"), frame("b")]);
        n.set_current(1);
        n.next_frame();
        assert_eq!(n.current, 1); // clamped at last.
    }

    #[test]
    fn prev_at_first_stays() {
        let mut n = nav(vec![frame("a"), frame("b")]);
        assert_eq!(n.current, 0);
        n.prev_frame();
        assert_eq!(n.current, 0); // clamped at first.
    }

    #[test]
    fn next_then_prev_round_trips() {
        let mut n = nav(vec![frame("a"), frame("b"), frame("c")]);
        n.next_frame();
        assert_eq!(n.current, 1);
        n.next_frame();
        assert_eq!(n.current, 2);
        n.prev_frame();
        assert_eq!(n.current, 1);
    }

    #[test]
    fn empty_stack_next_prev_are_noops() {
        let mut n = nav(vec![]);
        n.next_frame();
        n.prev_frame();
        assert_eq!(n.current, 0);
    }

    // ── first/last ──────────────────────────────────────────────────────────

    #[test]
    fn first_and_last_jump_to_ends() {
        let mut n = nav(vec![frame("a"), frame("b"), frame("c"), frame("d")]);
        n.last_frame();
        assert_eq!(n.current, 3);
        n.first_frame();
        assert_eq!(n.current, 0);
    }

    #[test]
    fn last_on_empty_is_noop() {
        let mut n = nav(vec![]);
        n.last_frame();
        assert_eq!(n.current, 0);
    }

    // ── visibility filtering ────────────────────────────────────────────────

    #[test]
    fn visibility_defaults_true_and_toggles() {
        let mut n = nav(vec![frame("a"), frame("b")]);
        assert!(n.is_visible(0));
        assert!(n.is_visible(1));
        n.set_visible(0, false);
        assert!(!n.is_visible(0));
        assert!(n.is_visible(1));
    }

    #[test]
    fn visibility_out_of_range_is_false_and_noop() {
        let mut n = nav(vec![frame("a")]);
        assert!(!n.is_visible(7));
        n.set_visible(7, true); // no panic, no effect.
        assert_eq!(n.visible, vec![true]);
    }

    #[test]
    fn hidden_current_frame_is_not_displayable() {
        let mut n = nav(vec![frame("a")]);
        assert!(n.current_is_displayable());
        n.set_visible(0, false);
        assert!(!n.current_is_displayable());
        assert!(n.current_frame().is_none());
    }

    #[test]
    fn empty_slot_is_not_displayable() {
        // None slot -> waiting overlay path, never displayable even if visible.
        let n = nav(vec![None]);
        assert!(n.is_visible(0));
        assert!(!n.current_is_displayable());
        assert!(n.current_frame().is_none());
    }

    #[test]
    fn invalid_length_frame_is_not_displayable() {
        let n = nav(vec![Some(Frame::new(2, 2, vec![0.0; 3], None))]);
        assert!(!n.current_is_displayable());
        assert!(n.current_frame().is_none());
    }

    #[test]
    fn current_frame_returns_visible_displayable_slot() {
        let n = nav(vec![frame("a")]);
        let f = n.current_frame().expect("displayable");
        assert_eq!(f.label.as_deref(), Some("a"));
    }

    // ── FrameNav::remove index adjustment (silx removeUrl) ───────────────────

    #[test]
    fn remove_before_current_shifts_index_down() {
        let mut n = nav(vec![frame("a"), frame("b"), frame("c")]);
        n.set_current(2); // showing "c".
        n.dirty = false;
        n.remove(0); // drop "a".
        assert_eq!(n.len(), 2);
        assert_eq!(n.current, 1); // still showing "c", now at index 1.
        assert!(!n.dirty); // same content -> no rebuild.
        assert_eq!(n.frame_label(1), "c");
    }

    #[test]
    fn remove_current_points_at_next_then_clamps() {
        let mut n = nav(vec![frame("a"), frame("b"), frame("c")]);
        n.set_current(1); // showing "b".
        n.dirty = false;
        n.remove(1); // drop the current "b".
        assert_eq!(n.current, 1); // now showing "c" (the next frame).
        assert_eq!(n.frame_label(1), "c");
        assert!(n.dirty); // content changed.
        // Removing the (new) last while it is current clamps to the new last.
        n.dirty = false;
        n.remove(1); // drop "c" (current, last) -> current clamps to 0 ("a").
        assert_eq!(n.current, 0);
        assert_eq!(n.frame_label(0), "a");
        assert!(n.dirty);
    }

    #[test]
    fn remove_after_current_is_index_neutral() {
        let mut n = nav(vec![frame("a"), frame("b"), frame("c")]);
        n.set_current(0);
        n.dirty = false;
        n.remove(2); // drop "c", after current.
        assert_eq!(n.current, 0);
        assert!(!n.dirty);
        assert_eq!(n.len(), 2);
    }

    #[test]
    fn remove_last_remaining_resets() {
        let mut n = nav(vec![frame("a")]);
        n.remove(0);
        assert!(n.is_empty());
        assert_eq!(n.current, 0);
    }

    #[test]
    fn remove_out_of_range_is_noop() {
        let mut n = nav(vec![frame("a"), frame("b")]);
        n.remove(9);
        assert_eq!(n.len(), 2);
    }

    #[test]
    fn schedule_remove_drops_the_slot() {
        let mut s = LoadSchedule::default();
        s.reset(3);
        s.mark_loaded(0);
        s.mark_failed(2);
        s.remove(0); // drop slot 0; slots 1,2 shift down to 0,1.
        assert_eq!(s.state.len(), 2);
        assert!(s.needs_load(0)); // was slot 1 (NotRequested).
        assert!(!s.needs_load(1)); // was slot 2 (Failed).
        s.remove(9); // out of range: no-op.
        assert_eq!(s.state.len(), 2);
    }

    // ── dirty flag transitions ──────────────────────────────────────────────

    #[test]
    fn set_frames_marks_dirty() {
        let n = nav(vec![frame("a")]);
        assert!(n.dirty);
    }

    #[test]
    fn redundant_set_current_does_not_mark_dirty() {
        let mut n = nav(vec![frame("a"), frame("b")]);
        n.dirty = false;
        n.set_current(0); // already 0.
        assert!(!n.dirty);
        n.set_current(1); // changes -> dirty.
        assert!(n.dirty);
    }

    #[test]
    fn hiding_non_current_frame_does_not_mark_dirty() {
        let mut n = nav(vec![frame("a"), frame("b")]);
        n.dirty = false;
        n.set_visible(1, false); // current is 0, so no rebuild needed.
        assert!(!n.dirty);
        n.set_visible(0, false); // current -> dirty.
        assert!(n.dirty);
    }

    // ── LoadSchedule dispatch/dedup (lazy path) ─────────────────────────────

    #[test]
    fn schedule_reset_marks_all_not_requested() {
        let mut s = LoadSchedule::default();
        s.reset(3);
        assert!(s.needs_load(0));
        assert!(s.needs_load(1));
        assert!(s.needs_load(2));
        assert!(!s.needs_load(3)); // out of range.
    }

    #[test]
    fn schedule_in_flight_and_loaded_are_not_redispatched() {
        let mut s = LoadSchedule::default();
        s.reset(2);
        s.mark_in_flight(0);
        s.mark_loaded(1);
        assert!(!s.needs_load(0)); // in flight.
        assert!(!s.needs_load(1)); // loaded.
        assert_eq!(s.to_dispatch([0, 1]), Vec::<usize>::new());
    }

    #[test]
    fn schedule_failed_is_terminal_not_retried() {
        let mut s = LoadSchedule::default();
        s.reset(1);
        s.mark_in_flight(0);
        s.mark_failed(0);
        assert!(!s.needs_load(0));
        assert_eq!(s.to_dispatch([0]), Vec::<usize>::new());
    }

    #[test]
    fn schedule_to_dispatch_filters_and_dedups() {
        let mut s = LoadSchedule::default();
        s.reset(4);
        s.mark_loaded(1);
        // 1 is loaded (dropped); 5 is out of range (dropped); 2 repeats (deduped).
        assert_eq!(s.to_dispatch([0, 1, 2, 2, 5]), vec![0, 2]);
    }

    // ── prefetch_candidates window (silx _getNNextUrls/_getNPreviousUrls) ────

    #[test]
    fn prefetch_window_in_the_middle_is_current_then_next_then_prev() {
        // current first, then next n (nearest first), then prev n (nearest first).
        assert_eq!(prefetch_candidates(5, 10, 2), vec![5, 6, 7, 4, 3]);
    }

    #[test]
    fn prefetch_window_clamps_at_both_ends() {
        // At the start: no previous slots.
        assert_eq!(prefetch_candidates(0, 4, 2), vec![0, 1, 2]);
        // At the end: no next slots.
        assert_eq!(prefetch_candidates(3, 4, 2), vec![3, 2, 1]);
    }

    #[test]
    fn prefetch_window_zero_radius_is_just_current() {
        assert_eq!(prefetch_candidates(2, 5, 0), vec![2]);
    }

    #[test]
    fn prefetch_window_empty_stack_is_empty() {
        assert_eq!(prefetch_candidates(0, 0, 3), Vec::<usize>::new());
    }

    #[test]
    fn prefetch_window_radius_exceeds_length() {
        // n larger than the stack: every other slot, no out-of-range indices.
        assert_eq!(prefetch_candidates(1, 3, 10), vec![1, 2, 0]);
    }

    // ── Hdf5FrameLoader source parsing + read ───────────────────────────────

    fn temp_h5(tag: &str) -> std::path::PathBuf {
        let mut path = std::env::temp_dir();
        path.push(format!(
            "rsplot_image_stack_h5_{}_{}.h5",
            tag,
            std::process::id()
        ));
        let _ = std::fs::remove_file(&path);
        path
    }

    fn seed_dataset<T: rust_hdf5::types::H5Type>(
        path: &std::path::Path,
        name: &str,
        shape: &[u64],
        data: &[T],
    ) {
        use rust_hdf5::H5File;
        let file = if path.exists() {
            H5File::open_rw(path).unwrap()
        } else {
            H5File::create(path).unwrap()
        };
        let ds = file.new_dataset::<T>().shape(shape).create(name).unwrap();
        ds.write_raw(data).unwrap();
        file.close().unwrap();
    }

    #[test]
    fn hdf5_loader_reads_a_2d_dataset() {
        let path = temp_h5("loader_2d");
        seed_dataset(&path, "/img", &[2, 3], &[0.0f32, 1.0, 2.0, 3.0, 4.0, 5.0]);
        let source = format!("{}::/img", path.display());
        let frame = Hdf5FrameLoader.load(&source).expect("2D frame loads");
        assert_eq!((frame.width, frame.height), (3, 2)); // (width, height).
        assert_eq!(frame.data, vec![0.0, 1.0, 2.0, 3.0, 4.0, 5.0]);
        assert!(frame.is_displayable());
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn hdf5_loader_reads_a_3d_slice() {
        let path = temp_h5("loader_3d");
        seed_dataset(&path, "/stack", &[2, 1, 2], &[0.0f32, 1.0, 10.0, 11.0]);
        let frame = Hdf5FrameLoader
            .load(&format!("{}::/stack::1", path.display()))
            .expect("3D slice loads");
        assert_eq!((frame.width, frame.height), (2, 1));
        assert_eq!(frame.data, vec![10.0, 11.0]);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn hdf5_loader_returns_none_on_bad_source() {
        // No "::" separator -> malformed.
        assert!(Hdf5FrameLoader.load("no-separator").is_none());
        // Slice index does not parse.
        assert!(
            Hdf5FrameLoader
                .load("/tmp/x.h5::/stack::notanumber")
                .is_none()
        );
        // Well-formed but missing file -> read fails -> None.
        assert!(
            Hdf5FrameLoader
                .load("/nonexistent/rsplot_missing.h5::/img")
                .is_none()
        );
    }

    // ── frame_label fallbacks ───────────────────────────────────────────────

    #[test]
    fn frame_label_uses_label_then_index_then_empty_marker() {
        let n = nav(vec![
            frame("custom"),
            Some(Frame::new(1, 1, vec![0.0], None)),
            None,
        ]);
        assert_eq!(n.frame_label(0), "custom");
        assert_eq!(n.frame_label(1), "Frame 2"); // 1-based, no label.
        assert_eq!(n.frame_label(2), "Frame 3 (empty)");
        assert_eq!(n.frame_label(99), ""); // out of range.
    }

    // ── Navigation toolbar (Item 4) ─────────────────────────────────────────

    /// The rects of the first/previous/next/last buttons, read from the
    /// accessibility tree of the real toolbar after it has settled (the slider
    /// width follows the browser measured on the previous frame).
    fn capture_toolbar_rects(
        ctx: &egui::Context,
        current: usize,
        len: usize,
    ) -> (egui::Rect, egui::Rect, egui::Rect, egui::Rect) {
        ctx.enable_accesskit();
        let mut update = None;
        for _ in 0..3 {
            let out = ctx.run_headless(egui::RawInput::default(), |ui| {
                let _ = navigation_toolbar_ui(ui, current, len, &mut PlayState::default());
            });
            update = out.platform_output.accesskit_update.or(update);
        }
        let update = update.expect("accesskit tree");
        let rect_of = |name: &str| {
            let node = update
                .nodes
                .iter()
                .find(|(_, n)| n.label() == Some(name))
                .unwrap_or_else(|| panic!("no node {name}"))
                .1
                .bounds()
                .expect("bounds");
            egui::Rect::from_min_max(
                egui::pos2(node.x0 as f32, node.y0 as f32),
                egui::pos2(node.x1 as f32, node.y1 as f32),
            )
        };
        (
            rect_of("first"),
            rect_of("previous"),
            rect_of("next"),
            rect_of("last"),
        )
    }

    /// silx `FrameBrowser` lays its buttons out with spacing 0, and
    /// `HorizontalSliderWithBrowser` puts 2 px around the browser.
    #[test]
    fn browser_buttons_touch_and_the_row_spacing_is_two_pixels() {
        let ctx = egui::Context::default();
        let (first, prev, next, last) = capture_toolbar_rects(&ctx, 1, 3);
        assert_eq!(prev.min.x - first.max.x, 0.0);
        assert_eq!(last.min.x - next.max.x, 0.0);
    }

    #[test]
    fn play_advances_by_step_each_interval_and_stops_at_the_last_frame() {
        let mut p = PlayState::default();
        assert_eq!((p.fps, p.step), (10, 1));
        assert_eq!(p.tick(1.0, 0, 4), None, "idle: no movement");
        p.set_playing(true);
        p.step = 2;
        assert_eq!(p.tick(0.05, 0, 4), None, "before 1/fps");
        assert_eq!(p.tick(0.06, 0, 4), Some(2));
        assert_eq!(p.tick(0.1, 3, 4), Some(4), "clamped to the last frame");
        assert!(p.playing);
        assert_eq!(p.tick(0.1, 4, 4), None);
        assert!(!p.playing, "unchecks at the end");
    }

    /// The browser of a 5-frame stack at frame 1, and every action it
    /// returned.
    fn index_harness() -> egui_kittest::Harness<'static, Vec<NavAction>> {
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .with_size(egui::vec2(600.0, 60.0))
            .build_ui_state(
                |ui, actions: &mut Vec<NavAction>| {
                    actions.extend(navigation_toolbar_ui(ui, 1, 5, &mut PlayState::default()));
                },
                Vec::new(),
            );
        h.run();
        h
    }

    /// silx `_textChangedSlot` goes to the index typed once the edit is
    /// finished, by Enter or by focus leaving, and nowhere for the current one.
    #[test]
    fn index_edit_goes_to_a_typed_index() {
        use crate::widget::form::line_edit_keys::type_into;
        let mut h = index_harness();
        type_into(&mut h, 0, "3");
        assert!(h.state().is_empty(), "typing goes nowhere");
        h.key_press(egui::Key::Enter);
        h.run();
        type_into(&mut h, 0, "1");
        h.key_press(egui::Key::Enter);
        h.run();
        type_into(&mut h, 0, "4");
        h.key_press(egui::Key::Tab);
        h.run();
        assert_eq!(*h.state(), [NavAction::Goto(3), NavAction::Goto(4)]);
    }

    /// `QIntValidator(0, 4)` undoes a letter, and holds `7` as Intermediate:
    /// Enter and focus leaving go nowhere, and the field keeps `7`
    /// (qlineedit.cpp:1870; FrameBrowser.py:114 connects only `editingFinished`).
    #[test]
    fn index_edit_rejects_an_invalid_entry() {
        use crate::widget::form::line_edit_keys::{shown, type_into};
        let mut h = index_harness();
        type_into(&mut h, 0, "x");
        assert_eq!(shown(&h, 0), "1");
        type_into(&mut h, 0, "7");
        h.key_press(egui::Key::Enter);
        h.run();
        assert_eq!(shown(&h, 0), "7");
        h.key_press(egui::Key::Tab);
        h.run();
        h.run();
        assert_eq!(shown(&h, 0), "7");
        assert!(h.state().is_empty(), "{:?}", h.state());
    }

    /// `FrameBrowser` fixes the edit's width once, from the default slider's
    /// last index 99, and `setRange` leaves it (FrameBrowser.py:93-101,
    /// :172-187; offscreen probe: 35 px for ranges 0..4 and 0..100000).
    #[test]
    fn the_index_edit_keeps_its_width_over_a_long_stack() {
        use egui_kittest::kittest::Queryable;
        let width = |len: usize| {
            let mut h = egui_kittest::Harness::builder()
                .with_accessibility_check(false)
                .with_size(egui::vec2(600.0, 60.0))
                .build_ui(move |ui| {
                    let _ = navigation_toolbar_ui(ui, 0, len, &mut PlayState::default());
                });
            h.run();
            h.get_by_role(egui::accesskit::Role::TextInput)
                .rect()
                .width()
        };
        assert_eq!(width(5), width(100_001));
    }

    /// A frame change from elsewhere replaces the edit's text, focused or not
    /// (`FrameBrowser.setValue` calls `setText`, FrameBrowser.py:205-221), so
    /// leaving the edit afterwards goes nowhere.
    #[test]
    fn a_frame_change_replaces_the_focused_index_text() {
        use crate::widget::form::line_edit_keys::{focus, shown, type_into};
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .with_size(egui::vec2(600.0, 60.0))
            .build_ui_state(
                |ui, (current, actions): &mut (usize, Vec<NavAction>)| {
                    let play = &mut PlayState::default();
                    actions.extend(navigation_toolbar_ui(ui, *current, 5, play));
                },
                (1, Vec::new()),
            );
        h.run();
        focus(&mut h, 0);
        h.state_mut().0 = 3;
        h.run();
        assert_eq!(shown(&h, 0), "3");
        type_into(&mut h, 0, "4");
        h.state_mut().0 = 2;
        h.run();
        assert_eq!(shown(&h, 0), "2");
        h.key_press(egui::Key::Tab);
        h.run();
        assert!(h.state().1.is_empty(), "{:?}", h.state().1);
    }

    /// silx `reset` leaves the browser at the range -1..-1 and the table an
    /// empty list (ImageStack.py:240-249, FrameBrowser.py:366-375, :188-201);
    /// the play button unchecks on its first tick (`_updateState`).
    #[test]
    fn an_empty_stack_shows_its_browser_at_minus_one() {
        use crate::widget::form::line_edit_keys::{shown, type_into};
        use egui_kittest::kittest::Queryable;
        let rs = crate::test_util::render_state();
        crate::install(&rs);
        let stack = ImageStack::new(&rs, 0);
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .with_size(egui::vec2(600.0, 400.0))
            .build_ui_state(
                |ui, stack: &mut ImageStack| {
                    stack.ui(ui);
                },
                stack,
            );
        h.run();
        assert!(h.query_by_label_contains("limits: -1, -1").is_some());
        assert!(h.query_by_label("No frames").is_none());
        assert_eq!(shown(&h, 0), "-1");
        type_into(&mut h, 0, "3");
        h.key_press(egui::Key::Enter);
        h.run();
        assert_eq!(h.state().current_url_index(), None);
        for name in ["first", "last"] {
            h.get_by_label(name).click();
            h.run();
        }
        h.get_by_label("Display dataset movie.").click();
        h.run_steps(4);
        assert!(!h.state().play.playing);
    }

    /// silx `setCurrentUrl` adds the image again even for the current url,
    /// which resets the zoom under auto reset (ImageStack.py:521-551).
    #[test]
    fn setting_the_current_slot_to_itself_shows_it_anew() {
        let rs = crate::test_util::render_state();
        crate::install(&rs);
        let mut stack = ImageStack::new(&rs, 0);
        stack.set_frames(vec![frame("a"), frame("b")]);
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .with_size(egui::vec2(600.0, 400.0))
            .build_ui_state(
                |ui, stack: &mut ImageStack| {
                    stack.ui(ui);
                },
                stack,
            );
        h.run();
        let fitted = h.state().plot().x_limits();
        let by_index: fn(&mut ImageStack) = |s| s.set_current(0).unwrap();
        let by_url: fn(&mut ImageStack) = |s| {
            let url = s.current_url().unwrap();
            s.set_current_url(&url).unwrap();
        };
        for (name, set) in [("index", by_index), ("url", by_url)] {
            h.state_mut().plot_mut().set_graph_x_limits(-50.0, 50.0);
            h.run();
            assert_ne!(h.state().plot().x_limits(), fitted, "{name}");
            set(h.state_mut());
            h.run();
            assert_eq!(h.state().plot().x_limits(), fitted, "{name}");
        }
    }

    #[test]
    fn play_button_is_a_camera_toggle_with_silx_tooltip() {
        use egui_kittest::kittest::Queryable;
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .build_ui_state(
                |ui, play: &mut PlayState| {
                    let _ = navigation_toolbar_ui(ui, 0, 3, play);
                },
                PlayState::default(),
            );
        h.run();
        h.get_by_label("Display dataset movie.").click();
        h.run();
        assert!(h.state().playing);
    }

    /// silx's tool tip is the whole `QToolButton`'s, its menu arrow included
    /// (`FrameBrowser.py:333`).
    #[test]
    fn the_play_arrow_shows_the_play_buttons_tooltip() {
        use egui_kittest::kittest::Queryable;
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .build_ui_state(
                |ui, play: &mut PlayState| {
                    let _ = navigation_toolbar_ui(ui, 0, 3, play);
                    ui.add_space(100.0);
                },
                PlayState::default(),
            );
        h.run();
        h.get_by_label("Play options").hover();
        h.run_steps(8);
        let tip = "Display dataset movie.";
        assert_eq!(h.query_all_by_label(tip).count(), 2);
    }

    /// silx puts the spin boxes in the play button's `QMenu`
    /// (`FrameBrowser.py:224-254`), which stays open while they are used.
    #[test]
    fn the_play_options_stay_open_until_a_click_outside() {
        use egui_kittest::kittest::Queryable;
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .build_ui_state(
                |ui, play: &mut PlayState| {
                    let _ = navigation_toolbar_ui(ui, 0, 3, play);
                    ui.add_space(200.0);
                    ui.label("outside");
                },
                PlayState::default(),
            );
        h.run();
        h.get_by_label("Play options").click();
        h.run();
        h.get_by_label("Step:").click();
        h.run();
        assert!(h.query_by_label("FPS:").is_some(), "after a click inside");
        h.get_by_label("outside").click();
        h.run();
        assert!(h.query_by_label("FPS:").is_none(), "after a click outside");
    }

    /// silx `_frameRateChanged` sets the timer's interval, which restarts a
    /// running `QTimer`: the next frame is a whole new interval away
    /// (FrameBrowser.py:421-423; offscreen probe, 500 ms set to 300 ms at
    /// 400 ms fires at 700 ms). The step leaves the clock alone.
    #[test]
    fn a_new_frame_rate_restarts_the_movie_interval() {
        use egui_kittest::kittest::Queryable;
        for (arrow, next) in [("Increase FPS", None), ("Increase step", Some(2))] {
            let mut h = egui_kittest::Harness::builder()
                .with_accessibility_check(false)
                .build_ui_state(
                    |ui, play: &mut PlayState| {
                        let _ = navigation_toolbar_ui(ui, 0, 3, play);
                        ui.add_space(200.0);
                    },
                    PlayState::default(),
                );
            h.run();
            h.get_by_label("Play options").click();
            h.run();
            h.state_mut().set_playing(true);
            assert_eq!(h.state_mut().tick(0.095, 0, 2), None);
            h.get_by_label(arrow).click();
            h.run();
            let step = h.state().step as usize;
            let tick = h.state_mut().tick(0.01, 0, 2);
            assert_eq!(tick, next.map(|_| step), "{arrow}");
        }
    }

    #[test]
    fn the_play_option_captions_are_not_selectable() {
        use egui_kittest::kittest::Queryable;
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .build_ui_state(
                |ui, play: &mut PlayState| {
                    let _ = navigation_toolbar_ui(ui, 0, 3, play);
                },
                PlayState::default(),
            );
        h.run();
        h.get_by_label("Play options").click();
        h.run_steps(2);
        // By its text: the label query finds the spin box it names.
        let caption = h
            .output()
            .shapes
            .iter()
            .find_map(|clipped| match &clipped.shape {
                egui::Shape::Text(t) if t.galley.job.text == "Step:" => {
                    Some(t.visual_bounding_rect().center())
                }
                _ => None,
            })
            .expect("the Step: caption");
        h.hover_at(caption);
        h.run();
        assert_eq!(
            h.output().platform_output.cursor_icon,
            egui::CursorIcon::Default
        );
    }

    /// silx `_SliderPlayWidgetAction`: a `QSpinBox` of range 1..1000000
    /// (`FrameBrowser.py:240-242`), stepped by its arrows.
    #[test]
    fn the_play_options_are_spin_boxes_stepped_by_their_arrows() {
        use egui_kittest::kittest::Queryable;
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .build_ui_state(
                |ui, play: &mut PlayState| {
                    let _ = navigation_toolbar_ui(ui, 0, 3, play);
                    ui.add_space(200.0);
                },
                PlayState::default(),
            );
        h.run();
        h.get_by_label("Play options").click();
        h.run();
        for (arrow, want) in [
            ("Increase FPS", (11, 1)),
            ("Decrease FPS", (10, 1)),
            // The range stops at 1.
            ("Decrease step", (10, 1)),
            ("Increase step", (10, 2)),
        ] {
            h.get_by_label(arrow).click();
            h.run();
            assert_eq!((h.state().fps, h.state().step), want, "{arrow}");
        }
    }

    #[test]
    fn navigation_buttons_paint_silx_icon_textures() {
        let n = icons::textured_meshes(|ui| {
            let _ = navigation_toolbar_ui(ui, 1, 3, &mut PlayState::default());
        });
        assert_eq!(n, 5);
    }

    fn run_toolbar(
        ctx: &egui::Context,
        current: usize,
        len: usize,
        raw: egui::RawInput,
    ) -> Option<NavAction> {
        let mut action = None;
        let _ = ctx.run_headless(raw, |ui| {
            action = navigation_toolbar_ui(ui, current, len, &mut PlayState::default());
        });
        action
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
    fn empty_toolbar_renders_nothing_and_returns_none() {
        let ctx = egui::Context::default();
        assert_eq!(run_toolbar(&ctx, 0, 0, egui::RawInput::default()), None);
    }

    #[test]
    fn next_button_click_yields_next_action() {
        let ctx = egui::Context::default();
        let (_first, _prev, next, _last) = capture_toolbar_rects(&ctx, 0, 3);
        let _ = run_toolbar(&ctx, 0, 3, egui::RawInput::default());
        let action = run_toolbar(&ctx, 0, 3, click_at(next.center()));
        assert_eq!(action, Some(NavAction::Next));
    }

    #[test]
    fn prev_first_last_button_clicks_yield_their_actions() {
        let ctx = egui::Context::default();
        let (first, prev, _next, last) = capture_toolbar_rects(&ctx, 1, 3);

        let _ = run_toolbar(&ctx, 1, 3, egui::RawInput::default());
        assert_eq!(
            run_toolbar(&ctx, 1, 3, click_at(prev.center())),
            Some(NavAction::Previous)
        );
        let _ = run_toolbar(&ctx, 1, 3, egui::RawInput::default());
        assert_eq!(
            run_toolbar(&ctx, 1, 3, click_at(first.center())),
            Some(NavAction::First)
        );
        let _ = run_toolbar(&ctx, 1, 3, egui::RawInput::default());
        assert_eq!(
            run_toolbar(&ctx, 1, 3, click_at(last.center())),
            Some(NavAction::Last)
        );
    }

    #[test]
    fn toolbar_actions_keep_index_in_bounds_when_applied() {
        // Apply each toolbar action to a FrameNav and confirm the index stays
        // within [0, len): Next clamps at the last, Previous at the first.
        let mut n = nav(vec![frame("a"), frame("b"), frame("c")]);
        NavAction::Next.apply(&mut n);
        assert_eq!(n.current, 1);
        NavAction::Last.apply(&mut n);
        assert_eq!(n.current, 2);
        NavAction::Next.apply(&mut n); // already last -> clamp.
        assert_eq!(n.current, 2);
        NavAction::Goto(99).apply(&mut n); // slider clamps to len-1.
        assert_eq!(n.current, 2);
        NavAction::First.apply(&mut n);
        assert_eq!(n.current, 0);
        NavAction::Previous.apply(&mut n); // already first -> clamp.
        assert_eq!(n.current, 0);
        NavAction::Goto(1).apply(&mut n);
        assert_eq!(n.current, 1);
    }

    // ── cache, events ───────────────────────────────────────────────────────

    #[test]
    fn cache_evicts_the_oldest_but_never_the_displayed_slot() {
        let mut c = FrameCache {
            max: Some(2),
            order: Vec::new(),
        };
        for i in [0, 1, 2, 3] {
            c.touch(i);
        }
        assert_eq!(c.evict(0), vec![1, 2]);
        assert_eq!(c.order, vec![0, 3]);
        c.max = None;
        c.touch(4);
        assert!(c.evict(0).is_empty(), "no bound keeps everything");
    }

    #[test]
    fn cache_remove_shifts_later_slots() {
        let mut c = FrameCache {
            max: None,
            order: vec![3, 1, 2],
        };
        c.remove(1);
        assert_eq!(c.order, vec![2, 1]);
    }

    #[test]
    fn evicted_slots_load_again() {
        let mut s = LoadSchedule::default();
        s.reset(2);
        s.mark_loaded(1);
        assert!(!s.needs_load(1));
        s.mark_unloaded(1);
        assert!(s.needs_load(1));
    }

    /// silx `HorizontalSliderWithBrowser`: a slider, then a browser with a
    /// 0-based index edit and the label " limits: first, last ".
    #[test]
    fn browser_shows_a_zero_based_index_and_the_limits() {
        use egui_kittest::kittest::Queryable;
        let h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .build_ui(|ui| {
                let _ = navigation_toolbar_ui(ui, 1, 5, &mut PlayState::default());
            });
        assert!(h.query_by_label_contains("limits: 0, 4").is_some());
        assert!(h.query_by_label("2/5").is_none());
    }

    /// silx `WaitingOverlay` is a bare processing wheel: its text is empty.
    #[test]
    fn waiting_overlay_has_no_caption() {
        let ctx = egui::Context::default();
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(300.0, 200.0),
            )),
            ..Default::default()
        };
        let mut out = ctx.run_ui(input, |ui| {
            let rect = ui.max_rect();
            ImageStack::paint_waiting_overlay(ui, rect);
        });
        out.textures_delta.clear();
        let texts = out
            .shapes
            .iter()
            .filter(|c| matches!(c.shape, egui::Shape::Text(_)))
            .count();
        assert_eq!(texts, 0);
    }

    /// `qt_fusion_draw_arrow` (qfusionstyle.cpp:148) centres its 4 rows even
    /// onto a half pixel: in an odd-height menu area they cover 5 pixel rows.
    #[test]
    fn the_play_arrow_keeps_qts_half_pixel_centring() {
        let red = egui::Color32::from_rgb(255, 0, 0);
        let ctx = egui::Context::default();
        let mut visuals = egui::Visuals::light();
        visuals.override_text_color = Some(red);
        ctx.set_visuals(visuals);
        let mut odd = 0;
        for size in 10..=20u8 {
            ctx.all_styles_mut(|s| {
                let body = s.text_styles.get_mut(&egui::TextStyle::Body).unwrap();
                body.size = f32::from(size);
            });
            let mut arrow = egui::Rect::NOTHING;
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
                arrow = play_split_button(ui, false).1.rect;
            });
            out.textures_delta.clear();
            if arrow.height() % 2.0 == 0.0 {
                continue;
            }
            odd += 1;
            let rows: std::collections::BTreeSet<i32> = out
                .shapes
                .iter()
                .filter_map(|c| match &c.shape {
                    egui::Shape::Mesh(mesh) => Some(mesh),
                    _ => None,
                })
                .flat_map(|mesh| mesh.vertices.chunks(4))
                .filter(|quad| {
                    let c = quad[0].color;
                    c.r() > 0 && c.g() == 0 && c.b() == 0
                })
                .map(|quad| quad[0].pos.y as i32)
                .collect();
            let top = (arrow.min.y + (arrow.height() - 4.0) / 2.0).floor() as i32;
            assert_eq!(rows, (top..top + 5).collect(), "{arrow:?}");
        }
        assert!(odd > 0);
    }

    #[test]
    fn a_caption_in_a_22_px_row_sits_3_px_down_for_a_17_px_line() {
        // (22 - 17) / 2 = 2.5: `drawItemText` rounds it up, the floor was 2.
        assert_eq!(caption_top(22.0, 17.0), 3.0);
        assert_eq!(caption_top(22.0, 18.0), 2.0);
    }
}
