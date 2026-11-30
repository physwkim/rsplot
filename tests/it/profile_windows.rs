//! `ProfileWindows` on a headless egui context: windows are created per ROI
//! profile, updated in place, closed with their ROI, and reopen where the last
//! closed window was.

use egui_kittest::Harness;
use egui_kittest::wgpu::{WgpuTestRenderer, create_render_state, default_wgpu_setup};
use rsplot::core::colormap::Colormap;
use rsplot::egui;
use rsplot::egui_wgpu::{RenderState, RendererOptions};
use rsplot::widget::high_level::{StackPerspective, StackProfileDimension};
use rsplot::widget::profile_manager::{
    AxisLabels, ImageItem, ManagedGeometry, ManagedKind, PlotLimits, ProfileItem, ProfileManager,
    ProfileRoiId, ProfileRoiKind, ProfileWindows, StackItem,
};
use std::cell::RefCell;
use std::rc::Rc;

struct App {
    rs: RenderState,
    manager: ProfileManager,
    windows: ProfileWindows,
    /// The ROI whose window the host draws in its own ui, and whether it did.
    hosted: Option<(ProfileRoiId, bool)>,
}

impl App {
    fn new(rs: RenderState) -> Self {
        let mut manager = ProfileManager::new();
        manager.set_plot(
            AxisLabels {
                x: "Columns".into(),
                y: "Rows".into(),
            },
            PlotLimits {
                x: (0.0, 10.0),
                y: (0.0, 8.0),
            },
        );
        manager.set_item(Some(ProfileItem::Image(ImageItem {
            width: 9,
            height: 7,
            data: (0..63).map(|n| (n * 37 % 23) as f32).collect(),
            origin: (10.0, 20.0),
            scale: (2.0, 3.0),
            rgba: None,
        })));
        Self {
            rs,
            manager,
            windows: ProfileWindows::new(100),
            hosted: None,
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui) {
        self.windows.sync(&self.manager, &self.rs, None);
        self.windows.show(ui.ctx());
        if let Some((id, drawn)) = &mut self.hosted {
            *drawn = self.windows.ui(*id, ui);
        }
    }
}

fn harness() -> (Rc<RefCell<App>>, Harness<'static>) {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    let app = Rc::new(RefCell::new(App::new(rs.clone())));
    let renderer = WgpuTestRenderer::from_render_state(rs);
    let ui_app = app.clone();
    let harness = Harness::builder()
        .with_size(egui::vec2(200.0, 200.0))
        .renderer(renderer)
        .build_ui(move |ui| ui_app.borrow_mut().ui(ui));
    (app, harness)
}

#[test]
fn a_new_window_opens_where_the_last_closed_one_was() {
    let (app, mut h) = harness();
    let at = egui::Rect::from_min_size(egui::pos2(300.0, 120.0), egui::vec2(500.0, 400.0));
    app.borrow_mut().windows.set_previous_geometry(Some(at));
    let cross = app
        .borrow_mut()
        .manager
        .add_roi(ManagedKind::ImageCross, ManagedGeometry::Cross(22.0, 29.0));
    h.run();
    let lines = app.borrow().manager.children(cross);
    assert_eq!(lines.len(), 2);
    // silx pops the remembered geometry: one window takes it, the next one is
    // placed afresh.
    let at_count = lines
        .iter()
        .filter(|l| app.borrow().windows.window_geometry(**l) == Some(at))
        .count();
    assert_eq!(at_count, 1);
    assert_eq!(app.borrow().windows.previous_geometry(), None);
    // Closing the ROI closes its windows and remembers their geometry.
    app.borrow_mut().manager.remove_roi(cross);
    h.run();
    assert!(app.borrow().windows.rois().is_empty());
    assert_eq!(app.borrow().windows.previous_geometry(), Some(at));
}

#[test]
fn a_window_outlives_its_item_and_shows_the_profile_again() {
    let (app, mut h) = harness();
    let stack = ProfileItem::Stack(StackItem {
        data: (0..189).map(|n| (n * 37 % 23) as f32).collect(),
        shape: [3, 7, 9],
        perspective: StackPerspective::Axis0,
        index: 1,
        origin: (10.0, 20.0),
        scale: (2.0, 3.0),
        colormap: Colormap::viridis(0.0, 30.0),
    });
    let id = {
        let mut a = app.borrow_mut();
        a.manager.set_item(Some(stack.clone()));
        let id = a.manager.add_roi(
            ManagedKind::Roi(ProfileRoiKind::StackHLine),
            ManagedGeometry::Position(29.0),
        );
        a.manager.set_profile_type(id, StackProfileDimension::TwoD);
        id
    };
    h.run();
    assert!(app.borrow().windows.stack_profile(id).is_some());
    // silx `requestUpdateProfile` empties the window (`setProfile(None)`) and
    // keeps it, for a removed item as for an incompatible one.
    app.borrow_mut().manager.set_item(None);
    h.run();
    assert_eq!(app.borrow().windows.rois(), vec![id]);
    assert!(app.borrow().windows.stack_profile(id).is_none());
    assert!(app.borrow_mut().windows.take_closed().is_empty());
    app.borrow_mut().manager.set_item(Some(stack));
    h.run();
    assert!(app.borrow().windows.stack_profile(id).is_some());
}

#[test]
fn a_2d_stack_profile_window_opens_where_the_last_closed_one_was() {
    let (app, mut h) = harness();
    let at = egui::Rect::from_min_size(egui::pos2(210.0, 90.0), egui::vec2(300.0, 200.0));
    let id = {
        let mut a = app.borrow_mut();
        a.manager.set_item(Some(ProfileItem::Stack(StackItem {
            data: (0..189).map(|n| (n * 37 % 23) as f32).collect(),
            shape: [3, 7, 9],
            perspective: StackPerspective::Axis0,
            index: 1,
            origin: (10.0, 20.0),
            scale: (2.0, 3.0),
            colormap: Colormap::viridis(0.0, 30.0),
        })));
        a.windows.set_previous_geometry(Some(at));
        let id = a.manager.add_roi(
            ManagedKind::Roi(ProfileRoiKind::StackHLine),
            ManagedGeometry::Position(29.0),
        );
        a.manager.set_profile_type(id, StackProfileDimension::TwoD);
        id
    };
    h.run();
    assert_eq!(app.borrow().windows.window_geometry(id), Some(at));
}

#[test]
fn windows_follow_the_manager() {
    let (app, mut h) = harness();
    let id = app.borrow_mut().manager.add_roi(
        ManagedKind::Roi(ProfileRoiKind::ImageHLine),
        ManagedGeometry::Position(29.0),
    );
    h.run();
    assert_eq!(app.borrow().windows.rois(), vec![id]);

    // Moving the ROI updates the window in place.
    app.borrow_mut()
        .manager
        .set_geometry(id, ManagedGeometry::Position(35.0));
    h.run();
    assert_eq!(app.borrow().windows.rois(), vec![id]);

    // No window is closed by the user, so none is reported.
    assert!(app.borrow_mut().windows.take_closed().is_empty());

    // Removing the ROI closes its window.
    app.borrow_mut().manager.remove_roi(id);
    h.run();
    assert!(app.borrow().windows.rois().is_empty());
}

#[test]
fn a_curve_window_stays_open_when_its_item_goes_away() {
    let (app, mut h) = harness();
    let id = app.borrow_mut().manager.add_roi(
        ManagedKind::Roi(ProfileRoiKind::ImageHLine),
        ManagedGeometry::Position(25.0),
    );
    h.run();
    assert_eq!(app.borrow().windows.rois(), vec![id]);
    // silx `requestUpdateProfile` empties the window and leaves it open.
    app.borrow_mut().manager.set_item(None);
    h.run();
    assert_eq!(app.borrow().windows.rois(), vec![id]);
    assert!(app.borrow_mut().windows.take_closed().is_empty());
}

/// A host that embeds the windows (silx `createProfileWindow` override) keeps
/// `show` from popping them up and draws a ROI's content itself.
#[test]
fn a_hosted_window_is_drawn_by_ui_and_not_popped_up() {
    use egui_kittest::kittest::Queryable;
    let (app, mut h) = harness();
    let id = app.borrow_mut().manager.add_roi(
        ManagedKind::Roi(ProfileRoiKind::ImageHLine),
        ManagedGeometry::Position(29.0),
    );
    app.borrow_mut().windows.set_popup(false);
    h.run();
    assert!(!app.borrow().windows.popup());
    assert_eq!(app.borrow().windows.rois(), vec![id]);
    assert!(
        h.query_all_by_label("Open a fit dialog").next().is_none(),
        "popped up"
    );

    app.borrow_mut().hosted = Some((id, false));
    h.run();
    assert_eq!(app.borrow().hosted, Some((id, true)));
    // An overflowing toolbar row lays out once per toolbar: it may be found twice.
    assert!(h.query_all_by_label("Open a fit dialog").next().is_some());
}
