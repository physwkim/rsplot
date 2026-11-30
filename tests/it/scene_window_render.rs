//! Composition checks for `SceneWindow` (plot3d P3.3): the window lays out a
//! viewpoint toolbar, a `ScalarFieldView` scene, and a toggleable
//! `ScalarFieldProperties` side panel. The scene renders an iso-surface through
//! the window (magenta, a colour the chrome cannot make), the "View" toolbar and
//! the properties controls are present, and toggling "Properties" hides the
//! panel.

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use egui_kittest::wgpu::{WgpuTestRenderer, create_render_state, default_wgpu_setup};
use rsplot::SceneWindow;
use rsplot::egui;
use rsplot::egui::Color32;
use rsplot::egui_wgpu::RenderState;
use rsplot::egui_wgpu::RendererOptions;
use std::cell::RefCell;
use std::rc::Rc;

const WIN: f32 = 480.0;

fn blob() -> Vec<f32> {
    let mut data = vec![0.0f32; 125];
    for z in 1..4 {
        for y in 1..4 {
            for x in 1..4 {
                data[(z * 5 + y) * 5 + x] = 1.0;
            }
        }
    }
    data
}

fn count_magenta(raw: &[u8], iw: usize, ih: usize) -> usize {
    (0..iw * ih)
        .filter(|&px| {
            let i = px * 4;
            raw[i] > 120 && raw[i + 2] > 120 && raw[i + 1] < 80
        })
        .count()
}

struct WindowApp {
    window: SceneWindow,
    rs: RenderState,
}

impl WindowApp {
    fn new(rs: &RenderState) -> Self {
        let mut window = SceneWindow::new(rs, 4);
        assert!(
            window.view_mut().set_data(rs, &blob(), 5, 5, 5),
            "5³ blob is valid data"
        );
        window
            .view_mut()
            .add_isosurface(0.5, Color32::from_rgb(255, 0, 255));
        Self {
            window,
            rs: rs.clone(),
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui) {
        self.window.show(ui, &self.rs);
    }
}

#[test]
fn scene_window_composes_toolbar_scene_and_properties() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    let app = Rc::new(RefCell::new(WindowApp::new(&rs)));
    let renderer = WgpuTestRenderer::from_render_state(rs.clone());

    let app_ui = app.clone();
    // The properties panel's iso-surface row ends at 424 px; the scene needs
    // room beside it.
    let mut harness = Harness::builder()
        .with_size(egui::vec2(560.0, WIN))
        .with_pixels_per_point(1.0)
        .renderer(renderer)
        .build_ui(move |ui| app_ui.borrow_mut().ui(ui));

    // Frame 1: scene renders the iso-surface; toolbar + properties controls exist.
    harness.step();
    let image = harness.render().expect("headless wgpu render");
    let (iw, ih) = (image.width() as usize, image.height() as usize);
    let magenta = count_magenta(image.as_raw(), iw, ih);
    assert!(
        magenta > 50,
        "the iso-surface (magenta) must render through the window scene; only {magenta} px"
    );
    assert!(
        harness.query_by_label("View").is_some(),
        "the viewpoint toolbar must be present"
    );
    assert!(
        harness.query_by_label("Autoscale").is_some(),
        "the properties panel must be shown by default"
    );
    // The position/value readout (silx PositionInfoWidget) is present; with no
    // cursor over the scene it reads "-" for the data value.
    let caption = harness.get_by_label("Data:").rect();
    assert!(
        harness.query_all_by_label("-").any(|value| {
            let value = value.rect();
            value.center().y == caption.center().y && value.min.x > caption.max.x
        }),
        "the position/value readout must be present, empty when nothing is picked"
    );

    // Hide the properties panel via the toolbar toggle.
    assert!(app.borrow().window.properties_visible());
    harness.get_by_label("Properties").click();
    harness.run();
    assert!(
        !app.borrow().window.properties_visible(),
        "the Properties toggle must hide the panel"
    );
    assert!(
        harness.query_by_label("Autoscale").is_none(),
        "the properties controls must be gone once the panel is hidden"
    );
    assert!(
        harness.query_by_label("View").is_some(),
        "the viewpoint toolbar stays after hiding the properties panel"
    );
}

#[test]
fn scene_window_toolbar_switches_mode_and_rotates_the_scene() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    let app = Rc::new(RefCell::new(WindowApp::new(&rs)));
    let renderer = WgpuTestRenderer::from_render_state(rs.clone());
    let app_ui = app.clone();
    let mut harness = Harness::builder()
        .with_size(egui::vec2(WIN, WIN))
        .with_pixels_per_point(1.0)
        .renderer(renderer)
        .build_ui(move |ui| app_ui.borrow_mut().ui(ui));
    harness.step();

    let mode = |a: &Rc<RefCell<WindowApp>>| a.borrow().window.view().scene().interactive_mode();
    assert_eq!(mode(&app), rsplot::SceneInteractiveMode::Rotate);
    harness.get_by_label("Pan").click();
    harness.run();
    assert_eq!(mode(&app), rsplot::SceneInteractiveMode::Pan);
    harness.get_by_label("Rotate").click();
    harness.run();
    assert_eq!(mode(&app), rsplot::SceneInteractiveMode::Rotate);

    // "Rotate scene" turns the camera while it is on.
    let dir = |a: &Rc<RefCell<WindowApp>>| {
        a.borrow()
            .window
            .view()
            .scene()
            .camera()
            .extrinsic
            .direction()
    };
    let before = dir(&app);
    harness.get_by_label("Rotate scene").click();
    for _ in 0..5 {
        harness.step();
    }
    assert_ne!(dir(&app), before, "the camera must turn while rotating");
}

#[test]
fn scene_window_output_buttons_follow_silx_order() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    let app = Rc::new(RefCell::new(WindowApp::new(&rs)));
    let renderer = WgpuTestRenderer::from_render_state(rs.clone());
    let app_ui = app.clone();
    let mut harness = Harness::builder()
        .with_size(egui::vec2(WIN, WIN))
        .with_pixels_per_point(1.0)
        .renderer(renderer)
        .build_ui(move |ui| app_ui.borrow_mut().ui(ui));
    harness.step();

    // silx `OutputToolBar`: copy, save, video, print.
    let x = |label: &str| harness.get_by_label(label).rect().min.x;
    assert!(x("Copy") < x("Save..."));
    assert!(x("Save...") < x("Record video.."));
    assert!(x("Record video..") < x("Print..."));
}

/// silx `SceneWindow.py:121-124`: the "Selection" toggle sits in the
/// interactive-mode toolbar, after "Pan" and before "Pan plane".
#[test]
fn selection_toggle_sits_between_pan_and_pan_plane_in_the_toolbar() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    let app = Rc::new(RefCell::new(WindowApp::new(&rs)));
    let app_ui = app.clone();
    let mut harness = Harness::builder()
        .with_size(egui::vec2(WIN * 2.0, WIN))
        .build_ui(move |ui| app_ui.borrow_mut().ui(ui));
    harness.run();
    let x = |label: &str| harness.get_by_label(label).rect().min.x;
    assert!(x("Pan") < x("Selection"), "Selection after Pan");
    assert!(
        x("Selection") < x("Pan plane"),
        "Selection before Pan plane"
    );
    let selection_y = harness.get_by_label("Selection").rect().min.y;
    let pan_y = harness.get_by_label("Pan").rect().min.y;
    assert!(
        (selection_y - pan_y).abs() < 4.0,
        "Selection is on the toolbar row, not the readout row"
    );
}
