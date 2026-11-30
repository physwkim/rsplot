//! The numeric fields of `high_level.rs` take the Qt size hints of the silx
//! widgets they stand for, in Qt's desktop font (Noto Sans 9 pt = 12 px):
//! a `QLineEdit` is `form::line_edit_height` high, a `QSpinBox`
//! `form::spin_box_height` high and as wide as `form::spin_box_width` of its
//! range's end texts.

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use egui_kittest::wgpu::{WgpuTestRenderer, create_render_state, default_wgpu_setup};
use rsplot::egui;
use rsplot::egui_wgpu::RendererOptions;
use rsplot::widget::profile_manager::{ManagedGeometry, ManagedKind, ProfileRoiKind};
use rsplot::widget::{form, qt_font_metrics};
use rsplot::{HistogramWidget, MedianFilterParams, Plot2D, PlotWidget, ProfileMode};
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

/// The outer frame of the spin box whose step-up arrow is labelled
/// "Increase value", found by its outline pixels (the accesskit node of a
/// spin box is only its text). Fusion's outline is the Window darker(140),
/// which egui's default visuals do not use for their stroke.
fn spin_frame<S>(h: &mut Harness<'_, S>, expected_width: f32) -> egui::Rect {
    h.ctx.set_visuals(rsplot::widget::palette::fusion_visuals());
    h.run();
    let img = h.render().expect("render");
    let up = h.get_by_label("Increase value").rect();
    let outline = h
        .ctx
        .global_style()
        .visuals
        .widgets
        .noninteractive
        .bg_stroke
        .color
        .to_array();
    let near = |p: [u8; 4]| (0..3).all(|i| (i32::from(p[i]) - i32::from(outline[i])).abs() <= 6);
    let y = up.center().y.round() as u32;
    let cols: Vec<u32> = ((up.max.x - expected_width - 3.0).round() as u32
        ..up.max.x.round() as u32 + 4)
        .filter(|&x| near(img.get_pixel(x, y).0))
        .collect();
    let (left, right) = (*cols.first().unwrap(), *cols.last().unwrap());
    let rows: Vec<u32> = (y.saturating_sub(20)..y + 20)
        .filter(|&yy| near(img.get_pixel(left + 20, yy).0))
        .collect();
    egui::Rect::from_min_max(
        egui::pos2(left as f32, *rows.first().unwrap() as f32),
        egui::pos2(right as f32 + 1.0, *rows.last().unwrap() as f32 + 1.0),
    )
}

fn line_edits<S>(h: &Harness<'_, S>) -> Vec<egui::Rect> {
    h.get_all_by_role(egui::accesskit::Role::TextInput)
        .map(|n| n.rect())
        .collect()
}

fn body_font<S>(h: &Harness<'_, S>) -> egui::FontId {
    egui::TextStyle::Body.resolve(&h.ctx.global_style())
}

fn spin_width<S>(h: &Harness<'_, S>, min: &str, max: &str) -> f32 {
    form::spin_box_width(&h.ctx, &body_font(h), min, max)
}

/// `QFontMetrics::height` of the fields' font.
fn font_height<S>(h: &Harness<'_, S>) -> f32 {
    form::font_height(&h.ctx, &body_font(h))
}

/// `QLineEdit::sizeHint` width: 17 `x` advances, the 2 px horizontal margin
/// and Fusion's 1 px frame a side (qlineedit.cpp:657-673,
/// qcommonstyle.cpp:4968-4971).
fn line_edit_width<S>(h: &Harness<'_, S>) -> f32 {
    17.0 * qt_font_metrics::horizontal_advance(&h.ctx, &body_font(h), "x") + 6.0
}

/// silx `LimitsToolBar`: four `FloatEdit` (`QLineEdit`).
#[test]
fn the_limits_fields_are_qt_line_edits() {
    let rs = render_state();
    let plot = Rc::new(RefCell::new(PlotWidget::new(&rs, 0)));
    let p = plot.clone();
    let mut h = builder()
        .renderer(WgpuTestRenderer::from_render_state(rs))
        .build_ui(move |ui| p.borrow_mut().show_limits_toolbar(ui));
    let Some(()) = qt_fonts(&mut h) else { return };
    let fields = line_edits(&h);
    assert_eq!(fields.len(), 4);
    let height = form::line_edit_height(font_height(&h));
    for r in fields {
        assert_eq!(r.size(), egui::vec2(line_edit_width(&h), height), "{r:?}");
    }
}

/// silx `ProfileRoiEditor`: "W:" is a `QSpinBox` of range 1..1000.
#[test]
fn the_profile_width_is_a_1_to_1000_spin_box() {
    let rs = render_state();
    let p = Rc::new(RefCell::new(Plot2D::new(&rs, 0)));
    let pc = p.clone();
    let mut h = builder()
        .with_size(egui::vec2(1600.0, 560.0))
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
    // The profile window covers the toolbar, so measure the box between its
    // neighbours (the "W:" label and the method button, 6 px each side).
    let label = h
        .get_by_role_and_label(egui::accesskit::Role::Label, "W:")
        .rect();
    let method = h.get_by_label("Compute profile mean").rect();
    let label_width = qt_font_metrics::text_width(&h.ctx, &body_font(&h), "W:");
    assert_eq!(
        method.min.x - 6.0 - (label.min.x + label_width + 6.0),
        spin_width(&h, "1", "1000")
    );
}

/// silx `HistogramWidget`: "N. bins:" is an `IntEdit` (`QLineEdit`) whose
/// maximum width is that of five italic zeros (IntEdit.py:30-34), narrower
/// than `QLineEdit::sizeHint`, so the maximum is its width.
#[test]
fn the_histogram_bins_field_is_a_qt_line_edit() {
    let rs = render_state();
    let mut h = builder()
        .renderer(WgpuTestRenderer::from_render_state(rs.clone()))
        .build_ui_state(
            |ui, w: &mut HistogramWidget| {
                w.show(ui);
            },
            HistogramWidget::new(&rs, 1),
        );
    let Some(()) = qt_fonts(&mut h) else { return };
    let r = line_edits(&h)[0];
    let height = form::line_edit_height(font_height(&h));
    let maximum = qt_font_metrics::horizontal_advance(&h.ctx, &body_font(&h), "00000");
    assert_eq!(
        r.size(),
        egui::vec2(line_edit_width(&h).min(maximum), height),
        "{r:?}"
    );
}

/// silx `MedianFilterDialog`: "filter width:" is a `QSpinBox`, minimum 1 and
/// the default maximum 99.
#[test]
fn the_median_filter_width_is_a_1_to_99_spin_box() {
    let rs = render_state();
    let plot = Rc::new(RefCell::new(Plot2D::new(&rs, 0)));
    let p = plot.clone();
    let mut params = MedianFilterParams::default();
    let mut h = builder()
        .renderer(WgpuTestRenderer::from_render_state(rs))
        .build_ui(move |ui| {
            p.borrow_mut().show_median_filter(ui, &mut params);
        });
    let Some(()) = qt_fonts(&mut h) else { return };
    let expected = spin_width(&h, "1", "99");
    let w = spin_frame(&mut h, expected);
    assert_eq!(
        (w.width(), w.height()),
        // The outline is 1 px inside the box's height on each side.
        (expected, form::spin_box_height(font_height(&h)) - 2.0),
        "{w:?}"
    );
}
