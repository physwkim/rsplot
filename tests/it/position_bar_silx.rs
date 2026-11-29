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

fn noto_harness() -> Option<Harness<'static>> {
    let regular = std::fs::read("/usr/share/fonts/truetype/noto/NotoSans-Regular.ttf").ok()?;
    let bold = std::fs::read("/usr/share/fonts/truetype/noto/NotoSans-Bold.ttf").ok()?;
    let mut h = harness();
    let mut defs = egui::FontDefinitions::default();
    defs.font_data.insert(
        "noto".into(),
        std::sync::Arc::new(egui::FontData::from_owned(regular)),
    );
    defs.font_data.insert(
        "noto-bold".into(),
        std::sync::Arc::new(egui::FontData::from_owned(bold)),
    );
    defs.families
        .get_mut(&egui::FontFamily::Proportional)
        .unwrap()
        .insert(0, "noto".into());
    defs.families.insert(
        egui::FontFamily::Name("rsplot-bold".into()),
        vec!["noto-bold".into()],
    );
    h.ctx.set_fonts(defs);
    h.ctx.all_styles_mut(|s| {
        for (ts, f) in s.text_styles.iter_mut() {
            if matches!(ts, egui::TextStyle::Body | egui::TextStyle::Button) {
                f.size = 12.0;
            }
        }
    });
    h.run();
    h.run();
    Some(h)
}

/// Qt puts a `QLabel`'s baseline `ascent` below its top (`PositionInfo.py:128`):
/// Noto Sans at 12 px has ascent `round(1069 * 12 / 1000)` = 13 and height 17,
/// so on a 17 px bar the "X" ink ends on row 12 and starts on row 4 (silx
/// capture: bar rows 603..620, "X:" ink rows 607..615).
#[test]
fn the_labels_stand_on_the_qt_baseline_in_noto_sans() {
    let Some(mut h) = noto_harness() else {
        eprintln!("Noto Sans is not installed; skipped");
        return;
    };
    let img = h.render().expect("headless wgpu render");
    let bar_top = SIZE.y as u32 - 8 - 17;
    let x = h.get_by_label("X:").rect();
    let ink_rows: Vec<u32> = (bar_top..SIZE.y as u32 - 8)
        .filter(|&y| (x.min.x as u32..x.max.x as u32).any(|px| img.get_pixel(px, y)[0] < 200))
        .collect();
    assert_eq!(
        (ink_rows.first().copied(), ink_rows.last().copied()),
        (Some(bar_top + 4), Some(bar_top + 12)),
        "{x:?}"
    );
}

/// Qt draws text unhinted, so the "-" of Noto Sans 12 px (2.75 to 3.68 px
/// above the baseline) covers two pixel rows: silx's "------" is on rows 9
/// and 10 of its 17 px bar. A hinted glyph snaps to one full row.
#[test]
fn the_dashes_are_two_rows_thick_as_in_unhinted_qt_text() {
    let Some(mut h) = noto_harness() else {
        eprintln!("Noto Sans is not installed; skipped");
        return;
    };
    let img = h.render().expect("headless wgpu render");
    let bar_top = SIZE.y as u32 - 8 - 17;
    let rows: Vec<u32> = (bar_top..bar_top + 17)
        .filter(|&y| (26..34).any(|px| img.get_pixel(px, y)[0] < 235))
        .collect();
    assert_eq!(rows, [bar_top + 9, bar_top + 10]);
}
