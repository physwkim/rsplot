//! The pixel-intensity histogram window is a real `Plot1D` with axes and a
//! histogram item (silx `PixelIntensitiesHistoAction` / `HistogramWidget`).

use egui_kittest::Harness;
use egui_kittest::wgpu::{WgpuTestRenderer, create_render_state, default_wgpu_setup};
use rsplot::egui;
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{Plot2D, PlotItemKind};
use std::cell::RefCell;
use std::rc::Rc;

#[test]
fn the_window_plots_the_histogram_in_a_plot1d_with_axis_labels() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut plot = Plot2D::new(&rs, 0);
    let data: Vec<f32> = (0..64).map(|i| i as f32).collect();
    plot.add_default_image(8, 8, &data);
    assert!(plot.pixel_histogram_plot().is_none());
    plot.set_pixel_histogram_open(true);
    let app = Rc::new(RefCell::new(plot));
    let ui_app = app.clone();
    let mut h = Harness::builder()
        .with_size(egui::vec2(700.0, 600.0))
        .with_pixels_per_point(1.0)
        .renderer(WgpuTestRenderer::from_render_state(rs))
        .build_ui(move |ui| {
            ui_app.borrow_mut().show_pixel_histogram_toolbar(ui);
        });
    h.step();
    h.step();
    let app = app.borrow();
    let histo = app.pixel_histogram_plot().expect("the window plot");
    assert_eq!(histo.graph_x_label(), Some("Value"));
    assert_eq!(histo.graph_y_label(rsplot::YAxis::Left), Some("Count"));
    let handles = histo.items_back_to_front();
    assert_eq!(handles.len(), 1);
    assert_eq!(histo.item_kind(handles[0]), Some(PlotItemKind::Histogram));
}

/// silx `PixelIntensitiesHistoAction` is never disabled: the button is
/// enabled with no image.
#[test]
fn the_toolbar_button_is_enabled_without_an_image() {
    use egui_kittest::kittest::{NodeT, Queryable};
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let app = Rc::new(RefCell::new(Plot2D::new(&rs, 0)));
    let ui_app = app.clone();
    let mut h = Harness::builder()
        .with_size(egui::vec2(700.0, 600.0))
        .renderer(WgpuTestRenderer::from_render_state(rs))
        .build_ui(move |ui| {
            ui_app.borrow_mut().show_pixel_histogram_toolbar(ui);
        });
    h.run();
    let button = h.get_by_label("Compute image intensity distribution");
    assert!(!button.accesskit_node().is_disabled());
}

/// A 520×480 window showing a `HistogramWidget` with a five-bin histogram.
fn histogram_widget() -> (Rc<RefCell<rsplot::HistogramWidget>>, Harness<'static>) {
    histogram_widget_in(None)
}

/// [`histogram_widget`] in Qt's desktop font (Noto Sans 12 px, bold under
/// `rsplot-bold`); `None` when the font is not installed.
fn noto_histogram_widget() -> Option<(Rc<RefCell<rsplot::HistogramWidget>>, Harness<'static>)> {
    let read = |name: &str| std::fs::read(format!("/usr/share/fonts/truetype/noto/{name}")).ok();
    let (regular, bold) = (read("NotoSans-Regular.ttf")?, read("NotoSans-Bold.ttf")?);
    let mut fonts = egui::FontDefinitions::default();
    for (name, bytes) in [("noto", regular), ("noto-bold", bold)] {
        fonts
            .font_data
            .insert(name.into(), egui::FontData::from_owned(bytes).into());
    }
    fonts
        .families
        .entry(egui::FontFamily::Proportional)
        .or_default()
        .insert(0, "noto".into());
    fonts.families.insert(
        egui::FontFamily::Name("rsplot-bold".into()),
        vec!["noto-bold".into()],
    );
    Some(histogram_widget_in(Some(fonts)))
}

fn histogram_widget_in(
    fonts: Option<egui::FontDefinitions>,
) -> (Rc<RefCell<rsplot::HistogramWidget>>, Harness<'static>) {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut widget = rsplot::HistogramWidget::new(&rs, 0);
    let edges: Vec<f64> = (0..=5).map(|i| 2.0 * i as f64).collect();
    widget
        .set_histogram(&[2.0, 6.0, 4.0, 8.0, 9.0], &edges)
        .expect("N + 1 edges for N counts");
    widget.reset_zoom();
    let widget = Rc::new(RefCell::new(widget));
    let ui_widget = widget.clone();
    let mut h = Harness::builder()
        .with_size(egui::vec2(520.0, 480.0))
        .with_pixels_per_point(1.0)
        .renderer(WgpuTestRenderer::from_render_state(rs))
        .build_ui(move |ui| {
            ui_widget.borrow_mut().show(ui);
        });
    if let Some(fonts) = fonts {
        h.ctx.set_fonts(fonts);
        h.ctx.all_styles_mut(|s| {
            for (ts, f) in s.text_styles.iter_mut() {
                if matches!(ts, egui::TextStyle::Body | egui::TextStyle::Button) {
                    f.size = 12.0;
                }
            }
        });
    }
    h.run();
    (widget, h)
}

/// silx `HistogramWidget.setHistogram` adds the histogram with `fill=True`:
/// a click inside a bar, far under its top, picks it.
#[test]
fn the_histogram_is_filled() {
    let (widget, _h) = histogram_widget();
    let widget = widget.borrow();
    let plot = widget.plot().expect("the plot");
    let handle = plot.items_back_to_front()[0];
    let p = plot
        .data_to_pixel(9.0, 2.0, rsplot::YAxis::Left)
        .expect("cached transform");
    assert!(plot.pick_item(p, handle).is_some());
}

/// silx `HistogramWidget` stacks the `Plot1D` (toolbar, canvas, position
/// row), the 4 px-margin controls row and the 4 px-margin statistics row,
/// top to bottom, with no spacing.
#[test]
fn the_plot_sits_above_the_controls_and_the_statistics() {
    use egui_kittest::kittest::Queryable;
    let (_widget, h) = histogram_widget();
    // An overflowing toolbar row runs once per toolbar, so a button may be
    // found more than once; the first is the one in the toolbar.
    let y = |label: &str| {
        h.query_all_by_label_contains(label)
            .next()
            .expect(label)
            .rect()
            .center()
            .y
    };
    let toolbar = y("Zoom-in on mouse selection");
    let position = y("X:");
    let controls = y("N. bins:");
    let stats = y("Min:");
    assert!(toolbar < 39.0, "toolbar on top: {toolbar}");
    assert!(
        position < controls && controls < stats,
        "position {position}, controls {controls}, stats {stats}"
    );
    // silx: controls row 422..455, statistics row 455..480.
    assert!((422.0..455.0).contains(&controls), "{controls}");
    assert!((455.0..480.0).contains(&stats), "{stats}");
}

/// silx's `HistogramWidget` controls row is a `QHBoxLayout` of 6 px spacing
/// with every widget at its size hint (qtgeom on a 520 px widget: bold
/// "Histogram:" x=4 w=67, "N. bins:" x=77, the `IntEdit` x=126 w=34, "Range:"
/// x=166, the 200 px slider x=211, the check box x=417), so "Use weights"
/// stays inside the window.
#[test]
fn the_controls_row_follows_the_qt_box_layout() {
    use egui_kittest::kittest::Queryable;
    let Some((_widget, h)) = noto_histogram_widget() else {
        return;
    };
    let bounds = |label: &str| h.get_by_label_contains(label).rect();
    let (histogram, bins) = (bounds("Histogram:"), bounds("N. bins:"));
    // The harness insets the widget by the same amount on every side.
    let x0 = histogram.min.x - 4.0;
    assert_eq!(histogram.width(), 67.0, "{histogram:?}");
    assert_eq!(bins.min.x - x0, 77.0, "{bins:?}");
    let edit = h
        .get_all_by_role(egui::accesskit::Role::TextInput)
        .next()
        .expect("the N. bins edit")
        .rect();
    assert_eq!(edit.min.x - x0, 126.0, "{edit:?}");
    assert_eq!(edit.width(), 34.0, "{edit:?}");
    assert_eq!(bounds("Range:").min.x - x0, 166.0);
    // The harness leaves 8 px on each side, so the 200 px slider shrinks and
    // the check box ends inside the window instead of past it.
    let weights = bounds("Use weights");
    assert!(weights.max.x - x0 <= 512.0, "{weights:?}");
}

/// silx's statistics row: five `_StatWidget`s at x = 4, 105, 209, 320 and 418
/// of a 520 px widget, each a bold label, 6 px and an equally wide value.
#[test]
fn the_statistics_row_spaces_five_widgets_as_silx() {
    use egui_kittest::kittest::Queryable;
    let Some((_widget, h)) = noto_histogram_widget() else {
        return;
    };
    let x0 = h.get_by_label_contains("Histogram:").rect().min.x - 4.0;
    // The harness leaves 8 px on each side, so the values are 16 px / 5 narrower.
    let starts: Vec<f32> = ["Min:", "Max:", "Mean:", "Std:", "Sum:"]
        .iter()
        .map(|l| h.get_by_label(l).rect().min.x - x0)
        .collect();
    // The value shares its label's line (silx `_StatWidget`'s `QHBoxLayout`).
    let (min, value) = (
        h.get_by_label("Min:").rect(),
        h.get_all_by_label_contains("-")
            .next()
            .expect("a statistic value")
            .rect(),
    );
    assert!(
        (min.center().y - value.center().y).abs() <= 1.0,
        "{min:?} {value:?}"
    );
    let widths = [27.0, 29.0, 37.0, 23.0, 30.0];
    let value = (504.0 - 8.0 - widths.iter().sum::<f32>() - 5.0 * 6.0 - 4.0 * 6.0) / 5.0;
    let mut x = 4.0;
    for (start, w) in starts.iter().zip(widths) {
        assert!((start - x).abs() <= 1.0, "{starts:?} expected {x}");
        x += w + 6.0 + value + 6.0;
    }
}

/// silx's `MedianFilterDialog` row is 26 px (the spin box) and its "filter
/// width:" `QLabel` gets all of it; `drawItemText` puts the 17 px line
/// `qRound(4.5) = 5` px down, so the glyphs start 9 px under the row (silx
/// capture: ink from y 20 in a row from y 11). egui's centring gave 4.
#[test]
fn the_median_filter_caption_is_drawn_at_qts_text_offset() {
    use egui_kittest::kittest::Queryable;
    let read = |name: &str| std::fs::read(format!("/usr/share/fonts/truetype/noto/{name}")).ok();
    let Some(regular) = read("NotoSans-Regular.ttf") else {
        return;
    };
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let plot = Rc::new(RefCell::new(Plot2D::new(&rs, 0)));
    let p = plot.clone();
    let mut params = rsplot::widget::high_level::MedianFilterParams::default();
    let mut h = Harness::builder()
        .with_size(egui::vec2(227.0, 48.0))
        .with_pixels_per_point(1.0)
        .with_theme(egui::Theme::Light)
        .renderer(WgpuTestRenderer::from_render_state(rs))
        .build_ui(move |ui| {
            p.borrow_mut().show_median_filter(ui, &mut params);
        });
    let mut fonts = egui::FontDefinitions::default();
    fonts
        .font_data
        .insert("noto".into(), egui::FontData::from_owned(regular).into());
    fonts
        .families
        .entry(egui::FontFamily::Proportional)
        .or_default()
        .insert(0, "noto".into());
    rsplot::core::items::set_dots_per_inch(&h.ctx, 101.6);
    h.ctx.set_visuals(rsplot::widget::palette::fusion_visuals());
    h.ctx.set_fonts(fonts);
    h.ctx.all_styles_mut(|s| {
        for (ts, f) in s.text_styles.iter_mut() {
            if matches!(ts, egui::TextStyle::Body | egui::TextStyle::Button) {
                f.size = 12.0;
            }
        }
    });
    h.run();
    let label = h
        .get_by_role_and_label(egui::accesskit::Role::Label, "filter width:")
        .rect();
    let image = h.render().expect("headless wgpu render");
    let ink_top = (label.min.y as u32..label.max.y as u32)
        .find(|&y| {
            (label.min.x as u32 + 2..label.max.x as u32 - 2).any(|x| {
                let [r, g, b, _] = image.get_pixel(x, y).0;
                u32::from(r) + u32::from(g) + u32::from(b) < 3 * 120
            })
        })
        .expect("the caption's glyphs");
    assert_eq!(ink_top as f32 - label.min.y, 9.0, "{label:?}");
}

/// silx stacks the 4 px-margin controls row (33 px) on the 4 px-margin
/// statistics row (25 px) with no gap, so the bins edit's top is 58 + 4 px
/// above the widget's bottom. The statistics row must not outgrow its
/// 17 px line: an 18 px row pushes the controls row 1 px down.
#[test]
fn the_statistics_row_is_one_text_line_high() {
    use egui_kittest::kittest::Queryable;
    let Some((_widget, h)) = noto_histogram_widget() else {
        return;
    };
    let edit = h
        .get_all_by_role(egui::accesskit::Role::TextInput)
        .next()
        .expect("the N. bins edit")
        .rect();
    // The harness leaves 8 px under the widget: 480 - 8 - 33 - 25 + 4.
    assert_eq!(edit.min.y, 418.0, "{edit:?}");
}

/// A widget over a 10 x 10 image, whose guessed bin count is 10.
fn guessed_bins_widget() -> (Rc<RefCell<rsplot::HistogramWidget>>, Harness<'static>) {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut plot = rsplot::Plot2D::new(&rs, 0);
    let pixels: Vec<f32> = (0..100).map(|i| i as f32).collect();
    plot.try_add_default_image(10, 10, &pixels).unwrap();
    let widget = Rc::new(RefCell::new(rsplot::HistogramWidget::new(&rs, 1)));
    widget.borrow_mut().set_selected_item(&plot);
    let w = widget.clone();
    let h = Harness::builder()
        .with_size(egui::vec2(520.0, 480.0))
        .with_pixels_per_point(1.0)
        .with_theme(egui::Theme::Light)
        .renderer(WgpuTestRenderer::from_render_state(rs))
        .build_ui(move |ui| {
            if w.borrow_mut().show(ui) {
                w.borrow_mut().set_selected_item(&plot);
            }
        });
    (widget, h)
}

fn bin_count(widget: &Rc<RefCell<rsplot::HistogramWidget>>) -> usize {
    widget.borrow().histogram().expect("a histogram").0.len()
}

/// silx `IntEdit.setDefaultValue` sets only the placeholder (IntEdit.py:99-107):
/// the field stays empty and shows the guessed count in the placeholder
/// colour, and the count used is the default until a value is committed
/// (`__commitValue`, :54-69), an empty commit going back to it.
#[test]
fn the_bins_field_is_empty_and_shows_the_guess_as_a_placeholder() {
    use egui_kittest::kittest::Queryable;
    let (widget, mut h) = guessed_bins_widget();
    h.run();
    fn edit<'a>(h: &'a Harness<'_>) -> egui_kittest::Node<'a> {
        h.get_all_by_role(egui::accesskit::Role::TextInput)
            .next()
            .unwrap()
    }
    assert_eq!(edit(&h).value().unwrap_or_default(), "");
    assert_eq!(bin_count(&widget), 10);
    // The guess is drawn at half alpha: no ink is black, some is drawn.
    let rect = edit(&h).rect();
    let image = h.render().expect("render");
    let mut darkest = 255u8;
    for y in rect.min.y as u32 + 2..rect.max.y as u32 - 2 {
        for x in rect.min.x as u32 + 2..rect.max.x as u32 - 2 {
            let p = image.get_pixel(x, y).0[0];
            darkest = darkest.min(p);
        }
    }
    assert!((100..200).contains(&darkest), "darkest ink {darkest}");
    // Committing a value uses it.
    edit(&h).click();
    h.step();
    edit(&h).type_text("5");
    h.step();
    assert_eq!(bin_count(&widget), 10, "typing alone does not commit");
    h.key_press(egui::Key::Enter);
    h.run();
    assert_eq!(bin_count(&widget), 5);
    // An empty commit is the default again.
    edit(&h).click();
    h.step();
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
    h.step();
    h.key_press(egui::Key::Backspace);
    h.step();
    h.key_press(egui::Key::Enter);
    h.run();
    assert_eq!(bin_count(&widget), 10);
}
