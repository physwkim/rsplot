//! Fusion `QDockWidget` (silx `PlotWindow.addTabbedDockWidget`): the frame,
//! splitter handle and title bar every docked tool panel sits in.

use egui::{Color32, Id, Pos2, Rect, Sense, Shape, Ui, UiBuilder, vec2};

/// Width of the splitter handle between the dock and the central widget.
pub(crate) const HANDLE: f32 = 6.0;
/// Fusion's `PM_DockWidgetTitleMargin`, above and below the title text.
const TITLE_MARGIN: f32 = 1.0;
/// Where Fusion starts the title text in the bar; the glyphs' own left
/// bearing comes on top of it.
const TITLE_TEXT_X: f32 = 4.0;
/// The float and close buttons' rect; their `sizeHint` is 14 px high.
const BUTTON: egui::Vec2 = vec2(18.0, 14.0);
/// The frame painted in each button, centred in [`BUTTON`].
const BUTTON_FRAME: f32 = 10.0;

/// Where a dock sits (`Qt.RightDockWidgetArea` / `Qt.BottomDockWidgetArea`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DockSide {
    /// Beside the central widget.
    Right,
    /// Below the central widget.
    Bottom,
}

impl DockSide {
    /// `PlotWindow.addTabbedDockWidget`: the first dock goes to the right when
    /// the central widget is wider than 1.25 times its height, else below.
    pub(crate) fn for_central(size: egui::Vec2) -> Self {
        if size.x > 1.25 * size.y {
            Self::Right
        } else {
            Self::Bottom
        }
    }
}

/// `QDockWidget::DockWidgetFeatures`: the title bar shows the close and float
/// buttons only for their feature (`QDockWidgetPrivate::updateButtons`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DockFeatures {
    /// `DockWidgetClosable`: the close button.
    pub closable: bool,
    /// `DockWidgetMovable`. The docks do not move, so nothing reads it yet.
    pub movable: bool,
    /// `DockWidgetFloatable`: the float button.
    pub floatable: bool,
}

impl DockFeatures {
    /// Qt's default: closable, movable and floatable.
    pub const ALL: Self = Self {
        closable: true,
        movable: true,
        floatable: true,
    };
    /// `DockWidgetMovable` alone, as silx's `ImageStack` docks
    /// (ImageStack.py:185, 192).
    pub const MOVABLE: Self = Self {
        closable: false,
        movable: true,
        floatable: false,
    };
}

impl Default for DockFeatures {
    fn default() -> Self {
        Self::ALL
    }
}

/// What the user did to the title bar this frame.
#[derive(Clone, Copy, Debug, Default)]
pub struct DockResponse {
    /// The title bar's close button was clicked; hiding the dock is the host's job.
    pub close_clicked: bool,
}

/// [`dock_widget_with_features`] with Qt's default [`DockFeatures::ALL`].
///
/// ```no_run
/// # use rsplot::{Plot2D, widget::dock::dock_widget};
/// # fn host(ui: &mut rsplot::egui::Ui, plot: &mut Plot2D, open: &mut bool) {
/// if *open {
///     let id = rsplot::egui::Id::new("roi_dock");
///     let hint = plot.roi_manager().size_hint();
///     let response = dock_widget(ui, id, "ROI", None, hint, |ui| plot.show_roi_manager(ui));
///     *open = !response.close_clicked;
/// }
/// # }
/// ```
pub fn dock_widget(
    ui: &mut Ui,
    id: Id,
    title: &str,
    side: Option<DockSide>,
    hint: egui::Vec2,
    add_contents: impl FnOnce(&mut Ui),
) -> DockResponse {
    dock_widget_with_features(ui, id, title, side, hint, DockFeatures::ALL, add_contents)
}

/// Show `add_contents` in silx's `QDockWidget` frame: title bar with the
/// buttons `features` allows, splitter handle and contents margins. The title
/// bar keeps its height without buttons, since Qt measures it from their size
/// hints either way (`QDockWidgetLayout::titleHeight`). `side` of `None` picks the
/// right side when the free area is wider than 1.25 times its height, else the
/// bottom, the first time and keeps it. Call it before the central widget,
/// which gets the space that is left.
///
/// `hint` is the content's `sizeHint`, which already includes the content's own
/// layout margins: like `QMainWindow`, the dock first opens that wide (right) or
/// high (bottom) plus the splitter handle and title bar; the user can resize it
/// afterwards. The contents start at the dock's left edge, directly under the
/// title bar, and draw their own margins.
pub fn dock_widget_with_features(
    ui: &mut Ui,
    id: Id,
    title: &str,
    side: Option<DockSide>,
    hint: egui::Vec2,
    features: DockFeatures,
    add_contents: impl FnOnce(&mut Ui),
) -> DockResponse {
    let background = crate::widget::palette::theme_background(ui.visuals());
    crate::widget::palette::with_plot_palette(ui, background, |ui| {
        crate::widget::qt_font_metrics::whole_ppem(ui, |ui| {
            let side = side.unwrap_or_else(|| {
                let key = id.with("dock_side");
                match ui.data(|d| d.get_temp::<DockSide>(key)) {
                    Some(side) => side,
                    None => {
                        let side = DockSide::for_central(ui.available_size());
                        ui.data_mut(|d| d.insert_temp(key, side));
                        side
                    }
                }
            });
            let frame = egui::Frame::NONE.fill(ui.visuals().panel_fill);
            let font = egui::TextStyle::Body.resolve(ui.style());
            let title_h = title_height(crate::widget::qt_font_metrics::height(ui.ctx(), &font));
            let size = match side {
                DockSide::Right => hint.x + HANDLE,
                DockSide::Bottom => hint.y + title_h + HANDLE,
            };
            let panel = match side {
                DockSide::Right => egui::Panel::right(id),
                DockSide::Bottom => egui::Panel::bottom(id),
            };
            panel
                .frame(frame)
                .show_separator_line(false)
                .resizable(true)
                .default_size(size)
                .show(ui, |ui| {
                    let rect = ui.max_rect();
                    paint_handle(ui, rect, side);
                    let inner = match side {
                        DockSide::Right => {
                            Rect::from_min_max(rect.min + vec2(HANDLE, 0.0), rect.max)
                        }
                        DockSide::Bottom => {
                            Rect::from_min_max(rect.min + vec2(0.0, HANDLE), rect.max)
                        }
                    };
                    let (bar, content) = inner.split_top_bottom_at_y(inner.min.y + title_h);
                    // The panel shrinks to what its ui covers; the title bar spans the
                    // dock whatever the contents' width.
                    ui.expand_to_include_rect(bar);
                    let response = title_bar(ui, bar, &font, title, features);
                    ui.scope_builder(UiBuilder::new().max_rect(content), add_contents);
                    response
                })
                .inner
        })
    })
}

/// `QDockWidgetLayout::titleHeight` for a title font `font_height` high: the
/// taller of the buttons' hint plus 2 and the font with its title margins.
fn title_height(font_height: f32) -> f32 {
    (BUTTON.y + 2.0).max(font_height + 2.0 * TITLE_MARGIN)
}

/// The float and close button rects in the title bar `bar`, each only for its
/// feature, laid out right to left (`SE_DockWidgetCloseButton` /
/// `SE_DockWidgetFloatButton`, qcommonstyle.cpp:3043-3074): the close button
/// 1 px from the right edge, the float button 1 px left of what precedes it,
/// both at `(title height - 1 - 14) / 2` rounded down.
fn title_buttons(bar: Rect, features: DockFeatures) -> (Option<Rect>, Option<Rect>) {
    let y = bar.min.y + ((bar.height() - 1.0 - BUTTON.y) / 2.0).floor();
    let mut right = bar.max.x - 1.0;
    let mut next = |shown: bool| {
        shown.then(|| {
            let button = Rect::from_min_size(Pos2::new(right - BUTTON.x, y), BUTTON);
            right = button.min.x - 1.0;
            button
        })
    };
    let close = next(features.closable);
    (next(features.floatable), close)
}

/// One exactly-covered pixel. `rect_filled` turns a rect at most two pixels
/// wide into a line segment, which draws nothing for a 1 px square.
fn pixel(painter: &egui::Painter, rect: Rect, color: Color32) {
    let mut mesh = egui::Mesh::default();
    mesh.add_colored_rect(rect, color);
    painter.add(Shape::mesh(mesh));
}

/// The splitter handle: six dots (a dark pixel and its light shadow) in the
/// middle of the dock's edge, 3 px apart.
fn paint_handle(ui: &Ui, rect: Rect, side: DockSide) {
    let painter = ui.painter();
    let dark = Color32::from_gray(187);
    let light = Color32::from_gray(245);
    let pixel = |p: Pos2, c: Color32| pixel(painter, Rect::from_min_size(p, vec2(1.0, 1.0)), c);
    for k in 0..6 {
        let step = 3.0 * k as f32;
        let (p, along, across) = match side {
            DockSide::Right => (
                Pos2::new(
                    rect.min.x + HANDLE / 2.0,
                    (rect.center().y - 6.5).round() + step,
                ),
                vec2(0.0, 1.0),
                vec2(1.0, 0.0),
            ),
            DockSide::Bottom => (
                Pos2::new(
                    (rect.center().x - 6.5).round() + step,
                    rect.min.y + HANDLE / 2.0,
                ),
                vec2(1.0, 0.0),
                vec2(0.0, 1.0),
            ),
        };
        pixel(p, dark);
        pixel(p + along, light);
        pixel(p + across, light);
        pixel(p + along + across, light);
    }
}

/// The title text and the float and close buttons `features` allows in the
/// title bar `bar`.
fn title_bar(
    ui: &mut Ui,
    bar: Rect,
    font: &egui::FontId,
    title: &str,
    features: DockFeatures,
) -> DockResponse {
    // Qt centres the font-height box in the title bar (integer division) and
    // puts the baseline one integer ascent below the box top.
    let qt = crate::widget::qt_font_metrics::height(ui.ctx(), font);
    let top = ((bar.height() - qt) / 2.0).floor()
        + crate::widget::qt_font_metrics::galley_shift(ui, font);
    let color = ui.visuals().text_color();
    let galley = ui
        .painter()
        .layout_no_wrap(title.to_owned(), font.clone(), color);
    let text = Rect::from_min_size(
        Pos2::new(bar.min.x + TITLE_TEXT_X, bar.min.y + top),
        galley.size(),
    );
    ui.painter().galley(text.min, galley, color);
    ui.interact(text, ui.scope_id().with("dock_title"), Sense::hover())
        .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, title));
    let (float, close) = title_buttons(bar, features);
    if let Some(float) = float {
        title_button(ui, float, "dock_float", "Float", TitleIcon::Float);
    }
    DockResponse {
        close_clicked: close
            .is_some_and(|close| title_button(ui, close, "dock_close", "Close", TitleIcon::Close)),
    }
}

enum TitleIcon {
    Float,
    Close,
}

/// One title button in `button`, its pixels as measured on silx: a rounded
/// 10 px frame of two rings around the icon, centred in the button.
fn title_button(ui: &mut Ui, button: Rect, id: &str, label: &str, icon: TitleIcon) -> bool {
    let response = ui.interact(button, ui.scope_id().with(id), Sense::click());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, label));
    let rect = Rect::from_center_size(button.center(), egui::Vec2::splat(BUTTON_FRAME));
    let g = Color32::from_gray;
    let mut pixels: Vec<(f32, f32, Color32)> = Vec::new();
    for i in 0..10 {
        let edge = if i == 0 || i == 9 { g(227) } else { g(186) };
        pixels.push((i as f32, 0.0, edge));
        pixels.push((i as f32, 9.0, edge));
        let side = if i == 0 || i == 9 { g(227) } else { g(190) };
        pixels.push((0.0, i as f32, side));
        pixels.push((9.0, i as f32, side));
    }
    for i in 1..9 {
        pixels.push((
            i as f32,
            1.0,
            if i == 1 || i == 8 { g(191) } else { g(213) },
        ));
        pixels.push((
            i as f32,
            8.0,
            if i == 1 || i == 8 { g(191) } else { g(213) },
        ));
        pixels.push((
            1.0,
            i as f32,
            if i == 1 || i == 8 { g(191) } else { g(211) },
        ));
        pixels.push((
            8.0,
            i as f32,
            if i == 1 || i == 8 { g(191) } else { g(211) },
        ));
    }
    let painter = ui.painter();
    painter.rect_filled(rect.shrink(2.0), 0.0, ui.visuals().panel_fill);
    for (x, y, c) in pixels {
        pixel(
            painter,
            Rect::from_min_size(rect.min + vec2(x, y), vec2(1.0, 1.0)),
            c,
        );
    }
    let set = |x: usize, y: usize, v: u8| {
        pixel(
            painter,
            Rect::from_min_size(rect.min + vec2(x as f32, y as f32), vec2(1.0, 1.0)),
            g(v),
        );
    };
    match icon {
        // Interior rows 2..=7 of the 10 px square (silx rows 45..=50).
        TitleIcon::Float => {
            const F: [[u8; 6]; 6] = [
                [239, 173, 170, 170, 170, 168],
                [173, 139, 137, 137, 147, 169],
                [169, 239, 239, 239, 137, 169],
                [169, 239, 239, 239, 137, 169],
                [169, 239, 239, 239, 135, 168],
                [164, 170, 170, 170, 169, 239],
            ];
            for (y, row) in F.iter().enumerate() {
                for (x, v) in row.iter().enumerate() {
                    set(x + 2, y + 2, *v);
                }
            }
        }
        TitleIcon::Close => {
            const C: [[u8; 6]; 6] = [
                [140, 179, 239, 239, 180, 140],
                [181, 108, 177, 181, 108, 177],
                [239, 181, 108, 108, 177, 239],
                [239, 181, 108, 108, 177, 239],
                [181, 108, 177, 181, 108, 177],
                [140, 180, 239, 239, 180, 140],
            ];
            for (y, row) in C.iter().enumerate() {
                for (x, v) in row.iter().enumerate() {
                    set(x + 2, y + 2, *v);
                }
            }
        }
    }
    response.clicked()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::widget::qt_font_metrics;
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable;
    use std::cell::Cell;
    use std::rc::Rc;

    /// One Qt title bar (`QMainWindow` and `QDockWidget`, Fusion): the font
    /// height, the dock width, where the contents start, and the float and
    /// close buttons' 18x14 rect origins.
    struct QtTitleBar {
        font_height: f32,
        width: f32,
        content_y: f32,
        float: Pos2,
        close: Pos2,
    }

    const fn qt(
        font_height: f32,
        width: f32,
        content_y: f32,
        float: Pos2,
        close: Pos2,
    ) -> QtTitleBar {
        QtTitleBar {
            font_height,
            width,
            content_y,
            float,
            close,
        }
    }

    /// Measured at 7, 9, 11, 14 and 20 pt.
    const QT_TITLE_BARS: [QtTitleBar; 5] = [
        qt(13.0, 49.0, 16.0, Pos2::new(11.0, 0.0), Pos2::new(30.0, 0.0)),
        qt(17.0, 52.0, 19.0, Pos2::new(14.0, 2.0), Pos2::new(33.0, 2.0)),
        qt(20.0, 55.0, 22.0, Pos2::new(17.0, 3.0), Pos2::new(36.0, 3.0)),
        qt(26.0, 61.0, 28.0, Pos2::new(23.0, 6.0), Pos2::new(42.0, 6.0)),
        qt(
            37.0,
            72.0,
            39.0,
            Pos2::new(34.0, 12.0),
            Pos2::new(53.0, 12.0),
        ),
    ];

    #[test]
    fn the_title_bar_is_qts_at_five_font_sizes() {
        let button = |min: Pos2| Rect::from_min_size(min, vec2(18.0, 14.0));
        for qt in QT_TITLE_BARS {
            let title_h = title_height(qt.font_height);
            assert_eq!(title_h, qt.content_y, "fm.height {}", qt.font_height);
            let bar = Rect::from_min_size(Pos2::ZERO, vec2(qt.width, title_h));
            assert_eq!(
                title_buttons(bar, DockFeatures::ALL),
                (Some(button(qt.float)), Some(button(qt.close))),
                "fm.height {}",
                qt.font_height
            );
        }
    }

    /// Each button only for its feature, and the float button takes the
    /// close button's place without it (qcommonstyle.cpp:3043-3074).
    #[test]
    fn the_title_buttons_follow_the_features() {
        let bar = Rect::from_min_size(Pos2::ZERO, vec2(52.0, 19.0));
        let close = Some(Rect::from_min_size(Pos2::new(33.0, 2.0), vec2(18.0, 14.0)));
        let features = |closable, floatable| DockFeatures {
            closable,
            movable: true,
            floatable,
        };
        assert_eq!(title_buttons(bar, features(true, false)), (None, close));
        assert_eq!(title_buttons(bar, features(false, true)), (close, None));
        assert_eq!(title_buttons(bar, DockFeatures::MOVABLE), (None, None));
    }

    /// silx's `ImageStack` docks, `DockWidgetMovable` alone with no title:
    /// no buttons, and the contents start where they do with both buttons
    /// (`QDockWidgetLayout::titleHeight` measures the hidden buttons too).
    #[test]
    fn a_movable_only_dock_has_no_buttons_and_keeps_its_title_height() {
        let content_y = |features: DockFeatures| {
            let seen = Rc::new(Cell::new(Rect::NOTHING));
            let s = seen.clone();
            let mut h = Harness::builder()
                .with_accessibility_check(false)
                .with_size(vec2(1000.0, 620.0))
                .build_ui(move |ui| {
                    let mut content = Rect::NOTHING;
                    let response = dock_widget_with_features(
                        ui,
                        Id::unique("d"),
                        "",
                        Some(DockSide::Right),
                        vec2(325.0, 31.0),
                        features,
                        |ui| content = ui.max_rect(),
                    );
                    assert!(!response.close_clicked);
                    s.set(content);
                });
            h.run();
            let buttons = ["Close", "Float"].map(|label| h.query_by_label(label).is_some());
            (seen.get().min.y, buttons)
        };
        let (all, buttons) = content_y(DockFeatures::ALL);
        assert_eq!(buttons, [true, true]);
        assert_eq!(
            content_y(DockFeatures::MOVABLE),
            (all, [false, false]),
            "Movable"
        );
    }

    /// silx's capture: in the dock at x 770 the "Mask" title's first ink
    /// column is 775, where Noto Sans' "M" (left bearing 1.16 px at 12 px)
    /// puts it when the text starts 4 px into the bar.
    #[test]
    fn the_title_text_starts_4_px_into_the_bar() {
        let dock = Rc::new(Cell::new(Rect::NOTHING));
        let d = dock.clone();
        let mut h = Harness::builder()
            .with_accessibility_check(false)
            .with_size(vec2(1000.0, 620.0))
            .build_ui(move |ui| {
                let host = ui.available_rect_before_wrap();
                d.set(Rect::from_min_max(
                    Pos2::new(host.max.x - 230.0, host.min.y),
                    host.max,
                ));
                dock_widget(
                    ui,
                    Id::unique("d"),
                    "Mask",
                    Some(DockSide::Right),
                    vec2(230.0, 443.0),
                    |_| {},
                );
            });
        h.run();
        assert_eq!(h.get_by_label("Mask").rect().min.x - dock.get().min.x, 4.0);
    }

    /// Qt draws the title at the whole ppem its bar is measured at: an 11 pt
    /// (14.67 px) Body draws at [`qt_font_metrics::text_font`]'s size.
    #[test]
    fn the_title_draws_at_the_whole_ppem() {
        use crate::test_util::HeadlessRun;
        let ctx = egui::Context::default();
        crate::widget::mask_tools::panel_hint_tests::set_body_pt(&ctx, 11.0);
        let mut out = egui::FullOutput::default();
        for _ in 0..2 {
            out = ctx.run_headless(egui::RawInput::default(), |ui| {
                dock_widget(
                    ui,
                    Id::unique("d"),
                    "Tools",
                    Some(DockSide::Right),
                    vec2(325.0, 31.0),
                    |_| {},
                );
            });
        }
        let body = egui::TextStyle::Body.resolve(&ctx.style_of(ctx.theme()));
        let drawn = qt_font_metrics::text_font(&ctx, &body);
        assert_ne!(drawn.size, body.size, "Body must be a fractional ppem here");
        fn texts(shape: &egui::Shape, out: &mut Vec<(String, f32)>) {
            match shape {
                egui::Shape::Vec(shapes) => shapes.iter().for_each(|s| texts(s, out)),
                egui::Shape::Text(t) => out.extend(
                    t.galley
                        .job
                        .sections
                        .iter()
                        .map(|s| (t.galley.text().to_owned(), s.format.font_id.size)),
                ),
                _ => {}
            }
        }
        let mut sizes = Vec::new();
        for clipped in &out.shapes {
            texts(&clipped.shape, &mut sizes);
        }
        assert_eq!(sizes, [("Tools".to_owned(), drawn.size)]);
    }

    /// The dock's contents draw at the whole ppem too, an egui `Label` in a
    /// 12.5 px host Body, and the host's own text after the dock keeps its size.
    #[test]
    fn the_contents_draw_at_the_whole_ppem_and_the_host_keeps_its_size() {
        use crate::test_util::HeadlessRun;
        let ctx = egui::Context::default();
        let host = egui::FontId::proportional(12.5);
        ctx.all_styles_mut(|s| {
            s.text_styles.insert(egui::TextStyle::Body, host.clone());
        });
        let mut out = egui::FullOutput::default();
        for _ in 0..2 {
            out = ctx.run_headless(egui::RawInput::default(), |ui| {
                dock_widget(
                    ui,
                    Id::unique("d"),
                    "Tools",
                    Some(DockSide::Right),
                    vec2(325.0, 31.0),
                    |ui| {
                        ui.label("inside");
                    },
                );
                ui.label("after");
            });
        }
        let drawn = qt_font_metrics::text_font(&ctx, &host);
        assert_ne!(drawn.size, host.size, "Body must be a fractional ppem here");
        let sizes = qt_font_metrics::drawn_text_sizes(&out);
        let of = |text: &str| sizes.iter().find(|(t, _)| t == text).map(|(_, s)| *s);
        assert_eq!(
            (of("inside"), of("after")),
            (Some(drawn.size), Some(host.size))
        );
    }

    /// `dock_widget` in the pixel fonts of the five sizes, with a 20 px item
    /// spacing: the contents start at the title height of the font's Qt
    /// height, the buttons sit by Qt's rule and the title's baseline is one Qt
    /// ascent below its font box, centred in the bar.
    #[test]
    fn the_contents_start_at_the_fonts_title_height() {
        for pt in [7.0f32, 9.0, 11.0, 14.0, 20.0] {
            let px = pt * 4.0 / 3.0;
            let seen = Rc::new(Cell::new((Rect::NOTHING, Rect::NOTHING)));
            let s = seen.clone();
            let mut h = Harness::builder()
                .with_accessibility_check(false)
                .with_size(vec2(1000.0, 620.0))
                .build_ui(move |ui| {
                    ui.spacing_mut().item_spacing.y = 20.0;
                    let host = ui.available_rect_before_wrap();
                    let mut content = Rect::NOTHING;
                    let hint = vec2(325.0, 31.0);
                    dock_widget(
                        ui,
                        Id::unique("d"),
                        "Tools",
                        Some(DockSide::Right),
                        hint,
                        |ui| {
                            content = ui.max_rect();
                        },
                    );
                    s.set((host, content));
                });
            h.ctx.all_styles_mut(|style| {
                style
                    .text_styles
                    .get_mut(&egui::TextStyle::Body)
                    .unwrap()
                    .size = px;
            });
            h.run();
            let (host, content) = seen.get();
            let dock = Rect::from_min_max(Pos2::new(host.max.x - 325.0, host.min.y), host.max);
            let font = egui::FontId::proportional(px);
            let (ascent, descent) = qt_font_metrics::font_metrics(&h.ctx, &font);
            let title_h = 16.0f32.max(ascent + descent + 2.0);
            assert_eq!(content.min, dock.min + vec2(0.0, title_h), "{pt} pt");
            assert_eq!(content.width(), dock.width(), "{pt} pt");
            let y = dock.min.y + ((title_h - 15.0) / 2.0).floor();
            let close = Rect::from_min_size(Pos2::new(dock.max.x - 19.0, y), vec2(18.0, 14.0));
            assert_eq!(h.get_by_label("Close").rect(), close, "{pt} pt");
            let float = close.translate(vec2(-19.0, 0.0));
            assert_eq!(h.get_by_label("Float").rect(), float, "{pt} pt");
            let drawn = qt_font_metrics::text_font(&h.ctx, &font);
            let galley = h
                .ctx
                .fonts_mut(|f| f.layout_no_wrap("Tools".into(), drawn, Color32::BLACK));
            let baseline = h.get_by_label("Tools").rect().min.y + galley.rows[0].glyphs[0].pos.y;
            let box_top = ((title_h - ascent - descent) / 2.0).floor();
            assert_eq!(baseline - dock.min.y, box_top + ascent, "{pt} pt");
        }
    }
}
