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
//!   row, updated by a left click while its "Selection" toggle is on,
//! - a collapsed [`scene_param_tree`] (silx `ParamTreeView`) under the properties.
//!
//! Like the other plot3d widgets, geometry is uploaded eagerly when the data
//! layer changes; `ui` only lays the parts out and paints.

use std::path::{Path, PathBuf};

use egui::{Response, Ui};
use egui_wgpu::RenderState;

use crate::core::scene3d::interaction::window_to_ndc;
use crate::render::gpu_scene3d::Scene3dId;
#[cfg(not(target_arch = "wasm32"))]
use crate::render::save::{SaveError, encode_png};
#[cfg(not(target_arch = "wasm32"))]
use crate::widget::actions::io::rgba_to_clipboard_image;
#[cfg(not(target_arch = "wasm32"))]
use crate::widget::print_dialog::{PrintDialog, PrintDialogAction};
use crate::widget::scalar_field_properties::ScalarFieldProperties;
use crate::widget::scalar_field_view::ScalarFieldView;
use crate::widget::scene_param_tree::{
    GroupPropertiesState, scene_group_properties, scene_param_tree, scene_settings,
};
use crate::widget::scene_position_info::ScenePositionInfo;
#[cfg(not(target_arch = "wasm32"))]
use crate::widget::scene_video::{VIDEO_FRAMES, VideoFormat, VideoRecorder};
use crate::widget::scene_widget::{interactive_mode_buttons_with, viewpoint_menu};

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
    /// Values the group properties panel applies (silx `GroupPropertiesWidget`).
    group_properties: GroupPropertiesState,
    /// Whether the properties side panel is shown (silx tabs the GroupProperties
    /// dock; here it is a toggle).
    show_properties: bool,
    /// Click position/value readout (silx `PositionInfoWidget` dock), fed by a
    /// click on the scene.
    position_info: ScenePositionInfo,
    /// The "Rotate scene" animation is running (silx `RotateViewpoint`).
    rotating: bool,
    /// Size in physical pixels of the scene as last laid out — what silx
    /// `grabGL` captures for copy, save and print.
    scene_size_px: (u32, u32),
    /// Printer chooser opened by the Print button (silx `QPrintDialog`).
    #[cfg(not(target_arch = "wasm32"))]
    print_dialog: PrintDialog,
    /// The video being recorded, one frame per [`Self::show`] (silx
    /// `VideoAction._video360` with its progress dialog).
    #[cfg(not(target_arch = "wasm32"))]
    video: Option<VideoRecorder>,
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
        force_extension(path, self.extension())
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn encode(self, rgba: &[u8], w: u32, h: u32) -> Result<Vec<u8>, SaveError> {
        match self {
            Self::Png => Ok(encode_png(rgba, w, h)?),
            Self::Jpeg => Ok(crate::render::jpeg::encode_jpeg(rgba, w, h)),
        }
    }
}

/// `path` with `.ext` appended unless it already ends with it, case-insensitively
/// (silx forces the extension of the selected filter; a name no longer than the
/// extension always gets it).
pub(crate) fn force_extension(path: &Path, ext: &str) -> PathBuf {
    let suffix = format!(".{ext}");
    let name = path.as_os_str().to_string_lossy();
    if name.len() > suffix.len() && name.to_lowercase().ends_with(&suffix) {
        path.to_path_buf()
    } else {
        PathBuf::from(format!("{name}{suffix}"))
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
            group_properties: GroupPropertiesState::default(),
            show_properties: true,
            position_info: ScenePositionInfo::new(),
            rotating: false,
            scene_size_px: (1024, 768),
            // silx `PrintSnapshotAction` (plot3d/actions/io.py:166).
            #[cfg(not(target_arch = "wasm32"))]
            print_dialog: PrintDialog::with_title("Print Plot3D snapshot"),
            #[cfg(not(target_arch = "wasm32"))]
            video: None,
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
    #[cfg(not(target_arch = "wasm32"))]
    pub fn save_snapshot(
        &mut self,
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
    /// `CopyAction`). Absent on wasm32, which has no clipboard backend.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn copy_snapshot(
        &mut self,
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
    #[cfg(not(target_arch = "wasm32"))]
    pub fn print_snapshot(
        &mut self,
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

    /// Start recording a 360° rotation of `nb_frames` frames at `size_px` into
    /// `path` (silx `VideoAction`). Frames are then taken by
    /// [`Self::step_video`], which [`Self::show`] calls once per frame while
    /// the progress window is up.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn start_video(
        &mut self,
        path: &Path,
        format: VideoFormat,
        size_px: (u32, u32),
        nb_frames: usize,
    ) -> Result<(), SaveError> {
        self.video = Some(VideoRecorder::new(path, format, size_px, nb_frames)?);
        Ok(())
    }

    /// Grab one frame of the running recording, then orbit by `360 / nb_frames`
    /// degrees (silx `_video360`). Returns `Ok(true)` while more frames are due
    /// and `Ok(false)` once the recording is complete or none is running.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn step_video(&mut self, render_state: &RenderState) -> Result<bool, SaveError> {
        let Some(mut video) = self.video.take() else {
            return Ok(false);
        };
        let size = video.size();
        let step = self
            .snapshot_rgba(render_state, size)
            .and_then(|rgba| video.push(&rgba));
        if let Err(e) = step {
            video.abort();
            return Err(e);
        }
        self.view
            .scene_mut()
            .rotate_scene(360.0 / video.nb_frames() as f32);
        if video.written() < video.nb_frames() {
            self.video = Some(video);
            Ok(true)
        } else {
            video.finish()?;
            Ok(false)
        }
    }

    /// Stop the running recording (silx Abort button): an MNG file is deleted,
    /// the frames of a PNG series stay.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn abort_video(&mut self) {
        if let Some(video) = self.video.take() {
            video.abort();
        }
    }

    /// Whether a recording is running.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn is_recording_video(&self) -> bool {
        self.video.is_some()
    }

    /// Record a whole video now, without the progress window.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn save_video(
        &mut self,
        render_state: &RenderState,
        path: &Path,
        format: VideoFormat,
        size_px: (u32, u32),
        nb_frames: usize,
    ) -> Result<(), SaveError> {
        self.start_video(path, format, size_px, nb_frames)?;
        while self.step_video(render_state)? {}
        Ok(())
    }

    /// Ask for a file name and format, then record the video at the scene's
    /// current size (silx `VideoAction._triggered`). `Ok(false)` when cancelled.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn record_video_dialog(&mut self) -> Result<bool, SaveError> {
        let dialog = rfd::FileDialog::new()
            .set_title("Save video as...")
            .add_filter("Serie of PNG files (*.png)", &["png"])
            .add_filter("Multiple-image Network Graphics file (*.mng)", &["mng"]);
        let Some(path) = dialog.save_file() else {
            return Ok(false);
        };
        let format = match path.extension().and_then(|e| e.to_str()) {
            Some(e) if e.eq_ignore_ascii_case("mng") => VideoFormat::Mng,
            _ => VideoFormat::PngSeries,
        };
        let path = format.apply_extension(&path);
        self.start_video(&path, format, self.scene_size_px, VIDEO_FRAMES)?;
        Ok(true)
    }

    /// Ask for a file name and format, then save a snapshot of the scene at its
    /// current size (silx `SaveAction`). `Ok(false)` when cancelled.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn save_snapshot_dialog(&mut self, render_state: &RenderState) -> Result<bool, SaveError> {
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

    /// The "Record Video" progress window with its Abort button (silx
    /// `_video360` dialog); takes the next frame while it is up.
    #[cfg(not(target_arch = "wasm32"))]
    fn video_progress(&mut self, ui: &mut Ui, render_state: &RenderState) {
        let Some((written, total)) = self.video.as_ref().map(|v| (v.written(), v.nb_frames()))
        else {
            return;
        };
        let mut abort = false;
        egui::Window::new("Record Video")
            .collapsible(false)
            .resizable(false)
            .show(ui.ctx(), |ui| {
                video_progress_bar(ui, written, total);
                abort = ui.button("Abort").clicked();
            });
        if abort {
            self.abort_video();
        } else {
            log_failure("video", self.step_video(render_state).map(|_| ()));
            ui.request_repaint();
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn snapshot_rgba(
        &mut self,
        render_state: &RenderState,
        size_px: (u32, u32),
    ) -> Result<Vec<u8>, SaveError> {
        self.view
            .scene_mut()
            .snapshot(render_state, size_px)
            .ok_or_else(|| SaveError::Readback("scene snapshot failed".into()))
    }

    /// Lay out the toolbar, optional properties column, and scene, handling
    /// interaction and painting. Returns the egui [`Response`] of the scene rect.
    pub fn show(&mut self, ui: &mut Ui, render_state: &RenderState) -> Response {
        #[cfg(target_arch = "wasm32")]
        let _ = render_state;
        // Toolbar (top): viewpoint presets + a properties-panel toggle.
        egui::Panel::top(ui.scope_id().with("scene_window_toolbar")).show(ui, |ui| {
            ui.horizontal(|ui| {
                let info = &mut self.position_info;
                interactive_mode_buttons_with(ui, self.view.scene_mut(), |ui| {
                    info.toggle_ui(ui);
                });
                viewpoint_menu(ui, self.view.scene_mut());
                ui.toggle_value(&mut self.rotating, "Rotate scene")
                    .on_hover_text("Rotate the 3D scene around the vertical axis");
                ui.checkbox(&mut self.show_properties, "Properties");
                // No GPU readback on wasm32, so no output toolbar after it.
                #[cfg(not(target_arch = "wasm32"))]
                ui.separator();
                // silx `OutputToolBar`: copy, save, video, print the `grabGL` snapshot.
                // Failures are only logged, like silx's `_logger.error`.
                #[cfg(not(target_arch = "wasm32"))]
                if ui
                    .button("Copy")
                    .on_hover_text("Copy a snapshot of the 3D scene to the clipboard")
                    .clicked()
                {
                    log_failure("copy", self.copy_snapshot(render_state, self.scene_size_px));
                }
                #[cfg(not(target_arch = "wasm32"))]
                if ui
                    .button("Save...")
                    .on_hover_text("Save a snapshot of the 3D scene")
                    .clicked()
                {
                    log_failure("save", self.save_snapshot_dialog(render_state).map(|_| ()));
                }
                #[cfg(not(target_arch = "wasm32"))]
                if ui
                    .button("Record video..")
                    .on_hover_text("Record a video of a 360 degrees rotation of the 3D scene.")
                    .clicked()
                {
                    log_failure("video", self.record_video_dialog().map(|_| ()));
                }
                #[cfg(not(target_arch = "wasm32"))]
                if ui
                    .button("Print...")
                    .on_hover_text("Print a snapshot of the 3D scene")
                    .clicked()
                {
                    self.print_dialog.open_with_system_printers();
                }
            });
        });
        #[cfg(not(target_arch = "wasm32"))]
        self.video_progress(ui, render_state);
        #[cfg(not(target_arch = "wasm32"))]
        match self.print_dialog.show(ui.ctx()) {
            Some(PrintDialogAction::Print { printer }) => log_failure(
                "print",
                self.print_snapshot(render_state, &printer, self.scene_size_px)
                    .map(|_| ()),
            ),
            #[cfg(not(target_arch = "wasm32"))]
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
            egui::Panel::left(ui.scope_id().with("scene_window_properties"))
                .default_size(PROPERTIES_WIDTH)
                .show(ui, |ui| {
                    self.properties.ui(ui, &mut self.view);
                    ui.separator();
                    egui::CollapsingHeader::new("Group properties")
                        .default_open(false)
                        .show(ui, |ui| {
                            let tree = self.view.scene_mut().tree_mut();
                            let root = tree.root();
                            scene_group_properties(ui, tree, root, &mut self.group_properties);
                        });
                    egui::CollapsingHeader::new("Object parameters")
                        .default_open(false)
                        .show(ui, |ui| {
                            egui::CollapsingHeader::new("Settings")
                                .default_open(true)
                                .show(ui, |ui| scene_settings(ui, self.view.scene_mut()));
                            scene_param_tree(ui, self.view.scene_mut().tree_mut());
                        });
                });
        }

        // Position/value readout (bottom). Shows the previous frame's pick — the
        // scene rect it picks against is only known after the central panel lays
        // out, so the update below feeds the next frame (one-frame lag, the
        // idiomatic egui immediate-mode trade-off).
        egui::Panel::bottom(ui.scope_id().with("scene_window_position_info")).show(ui, |ui| {
            self.position_info.ui(ui);
        });

        // Scene fills the rest.
        let response = egui::CentralPanel::default()
            .show(ui, |ui| {
                let response = self.view.show(ui);
                self.view.apply_plane_pan();
                response
            })
            .inner;
        let ppp = ui.ctx().pixels_per_point();
        self.scene_size_px = (
            (response.rect.width() * ppp).round().max(1.0) as u32,
            (response.rect.height() * ppp).round().max(1.0) as u32,
        );

        // Copy shortcut over the scene (silx `Plot3DWidget` adds `CopyAction`,
        // whose shortcut context is the widget).
        #[cfg(not(target_arch = "wasm32"))]
        if response.contains_pointer() && ui.input(|i| copy_shortcut_pressed(&i.events)) {
            log_failure("copy", self.copy_snapshot(render_state, self.scene_size_px));
        }
        // `SceneWindow` also adds the output toolbar's Save and Print actions
        // (`addActions(toolbar.actions())`), with the same widget shortcut context.
        #[cfg(not(target_arch = "wasm32"))]
        if response.contains_pointer() {
            if ui.input(|i| command_key_pressed(&i.events, egui::Key::S)) {
                log_failure("save", self.save_snapshot_dialog(render_state).map(|_| ()));
            }
            if ui.input(|i| command_key_pressed(&i.events, egui::Key::P)) {
                self.print_dialog.open_with_system_printers();
            }
        }

        // Update the readout from a left click on the scene while the
        // "Selection" toggle is on (silx `PickingModeAction.sigSceneClicked`).
        let rect = response.rect;
        let size_px = (
            (rect.width() * ppp).max(1.0),
            (rect.height() * ppp).max(1.0),
        );
        let click = self.view.scene().scene_click();
        let view = &mut self.view;
        self.position_info.on_scene_click(click, |(x, y)| {
            view.pick_reading(window_to_ndc((x * ppp, y * ppp), size_px))
        });

        response
    }
}

/// The `QProgressBar` of silx's `_video360` dialog (plot3d/actions/io.py:304-307)
/// at `value` of `maximum`: Fusion's groove and contents under the "%p%" label,
/// which `CE_ProgressBarLabel` draws in Text right of the bar's end and in
/// HighlightedText left of it (qfusionstyle.cpp:1259-1304). The dialog's 200 px
/// `adjustedSize` floor (qwidget.cpp:8767-8768) less its 11 px margins makes it
/// 178 px wide; `sizeHint` makes it `fm.height() + 8` high (qprogressbar.cpp:403).
#[cfg(not(target_arch = "wasm32"))]
fn video_progress_bar(ui: &mut Ui, value: usize, maximum: usize) -> Response {
    let font = crate::widget::form::body_text_font(ui);
    let font_height = crate::widget::qt_font_metrics::height(ui.ctx(), &font);
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(178.0, font_height + 8.0), egui::Sense::hover());
    let (value, maximum) = (value as i64, maximum as i64);
    let visuals = ui.visuals();
    let palette = [
        visuals.panel_fill,
        visuals.extreme_bg_color,
        visuals.selection.bg_fill,
    ];
    let colors = [visuals.text_color(), visuals.selection.stroke.color];
    ui.painter()
        .add(crate::widget::icons::fusion_paint::progress_bar(
            rect, palette, value, maximum,
        ));
    let total = maximum.max(1);
    let text = format!("{}%", (value as f64 * 100.0 / total as f64) as i64);
    let split = rect.min.x + (value * rect.width() as i64 / total) as f32;
    // `painter->drawText(rect, text, QTextOption)` (qfusionstyle.cpp:1299,
    // 1302) lays the label out through `qt_format_text` (qpainter.cpp:5985).
    let top = rect.top()
        + crate::widget::qt_font_metrics::drawn_text_offset(rect.height(), font_height)
        + crate::widget::qt_font_metrics::galley_shift(ui.ctx(), &font);
    for (clip, color) in [
        (rect.with_min_x(split), colors[0]),
        (rect.with_max_x(split), colors[1]),
    ] {
        let (x, galley) =
            crate::widget::icons::centred_line(ui.ctx(), rect.x_range(), &text, &font, color);
        ui.painter()
            .with_clip_rect(clip)
            .galley(egui::pos2(x, top), galley, color);
    }
    response
}

/// Whether `events` hold the platform Copy shortcut (silx `CopyAction`'s
/// `QKeySequence.Copy`): egui turns Ctrl/Cmd+C into [`egui::Event::Copy`], and
/// a backend that does not still delivers the key press.
#[cfg(not(target_arch = "wasm32"))]
fn copy_shortcut_pressed(events: &[egui::Event]) -> bool {
    events.iter().any(|e| matches!(e, egui::Event::Copy))
        || command_key_pressed(events, egui::Key::C)
}

/// Whether `events` hold Ctrl/Cmd+`key` (silx `QKeySequence.Save` / `.Print`).
#[cfg(not(target_arch = "wasm32"))]
fn command_key_pressed(events: &[egui::Event], key: egui::Key) -> bool {
    events.iter().any(|e| {
        matches!(
            e,
            egui::Event::Key {
                key: k,
                pressed: true,
                modifiers,
                ..
            } if *k == key && modifiers.command && !modifiers.shift && !modifiers.alt
        )
    })
}

/// Report a failed output action on stderr (silx logs it with `_logger.error`).
#[cfg(not(target_arch = "wasm32"))]
fn log_failure(action: &str, result: Result<(), SaveError>) {
    if let Err(e) = result {
        eprintln!("SceneWindow {action}: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `QWidget::grab` of silx's `_video360` dialog, Fusion offscreen at Noto
    /// Sans 9 pt: the bar 178 x 25, its "33%" at 12 of 36 on the baseline 17
    /// px down, white left of column 59 where the bar ends and black right.
    #[test]
    fn the_video_progress_bar_is_silx_s_fusion_bar() {
        use crate::widget::mask_tools::panel_hint_tests::{set_body_pt, with_noto};
        let out = std::rc::Rc::new(std::cell::Cell::new(egui::Rect::NOTHING));
        let o = out.clone();
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .with_size(egui::vec2(220.0, 60.0))
            .build_ui(move |ui| {
                ui.ctx()
                    .set_visuals(crate::widget::palette::fusion_visuals());
                o.set(video_progress_bar(ui, 12, 36).rect);
            });
        with_noto(&h.ctx);
        set_body_pt(&h.ctx, 9.0);
        h.run();
        let rect = out.get();
        assert_eq!(rect.size(), egui::vec2(178.0, 25.0));
        let mut labels = Vec::new();
        for clipped in &h.output().shapes {
            if let egui::Shape::Text(t) = &clipped.shape
                && t.galley.text() == "33%"
            {
                let baseline = t.pos.y + t.galley.rows[0].glyphs[0].pos.y;
                let color = t.galley.job.sections[0].format.color;
                labels.push((clipped.clip_rect.x_range(), baseline - rect.top(), color));
            }
        }
        let split = rect.min.x + 59.0;
        assert_eq!(
            labels,
            [
                (
                    egui::Rangef::new(split, rect.max.x),
                    17.0,
                    egui::Color32::BLACK
                ),
                (
                    egui::Rangef::new(rect.min.x, split),
                    17.0,
                    egui::Color32::WHITE
                ),
            ]
        );
    }

    fn key(key: egui::Key, modifiers: egui::Modifiers) -> egui::Event {
        egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        }
    }

    #[test]
    fn the_copy_shortcut_is_ctrl_c_or_the_copy_event() {
        assert!(copy_shortcut_pressed(&[egui::Event::Copy]));
        assert!(copy_shortcut_pressed(&[key(
            egui::Key::C,
            egui::Modifiers::COMMAND
        )]));
        assert!(!copy_shortcut_pressed(&[key(
            egui::Key::C,
            egui::Modifiers::NONE
        )]));
        assert!(!copy_shortcut_pressed(&[key(
            egui::Key::V,
            egui::Modifiers::COMMAND
        )]));
        assert!(!copy_shortcut_pressed(&[egui::Event::Cut]));
    }

    /// silx `PrintSnapshotAction` titles its `QPrintDialog` "Print Plot3D
    /// snapshot" (plot3d/actions/io.py:166).
    #[test]
    fn the_print_dialog_is_titled_as_silx_print_snapshot_action() {
        use egui_kittest::kittest::Queryable;
        let rs = crate::test_util::render_state();
        let mut window = SceneWindow::new(&rs, 0);
        window.print_dialog.open_with(Vec::new(), None);
        let h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .build_ui(|ui| {
                window.print_dialog.show(ui.ctx());
            });
        h.get_by_label("Print Plot3D snapshot");
        assert!(h.query_by_label("Print Plot").is_none());
    }

    #[test]
    fn save_and_print_shortcuts_are_ctrl_s_and_ctrl_p() {
        let ctrl = |k| [key(k, egui::Modifiers::COMMAND)];
        assert!(command_key_pressed(&ctrl(egui::Key::S), egui::Key::S));
        assert!(command_key_pressed(&ctrl(egui::Key::P), egui::Key::P));
        assert!(!command_key_pressed(&ctrl(egui::Key::S), egui::Key::P));
        assert!(!command_key_pressed(
            &[key(egui::Key::S, egui::Modifiers::NONE)],
            egui::Key::S
        ));
    }
}
