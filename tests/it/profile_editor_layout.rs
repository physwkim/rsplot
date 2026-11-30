//! silx `_DefaultImageProfileRoiEditor` (qtgeom/profile_window.txt): the
//! "W:" editor of the profile toolbar is a 6 px spaced `QHBoxLayout`.

//! The numeric fields of `high_level.rs` take the Qt size hints of the silx
//! widgets they stand for, in Qt's desktop font (Noto Sans 9 pt = 12 px):
//! `QLineEdit` is 25 px high, `QSpinBox` 26 px high and as wide as
//! `form::spin_box_width` of its range's end texts.

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use egui_kittest::wgpu::{WgpuTestRenderer, create_render_state, default_wgpu_setup};
use rsplot::egui;
use rsplot::egui_wgpu::RendererOptions;
use rsplot::widget::profile_manager::{ManagedGeometry, ManagedKind, ProfileRoiKind};
use rsplot::{Colormap, ColormapName, Plot2D, ProfileMode, ScatterView};
use std::cell::RefCell;
use std::rc::Rc;

fn qt_fonts<S>(h: &mut Harness<'_, S>) -> Option<()> {
    let Ok(noto) = std::fs::read("/usr/share/fonts/truetype/noto/NotoSans-Regular.ttf") else {
        eprintln!("Noto Sans is not installed; skipped");
        return None;
    };
    let mut defs = egui::FontDefinitions::default();
    defs.font_data.insert(
        "noto".into(),
        std::sync::Arc::new(egui::FontData::from_owned(noto)),
    );
    defs.families
        .get_mut(&egui::FontFamily::Proportional)
        .unwrap()
        .insert(0, "noto".into());
    h.ctx.set_fonts(defs);
    h.ctx.global_style_mut(|s| {
        for style in [egui::TextStyle::Body, egui::TextStyle::Button] {
            s.text_styles.get_mut(&style).unwrap().size = 12.0;
        }
    });
    h.run();
    Some(())
}

fn builder<S>() -> egui_kittest::HarnessBuilder<S> {
    Harness::builder()
        .with_size(egui::vec2(900.0, 560.0))
        .with_pixels_per_point(1.0)
}

fn render_state() -> egui_wgpu::RenderState {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    rs
}

/// `_DefaultImageProfileRoiEditor` (qtgeom/profile_window.txt): a `QHBoxLayout`
/// with 0 margins and 6 px spacing: the spin box 6 px after "W:" and the method
/// button 6 px after the spin box.
#[test]
fn the_profile_editor_spaces_its_widgets_by_6_px() {
    let rs = render_state();
    let p = Rc::new(RefCell::new(Plot2D::new(&rs, 0)));
    let pc = p.clone();
    let mut h = builder()
        .renderer(WgpuTestRenderer::from_render_state(rs))
        .build_ui(move |ui| {
            pc.borrow_mut().show_with_toolbar(ui);
        });
    let Some(()) = qt_fonts(&mut h) else { return };
    p.borrow_mut()
        .try_add_default_image(4, 4, &[0.0; 16])
        .unwrap();
    p.borrow_mut().set_profile_mode(ProfileMode::Line);
    p.borrow_mut().profile_manager_mut().add_interactive_roi(
        ManagedKind::Roi(ProfileRoiKind::ImageLine),
        ManagedGeometry::Segment {
            start: (0.0, 0.0),
            end: (3.0, 3.0),
        },
    );
    h.run();
    let label = h
        .get_by_role_and_label(egui::accesskit::Role::Label, "W:")
        .rect();
    // The box ends with its step-up arrow's right edge plus the 1 px frame and
    // is `form::spin_box_width` wide.
    let up = h.get_by_label("Increase value").rect();
    let method = h.get_by_label("Compute profile mean").rect();
    let font = egui::TextStyle::Body.resolve(&h.ctx.global_style());
    let width = rsplot::widget::form::spin_box_width(&h.ctx, &font, "1", "1000");
    let (left, right) = (up.max.x + 1.0 - width, up.max.x + 1.0);
    assert_eq!(left - label.min.x - 15.0, 6.0, "{label:?} {up:?}");
    assert_eq!(method.min.x - right, 6.0, "{up:?} {method:?}");
}

/// `QLabel::sizeHint` of "W:" is `boundingRect` wide: 15 px in Noto Sans 12 px
/// (qtgeom/profile_window.txt: label at +0, spin box at +21), where the rounded
/// advance gives 14.
#[test]
fn the_w_label_is_15_px_wide() {
    let rs = render_state();
    let p = Rc::new(RefCell::new(Plot2D::new(&rs, 0)));
    let pc = p.clone();
    let mut h = builder()
        .renderer(WgpuTestRenderer::from_render_state(rs))
        .build_ui(move |ui| {
            pc.borrow_mut().show_with_toolbar(ui);
        });
    let Some(()) = qt_fonts(&mut h) else { return };
    p.borrow_mut()
        .try_add_default_image(4, 4, &[0.0; 16])
        .unwrap();
    p.borrow_mut().set_profile_mode(ProfileMode::Line);
    p.borrow_mut().profile_manager_mut().add_interactive_roi(
        ManagedKind::Roi(ProfileRoiKind::ImageLine),
        ManagedGeometry::Segment {
            start: (0.0, 0.0),
            end: (3.0, 3.0),
        },
    );
    h.run();
    let label = h
        .get_by_role_and_label(egui::accesskit::Role::Label, "W:")
        .rect();
    let up = h.get_by_label("Increase value").rect();
    let font = egui::TextStyle::Body.resolve(&h.ctx.global_style());
    let width = rsplot::widget::form::spin_box_width(&h.ctx, &font, "1", "1000");
    assert_eq!(
        up.max.x + 1.0 - width - label.min.x,
        21.0,
        "{label:?} {up:?}"
    );
}

/// qtgeom/profile_window.txt: in the 31 px toolbar row the `QBoxLayout` puts
/// the 26 px spin box at y 6 and centres the "W:" text, 17 px high, at y 11,
/// both the integer `(31 - h) / 2` under the row top at 4, where the 23 px
/// method button sits at y 8.
#[test]
fn the_profile_editor_centres_its_widgets_on_whole_pixels() {
    let rs = render_state();
    let p = Rc::new(RefCell::new(Plot2D::new(&rs, 0)));
    let pc = p.clone();
    let mut h = builder()
        .renderer(WgpuTestRenderer::from_render_state(rs))
        .build_ui(move |ui| {
            pc.borrow_mut().show_with_toolbar(ui);
        });
    let Some(()) = qt_fonts(&mut h) else { return };
    p.borrow_mut()
        .try_add_default_image(4, 4, &[0.0; 16])
        .unwrap();
    p.borrow_mut().set_profile_mode(ProfileMode::Line);
    p.borrow_mut().profile_manager_mut().add_interactive_roi(
        ManagedKind::Roi(ProfileRoiKind::ImageLine),
        ManagedGeometry::Segment {
            start: (0.0, 0.0),
            end: (3.0, 3.0),
        },
    );
    h.run();
    let method = h.get_by_label("Compute profile mean").rect();
    // The step-up arrow is 3 px under the box top (qfusionstyle.cpp:2909-2923).
    let spin_top = h.get_by_label("Increase value").rect().min.y - 3.0;
    let label = h
        .get_by_role_and_label(egui::accesskit::Role::Label, "W:")
        .rect();
    assert_eq!(
        (spin_top - method.min.y, label.min.y - method.min.y),
        (-2.0, 3.0),
        "{label:?} {method:?}"
    );
}

/// silx `setEditorData` (tools/profile/editors.py:100-102): the editor shows a
/// width over its spin box's range limited, and leaves it set.
#[test]
fn the_width_editor_keeps_a_width_over_its_range() {
    let rs = render_state();
    let p = Rc::new(RefCell::new(Plot2D::new(&rs, 0)));
    let pc = p.clone();
    let mut h = builder()
        .renderer(WgpuTestRenderer::from_render_state(rs))
        .build_ui(move |ui| {
            pc.borrow_mut().show_with_toolbar(ui);
        });
    p.borrow_mut()
        .try_add_default_image(4, 4, &[0.0; 16])
        .unwrap();
    p.borrow_mut().set_profile_mode(ProfileMode::Line);
    let id = p.borrow_mut().profile_manager_mut().add_interactive_roi(
        ManagedKind::Roi(ProfileRoiKind::ImageLine),
        ManagedGeometry::Segment {
            start: (0.0, 0.0),
            end: (3.0, 3.0),
        },
    );
    p.borrow_mut()
        .profile_manager_mut()
        .set_line_width(id, 5000);
    h.run();
    h.get_by_label("Increase value").click();
    h.run();
    let width = p
        .borrow()
        .profile_manager()
        .params(id)
        .map(|p| p.line_width);
    assert_eq!(width, Some(5000));
}

/// The same for the sample count (editors.py:140-142).
#[test]
fn the_samples_editor_keeps_a_count_over_its_range() {
    let rs = render_state();
    let s = Rc::new(RefCell::new(ScatterView::new(&rs, 10)));
    s.borrow_mut()
        .set_data(
            &[0.0, 1.0, 0.0],
            &[0.0, 0.0, 1.0],
            &[0.0, 1.0, 2.0],
            Colormap::new(ColormapName::Gray, 0.0, 2.0),
        )
        .unwrap();
    let sc = s.clone();
    let mut h = builder()
        .renderer(WgpuTestRenderer::from_render_state(rs))
        .build_ui(move |ui| {
            sc.borrow_mut().show_toolbar(ui);
            sc.borrow_mut().show(ui);
        });
    let id = s.borrow_mut().profile_manager_mut().add_interactive_roi(
        ManagedKind::Roi(ProfileRoiKind::ScatterLine),
        ManagedGeometry::Segment {
            start: (0.0, 0.0),
            end: (1.0, 1.0),
        },
    );
    s.borrow_mut()
        .profile_manager_mut()
        .set_n_points(id, 20_000)
        .unwrap();
    // The toolbar shows the state of the frame before.
    h.step();
    h.step();
    assert!(h.query_by_label("Samples:").is_some());
    let samples = s.borrow().profile_manager().params(id).map(|p| p.n_points);
    assert_eq!(samples, Some(20_000));
}
