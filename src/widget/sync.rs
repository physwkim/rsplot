//! Axis synchronization across multiple plots (silx `SyncAxes`).
//!
//! In egui's immediate mode the sync is a per-frame call: detect which plot
//! changed an axis aspect since the previous frame, then propagate that
//! aspect to the other linked plots.

use crate::core::plot::{AxisSignal, Plot, PlotId};
use crate::core::transform::{KeepDim, Scale, clamp_axis_limits};

/// `start`/`stop` called in the wrong state (silx raises `RuntimeError`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SyncAxesError {
    /// [`SyncAxes::start`] while already synchronizing.
    AlreadySynchronizing,
    /// [`SyncAxes::stop`] while not synchronizing.
    NotSynchronizing,
    /// `syncCenter`/`syncZoom` over an axis with a non-linear scale (silx
    /// raises `NotImplementedError("Log scale not implemented")`).
    LogScaleNotImplemented,
    /// `syncZoom` without `syncCenter` (silx raises `NotImplementedError`
    /// when connecting the axes).
    ZoomWithoutCenterNotImplemented,
    /// [`SyncAxes::add_axis`] or [`SyncAxes::remove_axis`] on a group built
    /// without [`SyncAxes::with_axes`], which links every plot given.
    NoAxisList,
    /// [`SyncAxes::remove_axis`] of an axis that is not a member (silx raises
    /// `ValueError`).
    NotAMember,
}

/// One axis of a plot in a [`SyncAxes`] group (silx passes `Axis` objects).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SyncAxis {
    /// The X axis.
    X,
    /// The left Y axis.
    Y,
    /// The right Y axis: its own limits, the left axis' scale and direction
    /// (silx `YRightAxis`). Linked only as a [`SyncAxes::with_axes`] member.
    Y2,
}

/// A member of a [`SyncAxes`] group: the axis `axis` of the plot whose
/// [`Plot::id`] is `plot`. While that plot is not in the slice given to
/// [`SyncAxes::sync`], the member is left out, as silx drops a dead axis.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AxisRef {
    /// Id of the plot.
    pub plot: PlotId,
    /// Which of its axes.
    pub axis: SyncAxis,
}

impl AxisRef {
    /// Axis `axis` of the plot with id `plot`.
    pub fn new(plot: PlotId, axis: SyncAxis) -> Self {
        Self { plot, axis }
    }
}

/// A group member found in the slice being synchronized.
#[derive(Clone, Copy, Debug)]
struct Member {
    /// Index of the plot in that slice.
    plot: usize,
    axis: SyncAxis,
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
/// state differs from what the last call left it with is taken as the
/// *source*; all other plots are updated to match.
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
    /// `syncZoom`). Needs [`Self::sync_center`]; alone,
    /// synchronizing returns [`SyncAxesError::ZoomWithoutCenterNotImplemented`],
    /// as silx raises `NotImplementedError`. Exclusive with
    /// [`Self::sync_limits`]. Default `false`.
    pub sync_zoom: bool,
    /// Leave hidden plots out of the synchronization (silx
    /// `filterHiddenPlots`); a plot shown again is re-synchronized from the
    /// plot its axis was last changed on. Default `false`.
    pub filter_hidden_plots: bool,
    /// Explicit members (silx's `axes` list, any mix of plots and axis kinds);
    /// `None` links all plots' X and/or Y per [`Self::sync_x`]/[`Self::sync_y`].
    axes: Option<Vec<AxisRef>>,
    synchronizing: bool,
    /// Last-seen state per group (see [`Self::groups`]).
    state: Vec<GroupState>,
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
            axes: None,
            synchronizing: true,
            state: Vec::new(),
        }
    }
}

impl SyncAxes {
    /// Create a new `SyncAxes` that synchronizes everything on both axes
    /// (the silx default).
    pub fn new() -> Self {
        Self::default()
    }

    /// Synchronize exactly these axes, as silx's `SyncAxes(axes)`: any mix of
    /// plots and axis kinds (one plot's X with another's Y). Replaces the
    /// per-plot [`sync_x`](Self::sync_x)/[`sync_y`](Self::sync_y) linking.
    pub fn with_axes(mut self, axes: impl IntoIterator<Item = AxisRef>) -> Self {
        self.axes = Some(axes.into_iter().collect());
        self
    }

    /// Add a member to the [`with_axes`](Self::with_axes) list; the next
    /// [`sync`](Self::sync) brings it in line with the first one (silx
    /// `addAxis`).
    pub fn add_axis(&mut self, axis: AxisRef) -> Result<(), SyncAxesError> {
        let axes = self.axes.as_mut().ok_or(SyncAxesError::NoAxisList)?;
        axes.push(axis);
        Ok(())
    }

    /// Take a member out of the [`with_axes`](Self::with_axes) list; it keeps
    /// its state (silx `removeAxis`).
    pub fn remove_axis(&mut self, axis: AxisRef) -> Result<(), SyncAxesError> {
        let axes = self.axes.as_mut().ok_or(SyncAxesError::NoAxisList)?;
        let k = axes
            .iter()
            .position(|&member| member == axis)
            .ok_or(SyncAxesError::NotAMember)?;
        axes.remove(k);
        Ok(())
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
        self.sync(plots)
    }

    /// Reset the remembered state so the next [`sync`](Self::sync) call
    /// re-initializes from the first plot. Call this when replacing plots by
    /// others of the same ids.
    pub fn reset(&mut self) {
        self.state.clear();
    }

    /// Synchronize the enabled aspects across all `plots` for this frame.
    ///
    /// - On the first call, after [`reset`](Self::reset) and when a plot has
    ///   been added, each aspect is copied from the first plot to all others
    ///   (silx `synchronize()` with the first axis as `mainAxis`,
    ///   axis.py:238-241; `addAxis` calls it). Add plots after the first one.
    ///   Plots are told apart by [`Plot::id`], so one may be removed from the
    ///   slice without disturbing the others.
    /// - Otherwise, per aspect, the first plot whose current state differs
    ///   from its own previously seen one is used as the source.
    /// - A no-op for empty slices or when nothing is enabled.
    ///
    /// The plots carry no pixel size or visibility here, so
    /// [`sync_zoom`](Self::sync_zoom) leaves them out; use
    /// [`sync_with`](Self::sync_with) for those.
    pub fn sync(&mut self, plots: &mut [&mut Plot]) -> Result<(), SyncAxesError> {
        let mut targets: Vec<SyncPlot> = plots.iter_mut().map(|p| SyncPlot::new(p)).collect();
        self.sync_with(&mut targets)
    }

    /// [`sync`](Self::sync) for plots that report their pixel size and
    /// visibility (see [`SyncPlot`]).
    pub fn sync_with(&mut self, plots: &mut [SyncPlot]) -> Result<(), SyncAxesError> {
        if self.synchronizing {
            self.run(plots, None)?;
        }
        Ok(())
    }

    /// Push plot `main`'s state to all the others now, whatever was seen
    /// before (silx `synchronize(mainAxis)`). Works while stopped too.
    pub fn synchronize(
        &mut self,
        plots: &mut [&mut Plot],
        main: usize,
    ) -> Result<(), SyncAxesError> {
        let mut targets: Vec<SyncPlot> = plots.iter_mut().map(|p| SyncPlot::new(p)).collect();
        self.run(&mut targets, Some(main))
    }

    /// The synchronized groups: the explicit member list as one group (silx
    /// `SyncAxes(axes)`), else all plots' X and/or Y as one group each.
    fn groups(&self, plots: &[SyncPlot]) -> Vec<Vec<Member>> {
        if let Some(axes) = &self.axes {
            let find = |r: &AxisRef| {
                let plot = plots.iter().position(|p| p.plot.id == r.plot)?;
                Some(Member { plot, axis: r.axis })
            };
            return vec![axes.iter().filter_map(find).collect()];
        }
        let mut groups = Vec::new();
        for (on, axis) in [(self.sync_x, SyncAxis::X), (self.sync_y, SyncAxis::Y)] {
            if on {
                groups.push((0..plots.len()).map(|plot| Member { plot, axis }).collect());
            }
        }
        groups
    }

    fn run(&mut self, plots: &mut [SyncPlot], main: Option<usize>) -> Result<(), SyncAxesError> {
        if self.sync_zoom && !self.sync_center {
            return Err(SyncAxesError::ZoomWithoutCenterNotImplemented);
        }
        if plots.is_empty() {
            return Ok(());
        }

        // silx `__axesToUpdate`: hidden plots are not updated, though a change
        // on one still drives the others.
        let live: Vec<bool> = plots
            .iter()
            .map(|p| !self.filter_hidden_plots || p.visible)
            .collect();
        let groups = self.groups(plots);
        self.state.resize_with(groups.len(), GroupState::default);
        let keys = |plots: &[SyncPlot], members: &[Member]| -> Vec<MemberKey> {
            members
                .iter()
                .map(|m| (plots[m.plot].plot.id, m.axis))
                .collect()
        };
        let observe = |plots: &[SyncPlot], members: &[Member]| -> Vec<AxisState> {
            members
                .iter()
                .map(|m| plots[m.plot].state(m.axis))
                .collect()
        };
        // All taken before any write: what one group does to a plot (its
        // aspect ratio, say) is not a change to propagate in another.
        let before: Vec<_> = groups.iter().map(|g| observe(plots, g)).collect();
        for ((members, state), now) in groups.iter().zip(&mut self.state).zip(&before) {
            let keys = keys(plots, members);
            let seen: Vec<_> = state
                .recall(&keys)
                .into_iter()
                .zip(now)
                .map(|(seen, now)| seen.map(|seen| now.without_unsignalled(seen)))
                .collect();
            let frame = (now.as_slice(), seen.as_slice());
            // A forced source counts only inside a group it belongs to.
            let main =
                main.and_then(|m| members.iter().position(|r| r.plot == m))
                    // silx `addAxis`: a new member is brought in line with the
                    // first.
                    .or_else(|| seen.iter().any(Option::is_none).then_some(0))
                    // silx `__axisVisibilityChanged`: a plot that becomes visible
                    // is brought back in line with the last reference one.
                    .or_else(|| {
                        let shown = now.iter().zip(&seen).any(|(now, seen)| {
                            now.visible && seen.is_some_and(|seen| !seen.visible)
                        });
                        (self.filter_hidden_plots && shown).then(|| {
                            let last = keys.iter().position(|&key| Some(key) == state.last_main);
                            last.unwrap_or(0)
                        })
                    });
            let scales = |plots: &mut [SyncPlot]| {
                let get = |s: &AxisState| s.scale;
                let set = |p: &mut SyncPlot, a, v| p.set_scale(a, v);
                sync_aspect(plots, &live, members, main, frame, get, set)
            };
            // silx `synchronize` writes the limits, then the scale. A change
            // instead reaches the others as it is signalled, and the limits
            // set after `setScale(linear)` must not meet a log axis.
            let scale_first = main.is_none();
            let mut found = None;
            if self.sync_scale && scale_first {
                found = scales(plots);
            }
            if self.sync_center {
                let zoom = self.sync_zoom;
                let waiting = || {
                    keys.iter()
                        .position(|&key| Some(key) == state.unsized_source)
                };
                let source = main
                    .or_else(|| source_of(None, now, &seen, |s| s.limits))
                    .or_else(waiting);
                found = sync_center(plots, &live, members, source, frame, zoom)?.or(found);
                state.unsized_source = source
                    .filter(|&k| zoom && plots[members[k].plot].pixel_range(members[k].axis) == 0.0)
                    .map(|k| keys[k]);
            }
            if self.sync_limits {
                found = sync_aspect(
                    plots,
                    &live,
                    members,
                    main,
                    frame,
                    |s| s.limits,
                    |p, a, v| p.set_limits(a, v),
                )
                .or(found);
            }
            if self.sync_scale && !scale_first {
                found = scales(plots).or(found);
            }
            if self.sync_direction {
                found = sync_aspect(
                    plots,
                    &live,
                    members,
                    main,
                    frame,
                    |s| s.inverted,
                    |p, a, v| p.set_inverted(a, v),
                )
                .or(found);
            }
            if let Some(k) = main.or(found) {
                state.last_main = Some(keys[k]);
            }
        }
        // Read back after every write, so that what a follower made of a value
        // stays its own.
        for (members, state) in groups.iter().zip(&mut self.state) {
            state.seen = keys(plots, members)
                .into_iter()
                .zip(observe(plots, members))
                .collect();
        }
        Ok(())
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

    fn pixel_range(&self, axis: SyncAxis) -> f64 {
        self.pixel_size.map_or(0.0, |(w, h)| match axis {
            SyncAxis::X => w as f64,
            SyncAxis::Y | SyncAxis::Y2 => h as f64,
        })
    }

    fn state(&self, axis: SyncAxis) -> AxisState {
        AxisState {
            limits: self.limits(axis),
            scale: self.scale(axis),
            inverted: self.inverted(axis),
            visible: self.visible,
            signal: self.plot.signals[match axis {
                SyncAxis::X => 0,
                SyncAxis::Y => 1,
                SyncAxis::Y2 => 2,
            }],
        }
    }

    fn limits(&self, axis: SyncAxis) -> (f64, f64) {
        let l = self.plot.limits;
        match axis {
            SyncAxis::X => (l.0, l.1),
            SyncAxis::Y => (l.2, l.3),
            SyncAxis::Y2 => self.plot.y2,
        }
    }

    /// silx `Axis.setLimits`: checked against the plot's own scale, pinned
    /// under its aspect lock, and not bound by its view constraints.
    fn set_limits(&mut self, axis: SyncAxis, (a, b): (f64, f64)) {
        let (a, b) = clamp_axis_limits(a, b, self.scale(axis) == Scale::Log10);
        if self.limits(axis) == (a, b) {
            return;
        }
        let (l, y2) = (self.plot.limits, self.plot.y2);
        let (limits, y2, keep) = match axis {
            SyncAxis::X => ((a, b, l.2, l.3), y2, KeepDim::X),
            SyncAxis::Y => ((l.0, l.1, a, b), y2, KeepDim::Y),
            SyncAxis::Y2 => (l, (a, b), KeepDim::Y),
        };
        self.plot.set_axis_limits(limits, y2, keep);
    }

    fn set_scale(&mut self, axis: SyncAxis, scale: Scale) {
        match axis {
            SyncAxis::X => self.plot.set_x_scale(scale),
            SyncAxis::Y | SyncAxis::Y2 => self.plot.set_y_scale(scale),
        }
    }

    fn inverted(&self, axis: SyncAxis) -> bool {
        match axis {
            SyncAxis::X => self.plot.x_inverted,
            SyncAxis::Y | SyncAxis::Y2 => self.plot.y_inverted,
        }
    }

    fn set_inverted(&mut self, axis: SyncAxis, inverted: bool) {
        match axis {
            SyncAxis::X => self.plot.x_inverted = inverted,
            SyncAxis::Y | SyncAxis::Y2 => self.plot.y_inverted = inverted,
        }
    }

    fn scale(&self, axis: SyncAxis) -> Scale {
        match axis {
            SyncAxis::X => self.plot.x_scale(),
            SyncAxis::Y | SyncAxis::Y2 => self.plot.y_scale(),
        }
    }
}

/// The aspects of one member axis.
#[derive(Clone, Copy, Debug)]
struct AxisState {
    limits: (f64, f64),
    scale: Scale,
    inverted: bool,
    visible: bool,
    signal: AxisSignal,
}

impl AxisState {
    /// `seen` brought up to date with a change silx does not signal.
    fn without_unsignalled(&self, mut seen: Self) -> Self {
        if seen.signal.revision == self.signal.revision
            && self.signal.unsignalled == Some(self.limits)
        {
            seen.limits = self.limits;
        }
        seen
    }
}

/// What tells a member apart between calls: the plot's id, not its index,
/// which moves when another plot is removed.
type MemberKey = (PlotId, SyncAxis);

/// What a group's members were left with, each its own (silx keeps no such
/// state; its callbacks fire on the change itself, and are inhibited while it
/// is propagated).
#[derive(Clone, Debug, Default)]
struct GroupState {
    seen: Vec<(MemberKey, AxisState)>,
    /// silx `__lastMainAxis`: the member the last change came from, from which
    /// a plot shown later is re-synchronized.
    last_main: Option<MemberKey>,
    /// The source of a zoom synchronization still waiting for its pixel size.
    unsized_source: Option<MemberKey>,
}

impl GroupState {
    /// The state each of `keys` was left with, `None` for a new member. Equal
    /// keys are matched in order.
    fn recall(&self, keys: &[MemberKey]) -> Vec<Option<AxisState>> {
        keys.iter()
            .enumerate()
            .map(|(k, key)| {
                let earlier = keys[..k].iter().filter(|&other| other == key).count();
                self.seen
                    .iter()
                    .filter(|(other, _)| other == key)
                    .nth(earlier)
                    .map(|&(_, state)| state)
            })
            .collect()
    }
}

/// The member a change comes from: `main`, else the first whose `now` differs
/// from its own `seen` one.
fn source_of<T: PartialEq>(
    main: Option<usize>,
    now: &[AxisState],
    seen: &[Option<AxisState>],
    get: impl Fn(&AxisState) -> T,
) -> Option<usize> {
    main.or_else(|| (0..now.len()).find(|&k| seen[k].as_ref().map(&get) != Some(get(&now[k]))))
}

/// One aspect's per-frame sync over a group: write the source's value, as it
/// was before this frame's writes, to every other live member. Returns the
/// source member's index.
fn sync_aspect<T: Copy + PartialEq>(
    plots: &mut [SyncPlot],
    live: &[bool],
    members: &[Member],
    main: Option<usize>,
    (now, seen): (&[AxisState], &[Option<AxisState>]),
    get: impl Fn(&AxisState) -> T,
    mut set: impl FnMut(&mut SyncPlot, SyncAxis, T),
) -> Option<usize> {
    let source = source_of(main, now, seen, &get)?;
    let value = get(&now[source]);
    for (k, m) in members.iter().enumerate() {
        if k != source && live[m.plot] {
            set(&mut plots[m.plot], m.axis, value);
        }
    }
    Some(source)
}

/// Center sync over a group (silx `__axisCenterChanged`): the source is
/// picked by [`source_of`] its limits; every other live member is moved so
/// its center matches, keeping its own range. With `zoom` (silx
/// `__axisCenterAndZoomChanged`) the others instead take the source's size
/// per pixel; a member without a pixel size is skipped, as silx skips a
/// source of 0 pixels (the caller retries it). A non-linear scale on the source
/// or on a target is an error, as silx's
/// `NotImplementedError("Log scale not implemented")`.
fn sync_center(
    plots: &mut [SyncPlot],
    live: &[bool],
    members: &[Member],
    main: Option<usize>,
    (now, seen): (&[AxisState], &[Option<AxisState>]),
    zoom: bool,
) -> Result<Option<usize>, SyncAxesError> {
    let Some(source) = source_of(main, now, seen, |s| s.limits) else {
        return Ok(None);
    };
    let src = members[source];
    if now[source].scale != Scale::Linear {
        return Err(SyncAxesError::LogScaleNotImplemented);
    }
    let (lo, hi) = now[source].limits;
    let center = (lo + hi) * 0.5;
    let source_pixels = plots[src.plot].pixel_range(src.axis);
    let pixel_size = (hi - lo) / source_pixels;
    if !zoom || source_pixels != 0.0 {
        for (k, m) in members.iter().enumerate() {
            if k == source || !live[m.plot] {
                continue;
            }
            let plot = &mut plots[m.plot];
            if plot.scale(m.axis) != Scale::Linear {
                return Err(SyncAxesError::LogScaleNotImplemented);
            }
            let half = if zoom {
                let pixels = plot.pixel_range(m.axis);
                if pixels == 0.0 {
                    continue;
                }
                pixels * 0.5 * pixel_size
            } else {
                let (a, b) = plot.limits(m.axis);
                (b - a) * 0.5
            };
            let (a, b) = (center - half, center + half);
            plot.set_limits(m.axis, if a > b { (b, a) } else { (a, b) });
        }
    }
    Ok(Some(source))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::plot::DataRange;
    use egui::{Rect, pos2, vec2};

    fn plot_with_limits(x0: f64, x1: f64, y0: f64, y1: f64) -> Plot {
        let mut p = Plot::new(0);
        p.limits = (x0, x1, y0, y1);
        p
    }

    fn plot_with_id(id: PlotId) -> Plot {
        let mut p = Plot::new(id);
        p.limits = (0.0, 5.0, 0.0, 1.0);
        p
    }

    #[test]
    fn first_call_copies_first_plot_to_all() {
        let mut sync = SyncAxes::new();
        let mut a = plot_with_limits(0.0, 5.0, -1.0, 1.0);
        let mut b = plot_with_limits(0.0, 1.0, 0.0, 10.0); // different limits
        sync.sync(&mut [&mut a, &mut b]).unwrap();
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
        sync.sync(&mut [&mut a, &mut b]).unwrap();

        // Frame 2: a pans to [1, 6]
        a.limits = (1.0, 6.0, -1.0, 1.0);
        sync.sync(&mut [&mut a, &mut b]).unwrap();
        assert_eq!(b.limits.0, 1.0);
        assert_eq!(b.limits.1, 6.0);
    }

    #[test]
    fn sync_x_only_leaves_y_independent() {
        let mut sync = SyncAxes::new().with_sync_y(false);
        let mut a = plot_with_limits(0.0, 5.0, -1.0, 1.0);
        let mut b = plot_with_limits(0.0, 1.0, -2.0, 2.0);
        sync.sync(&mut [&mut a, &mut b]).unwrap();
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
        sync.sync(&mut [&mut a, &mut b]).unwrap();
        // Y synced; X not changed
        assert_eq!(b.limits.0, 10.0); // b x unchanged
        assert_eq!(b.limits.2, -1.0); // b y → from a (already same)
    }

    #[test]
    fn reset_reinitializes_from_first_plot() {
        let mut sync = SyncAxes::new();
        let mut a = plot_with_limits(0.0, 5.0, -1.0, 1.0);
        let mut b = plot_with_limits(0.0, 5.0, -1.0, 1.0);
        sync.sync(&mut [&mut a, &mut b]).unwrap();

        // Reset and replace with new limits
        sync.reset();
        a.limits = (100.0, 200.0, 50.0, 60.0);
        b.limits = (0.0, 1.0, 0.0, 1.0);
        sync.sync(&mut [&mut a, &mut b]).unwrap();
        assert_eq!(b.limits, (100.0, 200.0, 50.0, 60.0));
    }

    /// silx `__getAxes` holds the axes themselves: one that is gone drops out
    /// and the others stay linked (axis.py:253-259).
    #[test]
    fn a_member_whose_plot_is_gone_drops_out() {
        let x = |plot| AxisRef::new(plot, SyncAxis::X);
        let (mut a, mut b, mut c) = (plot_with_id(1), plot_with_id(2), plot_with_id(3));
        let mut other = plot_with_id(4);
        let mut sync = SyncAxes::new().with_axes([x(1), x(2), x(3)]);
        sync.sync(&mut [&mut a, &mut b, &mut c]).unwrap();

        // `a` is removed and an unlinked plot takes the end of the slice.
        b.limits.1 = 7.0;
        sync.sync(&mut [&mut b, &mut c, &mut other]).unwrap();
        assert_eq!((c.limits.1, other.limits.1), (7.0, 5.0));
    }

    /// silx pushes each change as it is signalled, so limits set after a
    /// switch to linear reach followers that are linear again.
    #[test]
    fn limits_changed_with_the_scale_are_checked_against_the_new_one() {
        for center in [false, true] {
            let mut sync = SyncAxes::new();
            if center {
                sync = sync.with_sync_center(true);
            }
            let (mut a, mut b) = (plot_with_id(1), plot_with_id(2));
            (a.limits, b.limits) = ((1.0, 10.0, 1.0, 10.0), (1.0, 10.0, 1.0, 10.0));
            sync.sync(&mut [&mut a, &mut b]).unwrap();
            a.set_x_scale(Scale::Log10);
            sync.sync(&mut [&mut a, &mut b]).unwrap();
            // Same size as the follower's, so center sync gives the same.
            a.set_x_scale(Scale::Linear);
            a.limits = (-6.0, 3.0, 1.0, 10.0);
            sync.sync(&mut [&mut a, &mut b]).unwrap();
            assert_eq!(b.x_scale(), Scale::Linear);
            assert_eq!((b.limits.0, b.limits.1), (-6.0, 3.0), "center {center}");
        }
    }

    #[test]
    fn empty_slice_is_noop() {
        let mut sync = SyncAxes::new();
        sync.sync(&mut []).unwrap(); // must not panic
    }

    #[test]
    fn scale_syncs_by_default_like_silx() {
        // silx SyncAxes(..., syncScale=True) by default (axis.py:57-66):
        // toggling one plot's axis scale propagates to the others.
        let mut sync = SyncAxes::new();
        let mut a = plot_with_limits(0.0, 5.0, -1.0, 1.0);
        let mut b = plot_with_limits(0.0, 5.0, -1.0, 1.0);
        sync.sync(&mut [&mut a, &mut b]).unwrap(); // initialize

        a.set_x_scale(Scale::Log10);
        a.set_y_scale(Scale::Log10);
        sync.sync(&mut [&mut a, &mut b]).unwrap();
        assert_eq!(b.x_scale(), Scale::Log10);
        assert_eq!(b.y_scale(), Scale::Log10);
    }

    /// silx syncs a scale through `setScale`, which refits a log axis whose
    /// lower limit is not positive (items/axis.py:409-418, 472-481).
    #[test]
    fn a_synced_log_scale_refits_a_non_positive_limit() {
        let mut a = plot_with_limits(1.0, 10.0, 1.0, 10.0);
        let mut b = plot_with_limits(-5.0, 50.0, -2.0, 8.0);
        let mut sync = SyncAxes::new().with_sync_limits(false);
        sync.sync(&mut [&mut a, &mut b]).unwrap();
        a.set_x_scale(Scale::Log10);
        a.set_y_scale(Scale::Log10);
        sync.sync(&mut [&mut a, &mut b]).unwrap();
        // No data: silx takes (1, 100).
        assert_eq!(b.limits, (1.0, 100.0, 1.0, 100.0));
    }

    /// The refit keeps a positive upper limit above the smallest positive
    /// datum, and the follower's refit does not travel back.
    #[test]
    fn a_synced_log_scale_refits_to_the_followers_positive_data() {
        let mut a = plot_with_limits(1.0, 10.0, 1.0, 10.0);
        let mut b = plot_with_limits(-5.0, 50.0, -2.0, 8.0);
        let data = DataRange {
            x: Some((0.5, 40.0)),
            y: Some((9.0, 90.0)),
            y2: None,
        };
        b.set_data_range(data);
        let mut sync = SyncAxes::new().with_sync_limits(false);
        sync.sync(&mut [&mut a, &mut b]).unwrap();
        a.set_x_scale(Scale::Log10);
        a.set_y_scale(Scale::Log10);
        for _ in 0..2 {
            sync.sync(&mut [&mut a, &mut b]).unwrap();
            assert_eq!(b.limits, (0.5, 50.0, 9.0, 90.0));
            assert_eq!(a.limits, (1.0, 10.0, 1.0, 10.0));
        }
    }

    #[test]
    fn direction_syncs_by_default_like_silx() {
        // silx syncDirection=True by default: sigInvertedChanged propagates
        // (axis.py:165-171).
        let mut sync = SyncAxes::new();
        let mut a = plot_with_limits(0.0, 5.0, -1.0, 1.0);
        let mut b = plot_with_limits(0.0, 5.0, -1.0, 1.0);
        sync.sync(&mut [&mut a, &mut b]).unwrap(); // initialize

        a.y_inverted = true;
        sync.sync(&mut [&mut a, &mut b]).unwrap();
        assert!(b.y_inverted);
        assert!(!b.x_inverted, "the untouched direction stays put");
    }

    #[test]
    fn first_call_pushes_scale_and_direction_from_first_plot() {
        // silx synchronize() pushes scale and inverted state from the main
        // axis too (axis.py:238-241).
        let mut sync = SyncAxes::new();
        let mut a = plot_with_limits(0.0, 5.0, -1.0, 1.0);
        a.set_x_scale(Scale::Log10);
        a.x_inverted = true;
        let mut b = plot_with_limits(0.0, 5.0, -1.0, 1.0);
        sync.sync(&mut [&mut a, &mut b]).unwrap();
        assert_eq!(b.x_scale(), Scale::Log10);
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
        sync.sync(&mut [&mut a, &mut b]).unwrap(); // initialize

        a.set_x_scale(Scale::Log10);
        a.x_inverted = true;
        a.limits = (1.0, 6.0, -1.0, 1.0);
        sync.sync(&mut [&mut a, &mut b]).unwrap();
        assert_eq!(b.x_scale(), Scale::Linear, "scale must stay independent");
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
        sync.sync(&mut [&mut a, &mut b]).unwrap(); // initialize

        a.set_x_scale(Scale::Log10);
        a.x_inverted = true;
        a.set_y_scale(Scale::Log10);
        sync.sync(&mut [&mut a, &mut b]).unwrap();
        assert_eq!(b.x_scale(), Scale::Linear);
        assert!(!b.x_inverted);
        assert_eq!(b.y_scale(), Scale::Log10);
    }

    // silx stop()/start()/isSynchronizing() (axis.py:107-123, 213-221).
    #[test]
    fn stopped_sync_leaves_plots_independent_until_started() {
        let mut sync = SyncAxes::new();
        assert!(sync.is_synchronizing());
        let mut a = plot_with_limits(0.0, 5.0, -1.0, 1.0);
        let mut b = plot_with_limits(0.0, 5.0, -1.0, 1.0);
        sync.sync(&mut [&mut a, &mut b]).unwrap();

        sync.stop().unwrap();
        assert!(!sync.is_synchronizing());
        a.limits = (1.0, 6.0, -1.0, 1.0);
        sync.sync(&mut [&mut a, &mut b]).unwrap();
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
        b.set_x_scale(Scale::Log10);
        sync.synchronize(&mut [&mut a, &mut b], 1).unwrap();
        assert_eq!(a.limits, (10.0, 20.0, 3.0, 4.0));
        assert_eq!(a.x_scale(), Scale::Log10);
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
        sync.sync(&mut [&mut a, &mut b]).unwrap(); // initialize: a is the reference
        assert_eq!(b.limits.0, 4.0); // center 5, own width 2 -> [4, 6]
        assert_eq!(b.limits.1, 6.0);

        a.limits = (10.0, 20.0, 0.0, 1.0); // center 15
        sync.sync(&mut [&mut a, &mut b]).unwrap();
        assert_eq!((b.limits.0, b.limits.1), (14.0, 16.0));
        assert_eq!((a.limits.0, a.limits.1), (10.0, 20.0));

        // b panned: a follows with its own width 10 (center 3 -> [-2, 8]).
        b.limits = (2.0, 4.0, 0.0, 1.0);
        sync.sync(&mut [&mut a, &mut b]).unwrap();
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
            ])
            .unwrap();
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
        sync.sync(&mut [&mut a, &mut b]).unwrap();
        assert_eq!((b.limits.0, b.limits.1), (0.0, 2.0));
    }

    // A plot has a pixel size only once laid out; silx's widgets always have
    // one, so the first synchronization must not be lost.
    #[test]
    fn sync_zoom_synchronizes_once_the_source_has_a_pixel_size() {
        let mut sync = SyncAxes::new().with_sync_center(true).with_sync_zoom(true);
        let mut a = plot_with_limits(0.0, 10.0, 0.0, 1.0);
        let mut b = plot_with_limits(0.0, 2.0, 0.0, 1.0);
        sync.sync(&mut [&mut a, &mut b]).unwrap();
        sync.sync_with(&mut [
            SyncPlot::new(&mut a).with_pixel_size(100.0, 50.0),
            SyncPlot::new(&mut b).with_pixel_size(400.0, 50.0),
        ])
        .unwrap();
        assert_eq!((b.limits.0, b.limits.1), (-15.0, 25.0));
        assert_eq!((a.limits.0, a.limits.1), (0.0, 10.0));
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
        ])
        .unwrap();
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
            sync.sync_with(&mut [SyncPlot::new(a), SyncPlot::new(b).with_visible(b_visible)])
                .unwrap();
        };
        frame(&mut sync, &mut a, &mut b, true);
        a.limits = (1.0, 2.0, 0.0, 1.0);
        frame(&mut sync, &mut a, &mut b, false);
        assert_eq!(b.limits.0, 0.0); // hidden: untouched
        frame(&mut sync, &mut a, &mut b, true);
        assert_eq!((b.limits.0, b.limits.1), (1.0, 2.0));
    }

    // silx callbacks fire on the axis that changed, so a plot left hidden and
    // out of date is never the source.
    #[test]
    fn an_out_of_date_hidden_plot_does_not_drive_the_others() {
        let mut sync = SyncAxes::new().with_filter_hidden_plots(true);
        let mut a = plot_with_limits(0.0, 5.0, 0.0, 1.0);
        let mut b = plot_with_limits(0.0, 5.0, 0.0, 1.0);
        sync.sync(&mut [&mut a, &mut b]).unwrap();
        a.limits = (1.0, 2.0, 0.0, 1.0);
        for _ in 0..3 {
            sync.sync_with(&mut [
                SyncPlot::new(&mut a),
                SyncPlot::new(&mut b).with_visible(false),
            ])
            .unwrap();
            assert_eq!(a.limits, (1.0, 2.0, 0.0, 1.0));
            assert_eq!(b.limits, (0.0, 5.0, 0.0, 1.0));
        }
    }

    // silx moves a follower through `Axis.setLimits`, which skips the view
    // constraints.
    #[test]
    fn a_follower_is_not_bound_by_its_view_constraints() {
        let mut sync = SyncAxes::new();
        let mut a = plot_with_limits(0.0, 5.0, 0.0, 1.0);
        let mut b = plot_with_limits(0.0, 5.0, 0.0, 1.0);
        b.x_constraints.max_pos = Some(10.0);
        sync.sync(&mut [&mut a, &mut b]).unwrap();
        a.limits = (8.0, 12.0, 0.0, 1.0);
        for _ in 0..2 {
            sync.sync(&mut [&mut a, &mut b]).unwrap();
            assert_eq!(b.limits, (8.0, 12.0, 0.0, 1.0));
            assert_eq!(a.limits, (8.0, 12.0, 0.0, 1.0));
        }
    }

    // `Axis.setLimits` pins the axis it sets under keep-aspect (silx backend
    // `setGraphXLimits`, keepDim="x").
    #[test]
    fn a_keep_aspect_follower_keeps_the_synced_axis() {
        let area = Rect::from_min_size(pos2(0.0, 0.0), vec2(100.0, 100.0));
        let mut sync = SyncAxes::new().with_sync_y(false);
        let mut a = plot_with_limits(0.0, 10.0, 0.0, 1.0);
        let mut b = plot_with_limits(0.0, 10.0, 0.0, 10.0);
        b.keep_aspect = true;
        b.fit_aspect(area);
        sync.sync(&mut [&mut a, &mut b]).unwrap();
        // As after the follower's own Y limits were set last.
        b.refit_aspect_keeping(Some(KeepDim::Y));
        a.limits = (0.0, 2.0, 0.0, 1.0);
        sync.sync(&mut [&mut a, &mut b]).unwrap();
        b.fit_aspect(area);
        assert_eq!(b.limits, (0.0, 2.0, 4.0, 6.0));
    }

    // silx emits only the set axis' signal (items/axis.py:123-142), so the
    // other one a keep-aspect follower adjusts reaches no plot, whether one
    // object links both axes or two do.
    #[test]
    fn a_followers_aspect_adjustment_is_not_a_change() {
        let area = Rect::from_min_size(pos2(0.0, 0.0), vec2(200.0, 100.0));
        let mut sx = SyncAxes::new().with_sync_y(false);
        let mut sy = SyncAxes::new().with_sync_x(false);
        let mut a = plot_with_limits(0.0, 20.0, 0.0, 10.0);
        let mut b = plot_with_limits(0.0, 20.0, 0.0, 10.0);
        b.keep_aspect = true;
        b.fit_aspect(area);
        sx.sync(&mut [&mut a, &mut b]).unwrap();
        sy.sync(&mut [&mut a, &mut b]).unwrap();
        a.limits = (0.0, 40.0, 0.0, 10.0);
        for _ in 0..2 {
            sx.sync(&mut [&mut a, &mut b]).unwrap();
            sy.sync(&mut [&mut a, &mut b]).unwrap();
        }
        assert_eq!(b.limits, (0.0, 40.0, -5.0, 15.0));
        assert_eq!(a.limits, (0.0, 40.0, 0.0, 10.0));
    }

    // A resize signals the axes it adjusts (silx `resizeGL`,
    // BackendOpenGL.py:845-875), also after a single-axis write did not.
    #[test]
    fn a_limit_set_after_an_unsignalled_adjustment_is_a_change() {
        let area = Rect::from_min_size(pos2(0.0, 0.0), vec2(200.0, 100.0));
        let mut sy = SyncAxes::new().with_sync_x(false);
        let mut a = plot_with_limits(0.0, 20.0, 0.0, 10.0);
        let mut b = plot_with_limits(0.0, 20.0, 0.0, 10.0);
        b.keep_aspect = true;
        b.fit_aspect(area);
        sy.sync(&mut [&mut a, &mut b]).unwrap();
        b.set_axis_limits((0.0, 40.0, 0.0, 10.0), b.y2, KeepDim::X);
        sy.sync(&mut [&mut a, &mut b]).unwrap();
        assert_eq!(a.limits.2, 0.0);
        b.set_limits((0.0, 40.0, 100.0, 120.0), b.y2);
        sy.sync(&mut [&mut a, &mut b]).unwrap();
        assert_eq!((a.limits.2, a.limits.3), (100.0, 120.0));
    }

    // silx `addAxis` synchronizes from the first axis: the added one is not
    // taken for a change.
    #[test]
    fn an_added_plot_takes_the_first_ones_state() {
        let mut sync = SyncAxes::new();
        let mut a = plot_with_limits(0.0, 5.0, 0.0, 1.0);
        let mut b = plot_with_limits(0.0, 5.0, 0.0, 1.0);
        sync.sync(&mut [&mut a, &mut b]).unwrap();
        let mut c = plot_with_limits(7.0, 9.0, 2.0, 3.0);
        c.x_inverted = true;
        sync.sync(&mut [&mut a, &mut b, &mut c]).unwrap();
        for p in [&a, &b, &c] {
            assert_eq!(p.limits, (0.0, 5.0, 0.0, 1.0));
            assert!(!p.x_inverted);
        }
    }

    // silx `removeAxis` only disconnects: the others stay as they are, each
    // still compared with its own state although its index moved.
    #[test]
    fn removing_a_plot_leaves_the_others_alone() {
        let mut sync = SyncAxes::new().with_sync_scale(false);
        let mut a = plot_with_id(1);
        let mut b = plot_with_id(2);
        let mut c = plot_with_id(3);
        // A log follower holds its own repair of a negative bound.
        c.set_x_scale(Scale::Log10);
        c.limits = (1.0, 5.0, 0.0, 1.0);
        let repaired = clamp_axis_limits(-1.0, 12.0, true);
        sync.sync(&mut [&mut a, &mut b, &mut c]).unwrap();
        a.limits = (-1.0, 12.0, 0.0, 1.0);
        sync.sync(&mut [&mut a, &mut b, &mut c]).unwrap();
        sync.sync(&mut [&mut a, &mut c]).unwrap();
        assert_eq!(a.limits, (-1.0, 12.0, 0.0, 1.0));
        assert_eq!((c.limits.0, c.limits.1), repaired);
    }

    // silx `addAxis`/`removeAxis`.
    #[test]
    fn an_axis_joins_and_leaves_the_group_while_synchronizing() {
        let x = |plot| AxisRef::new(plot, SyncAxis::X);
        let mut sync = SyncAxes::new().with_axes([x(1), x(2)]);
        let mut a = plot_with_id(1);
        let mut b = plot_with_id(2);
        let mut c = plot_with_id(3);
        c.limits = (7.0, 9.0, 0.0, 1.0);
        sync.sync(&mut [&mut a, &mut b, &mut c]).unwrap();
        assert_eq!(c.limits.0, 7.0, "not a member yet");

        sync.add_axis(x(3)).unwrap();
        sync.sync(&mut [&mut a, &mut b, &mut c]).unwrap();
        assert_eq!((c.limits.0, c.limits.1), (0.0, 5.0));

        sync.remove_axis(x(2)).unwrap();
        c.limits = (1.0, 2.0, 0.0, 1.0);
        sync.sync(&mut [&mut a, &mut b, &mut c]).unwrap();
        assert_eq!((a.limits.0, a.limits.1), (1.0, 2.0));
        assert_eq!((b.limits.0, b.limits.1), (0.0, 5.0), "removed");
        assert_eq!(sync.remove_axis(x(2)), Err(SyncAxesError::NotAMember));
        assert_eq!(
            SyncAxes::new().add_axis(x(0)),
            Err(SyncAxesError::NoAxisList)
        );
    }

    // silx builds one `SyncAxes` per axis kind, each with its own
    // `__lastMainAxis`.
    #[test]
    fn a_plot_shown_again_catches_up_with_each_groups_last_changed_plot() {
        let mut sync = SyncAxes::new()
            .with_filter_hidden_plots(true)
            .with_sync_scale(false);
        let mut a = plot_with_id(1);
        let mut b = plot_with_id(2);
        let mut c = plot_with_id(3);
        // A log follower holds its own repair of a negative bound.
        b.set_x_scale(Scale::Log10);
        b.limits = (1.0, 5.0, 0.0, 1.0);
        let repaired = clamp_axis_limits(-1.0, 12.0, true);
        let frame = |sync: &mut SyncAxes, a: &mut Plot, b: &mut Plot, c: &mut Plot, shown| {
            sync.sync_with(&mut [
                SyncPlot::new(a),
                SyncPlot::new(b),
                SyncPlot::new(c).with_visible(shown),
            ])
            .unwrap();
        };
        frame(&mut sync, &mut a, &mut b, &mut c, true);
        a.limits = (-1.0, 12.0, 0.0, 1.0);
        frame(&mut sync, &mut a, &mut b, &mut c, false);
        b.limits = (repaired.0, repaired.1, 2.0, 3.0);
        frame(&mut sync, &mut a, &mut b, &mut c, false);
        frame(&mut sync, &mut a, &mut b, &mut c, true);
        assert_eq!(c.limits, (-1.0, 12.0, 2.0, 3.0));
    }

    // silx `__axesToUpdate` filters only the plots to update: a hidden plot
    // whose limits changed still drives the others.
    #[test]
    fn a_hidden_plot_still_drives_the_others() {
        let mut sync = SyncAxes::new().with_filter_hidden_plots(true);
        let mut a = plot_with_limits(0.0, 5.0, 0.0, 1.0);
        let mut b = plot_with_limits(0.0, 5.0, 0.0, 1.0);
        sync.sync_with(&mut [SyncPlot::new(&mut a), SyncPlot::new(&mut b)])
            .unwrap();
        b.limits = (3.0, 4.0, 0.0, 1.0);
        sync.sync_with(&mut [
            SyncPlot::new(&mut a),
            SyncPlot::new(&mut b).with_visible(false),
        ])
        .unwrap();
        assert_eq!((a.limits.0, a.limits.1), (3.0, 4.0));
    }

    // silx syncs `getYAxis("right")` like any axis; its limits are its own
    // (items/axis.py `YRightAxis._internalSetLimits`).
    #[test]
    fn right_axes_sync_their_own_limits() {
        let y2 = |plot| AxisRef::new(plot, SyncAxis::Y2);
        let mut sync = SyncAxes::new().with_axes([y2(0), y2(1)]);
        let mut a = plot_with_limits(0.0, 5.0, 0.0, 1.0);
        let mut b = plot_with_limits(1.0, 2.0, 3.0, 4.0);
        b.id = 1;
        a.y2 = (10.0, 20.0);
        sync.sync(&mut [&mut a, &mut b]).unwrap();
        assert_eq!((b.y2, b.limits), ((10.0, 20.0), (1.0, 2.0, 3.0, 4.0)));
        b.y2 = (30.0, 40.0);
        sync.sync(&mut [&mut a, &mut b]).unwrap();
        assert_eq!((a.y2, a.limits), ((30.0, 40.0), (0.0, 5.0, 0.0, 1.0)));
    }

    // silx `YRightAxis.setScale` / `setInverted` act on the left axis.
    #[test]
    fn a_right_axis_shares_scale_and_direction_with_the_left_one() {
        let mut sync = SyncAxes::new()
            .with_axes([AxisRef::new(0, SyncAxis::Y), AxisRef::new(1, SyncAxis::Y2)]);
        let mut a = plot_with_limits(0.0, 5.0, 1.0, 10.0);
        let mut b = plot_with_limits(0.0, 5.0, 2.0, 3.0);
        b.id = 1;
        b.y2 = (4.0, 8.0);
        sync.sync(&mut [&mut a, &mut b]).unwrap();
        assert_eq!((b.y2, (b.limits.2, b.limits.3)), ((1.0, 10.0), (2.0, 3.0)));
        a.set_y_scale(Scale::Log10);
        a.y_inverted = true;
        sync.sync(&mut [&mut a, &mut b]).unwrap();
        assert_eq!((b.y_scale(), b.y_inverted), (Scale::Log10, true));
        b.y2 = (5.0, 50.0);
        sync.sync(&mut [&mut a, &mut b]).unwrap();
        assert_eq!((a.limits.2, a.limits.3), (5.0, 50.0));
    }

    // silx `SyncAxes(axes)`: any mix of axes, here one plot's X with
    // another's Y.
    #[test]
    fn a_group_can_mix_one_plots_x_with_anothers_y() {
        let mut sync =
            SyncAxes::new().with_axes([AxisRef::new(0, SyncAxis::X), AxisRef::new(1, SyncAxis::Y)]);
        let mut a = plot_with_limits(0.0, 5.0, 100.0, 200.0);
        let mut b = plot_with_limits(10.0, 20.0, -1.0, 1.0);
        b.id = 1;
        sync.sync(&mut [&mut a, &mut b]).unwrap();
        // The first member is the reference: b's Y takes a's X.
        assert_eq!((b.limits.2, b.limits.3), (0.0, 5.0));
        assert_eq!(a.limits, (0.0, 5.0, 100.0, 200.0), "a's Y is not a member");
        assert_eq!(
            (b.limits.0, b.limits.1),
            (10.0, 20.0),
            "b's X is not a member"
        );
        // Moving b's Y moves a's X.
        b.limits.2 = 1.0;
        b.limits.3 = 2.0;
        sync.sync(&mut [&mut a, &mut b]).unwrap();
        assert_eq!((a.limits.0, a.limits.1), (1.0, 2.0));
    }

    #[test]
    fn mixed_members_sync_scale_and_direction_too() {
        let mut sync =
            SyncAxes::new().with_axes([AxisRef::new(0, SyncAxis::X), AxisRef::new(1, SyncAxis::Y)]);
        let mut a = plot_with_limits(0.0, 5.0, 0.0, 1.0);
        let mut b = plot_with_limits(0.0, 5.0, 0.0, 1.0);
        b.id = 1;
        a.x_inverted = true;
        sync.sync(&mut [&mut a, &mut b]).unwrap();
        assert!(b.y_inverted);
        assert!(!b.x_inverted);
    }

    // silx `__getAxesCenter` / `__getLimitsFromCenter`: NotImplementedError.
    #[test]
    fn center_sync_over_a_log_scale_is_an_error() {
        let mut sync = SyncAxes::new().with_sync_center(true);
        let mut a = plot_with_limits(1.0, 100.0, 0.0, 1.0);
        let mut b = plot_with_limits(1.0, 10.0, 0.0, 1.0);
        a.set_x_scale(Scale::Log10);
        assert_eq!(
            sync.sync(&mut [&mut a, &mut b]),
            Err(SyncAxesError::LogScaleNotImplemented)
        );
        // A log target is an error as well.
        let mut sync = SyncAxes::new()
            .with_sync_center(true)
            .with_sync_scale(false);
        let mut a = plot_with_limits(1.0, 100.0, 0.0, 1.0);
        let mut b = plot_with_limits(1.0, 10.0, 0.0, 1.0);
        b.set_x_scale(Scale::Log10);
        assert_eq!(
            sync.sync(&mut [&mut a, &mut b]),
            Err(SyncAxesError::LogScaleNotImplemented)
        );
    }

    #[test]
    fn sync_zoom_without_center_is_an_error() {
        let mut a = plot_with_limits(0.0, 5.0, 0.0, 1.0);
        let mut b = plot_with_limits(0.0, 1.0, 0.0, 1.0);
        let mut sync = SyncAxes::new().with_sync_zoom(true);
        assert_eq!(
            sync.sync(&mut [&mut a, &mut b]),
            Err(SyncAxesError::ZoomWithoutCenterNotImplemented)
        );
        assert_eq!(
            sync.synchronize(&mut [&mut a, &mut b], 0),
            Err(SyncAxesError::ZoomWithoutCenterNotImplemented)
        );
        assert_eq!(b.limits, (0.0, 1.0, 0.0, 1.0));
    }
}
