//! The mask panel follows silx `MaskToolsWidget` / `MaskToolsDockWidget`.

use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use egui_kittest::wgpu::{WgpuTestRenderer, create_render_state, default_wgpu_setup};
use rsplot::Plot2D;
use rsplot::egui;
use rsplot::egui_wgpu::RendererOptions;
use std::cell::RefCell;
use std::rc::Rc;

fn plot2d() -> (Harness<'static>, Rc<RefCell<Plot2D>>) {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut plot = Plot2D::new(&rs, 0);
    plot.try_add_default_image(8, 6, &[0.5; 48]).unwrap();
    plot.set_mask_tools_open(true);
    let p = Rc::new(RefCell::new(plot));
    let pc = p.clone();
    let mut h = Harness::builder()
        .with_size(egui::vec2(900.0, 600.0))
        .with_pixels_per_point(1.0)
        .renderer(WgpuTestRenderer::from_render_state(rs))
        .build_ui(move |ui| {
            pc.borrow_mut().show_with_toolbar(ui);
        });
    silx_font(&h.ctx);
    h.run();
    (h, p)
}

/// silx's captures use Noto Sans 9 pt (12 px), which Qt sizes its group
/// boxes and dock title from; egui's default font is kept where it is absent.
fn silx_font(ctx: &egui::Context) {
    if let Ok(bytes) = std::fs::read("/usr/share/fonts/truetype/noto/NotoSans-Regular.ttf") {
        let mut defs = egui::FontDefinitions::default();
        defs.font_data
            .insert("noto".into(), egui::FontData::from_owned(bytes).into());
        defs.families
            .entry(egui::FontFamily::Proportional)
            .or_default()
            .insert(0, "noto".into());
        ctx.set_fonts(defs);
    }
    ctx.all_styles_mut(|s| {
        s.text_styles.get_mut(&egui::TextStyle::Body).unwrap().size = 12.0;
    });
}

#[test]
fn there_is_no_eraser_tool() {
    let (h, _) = plot2d();
    assert!(h.query_by_label("Eraser").is_none());
}

#[test]
fn mask_colours_are_api_only() {
    let (h, _) = plot2d();
    assert!(h.query_by_label("Reset color").is_none());
}

#[test]
fn panel_groups_follow_silx_order() {
    let (h, _) = plot2d();
    let y = |label: &str| {
        h.query_all_by_label(label)
            .map(|n| n.rect().min.y)
            .min_by(f32::total_cmp)
            .unwrap_or_else(|| panic!("no {label} group"))
    };
    let ys = [y("Mask"), y("Draw tools"), y("Threshold"), y("Other tools")];
    assert!(ys.windows(2).all(|w| w[0] < w[1]), "{ys:?}");
}

#[test]
fn mask_level_is_a_spinbox_before_the_display_slider() {
    let (h, _) = plot2d();
    let level = h.get_by_label("Mask level:").rect();
    let display = h.get_by_label("Display:").rect();
    assert!(level.min.y < display.min.y);
    assert!(h.query_by_label("Transparent").is_some() && h.query_by_label("Opaque").is_some());
}

#[test]
fn panel_docks_right_and_shrinks_the_plot() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut plot = Plot2D::new(&rs, 0);
    plot.try_add_default_image(8, 6, &[0.5; 48]).unwrap();
    let p = Rc::new(RefCell::new(plot));
    let area = Rc::new(std::cell::Cell::new(egui::Rect::NOTHING));
    let (pc, ac) = (p.clone(), area.clone());
    let mut h = Harness::builder()
        .with_size(egui::vec2(900.0, 600.0))
        .with_pixels_per_point(1.0)
        .renderer(WgpuTestRenderer::from_render_state(rs))
        .build_ui(move |ui| {
            let r = pc.borrow_mut().show_with_toolbar(ui);
            ac.set(r.plot.transform.area);
        });
    h.run();
    let closed = area.get();
    p.borrow_mut().set_mask_tools_open(true);
    h.run();
    let open = area.get();
    assert!(open.width() < closed.width() - 100.0, "{closed:?} {open:?}");
    let tools = h.get_by_label("Draw tools").rect();
    assert!(tools.min.x >= open.max.x, "{tools:?} {open:?}");
}

/// silx `undoAction`/`redoAction` carry the arrow icons (`_BaseMaskToolsWidget.py:614-627`).
#[test]
fn undo_and_redo_are_icon_buttons() {
    let (h, _) = plot2d();
    assert!(h.query_by_label("Undo").is_none());
    assert!(h.query_by_label("Redo").is_none());
    assert!(h.query_by_label("Undo last mask change Ctrl+Z").is_some());
    assert!(
        h.query_by_label("Redo last undone mask change Ctrl+Y")
            .is_some()
    );
}

/// silx `loadColormapRangeBtn` is an icon button at the right of the threshold
/// button row (`_BaseMaskToolsWidget.py:888-910`).
#[test]
fn set_min_max_from_colormap_is_a_refresh_icon_at_the_right_of_the_threshold_row() {
    let (h, _) = plot2d();
    let refresh = h
        .get_by_label("Set min and max values from current colormap range")
        .rect();
    assert!(refresh.width() < 40.0, "{refresh:?}");
    let above = h.get_by_label("Mask image where values are above given threshold");
    let panel_right = h.get_by_label("Other tools").rect().max.x;
    assert!(refresh.min.x > above.rect().max.x + 20.0, "{refresh:?}");
    assert!(refresh.max.x > panel_right - 60.0, "{refresh:?}");
}

/// silx `minLineEdit` is a `FloatEdit` printing `%g` and spanning the group
/// (`_BaseMaskToolsWidget.py:917-919`): "0", not "0.0", right of the label.
#[test]
fn threshold_min_is_a_full_width_g_formatted_edit() {
    let (h, _) = plot2d();
    let edit = h
        .get_all_by_value("0")
        .map(|n| n.rect())
        .max_by(|a, b| a.width().total_cmp(&b.width()))
        .unwrap();
    let group_right = h.get_by_label("Other tools").rect().max.x;
    assert!(edit.width() > 100.0, "{edit:?}");
    assert!(edit.max.x > group_right - 30.0, "{edit:?} vs {group_right}");
}

/// silx lays `applyMaskBtn` and `maskNanBtn` out in a `QVBoxLayout`, so both
/// span the group (`_BaseMaskToolsWidget.py:930-945, 962-975`).
#[test]
fn apply_and_not_finite_buttons_span_the_group_width() {
    let (h, _) = plot2d();
    let thr = h.get_by_label("Mask below").rect();
    let nan = h.get_by_label("Mask not finite values").rect();
    assert!(thr.width() > 170.0, "{thr:?}");
    assert!(nan.width() > 170.0, "{nan:?}");
}

/// silx `levelSpinBox` is a `QSpinBox` (1..255) with step arrows
/// (`_BaseMaskToolsWidget.py:588`).
#[test]
fn mask_level_has_step_arrows() {
    let (mut h, _) = plot2d();
    let level = |h: &Harness<'_>| {
        h.get_by_role_and_label(egui::accesskit::Role::SpinButton, "Mask level:")
            .value()
    };
    h.get_by_label("Increase mask level").click();
    h.run();
    assert_eq!(level(&h).as_deref(), Some("2"));
    h.get_by_label("Decrease mask level").click();
    h.run();
    h.get_by_label("Decrease mask level").click();
    h.run();
    assert_eq!(
        level(&h).as_deref(),
        Some("1"),
        "level stays at the minimum"
    );
}

/// silx grids "Display:" with a slider spanning the group and puts the
/// "Transparent" and "Opaque" labels under its two ends
/// (`_BaseMaskToolsWidget.py:568-579`).
#[test]
fn transparency_labels_sit_under_the_slider_ends() {
    let (h, _) = plot2d();
    let slider = h.get_by_role(egui::accesskit::Role::Slider).rect();
    let transparent = h.get_by_label("Transparent").rect();
    let opaque = h.get_by_label("Opaque").rect();
    assert!(slider.width() > 100.0, "{slider:?}");
    assert!(
        (transparent.min.x - slider.min.x).abs() < 6.0,
        "{transparent:?} {slider:?}"
    );
    assert!(
        (opaque.max.x - slider.max.x).abs() < 12.0,
        "{opaque:?} {slider:?}"
    );
}

/// Fusion frames a `QToolButton` outside a toolbar even at rest: 24x23 around
/// a 16 px icon, 25 px pitch (measured on silx's mask dock).
#[test]
fn panel_tool_buttons_are_framed_24_by_23() {
    let (h, _) = plot2d();
    for tip in [
        "Undo last mask change Ctrl+Z",
        "Redo last undone mask change Ctrl+Y",
        "Load mask from file",
        "Disable masking",
        "Mask image where values are below given threshold",
    ] {
        let r = h.get_by_label(tip).rect();
        assert_eq!((r.width(), r.height()), (24.0, 23.0), "{tip}");
    }
    let undo = h.get_by_label("Undo last mask change Ctrl+Z").rect();
    let redo = h.get_by_label("Redo last undone mask change Ctrl+Y").rect();
    assert_eq!(redo.min.x - undo.min.x, 25.0);
}

/// silx's 230 px dock leaves the group content 188 px (9 px dock margin, 12 px
/// group padding each side; measured).
#[test]
fn mask_panel_is_about_230_px_wide() {
    let (h, _) = plot2d();
    let w = h.get_by_label("Mask below").rect().width();
    assert!((186.0..=191.0).contains(&w), "{w}");
}

/// `applyMaskBtn` and `maskNanBtn` are `QPushButton`s: Fusion frames them,
/// 25 px high, with the `darker(140)` outline (measured on silx's dock).
#[test]
fn apply_and_not_finite_buttons_are_framed_push_buttons() {
    let (mut h, _) = plot2d();
    let img = h.render().expect("render");
    for label in ["Mask below", "Mask not finite values"] {
        let r = h.get_by_label(label).rect();
        assert!((r.height() - 25.0).abs() < 0.6, "{label} {r:?}");
        let px = |x: f32, y: f32| img.get_pixel(x.round() as u32, y.round() as u32).0[0];
        let mid = (r.min.y + r.max.y) / 2.0;
        let (edge, panel) = (px(r.min.x, mid), px(r.min.x - 3.0, mid));
        // darker(140) of the window colour, 0.71 of it.
        assert!(
            (f32::from(edge) / f32::from(panel) - 1.0 / 1.4).abs() < 0.05,
            "{label}: edge {edge} panel {panel}"
        );
    }
}

/// silx `FloatEdit` is a Fusion `QLineEdit`: a field in the base colour,
/// `QLineEdit::sizeHint` high (25 px in silx's 9 pt font), in a `darker(140)`
/// outline (measured on silx's dock).
#[test]
fn threshold_min_is_a_framed_line_edit() {
    let (mut h, _) = plot2d();
    let img = h.render().expect("render");
    let edit = h
        .get_all_by_value("0")
        .map(|n| n.rect())
        .max_by(|a, b| a.width().total_cmp(&b.width()))
        .unwrap();
    let font = egui::TextStyle::Body.resolve(&h.ctx.global_style());
    let font_height = h.ctx.fonts_mut(|f| {
        let g = f.layout_no_wrap("0".into(), font, egui::Color32::BLACK);
        let glyph = &g.rows[0].glyphs[0];
        // QFontMetrics: ascent and descent each rounded up.
        glyph.font_ascent.ceil() + (glyph.font_height - glyph.font_ascent).ceil()
    });
    // The node is the whole field, its 1 px outline included.
    assert_eq!(
        edit.height(),
        rsplot::widget::form::line_edit_height(font_height),
        "{edit:?}"
    );
    let px = |x: f32, y: f32| img.get_pixel(x.round() as u32, y.round() as u32).0[0];
    let mid = (edit.min.y + edit.max.y) / 2.0;
    let fill = h.ctx.global_style().visuals.extreme_bg_color.r();
    assert_eq!(px(edit.min.x + 2.0, mid), fill);
    let panel = px(edit.min.x - 6.0, mid);
    let want = (f32::from(panel) / 1.4).round() as i32;
    let ring: Vec<i32> = (-2..=2)
        .map(|d| i32::from(px(edit.min.x + d as f32, mid)))
        .collect();
    assert!(
        ring.iter().any(|v| (v - want).abs() <= 1),
        "{ring:?} want {want}"
    );
}

/// Fusion fills the slider groove with the highlight colour left of the
/// handle (silx `transparencySlider`, measured on its dock): blue at the
/// slider's left quarter, plain groove at its right end.
#[test]
fn display_slider_groove_is_filled_blue_left_of_the_handle() {
    let (mut h, _) = plot2d();
    let img = h.render().expect("render");
    let r = h.get_by_role(egui::accesskit::Role::Slider).rect();
    let y = r.center().y.round() as u32;
    let at = |x: f32| img.get_pixel(x.round() as u32, y).0;
    let left = at(r.min.x + r.width() * 0.2);
    let right = at(r.max.x - 3.0);
    assert!(i32::from(left[2]) - i32::from(left[0]) > 80, "{left:?}");
    assert!(i32::from(right[2]) - i32::from(right[0]) < 30, "{right:?}");
}

/// The captions are `<small><b>` labels: silx's dock measures "Transparent"
/// 61 px and "Opaque" 39 px wide in bold.
#[test]
fn transparency_captions_are_silx_sized_bold_text() {
    let (mut h, _) = plot2d();
    // silx's 9 pt (12 px) base font: `<small>` is 7 pt, hints 62 and 40 px.
    h.ctx.global_style_mut(|s| {
        s.text_styles.get_mut(&egui::TextStyle::Body).unwrap().size = 12.0;
    });
    h.run();
    let t = h.get_by_label("Transparent").rect().width();
    let o = h.get_by_label("Opaque").rect().width();
    assert!((t - 62.0).abs() < 2.0, "Transparent {t}");
    assert!((o - 40.0).abs() < 2.0, "Opaque {o}");
}

/// Fusion's `QGroupBox` in silx's 9 pt font: the title box (`SC_GroupBoxLabel`)
/// 1 px below the box's top, the first row 13 px below the frame top at 19 (31
/// below the title box), and the box's bottom 12 px below the previous group's
/// last row, 6 px above the next box; the dock's "Mask" title inks 28 px above
/// the group's (silx's capture: ink bottom rows 52 and 80).
#[test]
fn group_boxes_are_spaced_as_silx_and_the_dock_has_a_title() {
    let (mut h, _) = plot2d();
    let title = h.get_by_label("Other tools").rect();
    let button = h.get_by_label("Mask not finite values").rect();
    let above = h.get_by_label("Mask below").rect();
    assert_eq!(button.min.y - title.min.y, 31.0, "{title:?} {button:?}");
    assert_eq!(
        title.min.y - above.max.y,
        12.0 + 6.0 + 1.0,
        "{above:?} {title:?}"
    );
    let masks: Vec<_> = h.get_all_by_label("Mask").map(|n| n.rect()).collect();
    assert_eq!(masks.len(), 2, "dock title and group title: {masks:?}");
    let img = h.render().expect("render");
    let ink_bottom = |r: egui::Rect| {
        let x0 = r.min.x as u32;
        (r.min.y as u32 - 2..r.max.y as u32 + 2)
            .filter(|&y| {
                let bg = img.get_pixel(x0 - 2, y).0;
                (x0..r.max.x as u32).any(|x| {
                    let p = img.get_pixel(x, y).0;
                    (0..3).any(|c| p[c].abs_diff(bg[c]) > 40)
                })
            })
            .max()
            .unwrap()
    };
    assert_eq!(ink_bottom(masks[1]) - ink_bottom(masks[0]), 28, "{masks:?}");
}

/// silx lays the Draw tools and Threshold buttons out with the layout's 6 px
/// spacing: 30 px pitch over 24 px buttons (the action row keeps 25 px).
#[test]
fn draw_tool_and_threshold_buttons_are_30_px_apart() {
    let (h, _) = plot2d();
    let x = |tip: &str| h.get_by_label(tip).rect().min.x;
    let tools = [
        "Disable masking",
        "Rectangle selection tool: (Un)Mask a rectangular region R",
        "Elipse selection tool: (Un)Mask a elipse region R",
    ];
    assert_eq!(x(tools[1]) - x(tools[0]), 30.0);
    assert_eq!(x(tools[2]) - x(tools[1]), 30.0);
    let below = "Mask image where values are below given threshold";
    let between = "Mask image where values are within given range";
    assert_eq!(x(between) - x(below), 30.0);
}

/// silx's `levelSpinBox` is a `QSpinBox` 45 px wide and 24 px high whose text
/// sits at the left edge (measured on silx's mask dock).
#[test]
fn mask_level_spin_box_is_qt_size_hint_wide_and_24_high_with_left_text() {
    let (mut h, _) = plot2d();
    // Fusion's outline, the Window darker(140), is the stroke of its visuals.
    h.ctx.set_visuals(rsplot::widget::palette::fusion_visuals());
    h.run();
    let img = h.render().expect("render");
    let up = h.get_by_label("Increase mask level").rect();
    let spin = h
        .get_all_by_role(egui::accesskit::Role::SpinButton)
        .next()
        .expect("level spin")
        .rect();
    let outline = h
        .ctx
        .global_style()
        .visuals
        .widgets
        .noninteractive
        .bg_stroke
        .color;
    let near = |p: [u8; 4]| {
        (0..3).all(|i| (i32::from(p[i]) - i32::from(outline.to_array()[i])).abs() <= 6)
    };
    let y = up.center().y.round() as u32;
    let cols: Vec<u32> = (spin.min.x.round() as u32 - 12..up.max.x.round() as u32 + 4)
        .filter(|&x| near(img.get_pixel(x, y).0))
        .collect();
    let (left, right) = (*cols.first().unwrap(), *cols.last().unwrap());
    // qtgeom: the spin box starts 89 px into the dock, after the group's rows'
    // 21 px (9 + 12), the caption's 62 px in Noto Sans 12 px and the layout's
    // 6; the close button ends 1 px from the dock's right edge.
    let font = egui::TextStyle::Body.resolve(&h.ctx.global_style());
    let caption = rsplot::widget::qt_font_metrics::text_width(&h.ctx, &font, "Mask level:");
    assert_eq!(
        left as f32 - (h.get_by_label("Close").rect().max.x + 1.0 - 230.0),
        21.0 + caption + 6.0
    );
    // Qt: advance("255 ") + 2 + 22 = 48 in Noto Sans 12 px; egui's font adds 1.
    assert!((47..=49).contains(&(right - left + 1)), "{cols:?}");
    assert!(spin.min.x - (left as f32) <= 9.0, "{spin:?} {left}");
    // The outline rows nearest the value above and below it: the group's
    // frame above is the same gray.
    let centre = spin.center().y.round() as u32;
    let outline = |yy: &u32| near(img.get_pixel(left + 20, *yy).0);
    let top = (0..centre).rev().find(outline).unwrap();
    let bottom = (centre..img.height()).find(outline).unwrap();
    assert_eq!(bottom - top + 1, 24, "{top} {bottom}");
}

/// silx's Fusion slider groove has a 1 px outline, 5 grey rows right of the
/// handle and 6 blue rows left of it (silx's mask dock: rows 166-170 and
/// 166-171).
#[test]
fn display_slider_groove_is_five_rows_right_of_the_handle_and_six_left() {
    let (mut h, _) = plot2d();
    let img = h.render().expect("render");
    let r = h
        .get_all_by_role(egui::accesskit::Role::Slider)
        .next()
        .unwrap()
        .rect();
    let bg = img.get_pixel(r.min.x as u32 - 4, r.center().y as u32).0;
    let rows_at = |x: u32| -> Vec<[u8; 4]> {
        (r.center().y as u32 - 10..r.center().y as u32 + 10)
            .map(|y| img.get_pixel(x, y).0)
            .filter(|p| p != &bg)
            .collect()
    };
    let right = rows_at((r.max.x - 12.0) as u32);
    assert_eq!(right.len(), 5, "{right:?}");
    // The outline row is darker than the groove interior.
    assert!(right[0][0] < right[2][0], "{right:?}");
    let left = rows_at((r.min.x + r.width() * 0.2) as u32);
    assert_eq!(left.len(), 6, "{left:?}");
    assert!(left[2][2] > left[2][0] + 80, "{left:?}");
}

/// Row positions inside silx's mask dock, as offsets from the first group's
/// top outline (measured on silx's capture of `MaskToolsWidget`).
#[test]
fn panel_rows_follow_silx_vertical_rhythm() {
    let (mut h, _) = plot2d();
    let img = h.render().expect("render");
    let bg = h.ctx.global_style().visuals.panel_fill;
    let f = |v: u8| ((u32::from(v) * 215 + 119) / 239).min(255) as u8;
    let outline = [f(bg.r()), f(bg.g()), f(bg.b())];
    let title = h.get_all_by_label("Draw tools").next().unwrap().rect();
    let x = title.min.x as u32 + 10;
    let mut rows: Vec<u32> = (40..img.height())
        .filter(|&y| img.get_pixel(x, y).0[..3] == outline)
        .collect();
    rows.dedup_by(|b, a| *b == *a + 1);
    let t0 = rows[0] as f32;
    let off: Vec<f32> = rows.iter().map(|&r| r as f32 - t0).collect();
    let centre = |label: &str| h.get_by_label(label).rect().center().y - t0;
    let top = |label: &str| h.get_by_label(label).rect().min.y - t0;
    let field = h
        .get_all_by_role(egui::accesskit::Role::TextInput)
        .next()
        .unwrap()
        .rect()
        .min
        .y
        - t0;
    // Label centres, then the tops of the Min field and the two push buttons.
    let got = [
        centre("Mask level:"),
        centre("Display:"),
        centre("Transparent"),
        centre("Draw tools"),
        centre("Threshold"),
        centre("Other tools"),
        field,
        top("Mask below"),
        top("Mask not finite values"),
    ];
    // Title centres are label-box centres, 1 px above their ink's baseline-aligned centres.
    let want = [54.0, 82.0, 104.0, 137.5, 210.5, 345.5, 263.0, 293.0, 368.0];
    assert_eq!(off, [0.0, 121.0, 148.0, 194.0, 221.0, 329.0, 356.0, 404.0]);
    for (g, w) in got.iter().zip(want) {
        assert!((g - w).abs() <= 1.0, "{got:?} vs {want:?}");
    }
}

/// silx's group titles: the ink bottom is 20 px below the previous frame's
/// bottom outline row and 7 px above its own frame's top outline row (measured
/// on silx's capture: 208 / 228 / 235 and 281 / 301 / 308). The ink bottom is
/// the baseline; rsplot's glyphs are one row taller at the top.
#[test]
fn group_title_ink_sits_20_px_below_the_previous_frame_and_7_above_their_own() {
    let (mut h, _) = plot2d();
    let img = h.render().expect("render");
    let bg = h.ctx.global_style().visuals.panel_fill;
    let f = |v: u8| ((u32::from(v) * 215 + 119) / 239).min(255) as u8;
    let outline = [f(bg.r()), f(bg.g()), f(bg.b())];
    let title = h.get_all_by_label("Draw tools").next().unwrap().rect();
    let x = title.min.x as u32 + 10;
    let mut frames: Vec<u32> = (40..img.height())
        .filter(|&y| img.get_pixel(x, y).0[..3] == outline)
        .collect();
    frames.dedup_by(|b, a| *b == *a + 1);
    let bg_px = img
        .get_pixel(title.min.x as u32 - 4, title.center().y as u32)
        .0;
    let ink_bottom = |label: &str| {
        let r = h.get_by_label(label).rect();
        (r.min.y as u32..r.max.y as u32)
            .rev()
            .find(|&y| {
                (r.min.x as u32..r.max.x as u32).any(|x| {
                    let p = img.get_pixel(x, y).0;
                    let sum = |p: [u8; 4]| i32::from(p[0]) + i32::from(p[1]) + i32::from(p[2]);
                    (sum(p) - sum(bg_px)).abs() > 150
                })
            })
            .unwrap()
    };
    // frames = [Mask top, Mask bottom, Draw top, Draw bottom, Threshold top, ..]
    for (label, prev_bottom, top) in [("Draw tools", 1, 2), ("Threshold", 3, 4)] {
        let ink = ink_bottom(label);
        assert_eq!(
            (ink - frames[prev_bottom], frames[top] - ink),
            (20, 7),
            "{label} {frames:?} ink {ink}"
        );
    }
}

/// silx's Fusion slider handle is a 14 x 14 rounded white box (measured on
/// silx's capture: white fill rows 164-173 across x 932-941 around a 6 px
/// groove); rsplot drew an 11 x 14 rectangle outlined in black. Fusion derives
/// the handle from the palette's Button, so silx's light palette is set.
#[test]
fn display_slider_handle_is_a_14_px_white_rounded_box() {
    let (mut h, _) = plot2d();
    h.ctx.set_visuals(rsplot::widget::palette::fusion_visuals());
    h.run();
    let img = h.render().expect("render");
    let slider = h
        .get_all_by_role(egui::accesskit::Role::Slider)
        .next()
        .unwrap()
        .rect();
    let cy = slider.center().y.round() as u32;
    let white = |x: u32, y: u32| img.get_pixel(x, y).0[..3].iter().all(|&c| c >= 245);
    let xs: Vec<u32> = (slider.min.x as u32..slider.max.x as u32)
        .filter(|&x| white(x, cy))
        .collect();
    let (x0, x1) = (*xs.first().unwrap(), *xs.last().unwrap());
    // 14 px box less its two outline rings: 10 white columns, 10 white rows.
    assert_eq!(x1 - x0 + 1, 10, "{xs:?}");
    let ys: Vec<u32> = (cy - 12..cy + 12).filter(|&y| white(x0 + 4, y)).collect();
    assert_eq!(ys.last().unwrap() - ys.first().unwrap() + 1, 10, "{ys:?}");
    let dark = |x: u32, y: u32| img.get_pixel(x, y).0[..3].iter().all(|&c| c <= 8);
    assert!(
        !(x0 - 4..x1 + 4).any(|x| (cy - 9..cy + 9).any(|y| dark(x, y))),
        "no black outline around the handle"
    );
}

/// silx's group frames sit 10 px in from either edge of the dock (its capture:
/// columns 780 and 990 of the dock at 770..1000; qtgeom: group x=9 w=212 in
/// the 230 px MaskToolsWidget, whose frame Fusion starts 1 px in from the
/// group's left edge and ends on its last pixel).
#[test]
fn group_frames_keep_silx_insets_in_the_dock() {
    let (mut h, _) = plot2d();
    let img = h.render().expect("render");
    let bg = h.ctx.global_style().visuals.panel_fill;
    let f = |v: u8| ((u32::from(v) * 215 + 119) / 239).min(255) as u8;
    let outline = [f(bg.r()), f(bg.g()), f(bg.b())];
    // The close button ends 1 px from the dock's right edge.
    let right_edge = h.get_by_label("Close").rect().max.x + 1.0;
    // The title box is 1 px below the box's top and the frame 19 below that:
    // 3 rows below the frame top is on the outline's straight sides.
    let title = h.get_by_label("Draw tools").rect();
    let y = (title.min.y - 1.0 + 19.0 + 3.0) as u32;
    let cols: Vec<f32> = (0..img.width())
        .filter(|&x| img.get_pixel(x, y).0[..3] == outline)
        .map(|x| x as f32)
        .collect();
    assert_eq!(
        (cols[0], *cols.last().unwrap()),
        (right_edge - 230.0 + 10.0, right_edge - 10.0),
        "{cols:?}"
    );
}

/// silx centres a form row's caption on its field: "Mask level:" on the 24 px
/// spin box and "Min:" on the 25 px line edit.
#[test]
fn captions_are_centred_on_their_fields() {
    let (mut h, _) = plot2d();
    h.run();
    let cy = |label: &str| h.get_by_label(label).rect().center().y;
    let spin = h
        .get_all_by_role(egui::accesskit::Role::SpinButton)
        .next()
        .unwrap()
        .rect();
    let edit = h
        .get_all_by_role(egui::accesskit::Role::TextInput)
        .next()
        .unwrap()
        .rect();
    assert!(
        (cy("Mask level:") - spin.center().y).abs() <= 0.5,
        "{:?} {spin:?}",
        h.get_by_label("Mask level:").rect()
    );
    assert!(
        (cy("Min:") - edit.center().y).abs() <= 0.5,
        "{:?} {edit:?}",
        h.get_by_label("Min:").rect()
    );
}

/// silx's Mask group rows (measured on its capture, spin outline rows 129-152
/// under the buttons ending at 121, slider groove rows 166-171, "Transparent"
/// ink 187-193): the spin box's top outline row is 7 px under the action
/// buttons' rect and the slider's groove 14 px under the spin box's bottom row.
#[test]
fn level_and_display_rows_follow_silx_offsets() {
    let (mut h, _) = plot2d();
    h.ctx.set_visuals(rsplot::widget::palette::fusion_visuals());
    h.run();
    let img = h.render().expect("render");
    let bg = h.ctx.global_style().visuals.panel_fill;
    let g = |v: u8| ((u32::from(v) * 100 + 70) / 140) as u8;
    let outline = [g(bg.r()), g(bg.g()), g(bg.b())];
    let spin = h
        .get_all_by_role(egui::accesskit::Role::SpinButton)
        .next()
        .unwrap()
        .rect();
    let x = spin.min.x as u32 + 3;
    // Only below the toolbar: its disabled buttons draw the same edge colour.
    let buttons_bottom = h.get_by_label("Load mask from file").rect().max.y as u32;
    let rows: Vec<u32> = (buttons_bottom..img.height())
        .filter(|&y| img.get_pixel(x, y).0[..3] == outline)
        .collect();
    let (spin_top, spin_bottom) = (rows[0], rows[1]);
    let slider = h
        .get_all_by_role(egui::accesskit::Role::Slider)
        .next()
        .unwrap()
        .rect();
    let sx = (slider.min.x + 20.0) as u32;
    // The groove's top row: the slider's first one off the panel beside it.
    let panel = img.get_pixel(slider.min.x as u32 - 3, slider.center().y as u32);
    let groove = (slider.min.y as u32..slider.max.y as u32)
        .find(|&y| img.get_pixel(sx, y) != panel)
        .unwrap_or_else(|| panic!("{rows:?} {slider:?} {sx} {spin:?}"));
    assert_eq!(spin_bottom - spin_top, 23, "{rows:?}");
    assert_eq!(
        (spin_top - buttons_bottom, groove - spin_bottom),
        (7, 14),
        "{rows:?} groove {groove} buttons {buttons_bottom}"
    );
}

/// silx's "Disable masking" button is the plot's pan action: checked only while
/// the plot is in pan mode, so none of the draw tools is checked at start.
#[test]
fn pan_button_is_checked_only_in_pan_mode() {
    let (mut h, plot) = plot2d();
    let toggled = |h: &Harness<'_>, label: &str| h.get_by_label(label).accesskit_node().toggled();
    let pan = "Disable masking";
    assert_eq!(
        toggled(&h, pan),
        Some(egui::accesskit::Toggled::False),
        "plot starts in zoom mode"
    );
    h.get_by_label(pan).click();
    h.run();
    assert_eq!(toggled(&h, pan), Some(egui::accesskit::Toggled::True));
    assert_eq!(
        plot.borrow().interaction_mode(),
        rsplot::PlotInteractionMode::Pan
    );
    h.get_by_label_contains("Rectangle selection tool").click();
    h.run();
    assert_eq!(toggled(&h, pan), Some(egui::accesskit::Toggled::False));
}

/// Fusion's spin arrows are the window text colour at alpha 160 (alpha 80 when
/// the step is unavailable): silx's capture has the up arrow at grey 93 and the
/// down arrow, at the range's minimum, at 165 over the button's gradient.
#[test]
fn spin_arrows_are_translucent_grey_not_black() {
    let (mut h, _) = plot2d();
    h.ctx.set_visuals(rsplot::widget::palette::fusion_visuals());
    h.run();
    let img = h.render().expect("render");
    let darkest = |label: &str| {
        let r = h.get_by_label(label).rect();
        (r.min.x as u32..r.max.x as u32)
            .flat_map(|x| (r.min.y as u32..r.max.y as u32).map(move |y| (x, y)))
            .map(|(x, y)| img.get_pixel(x, y).0[0])
            .min()
            .unwrap()
    };
    let (up, down) = (
        darkest("Increase mask level"),
        darkest("Decrease mask level"),
    );
    assert!((i32::from(up) - 93).abs() <= 8, "up {up}");
    assert!((i32::from(down) - 165).abs() <= 8, "down {down}");
}

/// A disabled mask panel draws Fusion's disabled palette: its level text is 190
/// grey, not egui's faded text.
#[test]
fn a_disabled_mask_panel_has_text_190() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    let mask = Rc::new(RefCell::new(rsplot::MaskToolsWidget::new(4, 4)));
    mask.borrow_mut().set_enabled(false);
    let m = mask.clone();
    let mut h = Harness::builder()
        .with_size(egui::vec2(300.0, 400.0))
        .with_pixels_per_point(1.0)
        .renderer(WgpuTestRenderer::from_render_state(rs))
        .build_ui(move |ui| {
            ui.ctx()
                .set_visuals(rsplot::widget::palette::fusion_visuals());
            m.borrow_mut().show_toolbar(ui);
        });
    h.run();
    let img = h.render().expect("render");
    // The level digit's stems reach full coverage (thin stems stay a little lighter).
    let r = h
        .get_all_by_role(egui::accesskit::Role::SpinButton)
        .next()
        .expect("level spin")
        .rect();
    let darkest = (r.min.y as u32..r.max.y as u32)
        .flat_map(|y| (r.min.x as u32..r.max.x as u32).map(move |x| (x, y)))
        .map(|(x, y)| img.get_pixel(x, y).0[0])
        .min()
        .unwrap();
    // 190 text, lightened by glyph antialiasing; egui's fade would reach ~130.
    assert!((190..=205).contains(&darkest), "{darkest}");
}

/// The Mask group's frame spans its rows' Qt hints: 142 px of group box less
/// the 20 px above the frame, 122 rows (qtgeom: frame rows 87-208). The slider
/// row's widgets measure more than Qt's 17 px, but the row keeps its slot.
#[test]
fn mask_group_frame_is_122_rows_tall() {
    let (mut h, _) = plot2d();
    let img = h.render().expect("render");
    let bg = h.ctx.global_style().visuals.panel_fill;
    let f = |v: u8| ((u32::from(v) * 215 + 119) / 239).min(255) as u8;
    let outline = [f(bg.r()), f(bg.g()), f(bg.b())];
    // A column just inside the frame's left edge crosses only the top and
    // bottom edges.
    let x = (h.get_by_label("Close").rect().max.x + 1.0 - 230.0 + 9.0 + 6.0) as u32;
    let top = h.get_by_label("Float").rect().min.y as u32;
    let edges: Vec<u32> = (top..top + 200)
        .filter(|&y| img.get_pixel(x, y).0[..3] == outline)
        .collect();
    assert_eq!(edges[1] - edges[0] + 1, 122, "{edges:?}");
}
