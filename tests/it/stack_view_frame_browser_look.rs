//! The StackView frame row looks like Qt Fusion's `HorizontalSliderWithBrowser`:
//! framed push buttons, a bordered white index box, a raised slider handle and a
//! framed play split button.

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use egui_kittest::wgpu::{WgpuTestRenderer, create_render_state, default_wgpu_setup};
use rsplot::egui;
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{Colormap, StackView};
use std::cell::RefCell;
use std::rc::Rc;

fn harness() -> Harness<'static> {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut v = StackView::new(&rs, 0);
    v.set_volume(vec![0.0; 40], [10, 2, 2], Colormap::viridis(0.0, 1.0))
        .unwrap();
    let app = Rc::new(RefCell::new(v));
    let mut h = Harness::builder()
        .with_size(egui::vec2(1000.0, 80.0))
        .with_pixels_per_point(1.0)
        .renderer(WgpuTestRenderer::from_render_state(rs))
        .build_ui(move |ui| app.borrow_mut().show_frame_controls(ui));
    h.run();
    h
}

macro_rules! pixel {
    ($img:expr, $x:expr, $y:expr) => {{
        let p = $img.get_pixel($x as u32, $y as u32);
        [p[0], p[1], p[2]]
    }};
}

fn luma(c: [u8; 3]) -> u32 {
    u32::from(c[0]) + u32::from(c[1]) + u32::from(c[2])
}

/// Qt draws a QPushButton outline even at rest.
#[test]
fn first_previous_next_last_are_framed_push_buttons() {
    let mut h = harness();
    let img = h.render().unwrap();
    for name in ["first", "previous", "next", "last"] {
        let r = h.get_by_label(name).rect();
        let bg = pixel!(img, r.min.x + 5.0, r.min.y + 2.0);
        let edge = pixel!(img, r.min.x + 5.0, r.min.y);
        assert!(
            luma(edge) != luma(bg),
            "{name}: edge {edge:?} inside {bg:?}"
        );
    }
}

/// Qt frames a `QToolButton` that is not auto-raised, so the play button and
/// its dropdown arrow carry an outline at rest.
#[test]
fn the_play_button_and_its_dropdown_arrow_are_framed() {
    let mut h = harness();
    let img = h.render().unwrap();
    for name in ["Display dataset movie.", "Play options"] {
        let r = h.get_by_label(name).rect();
        let bg = pixel!(img, r.min.x + 5.0, r.min.y + 2.0);
        let edge = pixel!(img, r.min.x + 5.0, r.min.y);
        assert!(
            luma(edge) != luma(bg),
            "{name}: edge {edge:?} inside {bg:?}"
        );
    }
}

/// A QLineEdit has a Base fill (the palette's text-field colour, not the
/// widget grey) and an outline of its own colour around it.
#[test]
fn the_index_box_is_a_bordered_edit_field() {
    let mut h = harness();
    let img = h.render().unwrap();
    let r = h.get_by_role(egui::accesskit::Role::SpinButton).rect();
    let panel = pixel!(img, r.min.x - 8.0, r.center().y);
    let x = r.min.x + 6.0;
    let first = (0..4)
        .map(|dy| pixel!(img, x, r.min.y + dy as f32))
        .find(|p| *p != panel)
        .expect("a drawn edge");
    let fill = pixel!(img, x, r.min.y + 6.0);
    let base = egui::Visuals::dark().extreme_bg_color;
    assert_ne!(first, fill, "no outline: {first:?} == fill");
    assert_eq!(fill, [base.r(), base.g(), base.b()], "fill is not Base");
}
