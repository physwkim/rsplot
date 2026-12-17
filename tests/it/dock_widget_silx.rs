//! The mask docks are Fusion `QDockWidget`s (silx `addTabbedDockWidget`): a
//! title bar with float and close buttons, and a splitter handle.

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use egui_kittest::wgpu::WgpuTestRenderer;
use rsplot::Plot2D;
use rsplot::egui;
use std::cell::RefCell;
use std::rc::Rc;

fn plot2d() -> (Harness<'static>, Rc<RefCell<Plot2D>>) {
    let rs = crate::gpu::render_state();
    rsplot::install(&rs);
    let mut plot = Plot2D::new(&rs, 0);
    plot.try_add_default_image(8, 6, &[0.5; 48]).unwrap();
    plot.set_mask_tools_open(true);
    let p = Rc::new(RefCell::new(plot));
    let pc = p.clone();
    let mut h = Harness::builder()
        .with_accessibility_check(false)
        .with_size(egui::vec2(1000.0, 620.0))
        .with_pixels_per_point(1.0)
        .renderer(WgpuTestRenderer::from_render_state(rs))
        .build_ui(move |ui| {
            pc.borrow_mut().show_with_toolbar(ui);
        });
    h.ctx.set_visuals(rsplot::widget::palette::fusion_visuals());
    h.run();
    (h, p)
}

#[test]
fn the_close_button_hides_the_mask_dock() {
    let (mut h, plot) = plot2d();
    assert!(plot.borrow().mask_tools_open());
    h.get_by_label("Close").click();
    h.run();
    assert!(!plot.borrow().mask_tools_open());
}

#[test]
fn the_title_bar_buttons_sit_at_the_right_edge_of_the_dock() {
    let (h, _) = plot2d();
    let (float, close) = (
        h.get_by_label("Float").rect(),
        h.get_by_label("Close").rect(),
    );
    // qtgeom: 18x14 buttons at x 962 and 981 in a 1000 px window, at one
    // height (which follows the font, `dock::tests`); the harness root ui
    // adds an 8 px margin.
    let margin = 8.0;
    assert_eq!(
        (float.min.x + margin, float.size()),
        (962.0, egui::vec2(18.0, 14.0))
    );
    assert_eq!(
        (close.min.x + margin, close.size()),
        (981.0, egui::vec2(18.0, 14.0))
    );
    assert_eq!(float.min.y, close.min.y);
}

/// The 10 px frame each title button paints, centred in its 18x14 rect.
fn frame(button: egui::Rect) -> egui::Rect {
    egui::Rect::from_center_size(button.center(), egui::Vec2::splat(10.0))
}

/// A plot's mask dock is one of its rows: a plot set white keeps it in the
/// light palette under a dark host theme.
#[test]
fn the_mask_dock_takes_its_plot_palette_on_a_dark_host() {
    let (mut h, plot) = plot2d();
    plot.borrow_mut()
        .set_background_colors(egui::Color32::WHITE, egui::Color32::WHITE);
    h.ctx.set_visuals(egui::Visuals::dark());
    h.run();
    let img = h.render().expect("headless wgpu render");
    let close = h.get_by_label("Close").rect();
    // The title bar between the float and close buttons is the dock fill.
    let p = img.get_pixel((close.min.x - 5.0) as u32, (close.min.y + 4.0) as u32);
    assert_eq!([p[0], p[1], p[2]], [239; 3]);
}

/// A host can put its own panel in the dock frame through the public
/// `rsplot::widget::dock::dock_widget`.
#[test]
fn a_host_panel_sits_in_the_public_dock_frame_and_closes() {
    use rsplot::widget::dock::dock_widget;
    let open = Rc::new(RefCell::new(true));
    let o = open.clone();
    let mut h = Harness::builder()
        .with_accessibility_check(false)
        .with_size(egui::vec2(1000.0, 620.0))
        .build_ui(move |ui| {
            if *o.borrow() {
                let r = dock_widget(
                    ui,
                    egui::Id::unique("host"),
                    "Tools",
                    None,
                    egui::vec2(100.0, 50.0),
                    |ui| {
                        ui.label("panel body");
                    },
                );
                *o.borrow_mut() = !r.close_clicked;
            }
        });
    h.run();
    assert!(h.query_by_label("Tools").is_some());
    assert!(h.query_by_label("panel body").is_some());
    assert!(h.query_by_label("Float").is_some());
    h.get_by_label("Close").click();
    h.run();
    assert!(!*open.borrow());
    assert!(h.query_by_label("Tools").is_none());
}

/// A dock with no plot behind it is the host's: dark under a dark theme.
#[test]
fn a_host_dock_takes_the_host_theme() {
    use rsplot::widget::dock::dock_widget;
    let mut h = Harness::builder()
        .with_accessibility_check(false)
        .with_size(egui::vec2(1000.0, 620.0))
        .with_pixels_per_point(1.0)
        .with_theme(egui::Theme::Dark)
        .renderer(WgpuTestRenderer::from_render_state(
            crate::gpu::render_state(),
        ))
        .build_ui(|ui| {
            dock_widget(
                ui,
                egui::Id::unique("host"),
                "Tools",
                Some(rsplot::widget::dock::DockSide::Right),
                egui::vec2(200.0, 50.0),
                |_| {},
            );
        });
    h.run();
    let img = h.render().expect("headless wgpu render");
    let close = h.get_by_label("Close").rect();
    let p = img.get_pixel((close.min.x - 5.0) as u32, (close.min.y + 4.0) as u32);
    let panel = egui::Visuals::dark().panel_fill;
    assert_eq!([p[0], p[1], p[2]], [panel.r(), panel.g(), panel.b()]);
}

/// `QMainWindow` opens a dock at its content's `sizeHint` (which holds the
/// content's own margins) plus the 6 px splitter handle: a 325 px hint is a 325
/// px dock, with the content at its left edge (qtgeom roi_manager: dock x=675
/// w=325, central widget ends at 669).
#[test]
fn a_dock_opens_at_its_content_hint_plus_handle_with_the_content_at_its_edge() {
    use rsplot::widget::dock::dock_widget;
    let seen = Rc::new(RefCell::new((0.0f32, 0.0f32, 0.0f32, 0.0f32)));
    let r = seen.clone();
    let mut h = Harness::builder()
        .with_accessibility_check(false)
        .with_size(egui::vec2(1000.0, 620.0))
        .build_ui(move |ui| {
            let before = ui.available_width();
            let mut content = (0.0, 0.0);
            dock_widget(
                ui,
                egui::Id::unique("hinted"),
                "Tools",
                Some(rsplot::widget::dock::DockSide::Right),
                egui::vec2(325.0, 31.0),
                |ui| {
                    let r = ui.label("body").rect;
                    content = (r.min.x, ui.max_rect().min.x);
                },
            );
            *r.borrow_mut() = (before, ui.available_width(), content.0, content.1);
        });
    h.run();
    let (before, after, label_x, left) = *seen.borrow();
    assert_eq!(before - after, 325.0 + 6.0);
    assert_eq!(label_x, left, "the content starts at the dock's left edge");
}

/// The title buttons' frames and the splitter handle's dots are single pixels;
/// they must reach the screen (qtgeom: float/close frames at the dock's right).
#[test]
fn the_title_buttons_and_the_handle_are_drawn() {
    let (mut h, _) = plot2d();
    let img = h.render().expect("render");
    let panel = h.ctx.global_style().visuals.panel_fill.r();
    let close = frame(h.get_by_label("Close").rect());
    let (x, y) = (close.min.x as u32, close.min.y as u32);
    // The frame's top edge is a run of g(186) pixels between lighter corners.
    assert_eq!(img.get_pixel(x + 4, y).0[0], 186, "close frame top edge");
    assert_ne!(img.get_pixel(x + 4, y + 4).0[0], panel, "close icon");
    let float = frame(h.get_by_label("Float").rect());
    assert_eq!(
        img.get_pixel(float.min.x as u32 + 4, float.min.y as u32).0[0],
        186
    );
    // The handle's dark dots (187) sit 3 px inside the dock's left edge.
    let dock_left = float.min.x as u32 - 200;
    let dark = (0..img.height())
        .filter(|&y| (dock_left..dock_left + 8).any(|x| img.get_pixel(x, y).0[0] == 187))
        .count();
    assert_eq!(dark, 6, "six dark handle dots");
}

/// Qt centres the title's font box in the title bar, as it centres the
/// buttons: for the 12 px base font (silx's 9 pt) "Mask" ink ends 11 rows
/// below the buttons' top (silx ink rows 44-52, qtgeom buttons at y 41).
#[test]
fn the_title_text_sits_on_qts_baseline() {
    let (mut h, _) = plot2d();
    h.ctx.all_styles_mut(|s| {
        s.text_styles.get_mut(&egui::TextStyle::Body).unwrap().size = 12.0;
    });
    h.run();
    let img = h.render().expect("render");
    let title = h.get_all_by_label("Mask").next().unwrap().rect();
    let top = title.min.y.floor() as u32;
    let ink: Vec<u32> = (top..top + 22)
        .filter(|&y| {
            (title.min.x as u32..title.max.x as u32).any(|x| img.get_pixel(x, y).0[0] < 150)
        })
        .collect();
    let buttons = h.get_by_label("Float").rect().min.y;
    assert_eq!(*ink.last().unwrap() as f32 - buttons, 11.0, "{ink:?}");
}
