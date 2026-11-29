//! The numeric fields of `high_level.rs` take the Qt size hints of the silx
//! widgets they stand for, in Qt's desktop font (Noto Sans 9 pt = 12 px):
//! `QLineEdit` is 25 px high, `QSpinBox` 26 px high and as wide as
//! `form::spin_box_width` of its range's end texts.

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use egui_kittest::wgpu::{WgpuTestRenderer, create_render_state, default_wgpu_setup};
use rsplot::egui;
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{HistogramWidget, PlotWidget};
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

fn line_edits<S>(h: &Harness<'_, S>) -> Vec<egui::Rect> {
    h.get_all_by_role(egui::accesskit::Role::TextInput)
        .map(|n| n.rect())
        .collect()
}

/// silx `LimitsToolBar`: four `FloatEdit` (`QLineEdit`).
#[test]
fn the_limits_fields_are_25_px_line_edits() {
    let rs = render_state();
    let plot = Rc::new(RefCell::new(PlotWidget::new(&rs, 0)));
    let p = plot.clone();
    let mut h = builder()
        .renderer(WgpuTestRenderer::from_render_state(rs))
        .build_ui(move |ui| p.borrow_mut().show_limits_toolbar(ui));
    let Some(()) = qt_fonts(&mut h) else { return };
    let fields = line_edits(&h);
    assert_eq!(fields.len(), 4);
    for r in fields {
        assert_eq!(r.height(), 25.0, "{r:?}");
    }
}

/// silx `HistogramWidget`: "N. bins:" is an `IntEdit` (`QLineEdit`).
#[test]
fn the_histogram_bins_field_is_a_25_px_line_edit() {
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
    assert_eq!(r.height(), 25.0, "{r:?}");
}
