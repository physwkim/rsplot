//! silx reopens a profile window with the geometry, size included, of the one
//! last closed (tools/profile/manager.py:773-801,1025-1028). Needs a GPU (real
//! or software).

use std::cell::RefCell;
use std::rc::Rc;

use egui_kittest::wgpu::{create_render_state, default_wgpu_setup};
use rsplot::egui;
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{ProfileWindow, StackProfileWindow};

const FIRST: egui::Rect = egui::Rect {
    min: egui::pos2(50.0, 60.0),
    max: egui::pos2(850.0, 760.0),
};

/// One egui pass with nothing painted, so the font textures are dropped.
fn pass(ctx: &egui::Context, input: egui::RawInput, ui: impl FnMut(&mut egui::Ui)) {
    ctx.run_ui(input, ui).textures_delta.clear();
}

/// The position and size a viewport was asked to open with.
type Asked = (Option<egui::Pos2>, Option<egui::Vec2>);

/// A backend with native windows: each viewport reports `FIRST` as its client
/// area. Returns what each viewport was asked for.
fn native_windows() -> Rc<RefCell<Vec<Asked>>> {
    let asked = Rc::new(RefCell::new(Vec::new()));
    let log = asked.clone();
    egui::Context::set_immediate_viewport_renderer(move |ctx, mut viewport| {
        let builder = &viewport.builder;
        // silx `ProfileWindow.__init__`.
        assert_eq!(builder.title.as_deref(), Some("Profile window"));
        log.borrow_mut()
            .push((builder.position, builder.inner_size));
        let info = egui::ViewportInfo {
            // The frame: its corner is the position, its size is not the client's.
            outer_rect: Some(egui::Rect::from_min_max(
                FIRST.min,
                FIRST.max + egui::vec2(8.0, 30.0),
            )),
            inner_rect: Some(FIRST),
            ..Default::default()
        };
        let input = egui::RawInput {
            viewport_id: viewport.ids.this,
            viewports: std::iter::once((viewport.ids.this, info)).collect(),
            ..Default::default()
        };
        pass(ctx, input, |ui| (viewport.viewport_ui_cb)(ui));
    });
    asked
}

macro_rules! reopens_with_the_closed_geometry {
    ($name:ident, $window:ident) => {
        #[test]
        fn $name() {
            let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
            rsplot::install(&rs);
            let asked = native_windows();
            let ctx = egui::Context::default();
            ctx.set_embed_viewports(false);

            let mut first = $window::new(&rs, 1);
            first.set_open(true);
            pass(&ctx, Default::default(), |ui| first.show(ui.ctx()));
            let left = first.remembered_geometry().expect("native geometry");
            assert_eq!((left.min, left.size()), (FIRST.min, FIRST.size()));

            let mut next = $window::new(&rs, 2);
            next.set_remembered_geometry(Some(left));
            next.set_open(true);
            pass(&ctx, Default::default(), |ui| next.show(ui.ctx()));
            assert_eq!(
                asked.borrow().last(),
                Some(&(Some(FIRST.min), Some(FIRST.size())))
            );
        }
    };
}

reopens_with_the_closed_geometry!(profile_window, ProfileWindow);
reopens_with_the_closed_geometry!(stack_profile_window, StackProfileWindow);
