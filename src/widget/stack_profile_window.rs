//! A side window displaying the 2D "profile over stack" image — silx
//! `Profile3DToolBar`'s 2D profile (`ProfileImageStack*ROI` with
//! `profileType == "2D"`, `tools/profile/rois.py:1087-1120`).
//!
//! One 1D profile is taken from every frame along the browsed dimension and the
//! rows are stacked into an image of shape `(frame_count, profile_len)`
//! ([`StackProfile`]); this window shows that image, colormapped, in its own
//! viewport — mirroring silx, which builds a `core.ImageProfileData` and
//! displays the 2D profile in a `Plot2D` profile window with the stack's own
//! colormap.

use egui_wgpu::RenderState;

use crate::core::backend::{ImageSpec, ItemHandle};
use crate::core::colormap::Colormap;
use crate::core::plot::PlotId;
use crate::core::transform::YAxis;
use crate::widget::detached::{DetachedWindow, show_detached};
use crate::widget::high_level::{Plot2D, StackProfile};
use crate::widget::profile_window::WINDOW_TITLE;

/// Y axis label of the stacked profile (silx `_setImageProfile`).
const Y_LABEL: &str = "Frame index (depth)";

/// `(origin, scale)` of the stacked profile image for profile coordinates
/// `coords` over `columns` columns: silx `origin=(coords[0], 0)`,
/// `scale=((coords[-1] - coords[0]) / columns, 1)` (`manager.py:_setImageProfile`).
fn profile_image_extent(coords: &[f64], columns: usize) -> ((f64, f64), (f64, f64)) {
    match (coords.first(), coords.last()) {
        (Some(&first), Some(&last)) => ((first, 0.0), ((last - first) / columns as f64, 1.0)),
        _ => ((0.0, 0.0), (1.0, 1.0)),
    }
}

/// A window widget showing the stacked 2D profile of a [`StackView`] as a
/// colormapped image (silx `Profile3DToolBar` 2D profile window).
///
/// [`StackView`]: crate::widget::high_level::StackView
pub struct StackProfileWindow {
    plot: Plot2D,
    /// Handle of the live stacked-profile image, recreated when the profile
    /// dimensions change so a shrinking/growing profile does not keep a stale
    /// extent.
    image_handle: Option<ItemHandle>,
    /// `(profile_len, frame_count)` of the currently-uploaded image, so a
    /// dimension change re-fits the view (silx re-creates the profile image).
    last_dims: Option<(usize, usize)>,
    /// The last [`StackProfile`] uploaded (the values shown), retained for
    /// introspection/tests — lets a caller confirm the extracted profile
    /// (e.g. that the 2D profile honored the shared width/method).
    last_profile: Option<StackProfile>,
    window: DetachedWindow,
    open: bool,
    /// Whether [`Self::show`] pops the window up; a host that embeds it with
    /// [`Self::ui`] turns it off.
    popup: bool,
}

impl StackProfileWindow {
    /// Create a new stacked-profile window backed by a [`Plot2D`].
    pub fn new(render_state: &RenderState, plot_id: PlotId) -> Self {
        let mut plot = Plot2D::new(render_state, plot_id);
        plot.set_graph_title("Profile over stack");
        // The stacked image is profile-position (X) × frame index (Y); unlike the
        // browsed image the frame axis reads bottom-up, so do not invert Y.
        plot.set_y_inverted(false);
        plot.set_keep_data_aspect_ratio(false);
        plot.set_graph_x_label("Profile position");
        plot.set_graph_y_label(Y_LABEL, YAxis::Left);
        Self {
            plot,
            image_handle: None,
            last_dims: None,
            last_profile: None,
            window: DetachedWindow::new(
                egui::Id::unique(plot_id).with("stack_profile_window"),
                egui::vec2(420.0, 320.0),
            ),
            open: false,
            popup: true,
        }
    }

    /// Where the user last left the window, as its outer position and client
    /// size (silx `ProfileManager._previousWindowGeometry`).
    pub fn remembered_geometry(&self) -> Option<egui::Rect> {
        self.window.remembered_geometry()
    }

    /// Reopen with `geometry` instead of at the default size beside the main
    /// window.
    pub fn set_remembered_geometry(&mut self, geometry: Option<egui::Rect>) {
        self.window.set_remembered_geometry(geometry);
    }

    /// Is the window currently open?
    pub fn is_open(&self) -> bool {
        self.open
    }

    /// Open or close the window.
    pub fn set_open(&mut self, open: bool) {
        self.open = open;
    }

    /// Upload `profile` as a colormapped image of shape
    /// `(profile.frame_count, profile.profile_len)` (row-major `[frame,
    /// position]`), using the stack's `colormap` — silx
    /// `core.ImageProfileData(profile=..., colormap=item.getColormap())`.
    ///
    /// An empty profile (no frames or zero-length per-frame profile) is ignored,
    /// leaving the current image shown (a no-op extraction does not blank the
    /// window). The view is re-fit only when the image dimensions change.
    pub fn set_profile(&mut self, profile: &StackProfile, colormap: Colormap) {
        self.set_profile_with_coords(profile, colormap, &[]);
    }

    /// [`set_profile`](Self::set_profile) placing the image on the profile
    /// coordinates `coords` (silx `origin=(coords[0], 0)`,
    /// `scale=((coords[-1] - coords[0]) / columns, 1)`); empty `coords` keeps
    /// the unit placement.
    pub fn set_profile_with_coords(
        &mut self,
        profile: &StackProfile,
        colormap: Colormap,
        coords: &[f64],
    ) {
        if profile.frame_count == 0 || profile.profile_len == 0 {
            return;
        }
        self.last_profile = Some(profile.clone());
        // The image pipeline takes f32 scalars; the stacked profile is f64.
        let data: Vec<f32> = profile.values.iter().map(|&v| v as f32).collect();
        let mut spec = ImageSpec::scalar(
            profile.profile_len as u32,
            profile.frame_count as u32,
            &data,
            colormap,
        );
        (spec.origin, spec.scale) = profile_image_extent(coords, profile.profile_len);
        let dims = (profile.profile_len, profile.frame_count);
        if self.last_dims == Some(dims)
            && let Some(handle) = self.image_handle
        {
            self.plot.update_image_spec(handle, spec);
        } else {
            // First profile, or the profile changed shape (e.g. a longer line):
            // drop the old item and re-add so the extent tracks the new shape.
            if let Some(handle) = self.image_handle.take() {
                self.plot.remove_image(handle);
            }
            self.image_handle = Some(self.plot.add_image_spec(spec));
            self.last_dims = Some(dims);
            self.plot.reset_zoom();
        }
    }

    /// Remove the profile image and forget the profile, keeping the window
    /// open (silx `ProfileWindow.setProfile(None)` -> `clear`).
    pub fn clear(&mut self) {
        if let Some(handle) = self.image_handle.take() {
            self.plot.remove_image(handle);
        }
        self.last_dims = None;
        self.last_profile = None;
    }

    /// Mutable access to the backing plot (e.g. to change its colormap or fetch
    /// pick data in tests).
    pub fn plot_mut(&mut self) -> &mut Plot2D {
        &mut self.plot
    }

    /// The last [`StackProfile`] uploaded via [`set_profile`](Self::set_profile),
    /// or `None` before the first (or after only empty) profiles. Lets a caller
    /// confirm the extracted values (e.g. that the 2D stacked profile honored the
    /// shared line width / reduction method).
    pub fn profile(&self) -> Option<&StackProfile> {
        self.last_profile.as_ref()
    }

    /// Whether [`Self::show`] pops the window up (the default).
    pub fn popup(&self) -> bool {
        self.popup
    }

    /// Choose whether [`Self::show`] pops the window up (silx
    /// `initProfileWindow`'s `show()`); a host that draws it with [`Self::ui`]
    /// turns it off.
    pub fn set_popup(&mut self, popup: bool) {
        self.popup = popup;
    }

    /// The window's content, laid out in `ui`: [`Self::show`] draws exactly
    /// this in its viewport.
    pub fn ui(&mut self, ui: &mut egui::Ui) {
        self.plot.show(ui);
    }

    /// Show the stacked profile in its own native OS window (a separate egui
    /// viewport), mirroring [`ProfileWindow::show`]: positioned beside the main
    /// window on first open, then freely draggable, its position restored on the
    /// next open.
    ///
    /// [`ProfileWindow::show`]: crate::widget::profile_window::ProfileWindow::show
    pub fn show(&mut self, ctx: &egui::Context) {
        if !self.open || !self.popup {
            return;
        }

        let position = self.window.position(ctx);
        let signals = show_detached(
            ctx,
            self.window.id(),
            WINDOW_TITLE,
            self.window.size(),
            position,
            |ui| self.ui(ui),
        );
        self.window.apply_signals(&signals, &mut self.open);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn image_extent_follows_silx_origin_and_scale() {
        // coords 10..=40 over 3 columns: origin (10, 0), scale (30 / 3, 1).
        assert_eq!(
            profile_image_extent(&[10.0, 20.0, 40.0], 3),
            ((10.0, 0.0), (10.0, 1.0))
        );
        assert_eq!(profile_image_extent(&[], 3), ((0.0, 0.0), (1.0, 1.0)));
        assert_eq!(Y_LABEL, "Frame index (depth)");
    }

    fn window() -> StackProfileWindow {
        let rs = crate::test_util::render_state();
        crate::install(&rs);
        let mut w = StackProfileWindow::new(&rs, 9);
        w.set_open(true);
        w
    }

    #[test]
    fn show_pops_the_window_up_unless_popup_is_off() {
        use egui_kittest::kittest::Queryable;
        let mut w = window();
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .build_ui(|ui| w.show(ui.ctx()));
        h.run();
        let popped = h.query_all_by_role(egui::accesskit::Role::Unknown).count();
        drop(h);
        assert!(popped > 0, "the plot toolbar is not drawn");
        w.set_popup(false);
        assert!(!w.popup());
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .build_ui(|ui| w.show(ui.ctx()));
        h.run();
        assert_eq!(
            h.query_all_by_role(egui::accesskit::Role::Unknown).count(),
            0
        );
    }

    #[test]
    fn ui_draws_the_plot_in_the_given_ui() {
        use egui_kittest::kittest::Queryable;
        let mut w = window();
        w.set_popup(false);
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .build_ui(|ui| w.ui(ui));
        h.run();
        assert!(h.query_all_by_role(egui::accesskit::Role::Unknown).count() > 0);
    }
}
