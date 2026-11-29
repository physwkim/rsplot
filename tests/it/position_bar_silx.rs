//! The position bar is silx `PositionInfo` (PositionInfo.py:119-133): `QLabel`s
//! in a zero-margin `QHBoxLayout` of spacing 6, one `QFontMetrics.height()` tall.

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use egui_kittest::wgpu::{WgpuTestRenderer, create_render_state, default_wgpu_setup};
use rsplot::Plot2D;
use rsplot::egui;
use rsplot::egui_wgpu::RendererOptions;

const SIZE: egui::Vec2 = egui::vec2(700.0, 520.0);

fn harness() -> Harness<'static> {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut plot = Plot2D::new(&rs, 0);
    plot.try_add_default_image(8, 6, &[0.5; 48]).unwrap();
    let mut h = Harness::builder()
        .with_size(SIZE)
        .with_pixels_per_point(1.0)
        .renderer(WgpuTestRenderer::from_render_state(rs))
        .build_ui(move |ui| {
            plot.show_with_toolbar(ui);
        });
    h.ctx.set_visuals(rsplot::widget::palette::fusion_visuals());
    h.run();
    h
}

/// `QFontMetrics` of `font`: FreeType's ascent and descent each rounded up.
fn qt_ascent_and_height(h: &Harness<'_>, font: &egui::FontId) -> (f32, f32) {
    h.ctx.fonts_mut(|f| {
        let g = f.layout_no_wrap("X".into(), font.clone(), egui::Color32::BLACK);
        let glyph = &g.rows[0].glyphs[0];
        let descent = glyph.font_height - glyph.font_ascent;
        (
            glyph.font_ascent.ceil(),
            glyph.font_ascent.ceil() + descent.ceil(),
        )
    })
}

fn body(h: &Harness<'_>) -> egui::FontId {
    egui::TextStyle::Body.resolve(&h.ctx.global_style())
}

#[test]
fn the_bar_has_no_margin_around_its_labels() {
    let h = harness();
    let x = h.get_by_label("X:").rect();
    // The harness root ui has an 8 px margin on every side.
    assert_eq!(x.min.x, 8.0);
}

/// A `QLabel` is `fontMetrics().height()` tall with its baseline `ascent`
/// below the top, so the bar is that tall and the text sits on that baseline.
#[test]
fn the_bold_labels_sit_on_the_qt_baseline_of_a_row_one_font_height_tall() {
    let mut h = harness();
    let img = h.render().expect("headless wgpu render");
    let (ascent, height) = qt_ascent_and_height(&h, &body(&h));
    let top = SIZE.y - 8.0 - height;
    let x = h.get_by_label("X:").rect();
    // "X" stands on the baseline: its lowest ink row is the one above it.
    let ink_bottom = (0..(SIZE.y - 8.0) as u32)
        .rev()
        .find(|&y| (x.min.x as u32..x.max.x as u32).any(|px| img.get_pixel(px, y)[0] < 100))
        .expect("ink");
    assert_eq!(ink_bottom as f32, top + ascent - 1.0, "label {x:?}");
}

/// Qt's rule (PositionInfo.py:36, :128): a field is the bold label's width,
/// a 6 px gap, the value box and a 6 px gap; every `QLabel` width is a whole
/// number of pixels (`sizeHint` rounds up), and the box is the wider of the
/// text and the ink width of 14 `#`.
#[test]
fn a_field_is_label_gap_value_box_gap_in_whole_pixels() {
    let h = harness();
    let x = h.get_by_label("X:").rect();
    let y = h.get_by_label("Y:").rect();
    let font = body(&h);
    let (ink, text) = h.ctx.fonts_mut(|f| {
        let hashes = f.layout_no_wrap("#".repeat(14), font.clone(), egui::Color32::BLACK);
        let g = &hashes.rows[0].glyphs;
        let (a, b) = (g.first().unwrap(), g.last().unwrap());
        let ink = b.pos.x + b.uv_rect.offset.x + b.uv_rect.size.x - (a.pos.x + a.uv_rect.offset.x);
        let text = f
            .layout_no_wrap("------".into(), font, egui::Color32::BLACK)
            .size()
            .x;
        (ink, text)
    });
    let box_width = ink.max(text).ceil();
    assert_eq!(
        y.min.x - x.min.x,
        x.width().ceil() + 6.0 + box_width + 6.0,
        "{x:?} {y:?} box {box_width}"
    );
}
