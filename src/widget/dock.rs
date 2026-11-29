//! Fusion `QDockWidget` (silx `PlotWindow.addTabbedDockWidget`): the frame,
//! splitter handle and title bar every docked tool panel sits in.

use egui::{Color32, Id, Pos2, Rect, Sense, Shape, Ui, UiBuilder, vec2};

/// Width of the splitter handle between the dock and the central widget.
pub(crate) const HANDLE: f32 = 6.0;
/// The title rect Qt centres the title text in (the bar is taller by the
/// 3 px of the group box's own top).
const QT_TITLE_RECT: f32 = 19.0;
/// Height of the title bar, up to where the dock's contents start.
pub(crate) const TITLE_BAR: f32 = 22.0;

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

/// What the user did to the title bar this frame.
#[derive(Clone, Copy, Debug, Default)]
pub struct DockResponse {
    /// The title bar's close button was clicked; hiding the dock is the host's job.
    pub close_clicked: bool,
}

/// Show `add_contents` in silx's `QDockWidget` frame: title bar with its close
/// button, splitter handle and contents margins. `side` of `None` picks the
/// right side when the free area is wider than 1.25 times its height, else the
/// bottom, the first time and keeps it. Call it before the central widget,
/// which gets the space that is left.
///
/// `hint` is the content's `sizeHint`, which already includes the content's own
/// layout margins: like `QMainWindow`, the dock first opens that wide (right) or
/// high (bottom) plus the splitter handle and title bar; the user can resize it
/// afterwards. The contents start at the dock's left edge and draw their own
/// margins.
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
    let size = match side {
        DockSide::Right => hint.x + HANDLE,
        DockSide::Bottom => hint.y + TITLE_BAR + HANDLE,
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
                DockSide::Right => Rect::from_min_max(rect.min + vec2(HANDLE, 0.0), rect.max),
                DockSide::Bottom => Rect::from_min_max(rect.min + vec2(0.0, HANDLE), rect.max),
            };
            ui.scope_builder(UiBuilder::new().max_rect(inner), |ui| {
                let response = title_bar(ui, title);
                add_contents(ui);
                response
            })
            .inner
        })
        .inner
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

/// The title and the float and close buttons, 10 px frames 5 px from the
/// right edge (measured on silx's mask dock).
fn title_bar(ui: &mut Ui, title: &str) -> DockResponse {
    let (bar, _) = ui.allocate_exact_size(vec2(ui.available_width(), TITLE_BAR), Sense::hover());
    let font = egui::TextStyle::Body.resolve(ui.style());
    // Qt centres the font-height box in its 19 px title rect (integer
    // division) and puts the baseline one integer ascent below the box top.
    let color = ui.visuals().text_color();
    let galley = ui.painter().layout_no_wrap(title.to_owned(), font, color);
    let glyph = &galley.rows[0].row.glyphs[0];
    let box_top = ((QT_TITLE_RECT - galley.size().y) / 2.0).floor();
    let top = box_top + glyph.font_ascent.ceil() - glyph.pos.y;
    let text = Rect::from_min_size(Pos2::new(bar.min.x + 5.0, bar.min.y + top), galley.size());
    ui.painter().galley(text.min, galley, color);
    ui.interact(text, ui.id().with("dock_title"), Sense::hover())
        .widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, title));
    let button =
        |x: f32| Rect::from_min_size(Pos2::new(bar.max.x - x, bar.min.y + 4.0), vec2(10.0, 10.0));
    title_button(ui, button(34.0), "dock_float", "Float", TitleIcon::Float);
    let close = title_button(ui, button(15.0), "dock_close", "Close", TitleIcon::Close);
    DockResponse {
        close_clicked: close,
    }
}

enum TitleIcon {
    Float,
    Close,
}

/// One 10 px title button, its pixels as measured on silx: a rounded frame of
/// two rings around the icon.
fn title_button(ui: &mut Ui, rect: Rect, id: &str, label: &str, icon: TitleIcon) -> bool {
    let response = ui.interact(rect, ui.id().with(id), Sense::click());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, label));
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
