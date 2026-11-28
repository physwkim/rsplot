//! Axis synchronization across multiple plots (silx `SyncAxes`).
//!
//! In egui's immediate mode the sync is a per-frame call: detect which plot
//! changed an axis aspect since the previous frame, then propagate that
//! aspect to the other linked plots.

use crate::core::plot::Plot;
use crate::core::transform::Scale;

/// `start`/`stop` called in the wrong state (silx raises `RuntimeError`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SyncAxesError {
    /// [`SyncAxes::start`] while already synchronizing.
    AlreadySynchronizing,
    /// [`SyncAxes::stop`] while not synchronizing.
    NotSynchronizing,
}

/// Synchronize one or more axes (X and/or Y) across a set of [`Plot`]
/// instances every frame. Mirrors silx `SyncAxes` from
/// `silx.gui.plot.utils.axis`: by default limits, scale, AND direction are
/// all synchronized (`SyncAxes(..., syncLimits=True, syncScale=True,
/// syncDirection=True)`, "By default everything is synchronized",
/// axis.py:57-66; the scale/direction callbacks are `sigScaleChanged →
/// __axisScaleChanged` and `sigInvertedChanged → __axisInvertedChanged`,
/// :158-171, and `synchronize()` pushes scale and inverted state too,
/// :238-241).
///
/// [`Self::sync_x`]/[`Self::sync_y`] select which axes are linked (silx
/// builds one `SyncAxes` over a list of axes of one kind); the aspect flags
/// [`Self::sync_limits`]/[`Self::sync_scale`]/[`Self::sync_direction`]
/// mirror the silx constructor arguments and choose what is propagated
/// along the linked axes.
///
/// Call [`SyncAxes::sync`] once per frame, **before** calling
/// [`crate::PlotView::show`] for each plot. Per aspect, the first plot whose
/// state differs from the last-seen value is taken as the *source*; all
/// other plots are updated to match.
///
/// # Example
///
/// ```rust,ignore
/// let mut sync = SyncAxes::new(); // limits + scale + direction, both axes
///
/// // In the frame loop:
/// sync.sync(&mut [&mut plot_a, &mut plot_b]);
/// view.show(ui, &mut plot_a);
/// view.show(ui, &mut plot_b);
/// ```
#[derive(Debug, Clone)]
pub struct SyncAxes {
    /// Link the X axes. Default `true`.
    pub sync_x: bool,
    /// Link the left Y axes. Default `true`.
    pub sync_y: bool,
    /// Synchronize limits along the linked axes (silx `syncLimits`).
    /// Default `true`.
    pub sync_limits: bool,
    /// Synchronize the axis scale along the linked axes (silx `syncScale`).
    /// Default `true`.
    pub sync_scale: bool,
    /// Synchronize the axis direction along the linked axes (silx
    /// `syncDirection`). Default `true`.
    pub sync_direction: bool,
    /// Synchronize the center of the axes, each plot keeping its own range
    /// (silx `syncCenter`, linear scale only). Exclusive with
    /// [`Self::sync_limits`]. Default `false`.
    pub sync_center: bool,
    /// Synchronize the zoom (size per pixel) along with the center (silx
    /// `syncZoom`). Needs [`Self::sync_center`]; alone it synchronizes nothing,
    /// as silx raises `NotImplementedError`. Exclusive with
    /// [`Self::sync_limits`]. Default `false`.
    pub sync_zoom: bool,
    /// Leave hidden plots out of the synchronization (silx
    /// `filterHiddenPlots`); a plot shown again is re-synchronized from the
    /// last reference plot. Default `false`.
    pub filter_hidden_plots: bool,
    synchronizing: bool,
    prev_visible: Vec<bool>,
    last_main: Option<usize>,
    /// Per-plot limits seen at the last center sync (the plots keep their own
    /// ranges, so one shared "previous" value cannot detect the changed one).
    prev_center_x: Vec<(f64, f64)>,
    prev_center_y: Vec<(f64, f64)>,
    prev_x: Option<(f64, f64)>,
    prev_y: Option<(f64, f64)>,
    prev_x_scale: Option<Scale>,
    prev_y_scale: Option<Scale>,
    prev_x_inverted: Option<bool>,
    prev_y_inverted: Option<bool>,
}

impl Default for SyncAxes {
    fn default() -> Self {
        Self {
            sync_x: true,
            sync_y: true,
            sync_limits: true,
            sync_scale: true,
            sync_direction: true,
            sync_center: false,
            sync_zoom: false,
            filter_hidden_plots: false,
            prev_visible: Vec::new(),
            last_main: None,
            synchronizing: true,
            prev_center_x: Vec::new(),
            prev_center_y: Vec::new(),
            prev_x: None,
            prev_y: None,
            prev_x_scale: None,
            prev_y_scale: None,
            prev_x_inverted: None,
            prev_y_inverted: None,
        }
    }
}

impl SyncAxes {
    /// Create a new `SyncAxes` that synchronizes everything on both axes
    /// (the silx default).
    pub fn new() -> Self {
        Self::default()
    }

    /// Enable or disable X-axis linking.
    pub fn with_sync_x(mut self, on: bool) -> Self {
        self.sync_x = on;
        self
    }

    /// Enable or disable Y-axis linking.
    pub fn with_sync_y(mut self, on: bool) -> Self {
        self.sync_y = on;
        self
    }

    /// Enable or disable limit synchronization (silx `syncLimits`).
    ///
    /// Enabling it disables [`sync_center`](Self::sync_center) (silx asserts
    /// the two are exclusive).
    pub fn with_sync_limits(mut self, on: bool) -> Self {
        self.sync_limits = on;
        if on {
            self.sync_center = false;
            self.sync_zoom = false;
        }
        self
    }

    /// Enable or disable center synchronization (silx `syncCenter`).
    ///
    /// Enabling it disables [`sync_limits`](Self::sync_limits).
    pub fn with_sync_center(mut self, on: bool) -> Self {
        self.sync_center = on;
        if on {
            self.sync_limits = false;
        }
        self
    }

    /// Enable or disable zoom synchronization (silx `syncZoom`); use with
    /// [`with_sync_center`](Self::with_sync_center). Enabling it disables
    /// [`sync_limits`](Self::sync_limits).
    pub fn with_sync_zoom(mut self, on: bool) -> Self {
        self.sync_zoom = on;
        if on {
            self.sync_limits = false;
        }
        self
    }

    /// Enable or disable skipping hidden plots (silx `filterHiddenPlots`).
    pub fn with_filter_hidden_plots(mut self, on: bool) -> Self {
        self.filter_hidden_plots = on;
        self
    }

    /// Enable or disable scale synchronization (silx `syncScale`).
    pub fn with_sync_scale(mut self, on: bool) -> Self {
        self.sync_scale = on;
        self
    }

    /// Enable or disable direction synchronization (silx `syncDirection`).
    pub fn with_sync_direction(mut self, on: bool) -> Self {
        self.sync_direction = on;
        self
    }

    /// Whether the axes are being synchronized (silx `isSynchronizing`);
    /// `true` from creation until [`stop`](Self::stop).
    pub fn is_synchronizing(&self) -> bool {
        self.synchronizing
    }

    /// Stop synchronizing; [`sync`](Self::sync) becomes a no-op (silx `stop`).
    pub fn stop(&mut self) -> Result<(), SyncAxesError> {
        if !self.synchronizing {
            return Err(SyncAxesError::NotSynchronizing);
        }
        self.synchronizing = false;
        Ok(())
    }

    /// Resume synchronizing and synchronize `plots` at once, the first plot
    /// being the reference (silx `start`).
    pub fn start(&mut self, plots: &mut [&mut Plot]) -> Result<(), SyncAxesError> {
        if self.synchronizing {
            return Err(SyncAxesError::AlreadySynchronizing);
        }
        self.synchronizing = true;
        self.reset();
        self.sync(plots);
        Ok(())
    }

    /// Reset the remembered state so the next [`sync`](Self::sync) call
    /// re-initializes from the first plot. Call this when replacing all plots.
    pub fn reset(&mut self) {
        self.prev_visible.clear();
        self.prev_center_x.clear();
        self.prev_center_y.clear();
        self.prev_x = None;
        self.prev_y = None;
        self.prev_x_scale = None;
        self.prev_y_scale = None;
        self.prev_x_inverted = None;
        self.prev_y_inverted = None;
    }

    /// Synchronize the enabled aspects across all `plots` for this frame.
    ///
    /// - If this is the first call (or after [`reset`](Self::reset)), each
    ///   aspect is copied from the first plot to all others (silx
    ///   `synchronize()` with the first axis as `mainAxis`, axis.py:238-241).
    /// - Otherwise, per aspect, the first plot whose current state differs
    ///   from the previously seen value is used as the source.
    /// - A no-op for empty slices or when nothing is enabled.
    ///
    /// The plots carry no pixel size or visibility here, so
    /// [`sync_zoom`](Self::sync_zoom) leaves them out; use
    /// [`sync_with`](Self::sync_with) for those.
    pub fn sync(&mut self, plots: &mut [&mut Plot]) {
        let mut targets: Vec<SyncPlot> = plots.iter_mut().map(|p| SyncPlot::new(p)).collect();
        self.sync_with(&mut targets);
    }

    /// [`sync`](Self::sync) for plots that report their pixel size and
    /// visibility (see [`SyncPlot`]).
    pub fn sync_with(&mut self, plots: &mut [SyncPlot]) {
        if self.synchronizing {
            self.run(plots, None);
        }
    }

    /// Push plot `main`'s state to all the others now, whatever was seen
    /// before (silx `synchronize(mainAxis)`). Works while stopped too.
    pub fn synchronize(&mut self, plots: &mut [&mut Plot], main: usize) {
        let mut targets: Vec<SyncPlot> = plots.iter_mut().map(|p| SyncPlot::new(p)).collect();
        self.run(&mut targets, Some(main));
    }

    fn run(&mut self, plots: &mut [SyncPlot], main: Option<usize>) {
        if plots.is_empty() {
            return;
        }

        // silx `__axisVisibilityChanged`: a plot that becomes visible is
        // brought back in line with the last reference plot.
        let visible: Vec<bool> = plots.iter().map(|p| p.visible).collect();
        let shown = self.filter_hidden_plots
            && main.is_none()
            && self.prev_visible.len() == visible.len()
            && visible
                .iter()
                .zip(&self.prev_visible)
                .any(|(&now, &before)| now && !before);
        self.prev_visible = visible;
        let main = if shown {
            Some(self.last_main.unwrap_or(0).min(plots.len() - 1))
        } else {
            main
        };
        // silx `__axesToUpdate`: hidden plots are neither updated nor used as
        // the source.
        let live: Vec<bool> = plots
            .iter()
            .map(|p| !self.filter_hidden_plots || p.visible)
            .collect();
        let mut source = None;

        if self.sync_x {
            let axis = Axis::X;
            if self.sync_center {
                let zoom = self.sync_zoom;
                source = sync_center(
                    plots,
                    &live,
                    main,
                    &mut self.prev_center_x,
                    zoom.then_some(axis),
                    axis,
                )
                .or(source);
            }
            if self.sync_limits {
                source = sync_aspect(
                    plots,
                    &live,
                    main,
                    &mut self.prev_x,
                    |p| (p.limits.0, p.limits.1),
                    |p, (x0, x1)| p.limits = (x0, x1, p.limits.2, p.limits.3),
                )
                .or(source);
            }
            if self.sync_scale {
                source = sync_aspect(
                    plots,
                    &live,
                    main,
                    &mut self.prev_x_scale,
                    |p| p.x_scale,
                    |p, s| p.x_scale = s,
                )
                .or(source);
            }
            if self.sync_direction {
                source = sync_aspect(
                    plots,
                    &live,
                    main,
                    &mut self.prev_x_inverted,
                    |p| p.x_inverted,
                    |p, v| p.x_inverted = v,
                )
                .or(source);
            }
        }

        if self.sync_y {
            let axis = Axis::Y;
            if self.sync_center {
                let zoom = self.sync_zoom;
                source = sync_center(
                    plots,
                    &live,
                    main,
                    &mut self.prev_center_y,
                    zoom.then_some(axis),
                    axis,
                )
                .or(source);
            }
            if self.sync_limits {
                source = sync_aspect(
                    plots,
                    &live,
                    main,
                    &mut self.prev_y,
                    |p| (p.limits.2, p.limits.3),
                    |p, (y0, y1)| p.limits = (p.limits.0, p.limits.1, y0, y1),
                )
                .or(source);
            }
            if self.sync_scale {
                source = sync_aspect(
                    plots,
                    &live,
                    main,
                    &mut self.prev_y_scale,
                    |p| p.y_scale,
                    |p, s| p.y_scale = s,
                )
                .or(source);
            }
            if self.sync_direction {
                source = sync_aspect(
                    plots,
                    &live,
                    main,
                    &mut self.prev_y_inverted,
                    |p| p.y_inverted,
                    |p, v| p.y_inverted = v,
                )
                .or(source);
            }
        }
        // silx `__lastMainAxis`: the plot a change came from, kept so a plot
        // shown later can be re-synchronized from it.
        if let Some(m) = main.or(source) {
            self.last_main = Some(m);
        }
    }
}

/// A plot handed to [`SyncAxes::sync_with`] with what silx reads from the
/// axis' plot widget: the plot area in pixels (`getPlotBoundsInPixels`) for
/// `syncZoom`, and `isVisible()` for `filterHiddenPlots`.
pub struct SyncPlot<'a> {
    /// The plot to synchronize.
    pub plot: &'a mut Plot,
    /// Plot area `(width, height)` in pixels; `None` when not laid out yet
    /// (treated as 0, which silx skips).
    pub pixel_size: Option<(f32, f32)>,
    /// Whether the plot is currently shown. Default `true`.
    pub visible: bool,
}

impl<'a> SyncPlot<'a> {
    /// A visible plot with unknown pixel size.
    pub fn new(plot: &'a mut Plot) -> Self {
        Self {
            plot,
            pixel_size: None,
            visible: true,
        }
    }

    /// With its plot area in pixels.
    pub fn with_pixel_size(mut self, width: f32, height: f32) -> Self {
        self.pixel_size = Some((width, height));
        self
    }

    /// With its visibility.
    pub fn with_visible(mut self, visible: bool) -> Self {
        self.visible = visible;
        self
    }

    fn pixel_range(&self, axis: Axis) -> f64 {
        self.pixel_size.map_or(0.0, |(w, h)| match axis {
            Axis::X => w as f64,
            Axis::Y => h as f64,
        })
    }

    fn limits(&self, axis: Axis) -> (f64, f64) {
        let l = self.plot.limits;
        match axis {
            Axis::X => (l.0, l.1),
            Axis::Y => (l.2, l.3),
        }
    }

    fn set_limits(&mut self, axis: Axis, (a, b): (f64, f64)) {
        let l = self.plot.limits;
        self.plot.limits = match axis {
            Axis::X => (a, b, l.2, l.3),
            Axis::Y => (l.0, l.1, a, b),
        };
    }

    fn scale(&self, axis: Axis) -> Scale {
        match axis {
            Axis::X => self.plot.x_scale,
            Axis::Y => self.plot.y_scale,
        }
    }
}

#[derive(Clone, Copy)]
enum Axis {
    X,
    Y,
}

/// One aspect's per-frame sync: pick the source (the first plot whose
/// state differs from `prev`, or the first plot when `prev` is unset), write
/// it to every live plot, and remember it. Returns the source plot.
fn sync_aspect<T: Copy + PartialEq>(
    plots: &mut [SyncPlot],
    live: &[bool],
    main: Option<usize>,
    prev: &mut Option<T>,
    get: impl Fn(&Plot) -> T,
    mut set: impl FnMut(&mut Plot, T),
) -> Option<usize> {
    let source = match (main, *prev) {
        (Some(m), _) => Some(m),
        (None, None) => Some(0),
        (None, Some(p)) => (0..plots.len()).find(|&i| get(plots[i].plot) != p),
    }?;
    let value = get(plots[source].plot);
    for (i, plot) in plots.iter_mut().enumerate() {
        if live[i] {
            set(plot.plot, value);
        }
    }
    *prev = Some(value);
    Some(source)
}

/// Center sync of one axis kind (silx `__axisCenterChanged`): the source is
/// the plot forced by `main`, else the first one whose limits differ from
/// its own last-seen ones (the first plot on the first call); every other live
/// plot is moved so its center matches, keeping its own range. With `zoom`
/// (silx `__axisCenterAndZoomChanged`) the others instead take the source's
/// size per pixel, so they show the same data per pixel; a plot without a
/// pixel size is skipped, as silx skips a source of 0 pixels. A non-linear
/// source scale is not synchronized (silx raises `NotImplementedError`).
fn sync_center(
    plots: &mut [SyncPlot],
    live: &[bool],
    main: Option<usize>,
    prev: &mut Vec<(f64, f64)>,
    zoom: Option<Axis>,
    axis: Axis,
) -> Option<usize> {
    let source = match main {
        Some(m) => Some(m),
        None if prev.len() != plots.len() => Some(0),
        None => (0..plots.len()).find(|&i| plots[i].limits(axis) != prev[i]),
    };
    let source = source?;
    if plots[source].scale(axis) == Scale::Linear {
        let (lo, hi) = plots[source].limits(axis);
        let center = (lo + hi) * 0.5;
        let source_pixels = plots[source].pixel_range(axis);
        let pixel_size = (hi - lo) / source_pixels;
        if zoom.is_none() || source_pixels != 0.0 {
            for (i, plot) in plots.iter_mut().enumerate() {
                if i == source || !live[i] {
                    continue;
                }
                let half = if zoom.is_some() {
                    let pixels = plot.pixel_range(axis);
                    if pixels == 0.0 {
                        continue;
                    }
                    pixels * 0.5 * pixel_size
                } else {
                    let (a, b) = plot.limits(axis);
                    (b - a) * 0.5
                };
                let (a, b) = (center - half, center + half);
                plot.set_limits(axis, if a > b { (b, a) } else { (a, b) });
            }
        }
    }
    *prev = plots.iter().map(|p| p.limits(axis)).collect();
    Some(source)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plot_with_limits(x0: f64, x1: f64, y0: f64, y1: f64) -> Plot {
        let mut p = Plot::new(0);
        p.limits = (x0, x1, y0, y1);
        p
    }

    #[test]
    fn first_call_copies_first_plot_to_all() {
        let mut sync = SyncAxes::new();
        let mut a = plot_with_limits(0.0, 5.0, -1.0, 1.0);
        let mut b = plot_with_limits(0.0, 1.0, 0.0, 10.0); // different limits
        sync.sync(&mut [&mut a, &mut b]);
        // b should now match a's limits
        assert_eq!(b.limits, (0.0, 5.0, -1.0, 1.0));
        assert_eq!(a.limits, (0.0, 5.0, -1.0, 1.0));
    }

    #[test]
    fn changed_plot_propagates_to_others() {
        let mut sync = SyncAxes::new();
        let mut a = plot_with_limits(0.0, 5.0, -1.0, 1.0);
        let mut b = plot_with_limits(0.0, 5.0, -1.0, 1.0);
        // Frame 1: initialize
        sync.sync(&mut [&mut a, &mut b]);

        // Frame 2: a pans to [1, 6]
        a.limits = (1.0, 6.0, -1.0, 1.0);
        sync.sync(&mut [&mut a, &mut b]);
        assert_eq!(b.limits.0, 1.0);
        assert_eq!(b.limits.1, 6.0);
    }

    #[test]
    fn sync_x_only_leaves_y_independent() {
        let mut sync = SyncAxes::new().with_sync_y(false);
        let mut a = plot_with_limits(0.0, 5.0, -1.0, 1.0);
        let mut b = plot_with_limits(0.0, 1.0, -2.0, 2.0);
        sync.sync(&mut [&mut a, &mut b]);
        // X synced; Y not changed
        assert_eq!(b.limits.0, 0.0); // b x → 0.0 (from a)
        assert_eq!(b.limits.1, 5.0);
        assert_eq!(b.limits.2, -2.0); // b y unchanged
        assert_eq!(b.limits.3, 2.0);
    }

    #[test]
    fn sync_y_only_leaves_x_independent() {
        let mut sync = SyncAxes::new().with_sync_x(false);
        let mut a = plot_with_limits(0.0, 5.0, -1.0, 1.0);
        let mut b = plot_with_limits(10.0, 20.0, -1.0, 1.0);
        sync.sync(&mut [&mut a, &mut b]);
        // Y synced; X not changed
        assert_eq!(b.limits.0, 10.0); // b x unchanged
        assert_eq!(b.limits.2, -1.0); // b y → from a (already same)
    }

    #[test]
    fn reset_reinitializes_from_first_plot() {
        let mut sync = SyncAxes::new();
        let mut a = plot_with_limits(0.0, 5.0, -1.0, 1.0);
        let mut b = plot_with_limits(0.0, 5.0, -1.0, 1.0);
        sync.sync(&mut [&mut a, &mut b]);

        // Reset and replace with new limits
        sync.reset();
        a.limits = (100.0, 200.0, 50.0, 60.0);
        b.limits = (0.0, 1.0, 0.0, 1.0);
        sync.sync(&mut [&mut a, &mut b]);
        assert_eq!(b.limits, (100.0, 200.0, 50.0, 60.0));
    }

    #[test]
    fn empty_slice_is_noop() {
        let mut sync = SyncAxes::new();
        sync.sync(&mut []); // must not panic
    }

    #[test]
    fn scale_syncs_by_default_like_silx() {
        // silx SyncAxes(..., syncScale=True) by default (axis.py:57-66):
        // toggling one plot's axis scale propagates to the others.
        let mut sync = SyncAxes::new();
        let mut a = plot_with_limits(0.0, 5.0, -1.0, 1.0);
        let mut b = plot_with_limits(0.0, 5.0, -1.0, 1.0);
        sync.sync(&mut [&mut a, &mut b]); // initialize

        a.x_scale = Scale::Log10;
        a.y_scale = Scale::Log10;
        sync.sync(&mut [&mut a, &mut b]);
        assert_eq!(b.x_scale, Scale::Log10);
        assert_eq!(b.y_scale, Scale::Log10);
    }

    #[test]
    fn direction_syncs_by_default_like_silx() {
        // silx syncDirection=True by default: sigInvertedChanged propagates
        // (axis.py:165-171).
        let mut sync = SyncAxes::new();
        let mut a = plot_with_limits(0.0, 5.0, -1.0, 1.0);
        let mut b = plot_with_limits(0.0, 5.0, -1.0, 1.0);
        sync.sync(&mut [&mut a, &mut b]); // initialize

        a.y_inverted = true;
        sync.sync(&mut [&mut a, &mut b]);
        assert!(b.y_inverted);
        assert!(!b.x_inverted, "the untouched direction stays put");
    }

    #[test]
    fn first_call_pushes_scale_and_direction_from_first_plot() {
        // silx synchronize() pushes scale and inverted state from the main
        // axis too (axis.py:238-241).
        let mut sync = SyncAxes::new();
        let mut a = plot_with_limits(0.0, 5.0, -1.0, 1.0);
        a.x_scale = Scale::Log10;
        a.x_inverted = true;
        let mut b = plot_with_limits(0.0, 5.0, -1.0, 1.0);
        sync.sync(&mut [&mut a, &mut b]);
        assert_eq!(b.x_scale, Scale::Log10);
        assert!(b.x_inverted);
    }

    #[test]
    fn aspect_flags_gate_scale_and_direction_independently() {
        // syncScale=False leaves scales independent while limits still sync;
        // syncDirection=False likewise (the silx constructor flags).
        let mut sync = SyncAxes::new()
            .with_sync_scale(false)
            .with_sync_direction(false);
        let mut a = plot_with_limits(0.0, 5.0, -1.0, 1.0);
        let mut b = plot_with_limits(0.0, 5.0, -1.0, 1.0);
        sync.sync(&mut [&mut a, &mut b]); // initialize

        a.x_scale = Scale::Log10;
        a.x_inverted = true;
        a.limits = (1.0, 6.0, -1.0, 1.0);
        sync.sync(&mut [&mut a, &mut b]);
        assert_eq!(b.x_scale, Scale::Linear, "scale must stay independent");
        assert!(!b.x_inverted, "direction must stay independent");
        assert_eq!(b.limits.0, 1.0, "limits still sync");
    }

    #[test]
    fn unlinked_axis_syncs_no_aspect() {
        // sync_x=false unlinks the X axes entirely: neither X limits nor X
        // scale/direction propagate, while Y aspects still do.
        let mut sync = SyncAxes::new().with_sync_x(false);
        let mut a = plot_with_limits(0.0, 5.0, -1.0, 1.0);
        let mut b = plot_with_limits(0.0, 5.0, -1.0, 1.0);
        sync.sync(&mut [&mut a, &mut b]); // initialize

        a.x_scale = Scale::Log10;
        a.x_inverted = true;
        a.y_scale = Scale::Log10;
        sync.sync(&mut [&mut a, &mut b]);
        assert_eq!(b.x_scale, Scale::Linear);
        assert!(!b.x_inverted);
        assert_eq!(b.y_scale, Scale::Log10);
    }

    // silx stop()/start()/isSynchronizing() (axis.py:107-123, 213-221).
    #[test]
    fn stopped_sync_leaves_plots_independent_until_started() {
        let mut sync = SyncAxes::new();
        assert!(sync.is_synchronizing());
        let mut a = plot_with_limits(0.0, 5.0, -1.0, 1.0);
        let mut b = plot_with_limits(0.0, 5.0, -1.0, 1.0);
        sync.sync(&mut [&mut a, &mut b]);

        sync.stop().unwrap();
        assert!(!sync.is_synchronizing());
        a.limits = (1.0, 6.0, -1.0, 1.0);
        sync.sync(&mut [&mut a, &mut b]);
        assert_eq!(b.limits, (0.0, 5.0, -1.0, 1.0), "stopped: no propagation");

        // start() synchronizes at once, with the first plot as reference.
        sync.start(&mut [&mut a, &mut b]).unwrap();
        assert!(sync.is_synchronizing());
        assert_eq!(b.limits, (1.0, 6.0, -1.0, 1.0));
    }

    // silx raises RuntimeError on start() while running / stop() while stopped.
    #[test]
    fn start_and_stop_refuse_a_repeated_transition() {
        let mut sync = SyncAxes::new();
        assert!(sync.start(&mut []).is_err());
        sync.stop().unwrap();
        assert!(sync.stop().is_err());
    }

    // silx SyncAxes.synchronize(mainAxis): push the given axis' state to all
    // the others, whichever plot it is (axis.py:224-241).
    #[test]
    fn synchronize_takes_the_given_main_plot_as_reference() {
        let mut sync = SyncAxes::new();
        let mut a = plot_with_limits(0.0, 5.0, -1.0, 1.0);
        let mut b = plot_with_limits(10.0, 20.0, 3.0, 4.0);
        b.x_scale = Scale::Log10;
        sync.synchronize(&mut [&mut a, &mut b], 1);
        assert_eq!(a.limits, (10.0, 20.0, 3.0, 4.0));
        assert_eq!(a.x_scale, Scale::Log10);
    }

    // silx syncCenter=True (axis.py:299-310, 335-343): the changed axis' center
    // is applied to the others, each keeping its own range. Linear scale.
    #[test]
    fn sync_center_moves_others_keeping_their_own_range() {
        let mut sync = SyncAxes::new()
            .with_sync_limits(false)
            .with_sync_center(true);
        let mut a = plot_with_limits(0.0, 10.0, 0.0, 1.0);
        let mut b = plot_with_limits(0.0, 2.0, 0.0, 1.0);
        sync.sync(&mut [&mut a, &mut b]); // initialize: a is the reference
        assert_eq!(b.limits.0, 4.0); // center 5, own width 2 -> [4, 6]
        assert_eq!(b.limits.1, 6.0);

        a.limits = (10.0, 20.0, 0.0, 1.0); // center 15
        sync.sync(&mut [&mut a, &mut b]);
        assert_eq!((b.limits.0, b.limits.1), (14.0, 16.0));
        assert_eq!((a.limits.0, a.limits.1), (10.0, 20.0));

        // b panned: a follows with its own width 10 (center 3 -> [-2, 8]).
        b.limits = (2.0, 4.0, 0.0, 1.0);
        sync.sync(&mut [&mut a, &mut b]);
        assert_eq!((a.limits.0, a.limits.1), (-2.0, 8.0));
    }

    // silx asserts syncLimits and syncCenter are exclusive (axis.py:80-83).
    #[test]
    fn sync_center_and_sync_limits_are_exclusive() {
        let s = SyncAxes::new().with_sync_center(true);
        assert!(s.sync_center && !s.sync_limits);
        let s = s.with_sync_limits(true);
        assert!(s.sync_limits && !s.sync_center);
    }

    // silx syncCenter + syncZoom (axis.py:312-326): the others take the
    // source's data-per-pixel and its center, whatever their own range.
    #[test]
    fn sync_zoom_gives_every_plot_the_source_size_per_pixel() {
        let mut sync = SyncAxes::new().with_sync_center(true).with_sync_zoom(true);
        let mut a = plot_with_limits(0.0, 10.0, 0.0, 1.0);
        let mut b = plot_with_limits(0.0, 2.0, 0.0, 1.0);
        let frame = |sync: &mut SyncAxes, a: &mut Plot, b: &mut Plot| {
            sync.sync_with(&mut [
                SyncPlot::new(a).with_pixel_size(100.0, 50.0),
                SyncPlot::new(b).with_pixel_size(400.0, 50.0),
            ]);
        };
        frame(&mut sync, &mut a, &mut b);
        // a: 10 units / 100 px = 0.1 per px; b has 400 px -> 40 units wide.
        assert_eq!((b.limits.0, b.limits.1), (-15.0, 25.0));
        assert_eq!((a.limits.0, a.limits.1), (0.0, 10.0));

        // Zooming b to 20 units over 400 px (0.05 per px) gives a 5 units.
        b.limits = (0.0, 20.0, 0.0, 1.0);
        frame(&mut sync, &mut a, &mut b);
        assert_eq!((a.limits.0, a.limits.1), (7.5, 12.5));
    }

    // silx raises on a source of 0 pixels and does nothing (axis.py:318-319).
    #[test]
    fn sync_zoom_without_pixel_size_leaves_the_plots_alone() {
        let mut sync = SyncAxes::new().with_sync_center(true).with_sync_zoom(true);
        let mut a = plot_with_limits(0.0, 10.0, 0.0, 1.0);
        let mut b = plot_with_limits(0.0, 2.0, 0.0, 1.0);
        sync.sync(&mut [&mut a, &mut b]);
        assert_eq!((b.limits.0, b.limits.1), (0.0, 2.0));
    }

    #[test]
    fn sync_zoom_and_sync_limits_are_exclusive() {
        let s = SyncAxes::new().with_sync_zoom(true);
        assert!(s.sync_zoom && !s.sync_limits);
        let s = s.with_sync_limits(true);
        assert!(s.sync_limits && !s.sync_zoom);
    }

    // silx filterHiddenPlots (axis.py:268-273): hidden plots are not updated.
    #[test]
    fn hidden_plots_are_not_updated_when_filtering() {
        let mut sync = SyncAxes::new().with_filter_hidden_plots(true);
        let mut a = plot_with_limits(0.0, 5.0, 0.0, 1.0);
        let mut b = plot_with_limits(0.0, 1.0, 0.0, 1.0);
        sync.sync_with(&mut [
            SyncPlot::new(&mut a),
            SyncPlot::new(&mut b).with_visible(false),
        ]);
        assert_eq!(b.limits, (0.0, 1.0, 0.0, 1.0));
    }

    // silx __axisVisibilityChanged (axis.py:275-286): a plot shown again is
    // synchronized from the last reference plot.
    #[test]
    fn a_plot_shown_again_catches_up_with_the_last_changed_plot() {
        let mut sync = SyncAxes::new().with_filter_hidden_plots(true);
        let mut a = plot_with_limits(0.0, 5.0, 0.0, 1.0);
        let mut b = plot_with_limits(0.0, 5.0, 0.0, 1.0);
        let frame = |sync: &mut SyncAxes, a: &mut Plot, b: &mut Plot, b_visible| {
            sync.sync_with(&mut [SyncPlot::new(a), SyncPlot::new(b).with_visible(b_visible)]);
        };
        frame(&mut sync, &mut a, &mut b, true);
        a.limits = (1.0, 2.0, 0.0, 1.0);
        frame(&mut sync, &mut a, &mut b, false);
        assert_eq!(b.limits.0, 0.0); // hidden: untouched
        frame(&mut sync, &mut a, &mut b, true);
        assert_eq!((b.limits.0, b.limits.1), (1.0, 2.0));
    }

    // silx `__axesToUpdate` filters only the plots to update: a hidden plot
    // whose limits changed still drives the others.
    #[test]
    fn a_hidden_plot_still_drives_the_others() {
        let mut sync = SyncAxes::new().with_filter_hidden_plots(true);
        let mut a = plot_with_limits(0.0, 5.0, 0.0, 1.0);
        let mut b = plot_with_limits(0.0, 5.0, 0.0, 1.0);
        sync.sync_with(&mut [SyncPlot::new(&mut a), SyncPlot::new(&mut b)]);
        b.limits = (3.0, 4.0, 0.0, 1.0);
        sync.sync_with(&mut [
            SyncPlot::new(&mut a),
            SyncPlot::new(&mut b).with_visible(false),
        ]);
        assert_eq!((a.limits.0, a.limits.1), (3.0, 4.0));
    }
}
