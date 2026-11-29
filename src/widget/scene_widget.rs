//! [`SceneWidget`] — an interactive 3D scene inside an egui `Ui`.
//!
//! The plot3d analogue of [`crate::widget::plot_widget::PlotView`]: it owns a
//! [`Camera`], the scene bounds, and the scene geometry; on each frame it
//! handles orbit/pan/zoom pointer interaction (driven by the pure helpers in
//! [`crate::core::scene3d::interaction`]) and registers the wgpu paint callback
//! ([`paint_scene3d_with`]) that renders the scene offscreen and blits it in.
//!
//! Port of silx `Plot3DWidget` + `SceneWidget`'s default `RotateCameraControl`
//! (`orbitAroundCenter=False`, wheel mode `"position"`): left-drag orbits around
//! the picked point under the press (scene centre on a miss), Ctrl+left-drag pans
//! on the picked depth plane, and the wheel zooms keeping the picked pixel
//! invariant — each gesture anchors on [`SceneWidget::pick`], the CPU stand-in
//! for silx's depth-buffer read. [`SceneWidget::set_interactive_mode`] selects the
//! mode (silx `setInteractiveMode`): [`SceneInteractiveMode::Rotate`] (default),
//! [`Pan`](SceneInteractiveMode::Pan) which swaps the orbit/pan bindings, or
//! [`Disabled`](SceneInteractiveMode::Disabled) which takes no pointer
//! interaction. The right button is unbound, as in silx's string modes.
//! The scene chrome (bounding box + RGB axes) is generated from the bounds via
//! [`Scene3dGeometry::add_bounding_box_with_axes`]; the geometry of the items in
//! [`SceneWidget::tree`] is merged in beneath the chrome (every channel,
//! via [`Scene3dGeometry::extend_from`]).

use crate::widget::palette::FusionEnabled;
use egui::{Color32, PointerButton, Pos2, Response, Sense, Ui};
use egui_wgpu::RenderState;

use crate::core::scene3d::axes::labelled_axes_chrome;
use crate::core::scene3d::camera::{
    Camera, CameraDirection, CameraFace, CameraMove, Orthographic, Perspective, Projection,
};
use crate::core::scene3d::interaction::{OrbitDrag, PanDrag, unproject_window, window_to_ndc};
use crate::core::scene3d::mat4::Vec3;
use crate::core::scene3d::pick::{picking_segment_in, segment_triangles_intersection};
use crate::core::scene3d::plane::segment_plane_intersect;
pub use crate::render::gpu_scene3d::PICK_POINT_MIN_PX;
use crate::render::gpu_scene3d::{
    OVERVIEW_SIZE_PX, PointMarker, Scene3dFog, Scene3dGeometry, Scene3dId, Scene3dShading,
    install_scene3d, paint_scene3d_with, set_scene3d, snapshot_scene3d_with,
};
use crate::render::scene3d_items::{
    Box3D, ClipPlane, ComplexCutPlane, ComplexField3D, ComplexIsosurface, CutPlane, Cylinder3D,
    HeightMapData, HeightMapRGBA, Hexagon3D, ImageData3D, ImageRgba3D, Isosurface, Mesh3D,
    ScalarField3D, Scatter2D, Scatter3D,
};
use crate::render::scene3d_tree::{DEFAULT_FOREGROUND, ItemId, SceneItem, SceneTree, TreeHit};
use crate::widget::scene_position_info::PositionReading;

/// Default scene background: silx `Plot3DWidget` clears to `(0.2, 0.2, 0.2, 1.0)`
/// (`Plot3DWidget.py:161`), i.e. grey 51.
const DEFAULT_BACKGROUND: Color32 = Color32::from_gray(51);
/// Default text colour (axis/tick labels): white, as silx `SceneWidget`
/// (`SceneWidget.py:373` `_textColor = 1., 1., 1., 1.`).
const DEFAULT_TEXT_COLOR: Color32 = Color32::WHITE;
/// XOR salt deriving the orientation indicator's companion [`Scene3dId`] from
/// the widget's id (per-scene uniform buffers force the overview's slaved
/// camera into a scene of its own). Collides with a user scene only if two
/// widget ids differ by exactly this value.
const OVERVIEW_ID_SALT: Scene3dId = 0x4F56_5256_4945_5750; // "OVRVIEWP"

/// Fog mode of the scene — port of silx `Plot3DWidget.FogMode`
/// (`Plot3DWidget.py:119-124`): either no fog or a linear fog fading the scene
/// content toward the background colour over its depth extent.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FogMode {
    /// No fog (the silx default).
    #[default]
    None,
    /// Linear fog over the scene's camera-space depth extent.
    Linear,
}

/// silx `_DirectionalLightProxy._updateLight`: the direction the light travels
/// for an azimuth/altitude pair in degrees; `(0, 0)` is the `(0, 0, -1)`
/// headlight.
fn light_direction(azimuth_deg: f32, altitude_deg: f32) -> [f32; 3] {
    let azimuth = azimuth_deg.to_radians();
    let mut delta = std::f32::consts::FRAC_PI_2 - altitude_deg.to_radians();
    if delta == 0.0 {
        // silx avoids the zenith position, where the azimuth is undefined.
        delta = 0.0001;
    }
    [
        -delta.sin() * azimuth.sin(),
        -delta.cos(),
        -delta.sin() * azimuth.cos(),
    ]
}

/// The viewport lighting, silx `Plot3DWidget.setLightMode`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LightMode {
    /// Meshes are drawn unlit (silx `None`).
    None,
    /// A directional headlight (silx `"directional"`, the default).
    #[default]
    Directional,
}

/// The camera interaction mode, silx `Plot3DWidget.setInteractiveMode`
/// (`Plot3DWidget.py:177-219`).
///
/// silx wires two-string modes plus `None`. [`Rotate`](Self::Rotate) (the
/// default, silx `RotateCameraControl`, `interaction.py:448-469`) orbits on
/// left-drag and pans on **Ctrl**+left-drag; [`Pan`](Self::Pan) (silx
/// `PanCameraControl`, `interaction.py:472-491`) swaps those two;
/// [`Disabled`](Self::Disabled) (silx `None`, `Plot3DWidget.py:186-187`) takes no
/// pointer interaction at all. The wheel zooms in `Rotate`/`Pan` and is inert in
/// `Disabled` — silx puts `CameraWheel` in *both* the default and the Ctrl
/// handler set, so the modifier never gates it.
///
/// The right mouse button is unbound in every string mode: silx binds it only in
/// the separate two-button `CameraControl` (`interaction.py:494-511`), which is
/// passed as a `StateMachine` instance rather than a string mode and is not
/// exposed here.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SceneInteractiveMode {
    /// Left-drag orbits, Ctrl+left-drag pans (silx `RotateCameraControl`).
    #[default]
    Rotate,
    /// Left-drag pans, Ctrl+left-drag orbits (silx `PanCameraControl`).
    Pan,
    /// Left-drag moves the cut plane along the view, Ctrl+left-drag orbits
    /// (silx `PanPlaneZoomOnWheelControl`, ScalarFieldView's "plane" mode). The
    /// widget only reports the drag ([`SceneWidget::plane_pan`]); the owner of
    /// the plane applies it.
    PanPlane,
    /// No pointer interaction (silx `setInteractiveMode(None)`).
    Disabled,
}

/// Which camera gesture the left button drives for a given mode + modifier.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LeftGesture {
    Orbit,
    Pan,
    PlanePan,
}

/// A running pan-plane drag, in physical pixels relative to the scene rect
/// (silx `PlanePan`: press window position, current position, and the NDC depth
/// the press picked, which the cursor is un-projected at).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PlanePanDrag {
    pub begin: (f32, f32),
    pub current: (f32, f32),
    pub ndc_z: f32,
}

impl SceneInteractiveMode {
    /// The gesture the left button performs given whether **Ctrl** is held.
    ///
    /// silx's `FocusManager` swaps its default handler set for the Ctrl set on
    /// key-press and back on key-release (`interaction.py:435-441`); the drag that
    /// begins under the active set keeps that handler for its whole life. So the
    /// choice is made once, at press: `Rotate` orbits (pans under Ctrl), `Pan`
    /// pans (orbits under Ctrl), `Disabled` does nothing.
    fn left_gesture(self, ctrl: bool) -> Option<LeftGesture> {
        match (self, ctrl) {
            (SceneInteractiveMode::Rotate, false)
            | (SceneInteractiveMode::Pan, true)
            | (SceneInteractiveMode::PanPlane, true) => Some(LeftGesture::Orbit),
            (SceneInteractiveMode::PanPlane, false) => Some(LeftGesture::PlanePan),
            (SceneInteractiveMode::Pan, false) | (SceneInteractiveMode::Rotate, true) => {
                Some(LeftGesture::Pan)
            }
            (SceneInteractiveMode::Disabled, _) => None,
        }
    }

    /// Whether a left click reports the scene position (silx's `selectCB` is
    /// wired on the rotate and pan camera controls only).
    fn selects_on_click(self) -> bool {
        matches!(
            self,
            SceneInteractiveMode::Rotate | SceneInteractiveMode::Pan
        )
    }

    /// Whether the wheel zooms in this mode (every mode but `Disabled`).
    fn wheel_zooms(self) -> bool {
        !matches!(self, SceneInteractiveMode::Disabled)
    }
}

/// What an arrow key does to the camera (silx `Plot3DWidget.keyPressEvent`):
/// Ctrl rotates the camera in place, Shift moves it, no modifier orbits the scene
/// centre. Qt compares `modifiers()` for equality, so any other combination
/// (e.g. Ctrl+Shift) falls through to the orbit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CameraKeyAction {
    Rotate(CameraDirection),
    Move(CameraMove),
    Orbit(CameraDirection),
}

fn camera_key_action(key: egui::Key, mods: egui::Modifiers) -> Option<CameraKeyAction> {
    let direction = match key {
        egui::Key::ArrowLeft => CameraDirection::Left,
        egui::Key::ArrowRight => CameraDirection::Right,
        egui::Key::ArrowUp => CameraDirection::Up,
        egui::Key::ArrowDown => CameraDirection::Down,
        _ => return None,
    };
    let only_ctrl = mods.command && !mods.shift && !mods.alt;
    let only_shift = mods.shift && !mods.command && !mods.alt;
    Some(if only_ctrl {
        CameraKeyAction::Rotate(direction)
    } else if only_shift {
        CameraKeyAction::Move(match direction {
            CameraDirection::Up => CameraMove::Up,
            CameraDirection::Down => CameraMove::Down,
            CameraDirection::Left => CameraMove::Left,
            CameraDirection::Right => CameraMove::Right,
        })
    } else {
        CameraKeyAction::Orbit(direction)
    })
}

/// Camera projection (silx `Plot3DWidget.setProjection`: `'perspective'` or
/// `'orthographic'`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SceneProjection {
    /// Perspective projection, field of view 30° (silx default).
    Perspective,
    /// Orthographic projection.
    Orthographic,
}

/// An interactive 3D scene widget. Construct with [`SceneWidget::new`], optionally
/// set the data bounds and content geometry, then call [`SceneWidget::show`] each
/// frame.
pub struct SceneWidget {
    id: Scene3dId,
    camera: Camera,
    /// Axis-aligned scene bounds `(min, max)`; the chrome and camera framing
    /// derive from these.
    bounds: (Vec3, Vec3),
    box_color: Color32,
    text_color: Color32,
    /// Axis name labels `(x, y, z)` of the LabelledAxes chrome; empty (the
    /// silx `Text2D` default) draws no name.
    axes_labels: [String; 3],
    background: Color32,
    /// Fog mode (silx `Plot3DWidget.setFogMode`); default off.
    fog_mode: FogMode,
    /// Phong shininess of the viewport light (silx `viewport.light.shininess`);
    /// 0 (no specular) for plain scenes, 32 in [`crate::ScalarFieldView`].
    light_shininess: f32,
    /// Light direction angles in degrees (silx `_DirectionalLightProxy`).
    light_azimuth: f32,
    light_altitude: f32,
    light_mode: LightMode,
    /// Whether the corner orientation indicator (disc + RGB axes) is drawn;
    /// on by default, as silx (`Plot3DWidget.py:165`).
    orientation_indicator: bool,
    /// Data-item geometry (excludes the box/axes chrome, which is regenerated
    /// from `bounds` on every upload). Rebuilt from `tree`.
    content: Scene3dGeometry,
    /// The item tree (silx `SceneWidget.getSceneGroup`). `content` is rebuilt
    /// from it whenever its revision moves past `synced_revision`.
    tree: SceneTree,
    synced_revision: u64,
    /// Handle kept to re-upload when the tree changes between frames.
    render_state: RenderState,
    /// Current camera interaction mode (silx `Plot3DWidget.setInteractiveMode`);
    /// `Rotate` by default, matching silx's default `RotateCameraControl`.
    interaction_mode: SceneInteractiveMode,
    /// silx `LabelledAxes.boxVisible`: the bounding box, grid ticks and axes
    /// labels.
    box_visible: bool,
    /// Whether the camera was reframed for a real viewport size yet (silx
    /// `resizeGL` runs `centerScene` on the first size, since the camera
    /// distance depends on the viewport aspect).
    sized: bool,
    /// In-progress orbit drag, if any. Driven by the left button whenever the
    /// active [`SceneInteractiveMode`] + Ctrl resolves to [`LeftGesture::Orbit`].
    orbit: Option<OrbitDrag>,
    /// In-progress pan drag, if any. Driven by the left button whenever the active
    /// [`SceneInteractiveMode`] + Ctrl resolves to [`LeftGesture::Pan`].
    pan: Option<PanDrag>,
    /// In-progress pan-plane drag ([`SceneInteractiveMode::PanPlane`]).
    plane_pan: Option<PlanePanDrag>,
    /// A gesture started during the current left press (silx `ClickOrDrag` left
    /// its click state); latched until the button is released.
    press_dragging: bool,
    /// Ctrl as carried by the latest left press event: silx picks the handler
    /// set at press, and the drag now starts later, past its threshold.
    ctrl_at_press: bool,
    plane_pan_available: bool,
    /// Tooltip of the "Pan plane" action: SceneWindow's by default, the field
    /// view's when [`Self::set_plane_pan_tooltip`] says so.
    plane_pan_tooltip: &'static str,
    /// The selected plane the mode last followed, and the plane point the
    /// current tree plane drag started from.
    followed_plane: Option<ItemId>,
    tree_plane_origin: Option<Vec3>,
    /// The left click released on the scene during the last [`Self::show`], in
    /// widget-local logical points (silx `Plot3DWidget.sigSceneClicked`).
    scene_click: Option<(f32, f32)>,
}

impl SceneWidget {
    /// Create a scene widget bound to `id`, installing the 3D GPU resources into
    /// `render_state` if needed. Starts with a unit-box scene framed from the
    /// silx front viewpoint (down the -Z axis).
    pub fn new(render_state: &RenderState, id: Scene3dId) -> Self {
        install_scene3d(render_state);

        let bounds = (Vec3::ZERO, Vec3::new(1.0, 1.0, 1.0));
        let mut camera = Camera::new(
            30.0,
            0.1,
            100.0,
            (1.0, 1.0),
            Vec3::new(0.0, 0.0, 1.0),
            Vec3::new(0.0, 0.0, -1.0),
            Vec3::new(0.0, 1.0, 0.0),
        );
        // silx's viewport camera opens face-on down -Z: `direction=(0, 0, -1)`,
        // `position=(0, 0, 12)` (viewport.py:221-223, camera.py:50); the only
        // startup adjustment is `centerScene()`. 'side' is a viewpoint-action
        // preset, not the default. Frame the front view.
        camera.extrinsic.reset(CameraFace::Front);
        camera.reset_camera(bounds);
        camera.adjust_depth_extent(bounds);

        let widget = SceneWidget {
            id,
            camera,
            bounds,
            box_color: DEFAULT_FOREGROUND,
            text_color: DEFAULT_TEXT_COLOR,
            axes_labels: [String::new(), String::new(), String::new()],
            background: DEFAULT_BACKGROUND,
            fog_mode: FogMode::None,
            light_shininess: 0.0,
            light_azimuth: 0.0,
            light_altitude: 0.0,
            light_mode: LightMode::default(),
            orientation_indicator: true,
            content: Scene3dGeometry::new(),
            tree: SceneTree::new(),
            synced_revision: 0,
            render_state: render_state.clone(),
            interaction_mode: SceneInteractiveMode::default(),
            sized: false,
            box_visible: true,
            orbit: None,
            pan: None,
            plane_pan: None,
            press_dragging: false,
            ctrl_at_press: false,
            plane_pan_available: false,
            plane_pan_tooltip: "Pan selected plane. Press Ctrl to rotate the scene.",
            followed_plane: None,
            tree_plane_origin: None,
            scene_click: None,
        };
        widget.upload(render_state);
        // Upload the orientation indicator's companion scene once: its
        // geometry is static, only its per-frame camera follows the widget's.
        set_scene3d(render_state, widget.overview_id(), &overview_geometry());
        widget
    }

    /// The render state the scene resources live in.
    pub(crate) fn render_state(&self) -> &RenderState {
        &self.render_state
    }

    /// Set the scene background colour (used to clear the offscreen target).
    /// Port of silx `Plot3DWidget.setBackgroundColor`.
    pub fn set_background(&mut self, color: Color32) {
        self.background = color;
    }

    /// The scene background colour (silx `Plot3DWidget.getBackgroundColor`).
    pub fn background(&self) -> Color32 {
        self.background
    }

    /// Set the foreground colour — the bounding-box wireframe stroke. Port of
    /// silx `SceneWidget.setForegroundColor` (`SceneWidget.py:648`, applied to
    /// the root `BoxWithAxes`). Re-uploads the chrome geometry.
    pub fn set_foreground_color(&mut self, render_state: &RenderState, color: Color32) {
        if self.box_color != color {
            self.box_color = color;
            self.tree.set_foreground_color(color);
            self.upload(render_state);
        }
    }

    /// The foreground (bounding-box) colour (silx `SceneWidget.getForegroundColor`).
    pub fn foreground_color(&self) -> Color32 {
        self.box_color
    }

    /// Set the text colour used for the scene's axis and tick labels. Port of
    /// silx `SceneWidget.setTextColor` (`SceneWidget.py:623`, forwarded to the
    /// root `LabelledAxes.tickColor` — which also tints the dashed tick lines
    /// at 60 % alpha, `scene/axes.py:110-118`). Re-uploads the chrome.
    pub fn set_text_color(&mut self, render_state: &RenderState, color: Color32) {
        if self.text_color != color {
            self.text_color = color;
            self.upload(render_state);
        }
    }

    /// The text colour (silx `SceneWidget.getTextColor`).
    pub fn text_color(&self) -> Color32 {
        self.text_color
    }

    /// Set the text labels of the three axes (silx `setAxesLabels`,
    /// `items/core.py:702-717`; `None` leaves an axis unchanged). Names draw
    /// at the box edge midpoints (`scene/axes.py:57-67`); the default empty
    /// string draws nothing.
    pub fn set_axes_labels(
        &mut self,
        xlabel: Option<&str>,
        ylabel: Option<&str>,
        zlabel: Option<&str>,
    ) {
        for (slot, label) in self.axes_labels.iter_mut().zip([xlabel, ylabel, zlabel]) {
            if let Some(label) = label {
                *slot = label.to_string();
            }
        }
        self.upload(&self.render_state);
    }

    /// The current axis labels `(x, y, z)` (silx `getAxesLabels`).
    pub fn axes_labels(&self) -> (&str, &str, &str) {
        (
            &self.axes_labels[0],
            &self.axes_labels[1],
            &self.axes_labels[2],
        )
    }

    /// Set the fog mode. Port of silx `Plot3DWidget.setFogMode`
    /// (`Plot3DWidget.py:279-288`: `viewport.fog.isOn = mode is FogMode.LINEAR`).
    pub fn set_fog_mode(&mut self, mode: FogMode) {
        self.fog_mode = mode;
    }

    /// The fog mode (silx `Plot3DWidget.getFogMode`).
    pub fn fog_mode(&self) -> FogMode {
        self.fog_mode
    }

    /// Set the lighting mode (silx `Plot3DWidget.setLightMode`).
    pub fn set_light_mode(&mut self, mode: LightMode) {
        self.light_mode = mode;
    }

    /// The lighting mode (silx `Plot3DWidget.getLightMode`).
    pub fn light_mode(&self) -> LightMode {
        self.light_mode
    }

    /// Set the Phong shininess of the viewport's directional light; `0`
    /// disables the specular term (the silx `DirectionalLight` default,
    /// `function.py:296-300`). `ScalarFieldView` sets 32
    /// (`ScalarFieldView.py:928`).
    pub fn set_light_shininess(&mut self, shininess: f32) {
        self.light_shininess = shininess;
    }

    /// The viewport light's Phong shininess (`0` = no specular).
    pub fn light_shininess(&self) -> f32 {
        self.light_shininess
    }

    /// Set the light's azimuth (angle from the -z axis in the zx plane) and
    /// altitude (angle above the horizontal plane), in degrees (silx
    /// `_DirectionalLightProxy.setAzimuthAngle` / `setAltitudeAngle`, which
    /// store `int(round(angle))`: whole degrees, ties to even).
    pub fn set_light_angles(&mut self, azimuth: f32, altitude: f32) {
        self.light_azimuth = azimuth.round_ties_even();
        self.light_altitude = altitude.round_ties_even();
    }

    /// The light's `(azimuth, altitude)` in degrees.
    pub fn light_angles(&self) -> (f32, f32) {
        (self.light_azimuth, self.light_altitude)
    }

    /// The per-frame shading options (fog + shininess) matching this widget's
    /// current state — the one owner used by both [`SceneWidget::show`] and
    /// [`SceneWidget::snapshot`], so the snapshot matches the screen.
    fn shading(&self) -> Scene3dShading {
        Scene3dShading {
            fog: (self.fog_mode == FogMode::Linear)
                .then(|| Scene3dFog::linear(&self.camera, self.bounds, self.background)),
            shininess: self.light_shininess,
            lighting: self.light_mode == LightMode::Directional,
            light_direction: light_direction(self.light_azimuth, self.light_altitude),
        }
    }

    /// Set whether to display the orientation indicator — the half-transparent
    /// disc with the RGB axes in the top-right corner, its camera slaved to the
    /// scene's. Port of silx `Plot3DWidget.setOrientationIndicatorVisible`
    /// (`Plot3DWidget.py:325-336`); on by default (`:165`).
    pub fn set_orientation_indicator_visible(&mut self, visible: bool) {
        self.orientation_indicator = visible;
    }

    /// Whether the orientation indicator is displayed (silx
    /// `Plot3DWidget.isOrientationIndicatorVisible`, `Plot3DWidget.py:320-323`).
    pub fn is_orientation_indicator_visible(&self) -> bool {
        self.orientation_indicator
    }

    /// The companion scene id holding the orientation indicator's geometry.
    fn overview_id(&self) -> Scene3dId {
        self.id ^ OVERVIEW_ID_SALT
    }

    /// The scene's centre of bounds (centre of rotation for orbit/pan).
    pub fn center(&self) -> Vec3 {
        (self.bounds.0 + self.bounds.1) * 0.5
    }

    /// Read-only access to the camera.
    pub fn camera(&self) -> &Camera {
        &self.camera
    }

    /// Mutable access to the camera (e.g. to apply a viewpoint preset).
    pub fn camera_mut(&mut self) -> &mut Camera {
        &mut self.camera
    }

    /// Set the axis-aligned scene bounds, re-frame the camera, and re-upload the
    /// chrome geometry.
    pub fn set_bounds(&mut self, render_state: &RenderState, bounds: (Vec3, Vec3)) {
        self.bounds = bounds;
        self.camera.reset_camera(bounds);
        self.camera.adjust_depth_extent(bounds);
        self.upload(render_state);
    }

    /// Set the scene bounds and re-upload the chrome **without** re-framing the
    /// camera, so the user's current orbit/zoom is preserved. Used when the data
    /// changes but the viewpoint should stay put — silx re-frames (`centerScene`)
    /// only on the first `setData`, not on subsequent updates. The depth frustum
    /// is still adjusted so the new bounds stay clipped correctly.
    pub fn set_bounds_keep_view(&mut self, render_state: &RenderState, bounds: (Vec3, Vec3)) {
        self.bounds = bounds;
        self.camera.adjust_depth_extent(bounds);
        self.upload(render_state);
    }

    /// The data-item geometry handed to the GPU (without the box/axes chrome),
    /// rebuilt first when the tree changed.
    pub fn content(&mut self) -> &Scene3dGeometry {
        self.sync_tree();
        &self.content
    }

    /// The item tree (silx `SceneWidget.getSceneGroup`).
    pub fn tree(&self) -> &SceneTree {
        &self.tree
    }

    /// Mutable item tree; changes reach `content`, picks and the GPU on the
    /// next read of any of them.
    pub fn tree_mut(&mut self) -> &mut SceneTree {
        &mut self.tree
    }

    /// Add `item` to the root group (silx `SceneWidget.addItem`-style).
    pub fn add_item(&mut self, item: impl SceneItem) -> ItemId {
        self.tree.add_to_root(item)
    }

    /// Add `item` to the root group at `index`, or last when `None` (silx
    /// `addItem(item, index)`).
    pub fn add_item_at(&mut self, item: impl SceneItem, index: Option<usize>) -> ItemId {
        match index {
            Some(i) => {
                let root = self.tree.root();
                self.tree
                    .insert_at(root, i, item)
                    .expect("the root is a group")
            }
            None => self.tree.add_to_root(item),
        }
    }

    /// Add a scalar volume, `(depth, height, width)` order, each at least 2
    /// (silx `addVolume`); `None` when the shape does not match `data`.
    pub fn add_volume(
        &mut self,
        data: &[f32],
        dims: (usize, usize, usize),
        index: Option<usize>,
    ) -> Option<ItemId> {
        let mut field = ScalarField3D::new();
        field
            .set_data(data, dims.0, dims.1, dims.2)
            .then(|| self.add_item_at(field, index))
    }

    /// Add a complex volume (silx `addVolume` with complex data).
    pub fn add_complex_volume(
        &mut self,
        re: &[f32],
        im: &[f32],
        dims: (usize, usize, usize),
        index: Option<usize>,
    ) -> Option<ItemId> {
        let mut field = ComplexField3D::new();
        field
            .set_data(re, im, dims.0, dims.1, dims.2)
            .then(|| self.add_item_at(field, index))
    }

    /// Add a 3D scatter (silx `add3DScatter`).
    pub fn add_3d_scatter(
        &mut self,
        x: &[f32],
        y: &[f32],
        z: &[f32],
        values: &[f64],
        index: Option<usize>,
    ) -> ItemId {
        self.add_item_at(Scatter3D::new().with_data(x, y, z, values), index)
    }

    /// Add a 2D scatter (silx `add2DScatter`).
    pub fn add_2d_scatter(
        &mut self,
        x: &[f64],
        y: &[f64],
        values: &[f64],
        index: Option<usize>,
    ) -> ItemId {
        self.add_item_at(Scatter2D::new().with_data(x, y, values), index)
    }

    /// Add a data image (silx `addImage` with a 2D array).
    pub fn add_image(
        &mut self,
        data: &[f64],
        width: usize,
        height: usize,
        index: Option<usize>,
    ) -> ItemId {
        self.add_item_at(ImageData3D::new().with_data(data, width, height), index)
    }

    /// Add an RGBA image (silx `addImage` with a 3D array).
    pub fn add_image_rgba(
        &mut self,
        pixels: &[Color32],
        width: usize,
        height: usize,
        index: Option<usize>,
    ) -> ItemId {
        self.add_item_at(ImageRgba3D::new().with_data(pixels, width, height), index)
    }

    /// Rebuild `content` from the tree and re-upload if the tree changed since
    /// the last sync. Every reader of `content` calls this first.
    fn sync_tree(&mut self) {
        if self.tree.revision() == self.synced_revision {
            return;
        }
        self.tree.sync_children();
        self.synced_revision = self.tree.revision();
        self.content = self.tree.geometry();
        self.upload(&self.render_state);
    }

    /// Set the scene bounds to those of everything drawn in the tree and
    /// re-frame the camera (silx recomputes the root bounds from its items).
    pub fn frame_tree(&mut self) {
        if let Some(b) = self.tree.scene_bounds() {
            let rs = self.render_state.clone();
            self.set_bounds(&rs, b);
        }
    }

    /// Rotate the camera around the scene centre by `angle` degrees (silx
    /// `Viewport.orbitCamera`).
    pub fn orbit_camera(&mut self, direction: CameraDirection, angle: f32) {
        let center = self.center();
        self.camera.extrinsic.orbit(direction, center, angle);
    }

    /// Move the camera relative to the image plane by `step` of the scene
    /// extent in NDC (silx `Viewport.moveCamera`, default step 0.1): the scene
    /// centre is shifted by `2 * step` in NDC and the camera moves the
    /// resulting distance.
    pub fn move_camera(&mut self, direction: CameraMove, step: f32) {
        let center = self.center();
        let view_center = self
            .camera
            .extrinsic
            .matrix()
            .transform_point(center, false);
        let proj = self.camera.intrinsic.matrix();
        let mut ndc = proj.transform_point(view_center, true);
        let step = step * 2.0;
        match direction {
            CameraMove::Up => ndc.y -= step,
            CameraMove::Down => ndc.y += step,
            CameraMove::Right => ndc.x -= step,
            CameraMove::Left => ndc.x += step,
            CameraMove::Forward => ndc.z += step,
            CameraMove::Backward => ndc.z -= step,
        }
        let Some(inv) = proj.inverse() else { return };
        let moved = inv.transform_point(ndc, true);
        let distance = (moved - view_center).length();
        self.camera.extrinsic.move_to(direction, distance);
    }

    /// Apply one arrow-key press (silx `Plot3DWidget.keyPressEvent`).
    fn apply_camera_key(&mut self, action: CameraKeyAction) {
        match action {
            CameraKeyAction::Rotate(d) => {
                self.camera.extrinsic.rotate(d, 1.0);
            }
            CameraKeyAction::Move(d) => self.move_camera(d, 0.1),
            CameraKeyAction::Orbit(d) => self.orbit_camera(d, 1.0),
        }
    }

    /// Change the camera projection and re-frame the scene (silx
    /// `Plot3DWidget.setProjection`: replaces `camera.intrinsic` with a fresh
    /// `Perspective(fovy=30)` / `Orthographic` of the viewport size, then
    /// `resetCamera`).
    pub fn set_projection(&mut self, projection: SceneProjection) {
        let size = self.camera.size();
        self.camera.intrinsic = match projection {
            SceneProjection::Perspective => {
                Projection::Perspective(Perspective::new(30.0, 0.1, 1.0, size))
            }
            SceneProjection::Orthographic => Projection::Orthographic(Orthographic::new(
                [0.0, 1.0, 1.0, 0.0],
                -1.0,
                1.0,
                size,
                true,
            )),
        };
        self.reset_camera();
    }

    /// The camera projection in use (silx `Plot3DWidget.getProjection`).
    pub fn projection(&self) -> SceneProjection {
        match self.camera.intrinsic {
            Projection::Perspective(_) => SceneProjection::Perspective,
            Projection::Orthographic(_) => SceneProjection::Orthographic,
        }
    }

    /// Re-frame the camera to the current bounds without changing orientation.
    pub fn reset_camera(&mut self) {
        self.camera.reset_camera(self.bounds);
        self.camera.adjust_depth_extent(self.bounds);
    }

    /// Set the camera to one of the predefined viewpoints (front/back/left/
    /// right/top/bottom/side) and re-frame the scene. Port of silx
    /// `_SetViewpointAction`: `camera.extrinsic.reset(face)` followed by
    /// `centerScene()`.
    pub fn set_viewpoint(&mut self, face: CameraFace) {
        self.camera.extrinsic.reset(face);
        self.camera.reset_camera(self.bounds);
        self.camera.adjust_depth_extent(self.bounds);
    }

    /// Set the camera interaction mode (silx `Plot3DWidget.setInteractiveMode`,
    /// `Plot3DWidget.py:177-219`): `Rotate` (default) orbits on left-drag and pans
    /// on Ctrl+left-drag, `Pan` swaps those, `Disabled` takes no pointer
    /// interaction. Any drag in progress is cancelled so the new binding takes
    /// effect on the next press rather than mid-gesture.
    pub fn set_interactive_mode(&mut self, mode: SceneInteractiveMode) {
        // silx returns at once for the current mode, leaving a drag untouched.
        if mode == self.interaction_mode {
            return;
        }
        self.interaction_mode = mode;
        self.orbit = None;
        self.pan = None;
        self.plane_pan = None;
    }

    /// Whether the "Pan plane" mode is offered (set by the owner of a movable
    /// plane while it is visible; silx enables the action only then).
    pub fn plane_pan_available(&self) -> bool {
        self.plane_pan_available
    }

    /// Replace the "Pan plane" tooltip (silx `ScalarFieldView` words the action
    /// for its cutting plane).
    pub fn set_plane_pan_tooltip(&mut self, tip: &'static str) {
        self.plane_pan_tooltip = tip;
    }

    /// Whether the "Pan plane" action is enabled: a field view offers its
    /// plane, or a drawn plane is selected (silx's action `setEnabled`).
    pub fn plane_pan_enabled(&self) -> bool {
        self.plane_pan_available || self.selected_plane().is_some()
    }

    /// Offer or withdraw the "Pan plane" mode. Withdrawing it while active falls
    /// back to `Rotate` (silx `ScalarFieldView._updateInteractiveMode`).
    pub fn set_plane_pan_available(&mut self, available: bool) {
        self.plane_pan_available = available;
        if !available && self.interaction_mode == SceneInteractiveMode::PanPlane {
            self.set_interactive_mode(SceneInteractiveMode::Rotate);
        }
    }

    /// The tree's current item when it is a drawn [`ClipPlane`] (silx
    /// `PlaneMixIn` selection): the plane "Pan plane" moves.
    pub fn selected_plane(&self) -> Option<ItemId> {
        let id = self.tree.selection().current()?;
        (self.tree.is_drawn(id) && self.tree.item::<ClipPlane>(id).is_some()).then_some(id)
    }

    /// Follow the tree selection as silx `_handleSelectionChanged` and the
    /// "Pan plane" action's `_selectionChanged`: selecting a plane enters
    /// `PanPlane`; selecting anything else (or hiding the plane) leaves it.
    fn follow_selected_plane(&mut self) {
        let selected = self.selected_plane();
        if selected == self.followed_plane {
            return;
        }
        if selected.is_some() {
            self.set_interactive_mode(SceneInteractiveMode::PanPlane);
        } else if self.interaction_mode == SceneInteractiveMode::PanPlane
            && !self.plane_pan_available
        {
            self.set_interactive_mode(SceneInteractiveMode::Rotate);
        }
        self.followed_plane = selected;
    }

    /// Move the selected [`ClipPlane`] to follow the pan-plane drag in
    /// progress (silx `PlanePan.drag`): the cursor's displacement at the depth
    /// picked on press, in the plane's holding frame, added to the point the
    /// drag started from and clamped to the group's bounds. Call after
    /// [`Self::show`]; `true` when the plane moved.
    pub fn apply_selected_plane_pan(&mut self) -> bool {
        let (Some(id), Some(drag)) = (self.selected_plane(), self.plane_pan) else {
            self.tree_plane_origin = None;
            return false;
        };
        let Some((frame, bounds)) = self.tree.holding_frame(id) else {
            return false;
        };
        let Some(current) = self.tree.item::<ClipPlane>(id).map(|c| c.plane().point()) else {
            return false;
        };
        let origin = *self.tree_plane_origin.get_or_insert(current);
        let size = self.camera.size();
        let at = |win| {
            let p = unproject_window(&self.camera, win, size, drag.ndc_z)?;
            Some(frame.inverse()?.transform_point(p, false))
        };
        let (Some(from), Some(to)) = (at(drag.begin), at(drag.current)) else {
            return false;
        };
        let mut point = origin + (to - from);
        if let Some((lo, hi)) = bounds {
            point = Vec3::new(
                point.x.clamp(lo.x, hi.x),
                point.y.clamp(lo.y, hi.y),
                point.z.clamp(lo.z, hi.z),
            );
        }
        if point == current {
            return false;
        }
        if let Some(c) = self.tree.item_mut::<ClipPlane>(id) {
            c.set_point(point);
        }
        true
    }

    /// The pan-plane drag in progress, if any; the plane's owner turns it into
    /// a plane move each frame.
    pub fn plane_pan(&self) -> Option<PlanePanDrag> {
        self.plane_pan
    }

    /// The current camera interaction mode.
    pub fn interactive_mode(&self) -> SceneInteractiveMode {
        self.interaction_mode
    }

    /// Orbit the scene about its centre around the vertical axis by
    /// `angle_degrees` (positive = the silx "left" orbit direction). Port of
    /// silx `RotateViewpoint`'s per-frame `viewport.orbitCamera("left", angle)`;
    /// the caller drives the animation (e.g. `angle = deg_per_sec * dt` each
    /// frame, requesting a repaint). The depth frustum is re-adjusted so the
    /// scene stays clipped correctly.
    pub fn rotate_scene(&mut self, angle_degrees: f32) {
        let center = self.center();
        self.camera
            .extrinsic
            .orbit(CameraDirection::Left, center, angle_degrees);
        self.camera.adjust_depth_extent(self.bounds);
    }

    /// Build the combined geometry (chrome + content) and upload it for this
    /// scene id.
    fn upload(&self, render_state: &RenderState) {
        set_scene3d(render_state, self.id, &self.build_geometry());
    }

    /// The chrome (unless hidden) followed by the data-item content.
    fn build_geometry(&self) -> Scene3dGeometry {
        let mut geometry = Scene3dGeometry::new();
        if self.box_visible {
            geometry.add_bounding_box_with_axes(self.bounds, self.box_color);
            self.add_tick_lines(&mut geometry);
            self.add_axes_labels(&mut geometry);
        }
        // Append every data-item channel beneath the chrome (points, meshes,
        // images, and textured meshes too — not only lines/triangles), so the
        // P1.x/P2.x items render through the widget.
        geometry.extend_from(&self.content);
        geometry
    }

    /// Show or hide the bounding box, grid and axes labels (silx
    /// `LabelledAxes.boxVisible`).
    pub fn set_box_visible(&mut self, render_state: &RenderState, visible: bool) {
        if self.box_visible != visible {
            self.box_visible = visible;
            self.upload(render_state);
        }
    }

    /// Whether the bounding box, grid and axes labels are shown.
    pub fn box_visible(&self) -> bool {
        self.box_visible
    }

    /// Dashed tick lines of the LabelledAxes chrome (silx
    /// `LabelledAxes._updateTicks`, `scene/axes.py:172-213`): per tick one
    /// segment across each of the two box planes containing its axis, drawn
    /// in the text colour at 60 % alpha (`axes.py:110-118`), dashed 5 px on /
    /// 10 px off in screen space (`axes.py:71-73`).
    fn add_tick_lines(&self, geometry: &mut Scene3dGeometry) {
        let chrome = labelled_axes_chrome(self.bounds, ["", "", ""]);
        let color = Color32::from_rgba_unmultiplied(
            self.text_color.r(),
            self.text_color.g(),
            self.text_color.b(),
            (self.text_color.a() as f32 * 0.6).round() as u8,
        );
        for &(a, b) in &chrome.tick_segments {
            geometry.add_dashed_line(a.to_array(), b.to_array(), color, 1.0, [5.0, 10.0], true);
        }
    }

    /// The LabelledAxes text — axis names and tick values — as depth-tested
    /// `Text2D` billboards in the foreground colour (silx `scene/axes.py:57-67`
    /// names, `:216-245` tick values; align/valign center, `Font(size=10)`).
    fn add_axes_labels(&self, geometry: &mut Scene3dGeometry) {
        let chrome = labelled_axes_chrome(
            self.bounds,
            [
                self.axes_labels[0].as_str(),
                self.axes_labels[1].as_str(),
                self.axes_labels[2].as_str(),
            ],
        );
        geometry.add_axes_text(&chrome, self.text_color);
    }

    /// The left click on the scene during the last [`Self::show`], as
    /// `(x, y)` logical points from the widget's top-left corner (silx
    /// `Plot3DWidget.sigSceneClicked`, emitted from the rotate and pan
    /// controls' `selectCB` when a press is released without a drag).
    pub fn scene_click(&self) -> Option<(f32, f32)> {
        self.scene_click
    }

    /// Lay out the scene over the available space, handle interaction, and paint.
    /// Returns the egui [`Response`] for the scene rect.
    pub fn show(&mut self, ui: &mut Ui) -> Response {
        self.sync_tree();
        self.follow_selected_plane();
        let (rect, response) = ui.allocate_exact_size(ui.available_size(), Sense::click_and_drag());
        let ppp = ui.ctx().pixels_per_point();
        let size_px = (
            (rect.width() * ppp).max(1.0),
            (rect.height() * ppp).max(1.0),
        );
        // Keep the camera aspect in sync so interaction un-projection matches the
        // rendered frame (paint_scene3d uses the same physical pixel size).
        self.camera.set_size(size_px);
        if !self.sized {
            self.sized = true;
            self.reset_camera();
        }
        // Arrow keys drive the camera while the widget has focus (silx
        // `Plot3DWidget.keyPressEvent`; the widget takes StrongFocus).
        if response.has_focus() {
            let actions: Vec<CameraKeyAction> = ui.ctx().input(|i| {
                i.events
                    .iter()
                    .filter_map(|e| match e {
                        egui::Event::Key {
                            key,
                            pressed: true,
                            modifiers,
                            ..
                        } => camera_key_action(*key, *modifiers),
                        _ => None,
                    })
                    .collect()
            });
            for a in actions {
                self.apply_camera_key(a);
            }
        }
        let center = self.center();

        // Pointer position in physical pixels relative to the scene rect's origin.
        let to_local = |p: Pos2| ((p.x - rect.min.x) * ppp, (p.y - rect.min.y) * ppp);
        // Where the button went down. A drag is only *recognised* after the pointer
        // clears egui's click-vs-drag threshold, by which point
        // `interact_pointer_pos` has already moved; anchoring the orbit/pan at the
        // press origin keeps that threshold travel from being silently dropped.
        let press_origin = ui.ctx().input(|i| i.pointer.press_origin());

        // Left drag — orbit or pan, chosen once at press from the interaction
        // mode and the Ctrl modifier. silx's FocusManager selects its default or
        // Ctrl handler set at press and keeps that handler for the whole drag
        // (interaction.py:435-441), so the gesture never switches mid-drag even if
        // Ctrl is toggled. `Rotate` orbits (pans under Ctrl), `Pan` pans (orbits
        // under Ctrl), `Disabled` binds nothing. The modifier is read as egui's
        // `command` (Ctrl on Windows/Linux, ⌘ on macOS) to mirror Qt's default
        // Ctrl↔Meta swap that makes silx's "Ctrl" the ⌘ key on macOS.
        //
        // Orbit pivots on the picked object point under the press (silx
        // CameraSelectRotate.beginDrag, orbitAroundCenter=False,
        // interaction.py:150-161), a miss falling back to the scene centre; the
        // pan plane sits at the picked depth (silx CameraSelectPan.beginDrag:
        // `ndcZ = _pickNdcZGL(x, y)`, interaction.py:226-235), a miss reading the
        // cleared depth buffer — the far plane (NDC z = 1). The right button is
        // unbound in every string mode, as silx (it binds RIGHT only in the
        // separate two-button CameraControl, interaction.py:494-511).
        let primary_down = ui.ctx().input(|i| i.pointer.primary_down());
        let cursor = ui.ctx().input(|i| i.pointer.latest_pos());
        if let Some(command) = ui.ctx().input(|i| {
            i.events.iter().rev().find_map(|e| match e {
                egui::Event::PointerButton {
                    button: PointerButton::Primary,
                    pressed: true,
                    modifiers,
                    ..
                } => Some(modifiers.command),
                _ => None,
            })
        }) {
            self.ctrl_at_press = command;
        }
        // silx starts the drag on the first move past its own threshold, not
        // egui's click-vs-drag distance.
        if !self.press_dragging
            && primary_down
            && response.is_pointer_button_down_on()
            && let Some(p) = press_origin
            && let Some(cur) = cursor
            && silx_drag_started(((cur.x - p.x) * ppp, (cur.y - p.y) * ppp))
        {
            let win = to_local(p);
            match self.interaction_mode.left_gesture(self.ctrl_at_press) {
                Some(LeftGesture::Orbit) => {
                    let pivot = self
                        .pick(window_to_ndc(win, size_px))
                        .map_or(center, |hit| hit.position);
                    self.orbit = Some(OrbitDrag::begin(&self.camera, win, pivot));
                }
                Some(LeftGesture::Pan) => {
                    let plane_z = self
                        .pick(window_to_ndc(win, size_px))
                        .map_or(1.0, |hit| hit.ndc_depth);
                    self.pan = Some(PanDrag::begin(win, size_px, plane_z));
                }
                Some(LeftGesture::PlanePan) => {
                    // silx PlanePan.beginDrag reads the depth under the press.
                    let ndc_z = self
                        .pick(window_to_ndc(win, size_px))
                        .map_or(1.0, |hit| hit.ndc_depth);
                    self.plane_pan = Some(PlanePanDrag {
                        begin: win,
                        current: win,
                        ndc_z,
                    });
                }
                None => {}
            }
            self.press_dragging =
                self.orbit.is_some() || self.pan.is_some() || self.plane_pan.is_some();
        }
        // silx reports a click only when the press landed on something
        // (`ndcZ != 1.0`, interaction.py:140-147).
        self.scene_click = if self.interaction_mode.selects_on_click()
            && !self.press_dragging
            && response.clicked_by(PointerButton::Primary)
        {
            response
                .interact_pointer_pos()
                .filter(|&p| {
                    self.pick(window_to_ndc(to_local(p), size_px))
                        .is_some_and(|hit| hit.ndc_depth != 1.0)
                })
                .map(|p| (p.x - rect.min.x, p.y - rect.min.y))
        } else {
            None
        };
        if self.press_dragging
            && primary_down
            && let Some(p) = cursor
        {
            let local = to_local(p);
            if let Some(orbit) = self.orbit {
                orbit.update(&mut self.camera, local, size_px);
            }
            if let Some(mut pan) = self.pan {
                pan.update(&mut self.camera, local, size_px);
                self.pan = Some(pan);
            }
            if let Some(drag) = self.plane_pan.as_mut() {
                drag.current = local;
            }
        }
        if !primary_down {
            self.press_dragging = false;
            self.orbit = None;
            self.pan = None;
            self.plane_pan = None;
        }

        // Zoom — wheel while hovering. Un-project the cursor at its own picked
        // depth so the pixel under the mouse stays invariant (silx CameraWheel
        // mode "position", interaction.py:329-341); a miss anchors at the far
        // plane, as silx's depth-buffer read does.
        //
        // silx applies a FIXED ±0.2 step once per wheel EVENT, magnitude-
        // independent (one Qt `wheelEvent` → one `handleEvent("wheel", …)`,
        // Plot3DWidget.py:407-416 → interaction.py:340-341), so this reads the
        // raw `MouseWheel` events, not the frame's `smooth_scroll_delta` —
        // egui's sum-conserving smoothing dribbles one notch over N frames,
        // and a per-frame trigger would fire the full step N times (0.8^N per
        // notch, frame-rate-dependent). Same per-notch family as the 2D
        // calibration (R1-8), but the exponential composition trick does not
        // apply here because silx's 3D step does not scale with the angle.
        // silx keeps `CameraWheel` in both the default and the Ctrl handler set
        // for `Rotate`/`Pan` but has no handler at all for `None`, so the wheel
        // zooms in every mode except `Disabled`.
        // While the left button is held in a camera mode, silx's FocusManager
        // routes the wheel to the handler that took the press, which ignores it.
        let button_held = primary_down && self.interaction_mode.left_gesture(false).is_some();
        if self.interaction_mode.wheel_zooms()
            && !button_held
            && let Some(p) = response.hover_pos()
        {
            let steps = ui.input(|i| wheel_zoom_steps(&i.events));
            let ndc = window_to_ndc(to_local(p), size_px);
            for zoom_in in steps {
                // Re-pick per step: each zoom moves the camera, and silx
                // re-reads the depth buffer on every event.
                let ndc_z = self.pick(ndc).map_or(1.0, |hit| hit.ndc_depth);
                self.camera.zoom_at(ndc, ndc_z, zoom_in);
            }
        }

        // Keep the scene within the depth frustum after any interaction.
        self.camera.adjust_depth_extent(self.bounds);

        paint_scene3d_with(
            ui,
            rect,
            self.id,
            &self.camera,
            self.background,
            self.shading(),
            self.orientation_indicator.then(|| self.overview_id()),
        );
        response
    }

    /// Render the current scene at `size_px` physical pixels from the widget's
    /// camera, returning it as tightly packed RGBA8 (`width * height * 4`, top
    /// row first), or `None` if the GPU readback fails. Off-screen and
    /// synchronous — independent of the egui frame loop — so it suits saving a
    /// scene to an image file (pair with [`crate::encode_png`]).
    pub fn snapshot(&mut self, render_state: &RenderState, size_px: (u32, u32)) -> Option<Vec<u8>> {
        self.sync_tree();
        snapshot_scene3d_with(
            render_state,
            self.id,
            &self.camera,
            self.background,
            size_px,
            self.shading(),
            self.orientation_indicator.then(|| self.overview_id()),
        )
    }

    /// Pick the scene geometry under a click at normalized device coordinates
    /// `ndc` (`x, y ∈ [-1, 1]`; convert a widget-local pixel with
    /// [`window_to_ndc`]). Returns the nearest hit (smallest NDC depth) among the
    /// data surfaces and scatter points, or `None` if the ray misses everything
    /// or the camera is singular.
    ///
    /// Port of silx `SceneWidget.pickItems`: it builds the picking segment
    /// ([`picking_segment_in`]) and intersects it with the data triangles
    /// ([`segment_triangles_intersection`] over
    /// `Scene3dGeometry::pick_triangles` — flat fills, lit meshes,
    /// iso-surfaces); scatter points are hit-tested by projecting each to NDC
    /// and keeping those inside the silx square of half-size
    /// `max(size / 2, `[`PICK_POINT_MIN_PX`]`)` pixels (1 px for height-map
    /// vertices) around the click;
    /// Scatter2D-LINES data points via the [`PICK_LINE_TOLERANCE_PX`] square
    /// test (silx `_pickPoints`); image quads by plane intersection with a
    /// pixel row/column payload (silx `_Image._pickFull`). The bounding-box /
    /// axes chrome is excluded (it is not part of the data content), matching
    /// silx picking scene items rather than the frame.
    ///
    /// Uses the camera's current viewport size, so call after [`SceneWidget::show`]
    /// has run this frame (it syncs the camera aspect to the rendered rect).
    pub fn pick(&mut self, ndc: (f32, f32)) -> Option<ScenePick> {
        self.pick_items(ndc)
            .into_iter()
            .map(|hit| hit.pick)
            .min_by(|a, b| a.ndc_depth.total_cmp(&b.ndc_depth))
    }

    /// What silx `PositionInfoWidget.pick` reads under `ndc`: the closest hit
    /// among the supported item kinds (a later item wins a depth tie, `<=`),
    /// with its label, scene position and data. `None` when nothing
    /// supported is hit.
    pub fn pick_reading(&self, ndc: (f32, f32)) -> Option<PositionReading> {
        self.pick_reading_where(ndc, &|_| true)
    }

    /// [`Self::pick_reading`] further restricted by `pickable`.
    pub fn pick_reading_where(
        &self,
        ndc: (f32, f32),
        pickable: &dyn Fn(ItemId) -> bool,
    ) -> Option<PositionReading> {
        let tree = &self.tree;
        let mut best: Option<ItemPick> = None;
        for hit in self.pick_items_where(ndc, &|id| reading_supported(tree, id) && pickable(id)) {
            if best.is_none_or(|b| hit.pick.ndc_depth <= b.pick.ndc_depth) {
                best = Some(hit);
            }
        }
        let hit = best?;
        Some(PositionReading {
            position: hit.pick.position,
            item: tree.label(hit.item).unwrap_or_default().to_owned(),
            data: reading_data(tree, hit.item, &hit.pick),
            ndc_depth: hit.pick.ndc_depth,
        })
    }

    /// Every item hit under `ndc`, in tree order (silx
    /// `SceneWidget.pickItems`: top-down, left to right), each with its own
    /// nearest hit. Hidden nodes and nodes under a hidden group are skipped.
    /// Reads the tree directly.
    pub fn pick_items(&self, ndc: (f32, f32)) -> Vec<ItemPick> {
        self.pick_items_where(ndc, &|_| true)
    }

    /// [`Self::pick_items`] restricted to the items `pickable` accepts (silx's
    /// `condition` argument).
    pub fn pick_items_where(
        &self,
        ndc: (f32, f32),
        pickable: &dyn Fn(ItemId) -> bool,
    ) -> Vec<ItemPick> {
        let camera = &self.camera;
        self.tree
            .pick_items(camera, ndc, pickable, &mut |geometry, z_range| {
                pick_content(camera, geometry, ndc, z_range)
            })
            .into_iter()
            .map(|(item, hit)| ItemPick {
                item,
                pick: match hit {
                    TreeHit::Geometry(pick) => pick,
                    TreeHit::ClipPlane {
                        position,
                        ndc_depth,
                    } => ScenePick {
                        position,
                        ndc_depth,
                        kind: ScenePickKind::ClipPlane,
                    },
                },
            })
            .collect()
    }
}

/// silx `PositionInfoWidget._SUPPORTED_ITEMS`. The colormapped mesh is not a
/// `Mesh` subclass in silx, so it is not read.
fn reading_supported(tree: &SceneTree, id: ItemId) -> bool {
    tree.item::<Scatter3D>(id).is_some()
        || tree.item::<Scatter2D>(id).is_some()
        || tree.item::<ImageData3D>(id).is_some()
        || tree.item::<ImageRgba3D>(id).is_some()
        || tree.item::<HeightMapData>(id).is_some()
        || tree.item::<HeightMapRGBA>(id).is_some()
        || tree.item::<Mesh3D>(id).is_some()
        || tree.item::<Box3D>(id).is_some()
        || tree.item::<Cylinder3D>(id).is_some()
        || tree.item::<Hexagon3D>(id).is_some()
        || tree.item::<CutPlane>(id).is_some()
        || tree.item::<Isosurface>(id).is_some()
        || tree.item::<ComplexCutPlane>(id).is_some()
        || tree.item::<ComplexIsosurface>(id).is_some()
}

/// The data silx's `PickingResult.getData` returns for `pick` on item `id`
/// (empty when the item has none).
fn reading_data(tree: &SceneTree, id: ItemId, pick: &ScenePick) -> Vec<f64> {
    let point_index = match pick.kind {
        ScenePickKind::Point { index }
        | ScenePickKind::LinePoint { index }
        | ScenePickKind::SolidVertex { index } => Some(index),
        _ => None,
    };
    let rgba = |c: Color32| {
        let [r, g, b, a] = c.to_srgba_unmultiplied();
        vec![r, g, b, a].into_iter().map(f64::from).collect()
    };
    if let Some(s) = tree.item::<Scatter3D>(id) {
        return point_index
            .and_then(|i| s.value_data().get(i).copied())
            .into_iter()
            .collect();
    }
    if let Some(s) = tree.item::<Scatter2D>(id) {
        return point_index
            .and_then(|i| s.value_data().get(i).copied())
            .into_iter()
            .collect();
    }
    let xyz = |p: Option<[f32; 3]>| p.map_or_else(Vec::new, |p| p.map(f64::from).to_vec());
    if let Some(m) = tree.item::<Mesh3D>(id) {
        return point_index.map_or_else(Vec::new, |i| xyz(m.position_at(i)));
    }
    if let Some(b) = tree.item::<Box3D>(id) {
        return point_index.map_or_else(Vec::new, |i| xyz(b.position_at_vertex(i)));
    }
    if let Some(c) = tree.item::<Cylinder3D>(id) {
        return point_index.map_or_else(Vec::new, |i| xyz(c.position_at_vertex(i)));
    }
    if let Some(h) = tree.item::<Hexagon3D>(id) {
        return point_index.map_or_else(Vec::new, |i| xyz(h.position_at_vertex(i)));
    }
    // A transformed image is drawn as a textured mesh: its pixel follows
    // from the hit's texture coordinate.
    let pixel = |(w, h): (usize, usize)| match pick.kind {
        ScenePickKind::Image { row, col, .. } => Some((row, col)),
        ScenePickKind::TexturedSurface { uv, .. } => Some((
            ((uv[1] * h as f32) as usize).min(h.saturating_sub(1)),
            ((uv[0] * w as f32) as usize).min(w.saturating_sub(1)),
        )),
        _ => None,
    };
    if let Some(img) = tree.item::<ImageData3D>(id) {
        let Some((row, col)) = pixel(img.dimensions()) else {
            return Vec::new();
        };
        let (w, _) = img.dimensions();
        return img.data().get(row * w + col).copied().into_iter().collect();
    }
    if let Some(img) = tree.item::<ImageRgba3D>(id) {
        let Some((row, col)) = pixel(img.dimensions()) else {
            return Vec::new();
        };
        return img.pixel(row, col).map_or_else(Vec::new, rgba);
    }
    if let Some(hm) = tree.item::<HeightMapData>(id) {
        let (w, _) = hm.dimensions();
        return point_index
            .and_then(|i| hm.value_at_pixel(i / w, i % w))
            .into_iter()
            .collect();
    }
    if let Some(hm) = tree.item::<HeightMapRGBA>(id) {
        let (w, _) = hm.dimensions();
        return point_index
            .and_then(|i| hm.color_at_pixel(i / w, i % w))
            .map_or_else(Vec::new, rgba);
    }
    // Iso-surface and cut plane read the volume they are children of.
    let parent = tree.parent(id);
    let value = if let Some(field) = parent.and_then(|p| tree.item::<ScalarField3D>(p)) {
        if tree.item::<Isosurface>(id).is_some() {
            field.isosurface_value_at(pick.position)
        } else if tree.item::<CutPlane>(id).is_some() {
            field.cut_plane_value_at(pick.position)
        } else {
            None
        }
    } else if let Some(field) = parent.and_then(|p| tree.item::<ComplexField3D>(p)) {
        if tree.item::<ComplexIsosurface>(id).is_some() {
            field.isosurface_value_at(pick.position)
        } else if let Some(plane) = tree.item::<ComplexCutPlane>(id) {
            field.cut_plane_value_at(plane, pick.position)
        } else {
            None
        }
    } else {
        None
    };
    if let Some(v) = value {
        return vec![f64::from(v)];
    }
    Vec::new()
}

/// The nearest hit of `content` under `ndc` (the body of [`SceneWidget::pick`]).
fn pick_content(
    camera: &Camera,
    content: &Scene3dGeometry,
    ndc: (f32, f32),
    z_range: (f32, f32),
) -> Option<ScenePick> {
    let segment = picking_segment_in(camera, ndc, z_range)?;
    let mvp = camera.matrix();

    let mut best: Option<ScenePick> = None;
    let mut consider = |cand: ScenePick| {
        if best.is_none_or(|b| cand.ndc_depth < b.ndc_depth) {
            best = Some(cand);
        }
    };

    // Surfaces: the nearest triangle hit (the list is depth-sorted).
    let triangles = content.pick_triangles();
    if let Some(hit) = segment_triangles_intersection(segment, &triangles).first() {
        let position = hit.position(segment.0, segment.1);
        let ndc_depth = mvp.transform_point(position, true).z;
        // silx `Scatter._pickSolid`: the data point with the largest
        // barycentric weight of the hit triangle.
        let nearest = (0..3)
            .rev() // ties go to the lowest corner, like numpy argmax
            .max_by(|&a, &b| hit.barycentric[a].total_cmp(&hit.barycentric[b]))
            .and_then(|c| content.pick_triangle_data_index(hit.triangle, c));
        consider(ScenePick {
            position,
            ndc_depth,
            kind: nearest.map_or(ScenePickKind::Surface, |index| ScenePickKind::SolidVertex {
                index,
            }),
        });
    }

    // Points: silx `_pickPoints` with the item's threshold (scatter
    // `max(size / 2, 3)` px, height map 1 px), a per-axis square (`|Δndc| <
    // 2·threshold/viewport`) over the picking segment's depth range.
    let (vw, vh) = camera.size();
    for (index, (world, pick_px)) in content.pick_points().into_iter().enumerate() {
        let p = mvp.transform_point(world, true);
        if !(z_range.0..=z_range.1).contains(&p.z) {
            continue; // outside the depth frustum (behind camera / clipped)
        }
        if (p.x - ndc.0).abs() < 2.0 * pick_px / vw.max(1.0)
            && (p.y - ndc.1).abs() < 2.0 * pick_px / vh.max(1.0)
        {
            consider(ScenePick {
                position: world,
                ndc_depth: p.z,
                kind: ScenePickKind::Point { index },
            });
        }
    }

    // Pick-only anchors (Scatter2D LINES mode): silx `_pickPoints` with a
    // 5 px threshold (items/scatter.py:424-434, called with threshold=5.0
    // from :511) — a per-axis square test `|Δndc| < threshold/viewport`
    // plus the segment depth range `z ∈ [-1, 1]`, nearest by depth.
    let square_ndc_x = PICK_LINE_TOLERANCE_PX / vw.max(1.0);
    let square_ndc_y = PICK_LINE_TOLERANCE_PX / vh.max(1.0);
    for (index, &pos) in content.line_pick_anchors().iter().enumerate() {
        let world = Vec3::new(pos[0], pos[1], pos[2]);
        let p = mvp.transform_point(world, true);
        if !(z_range.0..=z_range.1).contains(&p.z) {
            continue;
        }
        if (p.x - ndc.0).abs() < square_ndc_x && (p.y - ndc.1).abs() < square_ndc_y {
            consider(ScenePick {
                position: world,
                ndc_depth: p.z,
                kind: ScenePickKind::LinePoint { index },
            });
        }
    }

    // Image quads: silx `_Image._pickFull` (items/image.py:55-84) —
    // intersect the picking segment with the image plane; exactly one
    // crossing (a coplanar segment picks nothing), reject in front of the
    // origin edge, then floor to the pixel row/column and bounds-check.
    // The layer is axis-aligned in its z = origin.z plane, pixel (col,row)
    // spanning origin + (col..col+1, row..row+1)·scale.
    for (image, layer) in content.images.iter().enumerate() {
        let hits = segment_plane_intersect(
            segment.0,
            segment.1,
            Vec3::new(0.0, 0.0, 1.0),
            Vec3::new(0.0, 0.0, layer.origin[2]),
        );
        let [hit] = hits.as_slice() else {
            continue; // no crossing, or segment coplanar with the image
        };
        // World → image-frame (column, row) continuous coordinates.
        let col_f = (hit.x - layer.origin[0]) / layer.scale[0];
        let row_f = (hit.y - layer.origin[1]) / layer.scale[1];
        if col_f < 0.0 || row_f < 0.0 {
            continue; // outside image (silx rejects negatives)
        }
        let (col, row) = (col_f as usize, row_f as usize);
        if row >= layer.height as usize || col >= layer.width as usize {
            continue; // outside image
        }
        consider(ScenePick {
            position: *hit,
            ndc_depth: mvp.transform_point(*hit, true).z,
            kind: ScenePickKind::Image { image, row, col },
        });
    }

    // Textured meshes (the cut plane): silx's gesture anchors read the depth
    // buffer, which contains every rendered fragment — the cut plane included
    // (`interaction.py:153-156, 228-229, 331` via `viewport._pickNdcZGL`), so
    // orbit/pan/zoom anchor on the slice, not the far plane. The
    // `pick_triangles` channel deliberately excludes these (they are not raw
    // data triangles); intersect them here as their own channel so the
    // gesture depth read is geometry-complete like silx's buffer read.
    for (mesh, tm) in content.textured_meshes.iter().enumerate() {
        let tris: Vec<[Vec3; 3]> = tm
            .vertices
            .as_chunks::<3>()
            .0
            .iter()
            .map(|t| {
                [
                    Vec3::from_array(t[0]),
                    Vec3::from_array(t[1]),
                    Vec3::from_array(t[2]),
                ]
            })
            .collect();
        if let Some(hit) = segment_triangles_intersection(segment, &tris).first() {
            let position = hit.position(segment.0, segment.1);
            let uv_of = |corner: usize| tm.uvs[hit.triangle * 3 + corner];
            let hit_uv = [0, 1].map(|k| (0..3).map(|c| hit.barycentric[c] * uv_of(c)[k]).sum());
            consider(ScenePick {
                position,
                ndc_depth: mvp.transform_point(position, true).z,
                kind: ScenePickKind::TexturedSurface { mesh, uv: hit_uv },
            });
        }
    }

    // Volume slices (the cut plane): same depth-buffer reasoning as the
    // textured meshes above; the hit carries the voxel-frame position.
    for (slice, sm) in content.slices.iter().enumerate() {
        let tris: Vec<[Vec3; 3]> = sm
            .vertices
            .as_chunks::<3>()
            .0
            .iter()
            .map(|t| t.map(Vec3::from_array))
            .collect();
        if let Some(hit) = segment_triangles_intersection(segment, &tris).first() {
            let position = hit.position(segment.0, segment.1);
            let tc_of = |corner: usize| sm.tex_coords[hit.triangle * 3 + corner];
            let voxel = [0, 1, 2].map(|k| (0..3).map(|c| hit.barycentric[c] * tc_of(c)[k]).sum());
            consider(ScenePick {
                position,
                ndc_depth: mvp.transform_point(position, true).z,
                kind: ScenePickKind::VolumeSlice { slice, voxel },
            });
        }
    }

    best
}

/// Pixel threshold of the pick-anchor square test — silx picks `Scatter2D`
/// LINES mode at its data points with `threshold=5.0`
/// (`items/scatter.py:511`), tested as `|Δndc| < threshold/viewport` per axis
/// (`items/scatter.py:424-428`).
pub const PICK_LINE_TOLERANCE_PX: f32 = 5.0;

/// What [`SceneWidget::pick`] hit.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ScenePickKind {
    /// A data surface (a triangle of a fill, lit mesh, or iso-surface).
    Surface,
    /// The data point of a solid Scatter2D nearest the hit (silx
    /// `Scatter._pickSolid`), with its index in the item's data.
    SolidVertex { index: usize },
    /// A scatter point, with its index in the points channel.
    Point { index: usize },
    /// A pick-only data-point anchor (Scatter2D LINES mode — silx picks the
    /// data points, not the segments; `items/scatter.py:509-511`), with its
    /// index in the anchors channel.
    LinePoint { index: usize },
    /// An image-quad pixel (silx `_Image._pickFull`, `items/image.py:55-84`),
    /// with the layer's index in the images channel and the picked pixel's
    /// row/column in the image data.
    Image {
        image: usize,
        row: usize,
        col: usize,
    },
    /// A textured arbitrary-triangle mesh — the cut plane's colormapped slice
    /// (or a transformed image quad) — with its index in the textured-meshes
    /// channel. silx's gesture anchors read the depth buffer, which contains
    /// every rendered fragment including the cut plane
    /// (`interaction.py:153-156, 228-229, 331` via `viewport._pickNdcZGL`), so
    /// this channel keeps orbit/pan/zoom anchored on the slice.
    /// `uv` is the texture coordinate of the hit.
    TexturedSurface { mesh: usize, uv: [f32; 2] },
    /// A volume slice (the cut plane), with its index in the slices channel and
    /// the hit's position in the volume's voxel frame. Keeps orbit/pan/zoom
    /// anchored on the slice like silx's depth-buffer read.
    VolumeSlice { slice: usize, voxel: [f32; 3] },
    /// A [`crate::ClipPlane`] crossed inside its group's bounds (only from
    /// [`SceneWidget::pick_items`]).
    ClipPlane,
}

/// One item's nearest hit from [`SceneWidget::pick_items`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ItemPick {
    /// The picked tree node.
    pub item: ItemId,
    /// Its nearest hit; channel indices are local to the item's own geometry.
    pub pick: ScenePick,
}

/// The nearest scene hit from [`SceneWidget::pick`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScenePick {
    /// World-space position of the hit.
    pub position: Vec3,
    /// NDC depth `z ∈ [-1, 1]` of the hit (smaller is nearer the camera); the
    /// key used to choose the nearest across surfaces and points.
    pub ndc_depth: f32,
    /// Which channel was hit.
    pub kind: ScenePickKind,
}

/// `glLineWidth` of the indicator's axes: silx `Axes.__init__` `width=3.0`
/// (`primitives.py:870`).
const OVERVIEW_AXIS_WIDTH: f32 = 3.0;

/// The orientation indicator's scene — port of silx `_OverviewViewport.__init__`
/// (`Plot3DWidget.py:59-77`): a half-transparent white disc backdrop
/// (`ColorPoints(0, 0, 0, color=(1., 1., 1., 0.5), size=100)` with the `'o'`
/// marker, added first inside a depth-disabled group) and the RGB unit axes
/// (`primitives.Axes()`, `primitives.py:842-870`: unit lines from the origin
/// along +x red, +y green, +z blue). silx scales the whole scene by
/// `transforms.Scale(2.5)` (`Plot3DWidget.py:64`); the scale is baked into the
/// axis endpoints here (the screen-sized disc sprite is unaffected by it).
fn overview_geometry() -> Scene3dGeometry {
    let mut g = Scene3dGeometry::new();
    g.add_point(
        [0.0; 3],
        Color32::from_rgba_unmultiplied(255, 255, 255, 128),
        OVERVIEW_SIZE_PX as f32,
        PointMarker::Circle,
    );
    g.add_wide_line(
        [0.0; 3],
        [2.5, 0.0, 0.0],
        Color32::from_rgb(255, 0, 0),
        OVERVIEW_AXIS_WIDTH,
        true,
    );
    g.add_wide_line(
        [0.0; 3],
        [0.0, 2.5, 0.0],
        Color32::from_rgb(0, 255, 0),
        OVERVIEW_AXIS_WIDTH,
        true,
    );
    g.add_wide_line(
        [0.0; 3],
        [0.0, 0.0, 2.5],
        Color32::from_rgb(0, 0, 255),
        OVERVIEW_AXIS_WIDTH,
        true,
    );
    g
}

/// Whether a press-to-cursor displacement in device pixels starts a drag: the
/// 2D `ClickOrDrag` rule `dx² + dy² >= 5²`. (silx 3D squares the deltas twice,
/// a bug its own TODO flags; 5 px is its `DRAG_THRESHOLD_SQUARE_DIST` intent.)
fn silx_drag_started(d: (f32, f32)) -> bool {
    d.0 * d.0 + d.1 * d.1 >= 25.0
}

/// One 3D zoom trigger per raw `MouseWheel` event this frame, in delivery
/// order: `true` = zoom in (scroll up). silx's `_zoomToPosition` applies its
/// fixed 0.2 step exactly once per wheel event regardless of the wheel angle
/// (interaction.py:340-341), so the trigger count must equal the EVENT count —
/// never the number of frames egui's scroll smoothing spreads a notch over.
/// Horizontal-only wheel events (`delta.y == 0`) produce no trigger.
fn wheel_zoom_steps(events: &[egui::Event]) -> Vec<bool> {
    events
        .iter()
        .filter_map(|e| match e {
            egui::Event::MouseWheel { delta, .. } if delta.y != 0.0 => Some(delta.y > 0.0),
            _ => None,
        })
        .collect()
}

/// The seven predefined viewpoints in silx's menu order, each with its silx menu
/// label and tooltip (`actions/viewpoint.py`).
const VIEWPOINT_PRESETS: [(CameraFace, &str, &str); 7] = [
    (CameraFace::Front, "Front", "View along the -Z axis"),
    (CameraFace::Back, "Back", "View along the +Z axis"),
    (CameraFace::Top, "Top", "View along the -Y axis"),
    (CameraFace::Bottom, "Bottom", "View along the +Y axis"),
    (CameraFace::Right, "Right", "View along the -X axis"),
    (CameraFace::Left, "Left", "View along the +X axis"),
    (CameraFace::Side, "Side", "Side view"),
];

/// Rotate / Pan mode buttons — silx `InteractiveModeToolBar`'s
/// `RotateArcballAction` and `PanAction`. Returns `true` when the mode changed.
pub fn interactive_mode_buttons(ui: &mut Ui, scene: &mut SceneWidget) -> bool {
    interactive_mode_buttons_with(ui, scene, |_| {})
}

/// [`interactive_mode_buttons`] with `between` drawn after "Pan" and before
/// "Pan plane", where silx `SceneWindow` inserts its "Selection" toggle.
pub fn interactive_mode_buttons_with(
    ui: &mut Ui,
    scene: &mut SceneWidget,
    between: impl FnOnce(&mut Ui),
) -> bool {
    let before = scene.interactive_mode();
    let mut mode = before;
    ui.selectable_value(&mut mode, SceneInteractiveMode::Rotate, "Rotate")
        .on_hover_text("Rotate the view. Press Ctrl to pan.");
    ui.selectable_value(&mut mode, SceneInteractiveMode::Pan, "Pan")
        .on_hover_text("Pan the view. Press Ctrl to rotate.");
    between(ui);
    // silx always lists the action and disables it without a plane to move.
    let tip = scene.plane_pan_tooltip;
    ui.fusion_enabled_ui(scene.plane_pan_enabled(), |ui| {
        ui.selectable_value(&mut mode, SceneInteractiveMode::PanPlane, "Pan plane")
            .on_hover_text(tip)
            .on_disabled_hover_text(tip);
    });
    if mode != before {
        scene.set_interactive_mode(mode);
    }
    mode != before
}

/// Draw a viewpoint drop-down menu button (port of silx
/// `tools.ViewpointTools.ViewpointToolButton`): a `View` button whose menu sets
/// one of the seven predefined viewpoints on `scene`. Returns the chosen
/// [`CameraFace`] when a preset is selected this frame, otherwise `None`.
pub fn viewpoint_menu(ui: &mut Ui, scene: &mut SceneWidget) -> Option<CameraFace> {
    let mut chosen = None;
    ui.menu_button("View", |ui| {
        for (face, label, tip) in VIEWPOINT_PRESETS {
            if ui.button(label).on_hover_text(tip).clicked() {
                scene.set_viewpoint(face);
                chosen = Some(face);
                ui.close();
            }
        }
    })
    .response
    .on_hover_text("Reset the viewpoint to a defined position");
    chosen
}

#[cfg(test)]
mod tests {
    use crate::core::complex::ComplexMode;

    /// silx `CutPlane._pickFull` over `ComplexCutPlane`: the data is the plane's
    /// own mode's value at the floored voxel (`re = z`, `im = 1`, so Real is
    /// the z index and Absolute would be sqrt(z² + 1)).
    #[test]
    fn position_reading_of_a_complex_cut_plane_carries_its_mode_value() {
        let rs = egui_kittest::wgpu::create_render_state(
            egui_kittest::wgpu::default_wgpu_setup(),
            egui_wgpu::RendererOptions::default(),
        );
        let mut w = SceneWidget::new(&rs, 97);
        w.camera_mut().set_size((200.0, 200.0));
        let re: Vec<f32> = (0..27).map(|i| (i / 9) as f32).collect();
        let field = w
            .add_complex_volume(&re, &[1.0; 27], (3, 3, 3), None)
            .unwrap();
        w.frame_tree();
        w.set_viewpoint(CameraFace::Front);
        let cut = w.tree().children(field)[0];
        w.tree_mut().set_visible(cut, true);
        let plane = w.tree_mut().item_mut::<ComplexCutPlane>(cut).unwrap();
        plane.set_complex_mode(Some(ComplexMode::Real));
        plane.cut_plane_mut().set_normal(Vec3::new(0.0, 0.0, 1.0));
        plane.cut_plane_mut().set_point(Vec3::new(1.5, 1.5, 1.5));
        let r = w.pick_reading((0.0, 0.0)).expect("plane under the centre");
        assert_eq!(r.item, "ComplexCutPlane");
        assert_eq!(r.data, vec![1.0]);
    }

    #[test]
    fn typed_adders_build_the_item_and_honour_the_index() {
        let rs = egui_kittest::wgpu::create_render_state(
            egui_kittest::wgpu::default_wgpu_setup(),
            egui_wgpu::RendererOptions::default(),
        );
        let mut w = SceneWidget::new(&rs, 96);
        let vol = w
            .add_volume(&[0.0; 8], (2, 2, 2), None)
            .expect("2x2x2 volume");
        assert!(
            w.add_volume(&[0.0; 7], (2, 2, 2), None).is_none(),
            "shape mismatch"
        );
        let cvol = w.add_complex_volume(&[0.0; 8], &[1.0; 8], (2, 2, 2), None);
        let s3 = w.add_3d_scatter(&[0.0, 1.0], &[0.0; 2], &[0.0; 2], &[1.0, 2.0], None);
        let s2 = w.add_2d_scatter(&[0.0, 1.0], &[0.0; 2], &[1.0, 2.0], None);
        let img = w.add_image(&[1.0; 4], 2, 2, None);
        let rgba = w.add_image_rgba(&[Color32::RED; 4], 2, 2, None);
        let first = w.add_3d_scatter(&[5.0], &[5.0], &[5.0], &[1.0], Some(0));
        let root = w.tree().root();
        let expected = vec![first, vol, cvol.unwrap(), s3, s2, img, rgba];
        assert_eq!(w.tree().children(root), expected);
        assert_eq!(
            w.tree().item::<Scatter3D>(s3).unwrap().x_data(),
            &[0.0, 1.0]
        );
        assert_eq!(
            w.tree().item::<ImageData3D>(img).unwrap().dimensions(),
            (2, 2)
        );
        assert_eq!(
            w.tree().item::<ScalarField3D>(vol).unwrap().dimensions(),
            (2, 2, 2)
        );
    }

    #[test]
    fn tick_lines_are_dashed_in_screen_pixels() {
        // silx `LabelledAxes` ticks: `DashedLines` 5 px on / 10 px off.
        let rs = egui_kittest::wgpu::create_render_state(
            egui_kittest::wgpu::default_wgpu_setup(),
            egui_wgpu::RendererOptions::default(),
        );
        let mut w = SceneWidget::new(&rs, 95);
        w.set_bounds(&rs, (Vec3::new(0.0, 0.0, 0.0), Vec3::new(4.0, 4.0, 4.0)));
        let g = w.build_geometry();
        let dashed: Vec<_> = g.wide_lines.iter().filter(|l| l.dash != [0.0; 2]).collect();
        assert!(!dashed.is_empty(), "tick lines are dashed lines");
        assert!(dashed.iter().all(|l| l.dash == [5.0, 10.0]));
    }

    #[test]
    fn a_pan_plane_drag_moves_the_selected_clip_plane_within_its_group_bounds() {
        let rs = egui_kittest::wgpu::create_render_state(
            egui_kittest::wgpu::default_wgpu_setup(),
            egui_wgpu::RendererOptions::default(),
        );
        let mut w = SceneWidget::new(&rs, 94);
        w.add_item(crate::render::scene3d_items::Scatter3D::new().with_data(
            &[0.0, 1.0],
            &[0.0, 1.0],
            &[0.0, 1.0],
            &[0.0, 1.0],
        ));
        let plane = w.add_item(ClipPlane::new(
            Vec3::new(0.5, 0.5, 0.5),
            Vec3::new(0.0, 0.0, 1.0),
        ));
        let point = |w: &SceneWidget| w.tree().item::<ClipPlane>(plane).unwrap().plane().point();

        // Not selected: the mode stays Rotate.
        run_frames(&mut w, vec![vec![]]);
        assert_eq!(w.interactive_mode(), SceneInteractiveMode::Rotate);

        // Selecting the plane switches to PanPlane (silx `_handleSelectionChanged`).
        w.tree_mut().set_current_item(Some(plane));
        run_frames(&mut w, vec![vec![]]);
        assert_eq!(w.interactive_mode(), SceneInteractiveMode::PanPlane);

        let ctx = egui::Context::default();
        let a = egui::pos2(100.0, 100.0);
        let mut moved = false;
        let frames = [
            vec![egui::Event::PointerMoved(a)],
            vec![button(a, true)],
            vec![egui::Event::PointerMoved(egui::pos2(100.0, 60.0))],
            vec![egui::Event::PointerMoved(egui::pos2(100.0, 20.0))],
        ];
        for events in frames {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(200.0, 200.0),
                )),
                events,
                ..Default::default()
            };
            let _ = ctx.run_headless(input, |ui| {
                w.show(ui);
                moved |= w.apply_selected_plane_pan();
            });
        }
        assert!(moved, "the drag moved the plane");
        let p = point(&w);
        assert_ne!(p, Vec3::new(0.5, 0.5, 0.5));
        for c in [p.x, p.y, p.z] {
            assert!((0.0..=1.0).contains(&c), "clamped to the bounds: {p:?}");
        }

        // Deselecting leaves the mode.
        w.tree_mut().set_current_item(None);
        run_frames(&mut w, vec![vec![]]);
        assert_eq!(w.interactive_mode(), SceneInteractiveMode::Rotate);
    }

    /// Run `w.show` over a 200x200 screen, once per entry of `frames`.
    fn run_frames(w: &mut SceneWidget, frames: Vec<Vec<egui::Event>>) {
        let ctx = egui::Context::default();
        for events in frames {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(200.0, 200.0),
                )),
                events,
                ..Default::default()
            };
            let _ = ctx.run_headless(input, |ui| {
                w.show(ui);
            });
        }
    }

    fn button(pos: egui::Pos2, pressed: bool) -> egui::Event {
        egui::Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        }
    }

    #[test]
    fn a_left_click_reports_the_scene_position_but_a_drag_does_not() {
        let rs = egui_kittest::wgpu::create_render_state(
            egui_kittest::wgpu::default_wgpu_setup(),
            egui_wgpu::RendererOptions::default(),
        );
        let mut w = SceneWidget::new(&rs, 93);
        // An opaque sheet through the whole view, so every click lands on an item.
        let mut sheet = Scene3dGeometry::new();
        sheet.add_triangle(
            [-900.0, -900.0, 0.0],
            [900.0, -900.0, 0.0],
            [0.0, 900.0, 0.0],
            Color32::from_rgb(40, 90, 200),
        );
        w.add_item(GeometryItem::new(sheet));
        w.set_viewpoint(CameraFace::Front);
        let at = egui::pos2(60.0, 40.0);
        run_frames(
            &mut w,
            vec![
                vec![egui::Event::PointerMoved(at)],
                vec![button(at, true)],
                vec![button(at, false)],
            ],
        );
        assert_eq!(w.scene_click(), Some((60.0, 40.0)));

        let far = egui::pos2(160.0, 140.0);
        run_frames(
            &mut w,
            vec![
                vec![egui::Event::PointerMoved(at)],
                vec![button(at, true)],
                vec![egui::Event::PointerMoved(far)],
                vec![button(far, false)],
            ],
        );
        assert_eq!(w.scene_click(), None);
    }

    #[test]
    fn drag_threshold_is_five_pixels_euclidean() {
        assert!(!silx_drag_started((4.0, 0.0)));
        assert!(!silx_drag_started((3.0, 3.0)));
        assert!(silx_drag_started((5.0, 0.0)));
        assert!(silx_drag_started((0.0, -5.0)));
        assert!(silx_drag_started((3.0, 4.0)));
    }

    /// Press at (60, 40), move `dx` px right, release; whether the orbit began.
    fn press_move_orbits(id: u64, dx: f32) -> bool {
        let rs = egui_kittest::wgpu::create_render_state(
            egui_kittest::wgpu::default_wgpu_setup(),
            egui_wgpu::RendererOptions::default(),
        );
        let mut w = SceneWidget::new(&rs, id);
        let mut sheet = Scene3dGeometry::new();
        sheet.add_triangle(
            [-900.0, -900.0, 0.0],
            [900.0, -900.0, 0.0],
            [0.0, 900.0, 0.0],
            Color32::from_rgb(40, 90, 200),
        );
        w.add_item(GeometryItem::new(sheet));
        w.set_viewpoint(CameraFace::Front);
        let before = w.camera().extrinsic.position();
        let at = egui::pos2(60.0, 40.0);
        let to = egui::pos2(60.0 + dx, 40.0);
        run_frames(
            &mut w,
            vec![
                vec![egui::Event::PointerMoved(at)],
                vec![button(at, true)],
                vec![egui::Event::PointerMoved(to)],
                vec![],
                vec![button(to, false)],
            ],
        );
        w.camera().extrinsic.position() != before
    }

    /// Ctrl carried only by the press event (never in the frame input
    /// modifiers) must pick silx's Ctrl handler set: Rotate + Ctrl pans, so
    /// the camera moves without orbiting (the view direction is unchanged).
    #[test]
    fn ctrl_on_the_press_event_selects_the_ctrl_handler() {
        let rs = egui_kittest::wgpu::create_render_state(
            egui_kittest::wgpu::default_wgpu_setup(),
            egui_wgpu::RendererOptions::default(),
        );
        let mut w = SceneWidget::new(&rs, 97);
        w.set_viewpoint(CameraFace::Front);
        let dir = w.camera().extrinsic.direction();
        let before = w.camera().extrinsic.position();
        let at = egui::pos2(60.0, 40.0);
        let to = egui::pos2(80.0, 40.0);
        let ctrl_press = egui::Event::PointerButton {
            pos: at,
            button: PointerButton::Primary,
            pressed: true,
            modifiers: Modifiers::COMMAND,
        };
        run_frames(
            &mut w,
            vec![
                vec![egui::Event::PointerMoved(at)],
                vec![ctrl_press],
                vec![egui::Event::PointerMoved(to)],
                vec![],
                vec![button(to, false)],
            ],
        );
        assert_ne!(w.camera().extrinsic.position(), before, "the camera moved");
        assert_eq!(w.camera().extrinsic.direction(), dir, "a pan, not an orbit");
    }

    #[test]
    fn four_pixels_stay_a_click_and_five_start_a_drag() {
        assert!(!press_move_orbits(95, 4.0));
        assert!(press_move_orbits(96, 5.0));
    }

    /// silx emits `sigSceneClicked` only when the press hit something
    /// (`ndcZ != 1.0`, `interaction.py:140-147`), so a click on empty space
    /// reports nothing and leaves the position readout as it was.
    #[test]
    fn a_click_on_empty_space_reports_no_scene_click() {
        let rs = egui_kittest::wgpu::create_render_state(
            egui_kittest::wgpu::default_wgpu_setup(),
            egui_wgpu::RendererOptions::default(),
        );
        let mut w = SceneWidget::new(&rs, 94);
        let at = egui::pos2(60.0, 40.0);
        run_frames(
            &mut w,
            vec![
                vec![egui::Event::PointerMoved(at)],
                vec![button(at, true)],
                vec![button(at, false)],
            ],
        );
        assert_eq!(w.scene_click(), None);
    }

    #[test]
    fn only_the_camera_modes_select_on_click() {
        assert!(SceneInteractiveMode::Rotate.selects_on_click());
        assert!(SceneInteractiveMode::Pan.selects_on_click());
        assert!(!SceneInteractiveMode::PanPlane.selects_on_click());
        assert!(!SceneInteractiveMode::Disabled.selects_on_click());
    }

    #[test]
    fn light_direction_follows_silx_angles() {
        let close = |a: [f32; 3], b: [f32; 3]| a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-6);
        assert!(close(light_direction(0.0, 0.0), [0.0, 0.0, -1.0]));
        // Azimuth 90°: the source sits on the -x side… silx: x = -sin(delta)sin(az).
        assert!(close(light_direction(90.0, 0.0), [-1.0, 0.0, 0.0]));
        // Altitude 90° (zenith): the light travels straight down.
        assert!(close(light_direction(0.0, 90.0), [0.0, -1.0, -1e-4]));
    }

    /// Numbers from silx `_DirectionalLightProxy._updateLight` (`_model/items.py`).
    #[test]
    fn light_direction_matches_silx_numbers() {
        let cases = [
            ((30.0, 40.0), [-0.383_022_2, -0.642_787_6, -0.663_413_9]),
            ((-120.0, 15.0), [0.836_516_3, -0.258_819_04, 0.482_962_9]),
            ((200.0, -30.0), [0.296_198_16, 0.5, 0.813_797_7]),
            ((45.0, 90.0), [-7.071_068e-5, -1.0, -7.071_068e-5]),
        ];
        for ((az, alt), want) in cases {
            for (g, w) in light_direction(az, alt).into_iter().zip(want) {
                assert!((g - w).abs() <= 1e-6, "({az}, {alt}): {g} vs {w}");
            }
        }
    }

    #[test]
    fn zenith_light_keeps_an_azimuth_via_silx_epsilon() {
        // At altitude 90° silx nudges delta to 0.0001 so azimuth still steers.
        let a = light_direction(0.0, 90.0);
        let b = light_direction(90.0, 90.0);
        assert!((a[2] + 1e-4).abs() < 1e-7 && a[0].abs() < 1e-9);
        assert!((b[0] + 1e-4).abs() < 1e-7 && b[2].abs() < 1e-7);
    }

    use super::*;
    use crate::render::scene3d_items::GeometryItem;
    use crate::test_util::HeadlessRun;
    use egui::{Event, Modifiers, MouseWheelUnit, TouchPhase, Vec2};

    fn wheel(unit: MouseWheelUnit, x: f32, y: f32) -> Event {
        Event::MouseWheel {
            unit,
            delta: Vec2::new(x, y),
            // Momentum phases are deliberately NOT filtered: Qt delivers
            // momentum as more wheelEvents and silx steps on each.
            phase: TouchPhase::Move,
            modifiers: Modifiers::NONE,
        }
    }

    #[test]
    fn hiding_the_box_removes_the_chrome_geometry() {
        let rs = egui_kittest::wgpu::create_render_state(
            egui_kittest::wgpu::default_wgpu_setup(),
            egui_wgpu::RendererOptions::default(),
        );
        let mut w = SceneWidget::new(&rs, 93);
        assert!(w.box_visible());
        assert!(!w.build_geometry().wide_lines.is_empty());
        w.set_box_visible(&rs, false);
        assert!(!w.box_visible());
        let g = w.build_geometry();
        assert!(g.lines.is_empty() && g.wide_lines.is_empty());
    }

    #[test]
    fn first_show_reframes_the_camera_for_the_real_viewport_size() {
        let rs = egui_kittest::wgpu::create_render_state(
            egui_kittest::wgpu::default_wgpu_setup(),
            egui_wgpu::RendererOptions::default(),
        );
        let mut w = SceneWidget::new(&rs, 92);
        w.set_bounds(&rs, (Vec3::new(0.0, 0.0, 0.0), Vec3::new(4.0, 4.0, 4.0)));
        // Framed at the 1x1 placeholder size: a portrait pane then clips.
        let framed_at_unit = w.camera().extrinsic.position();
        let ctx = egui::Context::default();
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(100.0, 400.0),
            )),
            ..Default::default()
        };
        let _ = ctx.run_headless(input, |ui| {
            w.show(ui);
        });
        let (width, height) = w.camera().size();
        assert!(width < height, "portrait viewport {width}x{height}");
        let framed = w.camera().extrinsic.position();
        assert!(
            (framed - w.center()).length() > (framed_at_unit - w.center()).length() * 1.5,
            "a portrait pane needs a larger camera distance: {framed:?} vs {framed_at_unit:?}"
        );
    }

    #[test]
    fn arrow_keys_map_to_orbit_rotate_and_move_by_modifier() {
        let none = Modifiers::NONE;
        assert_eq!(
            camera_key_action(egui::Key::ArrowLeft, none),
            Some(CameraKeyAction::Orbit(CameraDirection::Left))
        );
        assert_eq!(
            camera_key_action(egui::Key::ArrowUp, Modifiers::COMMAND),
            Some(CameraKeyAction::Rotate(CameraDirection::Up))
        );
        assert_eq!(
            camera_key_action(egui::Key::ArrowRight, Modifiers::SHIFT),
            Some(CameraKeyAction::Move(CameraMove::Right))
        );
        assert_eq!(camera_key_action(egui::Key::A, none), None);
    }

    #[test]
    fn orbit_and_move_camera_follow_silx_viewport() {
        let rs = egui_kittest::wgpu::create_render_state(
            egui_kittest::wgpu::default_wgpu_setup(),
            egui_wgpu::RendererOptions::default(),
        );
        let mut w = SceneWidget::new(&rs, 91);
        w.set_bounds(&rs, (Vec3::new(0.0, 0.0, 0.0), Vec3::new(4.0, 4.0, 4.0)));
        w.camera_mut().set_size((200.0, 200.0));
        w.reset_camera();
        let c = w.center();
        let d0 = (w.camera().extrinsic.position() - c).length();
        w.orbit_camera(CameraDirection::Left, 10.0);
        let d1 = (w.camera().extrinsic.position() - c).length();
        assert!(
            (d0 - d1).abs() < 1e-3,
            "orbit keeps the distance to the centre"
        );
        assert!(
            w.camera().extrinsic.direction().x.abs() > 1e-3,
            "direction rotated"
        );
        // Moving the camera right by 0.1 shifts the centre left by 0.2 NDC on screen.
        let ndc = |w: &SceneWidget| w.camera().matrix().transform_point(w.center(), true);
        let before = ndc(&w);
        w.move_camera(CameraMove::Right, 0.1);
        let after = ndc(&w);
        assert!(
            (before.x - after.x - 0.2).abs() < 1e-2,
            "{before:?} {after:?}"
        );
    }

    #[test]
    fn set_projection_switches_and_reframes_like_silx() {
        let rs = egui_kittest::wgpu::create_render_state(
            egui_kittest::wgpu::default_wgpu_setup(),
            egui_wgpu::RendererOptions::default(),
        );
        let mut w = SceneWidget::new(&rs, 90);
        w.set_bounds(&rs, (Vec3::new(0.0, 0.0, 0.0), Vec3::new(4.0, 4.0, 4.0)));
        w.camera_mut().set_size((200.0, 100.0));
        assert_eq!(w.projection(), SceneProjection::Perspective);
        w.set_projection(SceneProjection::Orthographic);
        assert_eq!(w.projection(), SceneProjection::Orthographic);
        assert_eq!(w.camera().size(), (200.0, 100.0));
        // Reframed: the bounds centre projects to the NDC origin.
        let c = w
            .camera()
            .matrix()
            .transform_point(Vec3::new(2.0, 2.0, 2.0), true);
        assert!(c.x.abs() < 1e-4 && c.y.abs() < 1e-4, "{c:?}");
        w.set_projection(SceneProjection::Perspective);
        assert_eq!(w.projection(), SceneProjection::Perspective);
    }

    #[test]
    fn the_wheel_does_not_zoom_while_the_left_button_is_held() {
        // silx `FocusManager` hands wheel events to the handler that took the
        // press, and the camera handlers ignore them.
        let rs = egui_kittest::wgpu::create_render_state(
            egui_kittest::wgpu::default_wgpu_setup(),
            egui_wgpu::RendererOptions::default(),
        );
        let mut w = SceneWidget::new(&rs, 96);
        w.set_viewpoint(CameraFace::Front);
        let at = egui::pos2(100.0, 100.0);
        run_frames(&mut w, vec![vec![egui::Event::PointerMoved(at)], vec![]]);
        let before = w.camera().extrinsic.position();
        run_frames(
            &mut w,
            vec![
                vec![egui::Event::PointerMoved(at)],
                vec![button(at, true)],
                vec![wheel(MouseWheelUnit::Line, 0.0, 1.0)],
            ],
        );
        assert_eq!(w.camera().extrinsic.position(), before);
        run_frames(
            &mut w,
            vec![
                vec![egui::Event::PointerMoved(at)],
                vec![wheel(MouseWheelUnit::Line, 0.0, 1.0)],
            ],
        );
        assert_ne!(
            w.camera().extrinsic.position(),
            before,
            "wheel zooms when idle"
        );
    }

    #[test]
    fn one_wheel_event_is_one_step_regardless_of_magnitude() {
        // R2-48: silx's step is fixed per EVENT (interaction.py:340-341) — a
        // one-line notch and a three-line notch are each ONE trigger.
        assert_eq!(
            wheel_zoom_steps(&[wheel(MouseWheelUnit::Line, 0.0, 1.0)]),
            vec![true]
        );
        assert_eq!(
            wheel_zoom_steps(&[wheel(MouseWheelUnit::Line, 0.0, -3.0)]),
            vec![false]
        );
        assert_eq!(
            wheel_zoom_steps(&[wheel(MouseWheelUnit::Point, 0.0, 2.5)]),
            vec![true]
        );
    }

    #[test]
    fn smoothing_frames_without_events_fire_nothing() {
        // egui dribbles smooth_scroll_delta over frames AFTER the event's
        // frame; those frames have no MouseWheel event and must not re-fire
        // the fixed step (the per-frame 0.8^N collapse this finding cites).
        assert_eq!(wheel_zoom_steps(&[]), Vec::<bool>::new());
        assert_eq!(wheel_zoom_steps(&[Event::PointerGone]), Vec::<bool>::new());
    }

    #[test]
    fn multiple_events_step_once_each_in_delivery_order() {
        let events = [
            wheel(MouseWheelUnit::Point, 0.0, 4.0),
            wheel(MouseWheelUnit::Point, 0.0, -2.0),
            wheel(MouseWheelUnit::Point, 0.0, 1.0),
        ];
        assert_eq!(wheel_zoom_steps(&events), vec![true, false, true]);
    }

    #[test]
    fn horizontal_only_wheel_events_do_not_zoom() {
        assert_eq!(
            wheel_zoom_steps(&[wheel(MouseWheelUnit::Line, 2.0, 0.0)]),
            Vec::<bool>::new()
        );
    }

    #[test]
    fn rotate_mode_left_gesture_orbits_and_ctrl_pans() {
        // R3-7: silx RotateCameraControl — default handler set orbits on the left
        // button, the Ctrl handler set pans (interaction.py:448-469).
        let m = SceneInteractiveMode::Rotate;
        assert_eq!(m.left_gesture(false), Some(LeftGesture::Orbit));
        assert_eq!(m.left_gesture(true), Some(LeftGesture::Pan));
    }

    #[test]
    fn pan_plane_mode_left_gesture_moves_plane_and_ctrl_orbits() {
        // silx PanPlaneZoomOnWheelControl: plain left-drag pans the plane,
        // Ctrl rotates the scene, the wheel still zooms.
        use super::*;
        let m = SceneInteractiveMode::PanPlane;
        assert_eq!(m.left_gesture(false), Some(LeftGesture::PlanePan));
        assert_eq!(m.left_gesture(true), Some(LeftGesture::Orbit));
        assert!(m.wheel_zooms());
    }

    #[test]
    fn pan_mode_left_gesture_pans_and_ctrl_orbits() {
        // R3-7: silx PanCameraControl is the mirror image — pan by default, orbit
        // under Ctrl (interaction.py:472-491).
        let m = SceneInteractiveMode::Pan;
        assert_eq!(m.left_gesture(false), Some(LeftGesture::Pan));
        assert_eq!(m.left_gesture(true), Some(LeftGesture::Orbit));
    }

    #[test]
    fn disabled_mode_binds_no_gesture_and_no_wheel() {
        // R3-7: silx setInteractiveMode(None) drops the event handler entirely
        // (Plot3DWidget.py:186-187), so neither the left button nor the wheel act.
        let m = SceneInteractiveMode::Disabled;
        assert_eq!(m.left_gesture(false), None);
        assert_eq!(m.left_gesture(true), None);
        assert!(!m.wheel_zooms());
    }

    #[test]
    fn rotate_and_pan_modes_zoom_on_wheel() {
        // silx keeps CameraWheel in both the default and the Ctrl handler set for
        // the two string modes, so the wheel zooms regardless of the modifier.
        assert!(SceneInteractiveMode::Rotate.wheel_zooms());
        assert!(SceneInteractiveMode::Pan.wheel_zooms());
    }

    #[test]
    fn rotate_is_the_default_mode() {
        // silx's default interactive mode is 'rotate' (RotateCameraControl).
        assert_eq!(
            SceneInteractiveMode::default(),
            SceneInteractiveMode::Rotate
        );
    }
}
