//! The StackView frame row looks like Qt Fusion's `HorizontalSliderWithBrowser`:
//! framed push buttons, a bordered white index box, a raised slider handle and a
//! framed play split button.

use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use egui_kittest::wgpu::{WgpuTestRenderer, create_render_state, default_wgpu_setup};
use rsplot::egui;
use rsplot::egui_wgpu::RendererOptions;
use rsplot::widget::qt_font_metrics;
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

/// `qt_fusion_draw_arrow` centres an 8 x 4 down triangle in the menu part
/// (`qfusionstyle.cpp:148-176`): in the 24 px button its rows are 10 to 13,
/// 8, 6, 4 and 2 px wide (`w5/stack_view.silx.png`: y=505-508, button y=495).
#[test]
fn the_play_menu_arrow_is_centred_in_the_menu_part() {
    let Some(mut h) = qt_font_harness() else {
        return;
    };
    h.ctx.set_visuals(rsplot::widget::palette::fusion_visuals());
    h.run();
    let img = h.render().expect("headless wgpu render");
    let r = h.get_by_label("Play options").rect();
    assert_eq!(r.size(), egui::vec2(12.0, 24.0), "{r:?}");
    let (left, top) = (r.min.x as u32, r.min.y as u32);
    let rows: Vec<(u32, usize)> = (2..22)
        .filter_map(|dy| {
            let ground = luma(pixel!(img, left + 1, top + dy));
            let width = (left + 1..left + 11)
                .filter(|&x| luma(pixel!(img, x, top + dy)) + 60 < ground)
                .count();
            (width > 0).then_some((dy, width))
        })
        .collect();
    assert_eq!(rows, [(10, 8), (11, 6), (12, 4), (13, 2)]);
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

/// A Fusion `QSlider` without ticks is 15 high with a round white 15x15
/// handle, and its groove (outline 171, fill 210..224 at window 239) runs
/// beside it at rows 5..9.
#[test]
fn the_slider_is_fusions_white_handle_on_an_outlined_groove() {
    let mut h = harness();
    let img = h.render().unwrap();
    let r = h.get_by_role(egui::accesskit::Role::Slider).rect();
    assert_eq!(r.height(), 15.0, "QSlider::sizeHint height: {r:?}");
    let bg = egui::Visuals::dark().panel_fill;
    let darker = |v: u32| {
        let f = |c: u8| ((u32::from(c) * v + 119) / 239) as u8;
        [f(bg.r()), f(bg.g()), f(bg.b())]
    };
    // Frame 0: the handle is at the left end; its interior is the Button
    // gradient (Fusion over Button 60: 82 on row 7; 251 over Button 239).
    assert_eq!(pixel!(img, r.min.x + 7.0, r.min.y + 7.0), [82; 3], "handle");
    let x = r.max.x - 20.0;
    assert_eq!(pixel!(img, x, r.min.y + 5.0), darker(171), "groove outline");
    // The fill follows Button (egui dark: 60), not the panel: Fusion's 64 for it.
    assert_eq!(pixel!(img, x, r.min.y + 7.0), [64; 3], "groove fill");
    assert_eq!(
        pixel!(img, x, r.min.y + 4.0),
        darker(239),
        "above the groove"
    );
}

/// The custom handle still browses: clicking the right end goes to the last frame.
#[test]
fn clicking_the_slider_end_goes_to_the_last_frame() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut v = StackView::new(&rs, 0);
    v.set_volume(vec![0.0; 40], [10, 2, 2], Colormap::viridis(0.0, 1.0))
        .unwrap();
    let app = Rc::new(RefCell::new(v));
    let app_ui = app.clone();
    let mut h = Harness::builder()
        .with_size(egui::vec2(1000.0, 80.0))
        .with_pixels_per_point(1.0)
        .build_ui(move |ui| app_ui.borrow_mut().show_frame_controls(ui));
    h.run();
    let r = h.get_by_role(egui::accesskit::Role::Slider).rect();
    h.hover_at(egui::pos2(r.max.x - 2.0, r.center().y));
    h.step();
    h.drag_at(egui::pos2(r.max.x - 2.0, r.center().y));
    h.step();
    h.drop_at(egui::pos2(r.max.x - 2.0, r.center().y));
    h.run();
    assert_eq!(app.borrow().frame(), 9);
}

/// silx `HorizontalSliderWithBrowser` gives the slider the stretch: it takes the
/// width the browser leaves, and the browser stays at its natural size.
#[test]
fn the_slider_fills_the_width_the_browser_leaves() {
    let h = harness();
    let slider = h.get_by_role(egui::accesskit::Role::Slider).rect();
    let arrow = h.get_by_label("Play options").rect();
    assert!(slider.width() > 300.0, "slider {slider:?}");
    assert!(
        (1000.0 - arrow.max.x - 8.0).abs() < 12.0,
        "row ends at {} of 1000",
        arrow.max.x
    );
}

fn row_is_exact(h: &Harness<'_>, width: f32) {
    let slider = h.get_by_role(egui::accesskit::Role::Slider).rect();
    let first = h.get_by_label("first").rect();
    let arrow = h.get_by_label("Play options").rect();
    assert!(
        (slider.max.x + 2.0 - first.min.x).abs() < 1.0,
        "slider {slider:?} first {first:?}"
    );
    assert!(
        (width - arrow.max.x - 8.0).abs() < 12.0,
        "row ends at {} of {width}",
        arrow.max.x
    );
}

/// The slider width comes from the same frame's layout, not from the previous
/// one: the very first frame and the first frame after a resize are exact.
#[test]
fn the_slider_row_is_exact_on_the_first_frame_and_after_a_resize() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut v = StackView::new(&rs, 0);
    v.set_volume(vec![0.0; 40], [10, 2, 2], Colormap::viridis(0.0, 1.0))
        .unwrap();
    let app = Rc::new(RefCell::new(v));
    let app_ui = app.clone();
    let mut h = Harness::builder()
        .with_size(egui::vec2(1000.0, 80.0))
        .with_pixels_per_point(1.0)
        .build_ui(move |ui| app_ui.borrow_mut().show_frame_controls(ui));
    h.step();
    row_is_exact(&h, 1000.0);
    h.set_size(egui::vec2(700.0, 80.0));
    h.step();
    row_is_exact(&h, 700.0);
    // More frames widen the limits label.
    app.borrow_mut()
        .set_volume(
            vec![0.0; 40_000],
            [10_000, 2, 2],
            Colormap::viridis(0.0, 1.0),
        )
        .unwrap();
    h.step();
    row_is_exact(&h, 700.0);
}

/// Qt's focus order follows creation order: slider, first, previous, index
/// box, next, last, play.
#[test]
fn tab_moves_focus_through_the_frame_row_left_to_right() {
    let mut h = harness();
    let mut seen: Vec<&str> = Vec::new();
    for _ in 0..16 {
        h.key_press(egui::Key::Tab);
        h.run();
        let focused = |h: &Harness<'_>, label: &str| {
            h.query_by_label(label)
                .is_some_and(|n| n.accesskit_node().is_focused())
        };
        let name = ["Image index slider", "first", "previous", "next", "last"]
            .into_iter()
            .chain(["Display dataset movie.", "Play options"])
            .find(|l| focused(&h, l))
            .or_else(|| {
                h.query_by_role(egui::accesskit::Role::SpinButton)
                    .filter(|n| n.accesskit_node().is_focused())
                    .map(|_| "index")
            });
        if let Some(n) = name
            && seen.last() != Some(&n)
        {
            seen.push(n);
        }
    }
    let order = [
        "Image index slider",
        "first",
        "previous",
        "index",
        "next",
        "last",
        "Display dataset movie.",
    ];
    let start = seen
        .iter()
        .position(|n| *n == order[0])
        .expect("slider focused");
    assert_eq!(&seen[start..start + order.len()], order, "{seen:?}");
}

#[test]
fn the_frame_row_is_window_grey() {
    // silx draws the browser row on the `QWidget` background (239), not the
    // 248 of the plot's surroundings.
    let mut h = harness();
    h.ctx.set_visuals(rsplot::widget::palette::fusion_visuals());
    h.run();
    let img = h.render().expect("headless wgpu render");
    // The 2 px gap between the slider and the first button is bare row.
    let first = h.get_by_label("first").rect();
    assert_eq!(pixel!(img, first.min.x - 1.0, first.center().y), [239; 3]);
}

/// Qt's sizes from the font height F (qtgeom/stack_view.txt, F = 17): the icons
/// are F square (`FrameBrowser.py:65`), a push button is F+18 by F+6, the index
/// box is the ink width of `"%05d" % last` (`FrameBrowser.py:99`), the play
/// `QToolButton` is F+8 by F+7 plus a 12 px menu arrow.
#[test]
fn browser_widgets_have_the_sizes_qt_derives_from_the_font_height() {
    let h = harness();
    let font = qt_font_metrics::text_font(
        &h.ctx,
        &egui::TextStyle::Body.resolve(&h.ctx.global_style()),
    );
    let f = qt_font_metrics::height(&h.ctx, &font);
    let ink = qt_font_metrics::horizontal_advance(&h.ctx, &font, "00009");
    let first = h.get_by_label("first").rect();
    let next = h.get_by_label("next").rect();
    let play = h.get_by_label("Display dataset movie.").rect();
    let arrow = h.get_by_label("Play options").rect();
    let index = h.get_by_role(egui::accesskit::Role::SpinButton).rect();
    assert_eq!(
        (first.width(), first.height()),
        (f + 18.0, f + 6.0),
        "{first:?}"
    );
    assert_eq!(next.size(), first.size());
    assert_eq!(
        (play.width(), play.height()),
        (f + 8.0, f + 7.0),
        "{play:?}"
    );
    assert_eq!(arrow.width(), 12.0, "{arrow:?}");
    assert!(
        (index.width() - ink).abs() < 0.01,
        "{index:?} advance {ink}"
    );
}

/// `QHBoxLayout` centres a widget at `(row - height) / 2` in integer
/// arithmetic, in a row as tall as the index `QLineEdit` (F + 8): the buttons
/// F + 6 high sit 1 px down, the play button F + 7 high 0, the 15 px slider (row - 15) / 2
/// (F = 17: qtgeom/stack_view.txt rows 495/496/495, the slider 500), and the limits label,
/// whole pixels wide, is followed by the next button at its rounded-up width.
#[test]
fn the_browser_widgets_are_centred_in_the_row_by_integer_division() {
    let h = harness();
    let edit = h.get_by_role(egui::accesskit::Role::SpinButton).rect();
    let at = |r: egui::Rect| r.min.y - edit.min.y;
    assert_eq!(edit.min.y.fract(), 0.0, "{edit:?}");
    assert_eq!(at(h.get_by_label("first").rect()), 1.0);
    assert_eq!(at(h.get_by_label("last").rect()), 1.0);
    assert_eq!(at(h.get_by_label("Display dataset movie.").rect()), 0.0);
    let slider = h.get_by_role(egui::accesskit::Role::Slider).rect();
    assert_eq!(slider.height(), 15.0);
    assert_eq!(at(slider), ((edit.height() - 15.0) / 2.0).floor());
    let limits = h.get_by_label_contains("limits:").rect();
    let next = h.get_by_label("next").rect();
    assert_eq!(
        next.min.x - limits.min.x,
        limits.width().ceil(),
        "{limits:?}"
    );
}

/// `HorizontalSliderWithBrowser` has spacing 2 and `FrameBrowser` spacing 0
/// (`FrameBrowser.py`, qtgeom/stack_view.txt): the slider ends 2 px before the
/// first button, the browser widgets abut, and the play button follows the
/// last one with the browser's 2 px.
#[test]
fn the_slider_and_browser_follow_the_two_and_zero_px_spacing() {
    let h = harness();
    let slider = h.get_by_role(egui::accesskit::Role::Slider).rect();
    let r = |l: &str| h.get_by_label(l).rect();
    let edit = h.get_by_role(egui::accesskit::Role::SpinButton).rect();
    let (first, previous, next, last) = (r("first"), r("previous"), r("next"), r("last"));
    let limits = h.get_by_label_contains("limits:").rect();
    let play = r("Display dataset movie.");
    let near = |a: f32, b: f32, what: &str| assert!((a - b).abs() < 0.01, "{what}: {a} vs {b}");
    near(slider.max.x + 2.0, first.min.x, "slider to first");
    near(first.max.x, previous.min.x, "first to previous");
    near(previous.max.x, edit.min.x, "previous to index");
    near(edit.max.x, limits.min.x, "index to limits");
    // The label is a whole number of pixels wide (`QLabel.sizeHint`).
    near(
        limits.min.x + limits.width().ceil(),
        next.min.x,
        "limits to next",
    );
    near(next.max.x, last.min.x, "next to last");
    near(last.max.x + 2.0, play.min.x, "last to play");
}

/// Fusion paints a resting `QPushButton` as a vertical gradient: 253 under the
/// top border down to 237 near the bottom (`w5/stack_view.silx.png`, x=425).
#[test]
fn the_browser_buttons_are_a_top_to_bottom_gradient() {
    let mut h = harness();
    h.ctx.set_visuals(rsplot::widget::palette::fusion_visuals());
    h.run();
    let img = h.render().expect("headless wgpu render");
    let r = h.get_by_label("first").rect();
    let x = r.min.x + 3.0;
    let at = |dy: f32| pixel!(img, x, r.min.y + dy)[0];
    let (top, mid, bottom) = (
        at(1.0),
        at((r.height() / 2.0).floor()),
        at(r.height() - 3.0),
    );
    assert_eq!(top, 253, "{r:?}");
    assert!(
        top > mid && mid > bottom,
        "not a gradient: {top} {mid} {bottom}"
    );
    assert!((236..=239).contains(&bottom), "bottom {bottom}");
}

/// silx puts its 6 px layout spacing above the 25 px browser row, on the window
/// grey, and the 23 px buttons sit 1 px down in the row (qtgeom/stack_view.txt,
/// F = 17: plot to y=489, row y=495, buttons y=496).
#[test]
fn the_frame_row_has_seven_px_of_grey_above_the_buttons() {
    // F = 17 is Noto Sans at 12 px; without it there is nothing to compare.
    let Ok(noto) = std::fs::read("/usr/share/fonts/truetype/noto/NotoSans-Regular.ttf") else {
        return;
    };
    let mut defs = egui::FontDefinitions::default();
    defs.font_data.insert(
        "noto".into(),
        std::sync::Arc::new(egui::FontData::from_owned(noto)),
    );
    defs.families
        .entry(egui::FontFamily::Proportional)
        .or_default()
        .insert(0, "noto".into());
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut v = StackView::new(&rs, 0);
    v.set_volume(vec![0.0; 40], [10, 2, 2], Colormap::viridis(0.0, 1.0))
        .unwrap();
    let height = Rc::new(std::cell::Cell::new(0.0));
    let consumed = height.clone();
    let mut h = Harness::builder()
        .with_size(egui::vec2(1000.0, 80.0))
        .with_pixels_per_point(1.0)
        .build_ui(move |ui| {
            let top = ui.cursor().top();
            v.show_frame_controls(ui);
            consumed.set(ui.min_rect().bottom() - top);
        });
    h.ctx.set_fonts(defs);
    h.ctx.all_styles_mut(|s| {
        for style in [egui::TextStyle::Body, egui::TextStyle::Button] {
            s.text_styles.get_mut(&style).expect("text style").size = 12.0;
        }
    });
    h.run();
    h.run();
    assert_eq!(height.get(), 6.0 + 25.0, "the row and the spacing above it");
    let first = h.get_by_label("first").rect();
    assert_eq!(first.height(), 23.0, "F = 17: {first:?}");
    // The harness panel's 8 px margin is where the grey starts.
    assert_eq!(first.min.y - 8.0, 7.0, "{first:?}");
}

/// A `QLabel` fills the 25 px row and centres its 17 px text line: the capitals
/// and ascenders start 14 px below the top of the grey
/// (`w5/stack_view.silx.png`: grey y=489, ink y=503).
#[test]
fn the_row_captions_sit_on_qlabels_baseline() {
    let Some(mut h) = qt_font_harness() else {
        return;
    };
    h.ctx.set_visuals(rsplot::widget::palette::fusion_visuals());
    h.run();
    let img = h.render().expect("headless wgpu render");
    for name in ["Axes selection:", "Image index (Dim0):", "limits: 0, 9"] {
        let r = h.get_by_label_contains(name).rect();
        // The harness panel's 8 px margin is where the grey starts.
        let ink_top = (8..33)
            .find(|&y| (r.min.x as u32..r.max.x as u32).any(|x| luma(pixel!(img, x, y)) < 360))
            .expect("caption ink");
        assert_eq!(ink_top, 8 + 14, "{name}: {r:?}");
    }
}

/// `QLineEdit` draws its text 3 px from the left edge (Fusion's 1 px
/// `PM_DefaultFrameWidth`, `qfusionstyle.cpp:2646-2647`, and the 2 px
/// `horizontalMargin`, `qlineedit.cpp:1918`) on the captions' baseline: the "0"
/// starts 4 px in, 14 px below the top of the grey
/// (`w5/stack_view.silx.png`: box x=492, ink x=496, y=503).
#[test]
fn the_index_sits_where_qlineedit_draws_its_text() {
    let Some(mut h) = qt_font_harness() else {
        return;
    };
    h.ctx.set_visuals(rsplot::widget::palette::fusion_visuals());
    h.run();
    let img = h.render().expect("headless wgpu render");
    let r = h.get_by_role(egui::accesskit::Role::SpinButton).rect();
    assert_eq!(r.height(), 25.0, "{r:?}");
    let (left, top) = (r.min.x as u32, r.min.y as u32);
    let mut ink = Vec::new();
    for y in top + 2..top + 23 {
        for x in left + 2..r.max.x as u32 - 2 {
            if luma(pixel!(img, x, y)) < 360 {
                ink.push((x, y));
            }
        }
    }
    let first_x = ink.iter().map(|p| p.0).min().expect("index ink");
    let first_y = ink.iter().map(|p| p.1).min().expect("index ink");
    assert_eq!((first_x - left, first_y), (4, 22), "{r:?}");
}

/// silx's row layout puts 6 px between the plane widget and the browser label
/// and between the label and the slider/browser (qtgeom: 202 -> 208, 322 -> 328),
/// and a label is as wide as its text advance in whole pixels.
#[test]
fn the_row_widgets_sit_6_px_apart_after_whole_pixel_labels() {
    let h = harness();
    let label = h.get_by_label("Image index (Dim0):").rect();
    let axes = h.get_by_label("Axes selection:").rect();
    let combo = h.get_by_label("Dim1-Dim2").rect();
    assert_eq!(combo.min.x, axes.min.x + axes.width().round() + 6.0);
    assert_eq!(label.min.x, combo.max.x + 6.0, "{combo:?} {label:?}");
    let first = h.get_by_label("first").rect();
    assert!(first.min.x >= label.min.x + label.width().round() + 6.0 - 0.01);
}

/// The stack view row under Qt's desktop font (Noto Sans 9 pt, 12 px), which
/// the qtgeom capture was taken with. `None` without the font installed.
fn qt_font_harness() -> Option<Harness<'static>> {
    let Ok(noto) = std::fs::read("/usr/share/fonts/truetype/noto/NotoSans-Regular.ttf") else {
        eprintln!("Noto Sans is not installed; skipped");
        return None;
    };
    let mut h = harness();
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
    Some(h)
}

/// `QLabel::sizeHint` is the text's whole-pixel advance, so "Axes selection:"
/// takes 83 px and the combo starts 6 px after it (qtgeom/stack_view.txt:
/// x=0, 89).
#[test]
fn the_axes_selection_label_takes_its_qt_size_hint() {
    let Some(h) = qt_font_harness() else { return };
    let axes = h.get_by_label("Axes selection:").rect();
    let combo = h.get_by_label("Dim1-Dim2").rect();
    assert_eq!(combo.min.x - axes.min.x, 83.0 + 6.0, "{axes:?} {combo:?}");
}

/// "Image index (Dim0):" takes its 114 px size hint: it starts 6 px after the
/// combo (x=208) and the slider 6 px after it (x=328).
#[test]
fn the_browser_label_takes_its_qt_size_hint() {
    let Some(h) = qt_font_harness() else { return };
    let axes = h.get_by_label("Axes selection:").rect();
    let label = h.get_by_label("Image index (Dim0):").rect();
    let slider = h.get_by_role(egui::accesskit::Role::Slider).rect();
    assert_eq!(label.min.x - axes.min.x, 208.0, "{axes:?} {label:?}");
    assert_eq!(
        slider.min.x - label.min.x,
        114.0 + 6.0,
        "{label:?} {slider:?}"
    );
}

/// silx sizes the index box with `fontMetrics().boundingRect("%05d" % last)`
/// (`FrameBrowser.py:99-100`): Noto Sans 12 px gives 35 for "00009" where
/// `horizontalAdvance` is 34 (qtgeom/stack_view.txt: the box is 35 wide, the
/// buttons at x 422, 457, 492).
#[test]
fn the_index_box_is_the_bounding_rect_width_of_the_last_index() {
    let Ok(regular) = std::fs::read("/usr/share/fonts/truetype/noto/NotoSans-Regular.ttf") else {
        eprintln!("Noto Sans is not installed; skipped");
        return;
    };
    let mut h = harness();
    let mut defs = egui::FontDefinitions::default();
    defs.font_data.insert(
        "noto".into(),
        std::sync::Arc::new(egui::FontData::from_owned(regular)),
    );
    defs.families
        .get_mut(&egui::FontFamily::Proportional)
        .unwrap()
        .insert(0, "noto".into());
    h.ctx.set_fonts(defs);
    h.ctx.global_style_mut(|s| {
        for ts in [egui::TextStyle::Body, egui::TextStyle::Button] {
            s.text_styles.get_mut(&ts).unwrap().size = 12.0;
        }
    });
    h.run();
    h.run();
    let index = h.get_by_role(egui::accesskit::Role::SpinButton).rect();
    assert_eq!(index.width(), 35.0, "{index:?}");
}
