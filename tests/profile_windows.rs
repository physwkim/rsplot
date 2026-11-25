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
    ProfileRoiKind, ProfileWindows, StackItem,
};
use std::cell::RefCell;
use std::rc::Rc;

struct App {
    rs: RenderState,
    manager: ProfileManager,
    windows: ProfileWindows,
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
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui) {
        self.windows.sync(&self.manager, &self.rs);
        self.windows.show(ui.ctx());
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
fn a_2d_stack_profile_window_opens_where_the_last_closed_one_was() {
    let (app, mut h) = harness();
    let at = egui::pos2(210.0, 90.0);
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
        a.windows.set_previous_position(Some(at));
        let id = a.manager.add_roi(
            ManagedKind::Roi(ProfileRoiKind::StackHLine),
            ManagedGeometry::Position(29.0),
        );
        a.manager.set_profile_type(id, StackProfileDimension::TwoD);
        id
    };
    h.run();
    assert_eq!(app.borrow().windows.window_position(id), Some(at));
}
