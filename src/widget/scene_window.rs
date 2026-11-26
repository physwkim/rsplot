//! [`SceneWindow`] — a composed 3D scene view: toolbar + scene + properties.
//!
//! Port of silx `plot3d.SceneWindow.SceneWindow`, which is a `QMainWindow`
//! composing a `SceneWidget` (central) with a viewpoint toolbar, an interactive
//! mode toolbar, a `GroupPropertiesWidget` dock, a `ParamTreeView` dock, and a
//! `PositionInfoWidget`. The rsplot analogue composes the parts that are ported:
//!
//! - the [`viewpoint_menu`] drop-down (silx `ViewpointToolBar`) in a toolbar row,
//! - a [`ScalarFieldView`] as the central scene,
//! - a [`ScalarFieldProperties`] panel (silx `GroupPropertiesWidget`) in a
//!   toggleable side column,
//! - a [`ScenePositionInfo`] readout (silx `PositionInfoWidget`) in a bottom
//!   row, fed each frame from the cursor pick over the scene,
//! - a collapsed [`scene_param_tree`] (silx `ParamTreeView`) under the properties.
//!
//! Like the other plot3d widgets, geometry is uploaded eagerly when the data
//! layer changes; `ui` only lays the parts out and paints.

use std::path::{Path, PathBuf};

use egui::{Response, Ui};
use egui_wgpu::RenderState;

use crate::core::scene3d::interaction::window_to_ndc;
use crate::render::gpu_scene3d::Scene3dId;
use crate::render::save::{SaveError, encode_png};
use crate::widget::actions::io::rgba_to_clipboard_image;
use crate::widget::print_dialog::{PrintDialog, PrintDialogAction};
use crate::widget::scalar_field_properties::ScalarFieldProperties;
use crate::widget::scalar_field_view::ScalarFieldView;
use crate::widget::scene_param_tree::scene_param_tree;
use crate::widget::scene_position_info::ScenePositionInfo;
use crate::widget::scene_widget::{interactive_mode_buttons, viewpoint_menu};

/// Default width (points) of the properties side column.
const PROPERTIES_WIDTH: f32 = 200.0;

/// A composed 3D scalar-field window: a viewpoint toolbar above a
/// [`ScalarFieldView`], with a toggleable [`ScalarFieldProperties`] side panel.
/// Construct with [`SceneWindow::new`], push data through
/// [`view_mut`](SceneWindow::view_mut), then call [`show`](SceneWindow::show)
/// each frame.
pub struct SceneWindow {
    view: ScalarFieldView,
    properties: ScalarFieldProperties,
    /// Whether the properties side panel is shown (silx tabs the GroupProperties
    /// dock; here it is a toggle).
    show_properties: bool,
    /// Cursor position/value readout (silx `PositionInfoWidget` dock), fed each
    /// frame from the scene hover.
    position_info: ScenePositionInfo,
    /// The "Rotate scene" animation is running (silx `RotateViewpoint`).
    rotating: bool,
    /// Size in physical pixels of the scene as last laid out — what silx
    /// `grabGL` captures for copy, save and print.
    scene_size_px: (u32, u32),
    /// Printer chooser opened by the Print button (silx `QPrintDialog`).
    print_dialog: PrintDialog,
}

/// Snapshot file format of the save dialog's two filters (silx
/// `SaveAction`: "Plot3D Snapshot PNG (*.png)" / "… JPEG (*.jpg)").
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SnapshotFormat {
    /// `*.png`.
    Png,
    /// `*.jpg`.
    Jpeg,
}

impl SnapshotFormat {
    /// The filter's extension, without the dot.
    pub fn extension(self) -> &'static str {
        match self {
            Self::Png => "png",
            Self::Jpeg => "jpg",
        }
    }

    /// `path` with this format's extension appended unless it already ends
    /// with it, case-insensitively (silx `SaveAction` forces the extension of
    /// the selected filter; a name no longer than the extension always gets it).
    pub fn apply_extension(self, path: &Path) -> PathBuf {
        let suffix = format!(".{}", self.extension());
        let name = path.as_os_str().to_string_lossy();
        if name.len() > suffix.len() && name.to_lowercase().ends_with(&suffix) {
            path.to_path_buf()
        } else {
            PathBuf::from(format!("{name}{suffix}"))
        }
    }

    fn encode(self, rgba: &[u8], w: u32, h: u32) -> Result<Vec<u8>, SaveError> {
        match self {
            Self::Png => Ok(encode_png(rgba, w, h)?),
            Self::Jpeg => Ok(crate::render::jpeg::encode_jpeg(rgba, w, h, 72)),
        }
    }
}

/// Speed of the "Rotate scene" animation, silx `RotateViewpoint._DEGREE_PER_SECONDS`.
const ROTATE_DEGREES_PER_SECOND: f32 = 360.0 / 5.0;

impl SceneWindow {
    /// Create a scene window bound to `id`, installing the 3D GPU resources into
    /// `render_state` if needed. Starts empty with the properties panel shown.
    pub fn new(render_state: &RenderState, id: Scene3dId) -> Self {
        Self {
            view: ScalarFieldView::new(render_state, id),
            properties: ScalarFieldProperties::new(),
            show_properties: true,
            position_info: ScenePositionInfo::new(),
            rotating: false,
            scene_size_px: (1024, 768),
            print_dialog: PrintDialog::new(),
        }
    }

    /// Read-only access to the central scalar-field view.
    pub fn view(&self) -> &ScalarFieldView {
        &self.view
    }

    /// Mutable access to the central scalar-field view (e.g. to set its data or
    /// iso-surfaces).
    pub fn view_mut(&mut self) -> &mut ScalarFieldView {
        &mut self.view
    }

    /// Mutable access to the properties panel state.
    pub fn properties_mut(&mut self) -> &mut ScalarFieldProperties {
        &mut self.properties
    }

    /// Read-only access to the cursor position/value readout (silx
    /// `getPositionInfoWidget`).
    pub fn position_info(&self) -> &ScenePositionInfo {
        &self.position_info
    }

    /// Whether the properties side panel is shown.
    pub fn properties_visible(&self) -> bool {
        self.show_properties
    }

    /// Show or hide the properties side panel.
    pub fn set_properties_visible(&mut self, visible: bool) {
        self.show_properties = visible;
    }

    /// Render the scene at `size_px` and encode it as `format` (silx
    /// `grabGL` + `QImage.save`), writing it to `path` as given.
    pub fn save_snapshot(
        &self,
        render_state: &RenderState,
        path: &Path,
        format: SnapshotFormat,
        size_px: (u32, u32),
    ) -> Result<(), SaveError> {
        let rgba = self.snapshot_rgba(render_state, size_px)?;
        std::fs::write(path, format.encode(&rgba, size_px.0, size_px.1)?)?;
        Ok(())
    }

    /// Put a `size_px` snapshot of the scene on the system clipboard (silx
    /// `CopyAction`).
    pub fn copy_snapshot(
        &self,
        render_state: &RenderState,
        size_px: (u32, u32),
    ) -> Result<(), SaveError> {
        let rgba = self.snapshot_rgba(render_state, size_px)?;
        let image = rgba_to_clipboard_image(&rgba, size_px.0, size_px.1)
            .ok_or_else(|| SaveError::Readback("clipboard image shaping failed".into()))?;
        arboard::Clipboard::new()
            .and_then(|mut c| c.set_image(image))
            .map_err(|e| SaveError::Readback(format!("clipboard: {e}")))
    }

    /// Print a `size_px` snapshot of the scene on the named system printer
    /// (silx `PrintAction`), through a temporary PNG. `Ok(false)` when no
    /// printer of that name exists.
    pub fn print_snapshot(
        &self,
        render_state: &RenderState,
        printer: &str,
        size_px: (u32, u32),
    ) -> Result<bool, SaveError> {
        if !crate::print_cli::system_printers()
            .iter()
            .any(|p| p == printer)
        {
            return Ok(false);
        }
        let path =
            std::env::temp_dir().join(format!("rsplot-scene-print-{}.png", std::process::id()));
        let saved = self.save_snapshot(render_state, &path, SnapshotFormat::Png, size_px);
        let submit = saved.map(|()| crate::print_cli::spool_file(&path, printer));
        let _ = std::fs::remove_file(&path);
        submit?.map_err(|e| SaveError::Readback(format!("print submit: {e}")))?;
        Ok(true)
    }

    /// Ask for a file name and format, then save a snapshot of the scene at its
    /// current size (silx `SaveAction`). `Ok(false)` when cancelled.
    pub fn save_snapshot_dialog(&self, render_state: &RenderState) -> Result<bool, SaveError> {
        let dialog = rfd::FileDialog::new()
            .set_title("Save snapshot as")
            .add_filter("Plot3D Snapshot PNG (*.png)", &["png"])
            .add_filter("Plot3D Snapshot JPEG (*.jpg)", &["jpg"]);
        let Some(path) = dialog.save_file() else {
            return Ok(false);
        };
        let format = match path.extension().and_then(|e| e.to_str()) {
            Some(e) if e.eq_ignore_ascii_case("jpg") || e.eq_ignore_ascii_case("jpeg") => {
                SnapshotFormat::Jpeg
            }
            _ => SnapshotFormat::Png,
        };
        let path = format.apply_extension(&path);
        self.save_snapshot(render_state, &path, format, self.scene_size_px)?;
        Ok(true)
    }

    fn snapshot_rgba(
        &self,
        render_state: &RenderState,
        size_px: (u32, u32),
    ) -> Result<Vec<u8>, SaveError> {
        self.view
            .scene()
            .snapshot(render_state, size_px)
            .ok_or_else(|| SaveError::Readback("scene snapshot failed".into()))
    }

    /// Lay out the toolbar, optional properties column, and scene, handling
    /// interaction and painting. Returns the egui [`Response`] of the scene rect.
    pub fn show(&mut self, ui: &mut Ui, render_state: &RenderState) -> Response {
        // Toolbar (top): viewpoint presets + a properties-panel toggle.
        egui::Panel::top(ui.id().with("scene_window_toolbar")).show(ui, |ui| {
            ui.horizontal(|ui| {
                interactive_mode_buttons(ui, self.view.scene_mut());
                viewpoint_menu(ui, self.view.scene_mut());
                ui.toggle_value(&mut self.rotating, "Rotate scene")
                    .on_hover_text("Rotate the 3D scene around the vertical axis");
                ui.checkbox(&mut self.show_properties, "Properties");
                ui.separator();
                // silx `OutputToolBar`: copy, save, print the `grabGL` snapshot.
                // Failures are only logged, like silx's `_logger.error`.
                if ui
                    .button("Copy")
                    .on_hover_text("Copy a snapshot of the 3D scene to the clipboard")
                    .clicked()
                {
                    log_failure("copy", self.copy_snapshot(render_state, self.scene_size_px));
                }
                if ui
                    .button("Save...")
                    .on_hover_text("Save a snapshot of the 3D scene")
                    .clicked()
                {
                    log_failure("save", self.save_snapshot_dialog(render_state).map(|_| ()));
                }
                if ui
                    .button("Print...")
                    .on_hover_text("Print a snapshot of the 3D scene")
                    .clicked()
                {
                    self.print_dialog.open_with_system_printers();
                }
            });
        });
        match self.print_dialog.show(ui.ctx()) {
            Some(PrintDialogAction::Print { printer }) => log_failure(
                "print",
                self.print_snapshot(render_state, &printer, self.scene_size_px)
                    .map(|_| ()),
            ),
            Some(PrintDialogAction::SaveToFile) => {
                log_failure("save", self.save_snapshot_dialog(render_state).map(|_| ()));
            }
            None => {}
        }

        if self.rotating {
            let dt = ui.input(|i| i.stable_dt);
            self.view
                .scene_mut()
                .rotate_scene(ROTATE_DEGREES_PER_SECOND * dt);
            ui.request_repaint();
        }

        // Properties (left), when shown.
        if self.show_properties {
            egui::Panel::left(ui.id().with("scene_window_properties"))
                .default_size(PROPERTIES_WIDTH)
                .show(ui, |ui| {
                    self.properties.ui(ui, &mut self.view, render_state);
                    ui.separator();
                    egui::CollapsingHeader::new("Object parameters")
                        .default_open(false)
                        .show(ui, |ui| {
                            scene_param_tree(ui, self.view.scene_mut().tree_mut());
                        });
                });
        }

        // Position/value readout (bottom). Shows the previous frame's pick — the
        // scene rect it picks against is only known after the central panel lays
        // out, so the update below feeds the next frame (one-frame lag, the
        // idiomatic egui immediate-mode trade-off).
        egui::Panel::bottom(ui.id().with("scene_window_position_info")).show(ui, |ui| {
            self.position_info.ui(ui);
        });

        // Scene fills the rest.
        let response = egui::CentralPanel::default()
            .show(ui, |ui| {
                let response = self.view.show(ui);
                self.view.apply_plane_pan(render_state);
                response
            })
            .inner;
        let ppp = ui.ctx().pixels_per_point();
        self.scene_size_px = (
            (response.rect.width() * ppp).round().max(1.0) as u32,
            (response.rect.height() * ppp).round().max(1.0) as u32,
        );

        // Update the readout from the cursor over the scene (silx
        // `PositionInfoWidget.updateInfo` picks at the cursor position).
        if let Some(pos) = response.hover_pos() {
            let rect = response.rect;
            let local = ((pos.x - rect.min.x) * ppp, (pos.y - rect.min.y) * ppp);
            let size_px = (
                (rect.width() * ppp).max(1.0),
                (rect.height() * ppp).max(1.0),
            );
            let ndc = window_to_ndc(local, size_px);
            self.position_info.set(self.view.pick(ndc));
        } else {
            self.position_info.clear();
        }

        response
    }
}

/// Report a failed output action on stderr (silx logs it with `_logger.error`).
fn log_failure(action: &str, result: Result<(), SaveError>) {
    if let Err(e) = result {
        eprintln!("SceneWindow {action}: {e}");
    }
}
