//! How the colormap dialog looks against silx's `ColormapDialog`
//! (gui/dialog/ColormapDialog.py).

use std::{cell::RefCell, rc::Rc};

use egui_kittest::kittest::{NodeT, Queryable};
use egui_kittest::wgpu::{WgpuTestRenderer, create_render_state, default_wgpu_setup};
use rsplot::egui::accesskit::Rect;
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{Colormap, ColormapDialog, ColormapSource};

static PIXELS: [f64; 4] = [1.0, 2.0, 3.0, 4.0];

/// The dialog in its window (`show_colormap`), for what only the window does.
fn open_window() -> egui_kittest::Harness<'static> {
    let mut cmap = Colormap::viridis(0.0, 1.0);
    let dialog = Rc::new(RefCell::new(ColormapDialog::new().with_colormap(&cmap)));
    dialog.borrow_mut().open = true;
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut harness = egui_kittest::Harness::builder()
        .with_size(rsplot::egui::vec2(420.0, 640.0))
        .with_theme(rsplot::egui::Theme::Light)
        .renderer(WgpuTestRenderer::from_render_state(rs))
        .build_ui(move |ui| {
            let source = ColormapSource {
                pixels: Some(&PIXELS),
                image_width: 2,
                points: None,
                stats_range: None,
                visible_bounds: None,
                revision: 0,
            };
            dialog
                .borrow_mut()
                .show_colormap(ui.ctx(), &mut cmap, &source);
        });
    harness.run();
    harness
}

/// The dialog's content in a 352 x 499 `ui`: silx's `ColormapDialog` client
/// area.
fn open_dialog() -> egui_kittest::Harness<'static> {
    open_dialog_with(None)
}

/// [`open_dialog`] set in silx's own font, Noto Sans, which Qt's `fc-match`
/// picks for its 9 pt dialogs; `None` where the face is not installed.
fn open_noto_dialog() -> Option<egui_kittest::Harness<'static>> {
    let bytes = std::fs::read("/usr/share/fonts/truetype/noto/NotoSans-Regular.ttf").ok()?;
    let mut fonts = rsplot::egui::FontDefinitions::default();
    fonts.font_data.insert(
        "noto".into(),
        rsplot::egui::FontData::from_owned(bytes).into(),
    );
    for family in [
        rsplot::egui::FontFamily::Proportional,
        rsplot::egui::FontFamily::Monospace,
    ] {
        fonts
            .families
            .entry(family)
            .or_default()
            .insert(0, "noto".into());
    }
    Some(open_dialog_with(Some(fonts)))
}

fn open_dialog_with(
    fonts: Option<rsplot::egui::FontDefinitions>,
) -> egui_kittest::Harness<'static> {
    let mut cmap = Colormap::viridis(0.0, 1.0);
    let dialog = Rc::new(RefCell::new(ColormapDialog::new().with_colormap(&cmap)));
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut harness = egui_kittest::Harness::builder()
        .with_size(rsplot::egui::vec2(380.0, 560.0))
        .with_theme(rsplot::egui::Theme::Light)
        .renderer(WgpuTestRenderer::from_render_state(rs))
        .build_ui(move |ui| {
            let source = ColormapSource {
                pixels: Some(&PIXELS),
                image_width: 2,
                points: None,
                stats_range: None,
                visible_bounds: None,
                revision: 0,
            };
            // Exactly silx's client area, whatever frame the harness adds.
            let client = rsplot::egui::Rect::from_min_size(
                rsplot::egui::Pos2::ZERO,
                rsplot::egui::vec2(352.0, 499.0),
            );
            // silx's palette: the host sets it, as the demos do.
            ui.ctx()
                .set_visuals(rsplot::widget::palette::fusion_visuals());
            // A viewport's backdrop is the host's: the window colour.
            ui.painter()
                .rect_filled(ui.ctx().content_rect(), 0.0, ui.visuals().panel_fill);
            let mut client_ui = ui.new_child(rsplot::egui::UiBuilder::new().max_rect(client));
            dialog.borrow_mut().ui(&mut client_ui, &mut cmap, &source);
        });
    if let Some(fonts) = fonts {
        harness.ctx.set_fonts(fonts);
        // silx's 9 pt is 12 px.
        harness.ctx.all_styles_mut(|style| {
            for font in style.text_styles.values_mut() {
                font.size = 12.0;
            }
        });
    }
    harness.run();
    harness
}

fn bounds(h: &egui_kittest::Harness<'_>, label: &str) -> Rect {
    h.get_by_label(label).accesskit_node().raw_bounds().unwrap()
}

fn image(h: &mut egui_kittest::Harness<'_>) -> rsplot::egui::ColorImage {
    let img = h.render().expect("render");
    rsplot::egui::ColorImage::from_rgba_unmultiplied(
        [img.width() as usize, img.height() as usize],
        img.as_raw(),
    )
}

/// Luminance sum of the darkest pixel in the `[x0, x1] x [y0, y1]` box.
fn darkest(img: &rsplot::egui::ColorImage, x0: f64, x1: f64, y0: f64, y1: f64) -> u32 {
    let mut m = u32::MAX;
    for y in y0.round() as usize..=y1.round() as usize {
        for x in x0.round() as usize..=x1.round() as usize {
            let c = img.pixels[y * img.width() + x];
            m = m.min(u32::from(c.r()) + u32::from(c.g()) + u32::from(c.b()));
        }
    }
    m
}

/// `QComboBox::sizeHint` height in the dialog's font: from a 16 px font up, the
/// font height plus 8 (qcombobox.cpp:633, qcommonstyle.cpp:4941,
/// qfusionstyle.cpp:2689).
fn combo_hint_height(h: &egui_kittest::Harness<'_>) -> f64 {
    let font = rsplot::egui::TextStyle::Button.resolve(&h.ctx.global_style());
    f64::from(rsplot::widget::form::font_height(&h.ctx, &font).ceil()) + 8.0
}

/// `QLineEdit::sizeHint` height in the dialog's font.
fn line_edit_hint_height(h: &egui_kittest::Harness<'_>) -> f64 {
    let font = rsplot::egui::TextStyle::Body.resolve(&h.ctx.global_style());
    let font_height = rsplot::widget::form::font_height(&h.ctx, &font);
    f64::from(rsplot::widget::form::line_edit_height(font_height))
}

/// Each combo takes its size hint in the layout.
#[test]
fn the_combos_are_as_tall_as_their_size_hint_in_a_17_px_font() {
    let mut h = open_dialog();
    h.ctx.all_styles_mut(|style| {
        for font in style.text_styles.values_mut() {
            font.size = 17.0;
        }
    });
    h.run();
    let heights: Vec<f64> = combo_bounds(&h).iter().map(|c| c.height()).collect();
    assert_eq!(heights, [combo_hint_height(&h); 3]);
}

/// silx `QDialogButtonBox(Close | Reset)` lays them out Reset, then Close.
#[test]
fn the_buttons_read_reset_then_close() {
    let h = open_dialog();
    let (reset, close) = (bounds(&h, "Reset"), bounds(&h, "Close"));
    assert!(reset.x1 <= close.x0, "reset {reset:?} close {close:?}");
}

/// Both standard buttons carry a 16 px icon before their text, so each is
/// wider than its label alone (text is under 36 px at 10 pt).
#[test]
fn reset_and_close_have_icons() {
    let mut h = open_dialog();
    let img = image(&mut h);
    for label in ["Reset", "Close"] {
        let r = bounds(&h, label);
        assert!(r.x1 - r.x0 >= 56.0, "{label} is {} px wide", r.x1 - r.x0);
        if label == "Close" {
            let ink = darkest(&img, r.x0 + 6.0, r.x0 + 20.0, r.y0 + 3.0, r.y1 - 3.0);
            assert!(ink < 450, "no icon ink before the Close text: {ink}");
        }
    }
}

/// Close is the dialog's default button (`button.setDefault(True)`): Enter,
/// with nothing focused, presses it.
#[test]
fn enter_presses_the_default_close_button() {
    let mut h = open_window();
    h.key_press(rsplot::egui::Key::Enter);
    h.run();
    assert!(h.query_by_label("Close").is_none(), "dialog still open");
}

/// Largest channel spread (max - min of r, g, b) in the `[x0, x1] x [y0, y1]`
/// box: a coloured icon stands out of the grey button face and black text.
fn most_colourful(img: &rsplot::egui::ColorImage, x0: f64, x1: f64, y0: f64, y1: f64) -> u8 {
    let mut m = 0;
    for y in y0.round() as usize..=y1.round() as usize {
        for x in x0.round() as usize..=x1.round() as usize {
            let c = img.pixels[y * img.width() + x];
            let hi = c.r().max(c.g()).max(c.b());
            let lo = c.r().min(c.g()).min(c.b());
            m = m.max(hi - lo);
        }
    }
    m
}

/// silx's colormap combo (`ColormapNameComboBox`) shows a gradient preview
/// before the name, the normalization combo its `colormap-norm-*` icon.
#[test]
fn the_colormap_and_normalization_combos_show_icons() {
    let mut h = open_dialog();
    let img = image(&mut h);
    let combos: Vec<_> = h
        .get_all_by_role(rsplot::egui::accesskit::Role::ComboBox)
        .map(|n| n.accesskit_node().raw_bounds().unwrap())
        .collect();
    for (i, what) in [(0, "colormap"), (1, "normalization")] {
        let r = combos[i];
        let spread = most_colourful(&img, r.x0 + 3.0, r.x0 + 22.0, r.y0 + 2.0, r.y1 - 2.0);
        assert!(spread > 60, "{what} combo has no icon: spread {spread}");
    }
}

/// silx `_gammaSpinBox.setDecimals(4)`: Gamma reads "2.0000", not "2.0".
#[test]
fn gamma_shows_four_decimals() {
    let h = open_dialog();
    let gamma = h
        .get_all_by_role(rsplot::egui::accesskit::Role::SpinButton)
        .next()
        .expect("gamma spin box");
    assert_eq!(gamma.accesskit_node().value().as_deref(), Some("2.0000"));
}

/// silx `_plotToolbar` is a vertical `QToolBar` with 8 px icons at the left of
/// the histogram plot: the two mode buttons are stacked and small.
#[test]
fn the_display_mode_buttons_are_a_small_vertical_toolbar_at_the_left() {
    let h = open_dialog();
    let range = h
        .get_by_label_contains("Display the data range")
        .accesskit_node()
        .raw_bounds()
        .unwrap();
    let histo = h
        .get_by_label_contains("Display the data histogram")
        .accesskit_node()
        .raw_bounds()
        .unwrap();
    let caption = bounds(&h, "Colormap:");
    assert!(
        histo.y0 >= range.y1 - 1.0,
        "not stacked: {range:?} {histo:?}"
    );
    assert!((histo.x0 - range.x0).abs() < 1.0, "not one column");
    assert!(
        range.x1 - range.x0 <= 16.0,
        "{} px wide",
        range.x1 - range.x0
    );
    assert!(range.x0 < caption.x0 + 30.0, "not at the left: {range:?}");
}

/// silx `_AutoScaleButton` is a `QPushButton`: it has a button face and
/// frame even when unchecked, where a flat label has neither.
#[test]
fn autoscale_is_a_push_button() {
    let mut h = open_dialog();
    let img = image(&mut h);
    let r = bounds(&h, "Autoscale");
    let panel = darkest(&img, r.x0 - 8.0, r.x0 - 8.0, r.y0 + 4.0, r.y0 + 4.0);
    let frame = darkest(&img, r.x0, r.x0 + 1.0, r.y0 + 4.0, r.y1 - 4.0);
    assert!(frame + 30 < panel, "frame {frame} vs panel {panel}");
}

/// silx `ColormapPercentilesWidget`: a slider and a `QSpinBox` showing the
/// same saturation (98 for the default 1st..99th percentiles).
#[test]
fn the_percentile_has_a_spin_box() {
    use rsplot::egui::accesskit::Role;
    let h = open_dialog();
    let spin = h
        .query_all_by_role(Role::SpinButton)
        .find(|n| n.accesskit_node().value().as_deref() == Some("98"));
    assert!(spin.is_some(), "no plain spin box reading 98");
}

/// `setTickPosition(TicksBelow)`: a tick mark every 10 (the slider's page
/// step), 11 of them over 0..100, drawn under the groove.
#[test]
fn the_percentile_slider_has_tick_marks_below() {
    use rsplot::egui::accesskit::Role;
    let mut h = open_dialog();
    let img = image(&mut h);
    let r = h
        .get_by_role(Role::Slider)
        .accesskit_node()
        .raw_bounds()
        .unwrap();
    let ticks_in_row = |y: f64| {
        let (mut runs, mut was_dark) = (0, false);
        for x in r.x0.round() as usize..=r.x1.round() as usize {
            let dark = darkest(&img, x as f64, x as f64, y, y) < 700;
            runs += usize::from(dark && !was_dark);
            was_dark = dark;
        }
        runs
    };
    let best = (r.y1.round() as i32 - 6..=r.y1.round() as i32 + 8)
        .map(|y| ticks_in_row(f64::from(y)))
        .max()
        .unwrap();
    assert_eq!(best, 11, "tick marks under the slider");
}

/// silx lays the dialog out with no separator lines between its sections.
#[test]
fn the_dialog_has_no_separator_lines() {
    let mut h = open_dialog();
    let img = image(&mut h);
    let top = bounds(&h, "Colormap:").y0.round() as usize;
    let bottom = bounds(&h, "Close").y1.round() as usize;
    let (x0, x1) = (40, 300);
    let at = |x: usize, y: usize| img.pixels[y * img.width() + x];
    let lines: Vec<usize> = (top..bottom)
        .filter(|&y| {
            (x0..x1).all(|x| at(x, y) == at(x0, y))
                && (x0..x1).all(|x| at(x, y) != at(x, y - 1) && at(x, y) != at(x, y + 1))
        })
        .collect();
    assert!(lines.is_empty(), "separator rows at y = {lines:?}");
}

/// silx's matplotlib histogram leaves one gray(127) pixel per y tick in the
/// plot's left column at the ticks 0, 0.2 ... 1: the first on the fill's top
/// row, the last on the row under its bottom (silx rows 107 and 285 around a
/// fill over 107..=284).
#[test]
fn the_histogram_plot_has_left_tick_marks() {
    let mut h = open_dialog();
    let img = image(&mut h);
    let plot_top = bounds(&h, "Gamma:").y1.round() as usize + 4;
    let rows = |x: usize, c: rsplot::egui::Color32| -> Vec<usize> {
        (plot_top..img.height())
            .filter(|&y| img.pixels[y * img.width() + x] == c)
            .collect()
    };
    let ticks = (20..120)
        .map(|x| rows(x, rsplot::egui::Color32::from_gray(127)))
        .find(|r| r.len() == 6)
        .expect("a column with six tick marks");
    let fill = rows(
        img.width() / 2,
        rsplot::egui::Color32::from_rgb(160, 160, 164),
    );
    let (top, bottom) = (fill[0], fill[fill.len() - 1]);
    assert_eq!((ticks[0], ticks[5]), (top, bottom + 1), "{ticks:?}");
    let step = (ticks[5] - ticks[0]) as f64 / 5.0;
    for (i, &y) in ticks.iter().enumerate() {
        let at = ticks[0] as f64 + step * i as f64;
        assert!((y as f64 - at).abs() <= 1.0, "{ticks:?}");
    }
}

/// Qt Fusion `QPushButton` (measured over window 239): 25 px high, 80 px at
/// least, a `darker(140)` outline around a gradient running from 1.059 to
/// 0.992 of the window colour; the default button's outline is the highlight
/// colour darkened (38, 112, 158).
#[test]
fn the_dialog_buttons_are_fusion_push_buttons() {
    let mut h = open_dialog();
    let img = image(&mut h);
    let px = |x: f64, y: f64| img.pixels[y.round() as usize * img.width() + x.round() as usize];
    for label in ["Autoscale", "Reset", "Close"] {
        let r = bounds(&h, label);
        assert!((r.y1 - r.y0 - 25.0).abs() < 0.6, "{label} {r:?}");
        assert!(r.x1 - r.x0 >= 79.5, "{label} {r:?}");
        let mid = (r.y0 + r.y1) / 2.0;
        let edge = px(r.x0, mid);
        if label == "Close" {
            assert_eq!([edge.r(), edge.g(), edge.b()], [38, 112, 158], "{label}");
            continue;
        }
        let window = f64::from(px(r.x0 - 3.0, mid).r());
        let near = |got: u8, want: f64, tol: f64, what: &str| {
            assert!(
                (f64::from(got) - want).abs() <= tol,
                "{label} {what} {got} vs {want}"
            );
        };
        // The disabled Reset keeps the frame, in a lighter outline.
        if label == "Autoscale" {
            near(edge.r(), window / 1.4, 2.0, "outline");
        }
        let cx = (r.x0 + r.x1) / 2.0 - 20.0;
        near(
            px(cx, r.y0 + 1.5).r(),
            (window * 1.0586).min(255.0),
            5.0,
            "top",
        );
        near(px(cx, r.y1 - 2.5).r(), window * 0.9916, 4.0, "bottom");
    }
}

/// silx `_gammaSpinBox` is a `QDoubleSpinBox`: step arrows beside the field,
/// each press moving the value by the adaptive decimal step (2.0 -> 2.1).
#[test]
fn gamma_is_a_spin_box_with_step_arrows() {
    let h = open_dialog();
    assert!(
        h.query_by_label("Increase gamma").is_some(),
        "no gamma step arrows"
    );
    assert!(h.query_by_label("Decrease gamma").is_some());
}

/// silx `ColormapPercentilesWidget._spinBox` is a `QSpinBox`: step arrows.
#[test]
fn the_percentile_spin_box_has_step_arrows() {
    let h = open_dialog();
    assert!(
        h.query_by_label("Increase percentile").is_some(),
        "no percentile step arrows"
    );
    assert!(h.query_by_label("Decrease percentile").is_some());
}

fn combo_bounds(h: &egui_kittest::Harness<'_>) -> Vec<Rect> {
    h.get_all_by_role(rsplot::egui::accesskit::Role::ComboBox)
        .map(|n| n.accesskit_node().raw_bounds().unwrap())
        .collect()
}

/// silx's colormap and normalization combos are Fusion `QComboBox`es at their
/// size hint in silx's font.
#[test]
fn the_name_and_normalization_combos_take_their_size_hint() {
    let Some(h) = open_noto_dialog() else {
        return;
    };
    for r in &combo_bounds(&h)[..2] {
        assert_eq!(r.y1 - r.y0, combo_hint_height(&h), "{r:?}");
    }
}

/// `QFormLayout` spacing is 6 px: the combo tops sit at y = 10 and 41.
#[test]
fn form_rows_are_6_px_apart() {
    let h = open_dialog();
    let combos = combo_bounds(&h);
    assert_eq!(combos[1].y0 - combos[0].y1, 6.0, "{combos:?}");
}

/// The combos start 90 px right of the caption column's left edge (silx: 100
/// against the 10 px margin; the 85.7 px "Normalization:" text widens its own
/// row by under 1 px) and stretch to the same right edge.
#[test]
fn the_combos_start_90_px_from_the_captions_and_share_a_right_edge() {
    let h = open_dialog();
    let combos = combo_bounds(&h);
    let caption = bounds(&h, "Colormap:");
    assert_eq!(combos[0].x0 - caption.x0, 90.0, "{combos:?} {caption:?}");
    assert!((combos[1].x0 - combos[0].x0).abs() < 1.0, "{combos:?}");
    assert_eq!(combos[1].x1, combos[0].x1);
}

fn min_max_fields(h: &egui_kittest::Harness<'_>) -> [Rect; 2] {
    // Each bound is a "Toggle auto scale" button followed by its text field:
    // return the span of the pair (silx's `_BoundaryWidget`).
    let toggles: Vec<_> = h
        .get_all_by_label("Toggle auto scale")
        .map(|n| n.accesskit_node().raw_bounds().unwrap())
        .collect();
    let inputs: Vec<_> = h
        .get_all_by_role(rsplot::egui::accesskit::Role::TextInput)
        .map(|n| n.accesskit_node().raw_bounds().unwrap())
        .collect();
    let span = |t: Rect, i: Rect| Rect {
        x0: t.x0.min(i.x0),
        y0: t.y0.min(i.y0),
        x1: t.x1.max(i.x1),
        y1: t.y1.max(i.y1),
    };
    [span(toggles[0], inputs[0]), span(toggles[1], inputs[1])]
}

/// silx `_BoundaryWidget.setMinimumWidth(140)`: each Min/Max field is 140 px
/// wide, around a `QLineEdit` at its size hint's height.
#[test]
fn the_min_and_max_fields_are_140_px_wide_line_edits() {
    let Some(h) = open_noto_dialog() else {
        eprintln!("Noto Sans is not installed; skipped");
        return;
    };
    for r in min_max_fields(&h) {
        let want = (140.0, line_edit_hint_height(&h));
        assert_eq!((r.x1 - r.x0, r.y1 - r.y0), want, "{r:?}");
    }
}

/// `QLineEdit::paintEvent` starts the text line `(h - fm.height() + 1) / 2`
/// below the frame top: with Noto Sans (17 px) in the 25 px `FloatEdit` of the
/// dump (y=328), the digits' baseline row is 344, 16 below the top.
#[test]
fn the_bound_field_digits_sit_on_the_line_edit_baseline() {
    let Some(mut h) = open_noto_dialog() else {
        eprintln!("Noto Sans is not installed; skipped");
        return;
    };
    let img = image(&mut h);
    let field = h
        .get_all_by_role(rsplot::egui::accesskit::Role::TextInput)
        .next()
        .unwrap()
        .accesskit_node()
        .raw_bounds()
        .unwrap();
    // Right of the auto toggle, inside the frame.
    let (x0, x1) = ((field.x0 + 27.0) as usize, (field.x1 - 3.0) as usize);
    let dark = |y: usize| {
        (x0..x1).any(|x| {
            let c = img.pixels[y * img.width() + x];
            u32::from(c.r()) + u32::from(c.g()) + u32::from(c.b()) < 360
        })
    };
    let bottom = (field.y0 as usize + 3..field.y1 as usize - 3)
        .rev()
        .find(|&y| dark(y))
        .unwrap();
    assert_eq!(bottom, field.y0 as usize + 16, "{field:?}");
}

/// The `QGridLayout` (column stretch 1:2:1:2:1, fields at their 140 px
/// minimum, 6 px between columns) leaves 15.3 px before Min and after Max and
/// 21.3 px between the fields (silx capture: frames at 25 and 187).
#[test]
fn the_min_and_max_fields_sit_15_and_21_px_apart_as_in_silx() {
    let h = open_dialog();
    let [min, max] = min_max_fields(&h);
    let left = bounds(&h, "Colormap:").x0;
    let right = bounds(&h, "Close").x1;
    let gaps = [min.x0 - left, max.x0 - min.x1, right - max.x1];
    for (g, want) in gaps.iter().zip([15.33, 21.33, 15.33]) {
        assert!((g - want).abs() <= 0.5, "gaps {gaps:?}");
    }
}

/// The autoscale-mode combo is a `QComboBox` 6 px right of the
/// Autoscale button (silx capture: button 100..179, combo 186..341), stretching
/// to the same right edge as the other combos.
#[test]
fn the_autoscale_mode_combo_sits_beside_the_button() {
    let Some(h) = open_noto_dialog() else {
        return;
    };
    let combos = combo_bounds(&h);
    let (mode, button) = (combos[2], bounds(&h, "Autoscale"));
    assert_eq!(mode.y1 - mode.y0, combo_hint_height(&h), "{mode:?}");
    assert_eq!(mode.x0 - button.x1, 6.0, "{mode:?} {button:?}");
    assert_eq!(mode.x1, combos[0].x1);
}

/// silx's `_plotToolbar` column is 20 px wide and 2 px from the histogram
/// plot, which fills the rest of the row and is 200 px high (capture: plot at
/// x = 32 with the dialog margin at 10, right edge flush with the combos).
#[test]
fn the_histogram_plot_sits_22_px_in_and_spans_to_the_right_edge() {
    let h = open_dialog();
    let plot = h
        .get_all_by_role(rsplot::egui::accesskit::Role::Unknown)
        .map(|n| n.accesskit_node().raw_bounds().unwrap())
        .find(|r| r.y1 - r.y0 == 200.0)
        .expect("histogram plot");
    let caption = bounds(&h, "Colormap:");
    assert_eq!(plot.x0 - caption.x0, 22.0, "{plot:?} {caption:?}");
    assert_eq!(plot.x1, combo_bounds(&h)[0].x1, "{plot:?}");
}

/// silx's Reset/Close are 80 x 25 `QPushButton`s and the `QFormLayout` margin
/// is 10 px, so the content is 352 - 20 = 332 px wide.
#[test]
fn the_buttons_are_80_by_25_in_a_332_px_content_width() {
    let h = open_dialog();
    let close = bounds(&h, "Close");
    let reset = bounds(&h, "Reset");
    assert_eq!(
        (close.x1 - close.x0, close.y1 - close.y0),
        (80.0, 25.0),
        "{close:?}"
    );
    assert_eq!(reset.y0, close.y0);
    assert_eq!(close.x1 - bounds(&h, "Colormap:").x0, 332.0, "{close:?}");
}

/// silx's combos (outline rounded, so its top edge ends at 338) and histogram
/// plot (white to x = 341) reach x = 341, the content edge where Close ends.
#[test]
fn the_combos_and_plot_end_at_the_content_edge() {
    let h = open_dialog();
    let edge = bounds(&h, "Close").x1;
    for r in combo_bounds(&h) {
        assert_eq!(edge, r.x1, "{r:?}");
    }
    let plot = h
        .get_all_by_role(rsplot::egui::accesskit::Role::Unknown)
        .map(|n| n.accesskit_node().raw_bounds().unwrap())
        .find(|r| r.y1 - r.y0 == 200.0)
        .expect("histogram plot");
    assert_eq!(edge, plot.x1, "{plot:?}");
}

/// silx's percentile widget is a 42 px high row (slider, ticks, spin box)
/// under the Scale row (capture: Close 78 px below the mode combo, slider
/// centre 28 px below it: the 20 px slider at 403..423 under a combo ending at 385), starting 9 px in from the mode combo's left edge and ending
/// 9 px short of the content edge (the widget's layout margins).
#[test]
fn the_percentile_row_aligns_with_the_mode_combo_and_is_42_px_high() {
    let Some(h) = open_noto_dialog() else {
        return;
    };
    let close = bounds(&h, "Close");
    let mode = combo_bounds(&h)[2];
    let slider = h
        .get_by_role(rsplot::egui::accesskit::Role::Slider)
        .accesskit_node()
        .raw_bounds()
        .unwrap();
    let up = bounds(&h, "Increase percentile");
    // silx capture: mode combo 360..385, Close 464..489.
    assert_eq!(close.y0 - mode.y1, 79.0, "{close:?} {mode:?}");
    assert_eq!(
        (slider.y0 + slider.y1) / 2.0 - mode.y1,
        28.0,
        "{slider:?} {mode:?}"
    );
    // The widget's 9 px layout margins, both sides (qtgeom: widget 186..342,
    // slider from 195, spin box to 333).
    assert_eq!(slider.x0, mode.x0 + 9.0, "{slider:?} {mode:?}");
    // The spin frame ends 1 px (stroke) past the up button.
    assert_eq!(close.x1 - (up.x1 + 1.0), 9.0, "{up:?} {close:?}");
}

/// Without an item to scale to, silx keeps the "Fixed scale on:" label (ink
/// centre 64 px below the mode combo) and hides both buttons.
#[test]
fn the_fixed_scale_row_keeps_its_label_and_hides_the_buttons() {
    let Some(h) = open_noto_dialog() else {
        return;
    };
    let mode = combo_bounds(&h)[2];
    let label = bounds(&h, "Fixed scale on:");
    let centre = (label.y0 + label.y1) / 2.0 - mode.y1;
    assert!(
        (centre - 64.0).abs() <= 1.0,
        "label centre {centre} below the mode combo"
    );
    assert!(h.query_by_label("Visible Area").is_none());
    assert!(h.query_by_label("Selection").is_none());
}

/// silx sets the Min/Max captions in a 8 px `miniFont`
/// (`ColormapDialog.py:983`), so their text rows are about 9.6 px high
/// against 15 px for body text.
#[test]
fn the_min_and_max_captions_use_an_8_px_font() {
    let h = open_dialog();
    for caption in ["Min", "Max"] {
        let r = bounds(&h, caption);
        assert!((r.y1 - r.y0 - 9.6).abs() <= 0.6, "{caption} {r:?}");
    }
}

/// The top of the spin box holding the `up_label` arrow, which Fusion puts
/// `fw` = 3 px below it (qfusionstyle.cpp:2909-2923).
fn spin_box_top(h: &egui_kittest::Harness<'_>, up_label: &str) -> f64 {
    bounds(h, up_label).y0 - 3.0
}

/// `QSpinBox::sizeHint` height in the dialog's font.
fn spin_box_hint_height(h: &egui_kittest::Harness<'_>) -> f64 {
    let font = rsplot::egui::TextStyle::Body.resolve(&h.ctx.global_style());
    let font_height = rsplot::widget::form::font_height(&h.ctx, &font);
    f64::from(rsplot::widget::form::spin_box_height(font_height))
}

fn spin_frame(h: &egui_kittest::Harness<'_>, role_index: usize, up_label: &str) -> Rect {
    let text = h
        .get_all_by_role(rsplot::egui::accesskit::Role::SpinButton)
        .nth(role_index)
        .expect("spin box")
        .accesskit_node()
        .raw_bounds()
        .unwrap();
    let up = bounds(h, up_label);
    // The value sits on Fusion's edit field, 3 px inside the box
    // (qfusionstyle.cpp:2931-2936); the arrows end 1 px short of its right edge.
    Rect {
        x0: text.x0 - 3.0,
        y0: text.y0,
        x1: up.x1 + 1.0,
        y1: text.y1,
    }
}

/// silx's gamma `QDoubleSpinBox` is 242 px wide and the percentile `QSpinBox`
/// as wide as its size hint for 0..100.
#[test]
fn the_gamma_spin_is_242_px_wide_and_the_percentile_spin_takes_its_hint() {
    let Some(h) = open_noto_dialog() else {
        eprintln!("Noto Sans is not installed; skipped");
        return;
    };
    let gamma = spin_frame(&h, 0, "Increase gamma");
    let percentile = spin_frame(&h, 1, "Increase percentile");
    assert_eq!(gamma.x1 - gamma.x0, 242.0, "{gamma:?}");
    // The field column starts 90 px right of the caption (silx x = 100) and
    // the gamma spin fills it up to the content edge.
    assert_eq!(gamma.x0 - bounds(&h, "Colormap:").x0, 90.0, "{gamma:?}");
    assert_eq!(gamma.x1, bounds(&h, "Close").x1, "{gamma:?}");
    let font = rsplot::egui::TextStyle::Body.resolve(&h.ctx.global_style());
    let hint = rsplot::widget::form::spin_box_width(&h.ctx, &font, "0", "100");
    assert_eq!(
        percentile.x1 - percentile.x0,
        f64::from(hint),
        "{percentile:?}"
    );
}

/// Laid out in silx's 352 x 499 client area, the content keeps the 10 px
/// `QFormLayout` margin: captions start at x = 10, the first combo at y = 10,
/// Close ends at x = 342 and 10 px above the bottom (capture: Close at
/// y = 464..488). rsplot's extra NaN colour row pushes everything below the
/// plot down by its height (the histogram plot is 105 px from the top in
/// silx); the remaining rows are within 4 px of silx's.
#[test]
fn the_content_fills_the_352_by_499_client_area() {
    let Some(h) = open_noto_dialog() else {
        return;
    };
    let close = bounds(&h, "Close");
    let caption = bounds(&h, "Colormap:");
    assert_eq!(caption.x0, 10.0, "{caption:?}");
    assert_eq!(combo_bounds(&h)[0].y0, 10.0);
    assert_eq!(close.x1, 342.0, "{close:?}");
    let plot = h
        .get_all_by_role(rsplot::egui::accesskit::Role::Unknown)
        .map(|n| n.accesskit_node().raw_bounds().unwrap())
        .find(|r| r.y1 - r.y0 == 200.0)
        .expect("histogram plot");
    let extra = plot.y0 - 105.0;
    assert_eq!(close.y1 - 489.0, extra, "{close:?} plot {plot:?}");
}

/// silx draws the range with `addHistogram(color="gray")`: opaque #a0a0a4.
#[test]
fn the_range_fill_is_silx_gray() {
    let mut h = open_dialog();
    let img = image(&mut h);
    let plot = h
        .get_all_by_role(rsplot::egui::accesskit::Role::Unknown)
        .map(|n| n.accesskit_node().raw_bounds().unwrap())
        .find(|r| r.y1 - r.y0 == 200.0)
        .expect("histogram plot");
    let (x, y) = (
        ((plot.x0 + plot.x1) / 2.0) as usize,
        (plot.y0 + 100.0) as usize,
    );
    let c = img.pixels[y * img.width() + x];
    assert_eq!([c.r(), c.g(), c.b()], [160, 160, 164]);
}

/// silx strokes the filled histogram with the item's 1 pt line
/// (items/histogram.py:129), which matplotlib snaps to pixel centres with
/// projecting caps: a fifth of a pixel shows above the fill and past its end
/// (the Max marker covers its start here).
#[test]
fn the_histogram_fill_is_outlined_as_matplotlib_draws_it() {
    let mut h = open_dialog();
    let img = image(&mut h);
    let plot = h
        .get_all_by_role(rsplot::egui::accesskit::Role::Unknown)
        .map(|n| n.accesskit_node().raw_bounds().unwrap())
        .find(|r| r.y1 - r.y0 == 200.0)
        .expect("histogram plot");
    let rgb = |x: usize, y: usize| {
        let c = img.pixels[y * img.width() + x];
        [c.r(), c.g(), c.b()]
    };
    let gray = [160, 160, 164];
    let x = ((plot.x0 + plot.x1) / 2.0) as usize;
    let top = (plot.y0 as usize..plot.y1 as usize)
        .find(|&y| rgb(x, y) == gray)
        .expect("fill");
    let right = (x..plot.x1 as usize)
        .rev()
        .find(|&x| rgb(x, top) == gray)
        .expect("outline's end");
    let near = |c: [u8; 3], v: u8| c.iter().all(|&c| c.abs_diff(v) <= 2);
    assert!(near(rgb(x, top - 1), 236), "above {:?}", rgb(x, top - 1));
    assert!(
        near(rgb(right + 1, top), 236),
        "cap {:?}",
        rgb(right + 1, top)
    );
    let corner = rgb(right + 1, top - 1);
    assert!(near(corner, 251), "corner {corner:?}");
}

/// silx's percentile slider (capture): a 6 px groove across the whole slider,
/// shaded 138, 137, 168, 175, 148, 171 from its top, and a light handle at
/// 98 %, 15 px wide, at the slider's right end.
#[test]
fn the_percentile_slider_draws_a_groove_and_a_handle() {
    let mut h = open_dialog();
    let img = image(&mut h);
    let r = h
        .get_by_role(rsplot::egui::accesskit::Role::Slider)
        .accesskit_node()
        .raw_bounds()
        .unwrap();
    let px = |x: f64, y: f64| img.pixels[y.round() as usize * img.width() + x.round() as usize].r();
    // The groove starts 4 px under the top of the 20 px slider (capture rows
    // 403 + 4..10).
    let top = (r.y0 + 4.0).round();
    let groove: Vec<u8> = (0..6)
        .map(|i| px(r.x0 + 30.0, top + f64::from(i)))
        .collect();
    assert_eq!(groove, [138, 137, 168, 175, 148, 171]);
    assert!(px(r.x1 - 9.0, top + 3.0) >= 245, "handle");
    assert_eq!(px(r.x1 - 18.0, top + 3.0), 175, "groove left of the handle");
}

/// silx's Fusion combo arrow (capture, over the box gradient): rows of 7, 7, 5, 3
/// and 0 pixels at least 40 darker than the box, from 10 px below the box
/// top, centred 11.5 px in from its right edge; the tip row stays that light.
#[test]
fn the_combo_arrow_is_fusions_small_triangle() {
    let Some(mut h) = open_noto_dialog() else {
        return;
    };
    let img = image(&mut h);
    for combo in combo_bounds(&h) {
        let px =
            |x: f64, y: f64| img.pixels[y.round() as usize * img.width() + x.round() as usize].r();
        let (top, cx) = (combo.y0 + 10.0, combo.x1 - 11.5);
        let width_at = |row: f64| {
            (0..16)
                .filter(|dx| {
                    // The box is a vertical gradient: compare with its own row.
                    let bg = i32::from(px(cx - 8.0, top + row));
                    bg - i32::from(px(cx - 8.0 + f64::from(*dx), top + row)) >= 40
                })
                .count()
        };
        assert_eq!(
            [0.0, 1.0, 2.0, 3.0, 4.0, 5.0].map(width_at),
            [7, 7, 5, 3, 0, 0],
            "{combo:?}"
        );
    }
}

/// silx's Min/Max frames start 230 px under the Gamma spin box, whose bottom
/// moves with the font (capture: box top 72, 26 px high, frames at 328).
#[test]
fn the_min_and_max_frames_sit_below_the_gamma_row_as_in_silx() {
    let Some(h) = open_noto_dialog() else {
        return;
    };
    let [min, _] = min_max_fields(&h);
    assert_eq!(
        min.y0 - spin_box_top(&h, "Increase gamma"),
        spin_box_hint_height(&h) + 230.0
    );
}

/// The Scale row starts 7 px under the bound frames (silx capture: frames end
/// at 353, the Autoscale button starts at 360).
#[test]
fn the_scale_row_is_7_px_below_the_bound_frames() {
    let h = open_dialog();
    let [min, _] = min_max_fields(&h);
    assert_eq!(bounds(&h, "Autoscale").y0 - min.y1, 7.0);
}

/// A `QLabel` takes its row's full height and centres its text vertically
/// (qtgeom: "Colormap:" y=10 h=25 beside the 25 px combo at y=10), so each
/// caption is centred on the field of its row.
#[test]
fn the_captions_are_centred_on_their_rows() {
    let h = open_dialog();
    let combos = combo_bounds(&h);
    for (caption, field) in [("Colormap:", combos[0]), ("Normalization:", combos[1])] {
        let c = bounds(&h, caption);
        let (text, row) = ((c.y0 + c.y1) / 2.0, (field.y0 + field.y1) / 2.0);
        assert!((text - row).abs() <= 0.5, "{caption} {c:?} row {field:?}");
    }
}

/// The Normalization combo is the shared Fusion combo given its grid cell
/// (qtgeom: x=100 w=242): it is named by its text, ends at the cell's right
/// edge and takes its size hint's height.
#[test]
fn the_normalization_combo_is_the_shared_fusion_combo() {
    let Some(h) = open_noto_dialog() else {
        return;
    };
    let node = h.get_by_label("Linear");
    assert_eq!(
        node.accesskit_node().role(),
        rsplot::egui::accesskit::Role::ComboBox
    );
    let b = node.accesskit_node().raw_bounds().unwrap();
    assert_eq!((b.x1, b.y1 - b.y0), (342.0, combo_hint_height(&h)), "{b:?}");
}

/// silx's `FormGridLayout` holds a 1 x 1 fixed `QSpacerItem` row before the
/// histogram, so the 6 px grid spacing gives 7 px (qtgeom: Gamma ends at 98,
/// the histogram starts at 105). silx's form ends at the Gamma row.
#[test]
fn the_histogram_starts_7_px_below_the_form_rows() {
    let h = open_dialog();
    let gamma_bottom = spin_box_top(&h, "Increase gamma") + spin_box_hint_height(&h);
    let plot = h
        .get_all_by_role(rsplot::egui::accesskit::Role::Unknown)
        .map(|n| n.accesskit_node().raw_bounds().unwrap())
        .find(|b| b.x1 - b.x0 == 310.0)
        .expect("histogram plot");
    assert_eq!(plot.y0 - gamma_bottom, 7.0, "{plot:?}");
}

/// The rows under the Scale row follow from Qt's hints and the 6 px spacing
/// (qtgeom, from the Autoscale button at y=360): the percentile widget is 44
/// high (9 px margins around the 26 px spin box), so "Fixed scale on:" (a
/// 17 px row) is centred 89.5 below it and the button box 104 below it.
#[test]
fn the_rows_under_the_scale_row_follow_the_widget_heights() {
    let h = open_dialog();
    let top = bounds(&h, "Autoscale").y0;
    let fixed = bounds(&h, "Fixed scale on:");
    assert_eq!((fixed.y0 + fixed.y1) / 2.0 - top, 89.5, "{fixed:?}");
    assert_eq!(bounds(&h, "Reset").y0 - top, 104.0);
}

/// The Colormap combo is the same shared Fusion combo as Normalization's, so
/// for the same grid cell its box is the same and its icon (the colormap
/// gradient) fills the 16 px at 6 px in, its text starting 4 px after it.
#[test]
fn the_colormap_combo_matches_the_normalization_combo_geometry() {
    let Some(mut h) = open_noto_dialog() else {
        return;
    };
    let name = h.get_by_label("Viridis");
    assert_eq!(
        name.accesskit_node().role(),
        rsplot::egui::accesskit::Role::ComboBox
    );
    let (name, norm) = (
        name.accesskit_node().raw_bounds().unwrap(),
        bounds(&h, "Linear"),
    );
    assert_eq!(
        (name.x1, name.y1 - name.y0),
        (norm.x1, combo_hint_height(&h)),
        "{name:?}"
    );
    let img = image(&mut h);
    let cy = ((name.y0 + name.y1) / 2.0) as usize;
    let at = |x: f64| img.pixels[cy * img.width() + x as usize];
    let coloured =
        |c: rsplot::egui::Color32| c.r().max(c.g()).max(c.b()) - c.r().min(c.g()).min(c.b()) > 20;
    assert!(coloured(at(name.x0 + 6.0)), "gradient icon starts 6 px in");
    assert!(!coloured(at(name.x0 + 5.0)), "nothing before the icon");
    assert!(coloured(at(name.x0 + 21.0)), "icon is 16 px wide");
    assert!(!coloured(at(name.x0 + 22.0)), "nothing after the icon");
}

/// The autoscale-mode combo is drawn by the same shared Fusion combo as the
/// other two: named by its text, in the Scale row's second column (qtgeom:
/// _AutoscaleModeComboBox x=186 y=360 w=156, 6 px after the 80 px
/// Autoscale button).
#[test]
fn the_autoscale_mode_combo_is_the_shared_fusion_combo() {
    let Some(h) = open_noto_dialog() else {
        return;
    };
    let node = h.get_by_label("Min/max");
    assert_eq!(
        node.accesskit_node().role(),
        rsplot::egui::accesskit::Role::ComboBox
    );
    let b = node.accesskit_node().raw_bounds().unwrap();
    let button = bounds(&h, "Autoscale");
    assert_eq!(
        (b.x0 - button.x1, b.x1, b.y1 - b.y0, b.y0),
        (6.0, 342.0, combo_hint_height(&h), button.y0),
        "{b:?}"
    );
}

/// Fusion draws the disabled Gamma spin box (Linear normalization) with the
/// disabled palette group: text 190 on a base of the window grey 239, not
/// egui's fade (silx capture, w5/colormap_dialog.silx.png). Qt hints its
/// stems onto whole pixels, so the capture has pixels of exactly 190; the
/// unhinted glyphs here blend 190 over 239 and their stems cover at least
/// 0.9 of a pixel, so the darkest is 190 to 195 (egui's fade over the base
/// reaches well below 190).
#[test]
fn the_disabled_gamma_spin_box_is_text_190_on_base_239() {
    let mut h = open_dialog();
    let spin = bounds(&h, "Gamma:");
    let img = image(&mut h);
    let px = |x: f64, y: f64| img.pixels[y as usize * img.width() + x as usize].r();
    assert_eq!(px(spin.x0 + 120.0, (spin.y0 + spin.y1) / 2.0), 239);
    let text = darkest(&img, spin.x0, spin.x0 + 30.0, spin.y0 + 1.0, spin.y1 - 1.0);
    assert!((3 * 190..=3 * 195).contains(&text), "{text}");
}

/// silx capture: the percentile spin box (y=400) sits 9 px, the widget's
/// layout margin, below its row (y=391), which is 6 px under the mode combo
/// (ends 385). Each spin box is as tall as its size hint, the down arrow ending
/// 3 px above its bottom (qfusionstyle.cpp:2924-2929).
#[test]
fn the_percentile_spin_box_sits_one_layout_margin_below_its_row() {
    let Some(h) = open_noto_dialog() else {
        return;
    };
    let mode = combo_bounds(&h)[2];
    assert_eq!(spin_box_top(&h, "Increase percentile") - mode.y1, 15.0);
    let height = bounds(&h, "Decrease gamma").y1 + 3.0 - spin_box_top(&h, "Increase gamma");
    assert_eq!(height, spin_box_hint_height(&h));
}

fn histogram_plot_bounds(h: &egui_kittest::Harness<'_>) -> Rect {
    h.get_all_by_role(rsplot::egui::accesskit::Role::Unknown)
        .map(|n| n.accesskit_node().raw_bounds().unwrap())
        .find(|r| r.y1 - r.y0 == 200.0)
        .expect("histogram plot")
}

/// silx (qtgeom): the histogram ends at 305, the 11 px "Min"/"Max" labels
/// start 6 px below (311, glyphs from 314) and the bound frames 6 px under
/// the labels (328), so 23 below the histogram.
#[test]
fn the_min_max_captions_and_frames_follow_the_histogram_by_qts_spacing() {
    let Some(mut h) = open_noto_dialog() else {
        return;
    };
    let plot = histogram_plot_bounds(&h);
    let [min, _] = min_max_fields(&h);
    let img = image(&mut h);
    let ink = (plot.y1 as usize + 1..)
        .find(|&y| (88..264).any(|x| img.pixels[y * img.width() + x].r() != 239))
        .unwrap();
    assert_eq!(ink as f64 - plot.y1, 9.0, "caption ink {ink} {plot:?}");
    assert_eq!(min.y0 - plot.y1, 23.0, "{min:?} {plot:?}");
}

/// silx's `_plotToolbar` is a 20 px column whose 16 px buttons sit 2 px in
/// (capture: frames at x = 12 with the plot at x = 32).
#[test]
fn the_display_mode_buttons_sit_2_px_into_their_toolbar_column() {
    let h = open_dialog();
    let plot = histogram_plot_bounds(&h);
    let range = h
        .get_by_label_contains("Display the data range")
        .accesskit_node()
        .raw_bounds()
        .unwrap();
    assert_eq!(plot.x0 - range.x0, 20.0, "{range:?} {plot:?}");
}

/// silx's `_plotToolbar` keeps `PM_ToolBarItemMargin` = 2 px above its first
/// button and stacks the buttons `PM_ToolBarItemSpacing` = 1 px apart (capture:
/// frames at y = 107 and 123, 2 px below the plot's top).
#[test]
fn the_display_mode_buttons_start_with_the_plot_and_stack_1_px_apart() {
    let h = open_dialog();
    let plot = histogram_plot_bounds(&h);
    let range = bounds(
        &h,
        "Display the data range within the colormap range. \
         A fast data processing have to be done.",
    );
    let hist = h
        .get_by_label_contains("Display the data histogram")
        .accesskit_node()
        .raw_bounds()
        .unwrap();
    assert_eq!(
        (range.y0 - plot.y0, hist.y0 - range.y1),
        (2.0, 1.0),
        "{range:?} {hist:?} {plot:?}"
    );
}

/// The "Fixed scale on:" label is a `QLabel` whose text line starts at the
/// row top, so its glyphs' top ink sits 140 px below the histogram's end
/// (capture: histogram ends at 305, the "F" top at 445).
#[test]
fn the_fixed_scale_label_ink_starts_140_px_below_the_histogram() {
    let Some(mut h) = open_noto_dialog() else {
        return;
    };
    let plot = histogram_plot_bounds(&h);
    let label = bounds(&h, "Fixed scale on:");
    let img = image(&mut h);
    let ink = (label.y0 as usize - 4..)
        .find(|&y| (7..90).any(|x| img.pixels[y * img.width() + x].r() < 180))
        .unwrap();
    assert_eq!(ink as f64 - plot.y1, 140.0, "{label:?} {plot:?}");
}

/// silx's `ColormapDialog` form ends at the Gamma row: its NaN colour is set
/// through `Colormap.setNaNColor`, with no widget in the dialog.
#[test]
fn the_dialog_has_no_nan_color_row() {
    let h = open_dialog();
    assert_eq!(h.query_all_by_label("NaN color:").count(), 0);
    assert_eq!(
        h.query_all_by_role(rsplot::egui::accesskit::Role::ColorWell)
            .count(),
        0
    );
}
