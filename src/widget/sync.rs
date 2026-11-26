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
    synchronizing: bool,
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
    pub fn sync(&mut self, plots: &mut [&mut Plot]) {
        if self.synchronizing {
            self.run(plots, None);
        }
    }

    /// Push plot `main`'s state to all the others now, whatever was seen
    /// before (silx `synchronize(mainAxis)`). Works while stopped too.
    pub fn synchronize(&mut self, plots: &mut [&mut Plot], main: usize) {
        self.run(plots, Some(main));
    }

    fn run(&mut self, plots: &mut [&mut Plot], main: Option<usize>) {
        if plots.is_empty() {
            return;
        }

        if self.sync_x {
            if self.sync_center {
                sync_center(
                    plots,
                    main,
                    &mut self.prev_center_x,
                    |p| (p.limits.0, p.limits.1),
                    |p| p.x_scale,
                    |p, (x0, x1)| p.limits = (x0, x1, p.limits.2, p.limits.3),
                );
            }
            if self.sync_limits {
                sync_aspect(
                    plots,
                    main,
                    &mut self.prev_x,
                    |p| (p.limits.0, p.limits.1),
                    |p, (x0, x1)| p.limits = (x0, x1, p.limits.2, p.limits.3),
                );
            }
            if self.sync_scale {
                sync_aspect(
                    plots,
                    main,
                    &mut self.prev_x_scale,
                    |p| p.x_scale,
                    |p, s| {
                        p.x_scale = s;
                    },
                );
            }
            if self.sync_direction {
                sync_aspect(
                    plots,
                    main,
                    &mut self.prev_x_inverted,
                    |p| p.x_inverted,
                    |p, v| p.x_inverted = v,
                );
            }
        }

        if self.sync_y {
            if self.sync_center {
                sync_center(
                    plots,
                    main,
                    &mut self.prev_center_y,
                    |p| (p.limits.2, p.limits.3),
                    |p| p.y_scale,
                    |p, (y0, y1)| p.limits = (p.limits.0, p.limits.1, y0, y1),
                );
            }
            if self.sync_limits {
                sync_aspect(
                    plots,
                    main,
                    &mut self.prev_y,
                    |p| (p.limits.2, p.limits.3),
                    |p, (y0, y1)| p.limits = (p.limits.0, p.limits.1, y0, y1),
                );
            }
            if self.sync_scale {
                sync_aspect(
                    plots,
                    main,
                    &mut self.prev_y_scale,
                    |p| p.y_scale,
                    |p, s| {
                        p.y_scale = s;
                    },
                );
            }
            if self.sync_direction {
                sync_aspect(
                    plots,
                    main,
                    &mut self.prev_y_inverted,
                    |p| p.y_inverted,
                    |p, v| p.y_inverted = v,
                );
            }
        }
    }
}

/// One aspect's per-frame sync: pick the source (the first plot whose state
/// differs from `prev`, or the first plot when `prev` is unset), write it to
/// every plot, and remember it.
fn sync_aspect<T: Copy + PartialEq>(
    plots: &mut [&mut Plot],
    main: Option<usize>,
    prev: &mut Option<T>,
    get: impl Fn(&Plot) -> T,
    mut set: impl FnMut(&mut Plot, T),
) {
    let source = match (main, *prev) {
        (Some(m), _) => Some(get(plots[m])),
        (None, None) => Some(get(plots[0])),
        (None, Some(p)) => plots.iter().map(|plot| get(plot)).find(|&v| v != p),
    };
    if let Some(value) = source {
        for plot in plots.iter_mut() {
            set(plot, value);
        }
        *prev = Some(value);
    }
}

/// Center sync of one axis kind (silx `__axisCenterChanged`): the source is
/// the plot forced by `main`, else the first whose limits differ from its own
/// last-seen ones (the first plot on the first call); every other plot is
/// moved so its center matches, keeping its own range. A non-linear source
/// scale is not synchronized (silx raises `NotImplementedError`).
fn sync_center(
    plots: &mut [&mut Plot],
    main: Option<usize>,
    prev: &mut Vec<(f64, f64)>,
    get: impl Fn(&Plot) -> (f64, f64),
    scale: impl Fn(&Plot) -> Scale,
    mut set: impl FnMut(&mut Plot, (f64, f64)),
) {
    let source = match main {
        Some(m) => Some(m),
        None if prev.len() != plots.len() => Some(0),
        None => (0..plots.len()).find(|&i| get(plots[i]) != prev[i]),
    };
    let Some(source) = source else { return };
    if scale(plots[source]) == Scale::Linear {
        let (lo, hi) = get(plots[source]);
        let center = (lo + hi) * 0.5;
        for (i, plot) in plots.iter_mut().enumerate() {
            if i == source {
                continue;
            }
            let (a, b) = get(plot);
            let half = (b - a) * 0.5;
            let (a, b) = (center - half, center + half);
            set(plot, if a > b { (b, a) } else { (a, b) });
        }
    }
    *prev = plots.iter().map(|p| get(p)).collect();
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
}
