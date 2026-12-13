//! The dialog silx `PrintPreviewDialog.setup` opens: a unix `QPrintDialog`,
//! limited to what rsplot acts on. Its printer is "Print to File (PDF)"
//! (qprintdialog_unix.cpp:1117, 1171-1172). Its "Properties" button opens the
//! `QPrintPropertiesDialog`, of which `QPageSetupWidget` (qpagesetupwidget.ui)
//! is the page rsplot shows.

use std::path::{Path, PathBuf};

use egui::vec2;

use crate::widget::detached::{DetachedWindow, Modal, exec_message_box, show_modal_detached};
use crate::widget::fit_widget::{qt_spin_box, step_by_one};
use crate::widget::form::{self, LineEditSpec, SpinSpec, spin_box_by};
use crate::widget::icons::push_button;
use crate::widget::palette::FusionEnabled;
use crate::widget::print_dialog::{enter_presses_default, escape_rejects};
use crate::widget::print_preview::PagePreset;

/// The print dialog's size.
const SIZE: egui::Vec2 = vec2(400.0, 230.0);
/// What "Options >>" adds: the width of the pane's two columns, which the
/// dialog keeps once it has shown them, and the pane's height.
const OPTIONS_SIZE: egui::Vec2 = vec2(514.0, 160.0);
/// "Print range"'s share of the two columns (252 and 221 px in Qt).
const RANGE_SHARE: f32 = 252.0 / 473.0;
/// The largest page number (`updateWidgets` of an unbounded document) and
/// copy count (qprintsettingsoutput.ui).
const MAX_PAGE: u32 = 9999;
const MAX_COPIES: u32 = 999;
/// The properties dialog's size.
const PROPERTIES_SIZE: egui::Vec2 = vec2(472.0, 480.0);
/// `QComboBox::maxVisibleItems`.
const VISIBLE_ENTRIES: f32 = 10.0;
/// qpagelayout.cpp:176: a PDF printer's default margin, in points.
const DEFAULT_MARGIN: f64 = 10.0;

/// Fusion's `QPalette::Mid` and `Dark`, as greys.
const MID: u8 = 184;
const DARK: u8 = 159;
/// `QPagePreview`'s paragraph, which it draws eight times over.
const LOREM: &str = "Lorem ipsum dolor sit amet, consectetuer adipiscing elit, \
sed diam nonummy nibh euismod tincidunt ut laoreet dolore magna aliquam erat \
volutpat. Ut wisi enim ad minim veniam, quis nostrud exerci tation \
ullamcorper suscipit lobortis nisl ut aliquip ex ea commodo consequat. Duis \
autem vel eum iriure dolor in hendrerit in vulputate velit esse molestie \
consequat, vel illum dolore eu feugiat nulla facilisis at vero eros et \
accumsan et iusto odio dignissim qui blandit praesent luptatum zzril delenit \
augue duis dolore te feugait nulla facilisi.";

/// `QPageLayout::Unit`, in the order of the unit combo
/// (qpagesetupdialog_unix.cpp `initUnits`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum PageUnit {
    Millimeter,
    Inch,
    Point,
    Pica,
    Didot,
    Cicero,
}

impl PageUnit {
    const ALL: [Self; 6] = [
        Self::Millimeter,
        Self::Inch,
        Self::Point,
        Self::Pica,
        Self::Didot,
        Self::Cicero,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::Millimeter => "Millimeters (mm)",
            Self::Inch => "Inches (in)",
            Self::Point => "Points (pt)",
            Self::Pica => "Pica (P\u{338})",
            Self::Didot => "Didot (DD)",
            Self::Cicero => "Cicero (CC)",
        }
    }

    fn suffix(self) -> &'static str {
        match self {
            Self::Millimeter => "mm",
            Self::Inch => "in",
            Self::Point => "pt",
            Self::Pica => "P\u{338}",
            Self::Didot => "DD",
            Self::Cicero => "CC",
        }
    }

    /// `qt_pointMultiplier` (qpagelayout.cpp:20-39).
    fn points(self) -> f64 {
        match self {
            Self::Millimeter => 2.834_645_669_29,
            Self::Point => 1.0,
            Self::Inch => 72.0,
            Self::Pica => 12.0,
            Self::Didot => 1.065_826_771,
            Self::Cicero => 12.789_921_252,
        }
    }

    /// `points` in this unit, to 2 decimals (`qt_convertPointsToUnits`).
    fn of_points(self, points: f64) -> f64 {
        (points * 100.0 / self.points()).round() / 100.0
    }

    /// `qt_convertMargins` (qpagelayout.cpp:43-68) of one margin from `self`:
    /// to points it rounds up.
    fn margin_to(self, value: f64, to: Self) -> f64 {
        if self == to {
            value
        } else if to == Self::Point {
            (value * (self.points() * 100.0)).ceil() / 100.0
        } else {
            to.of_points(value * self.points())
        }
    }

    /// The unit of `locale`'s measurement system: inches for the US and UK
    /// systems (`initUnits`), else millimetres.
    fn of_locale(locale: &str) -> Self {
        let name = locale.split(['.', '@']).next().unwrap_or_default();
        match name.split_once('_') {
            Some((_, "US" | "GB")) => Self::Inch,
            _ => Self::Millimeter,
        }
    }

    /// [`Self::of_locale`] of the measurement locale, as `QLocale` reads it.
    fn system() -> Self {
        let locale = ["LC_ALL", "LC_MEASUREMENT", "LANG"]
            .into_iter()
            .filter_map(|name| std::env::var(name).ok())
            .find(|value| !value.is_empty());
        Self::of_locale(&locale.unwrap_or_default())
    }
}

/// The page setup's paper: a listed size, or "Custom" with its portrait width
/// and height.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum Paper {
    Preset(PagePreset),
    Custom([f64; 2], PageUnit),
}

impl Paper {
    /// The listed size, as it is or turned, that makes a page of `size` px,
    /// else a custom one; and whether it is turned.
    pub(crate) fn of(size: (u32, u32)) -> (Self, bool) {
        let listed = [false, true].into_iter().find_map(|landscape| {
            let mut all = PagePreset::ALL.into_iter();
            all.find(|p| p.size_px(landscape) == size)
                .map(|p| (Self::Preset(p), landscape))
        });
        let inches = |px: u32| f64::from(px) / 96.0;
        let custom = Self::Custom([inches(size.0), inches(size.1)], PageUnit::Inch);
        listed.unwrap_or((custom, false))
    }

    /// `QPageSize::sizePoints`: whole points.
    fn points(self) -> (u32, u32) {
        match self {
            Self::Preset(preset) => preset.points(),
            Self::Custom(size, unit) => {
                let [w, h] = size.map(|v| (v * unit.points()).round() as u32);
                (w, h)
            }
        }
    }

    /// `QPageSize::size(unit)` (qpagesize.cpp:853-868).
    fn size(self, unit: PageUnit) -> [f64; 2] {
        let points = |(w, h): (u32, u32)| [w, h].map(f64::from);
        match self {
            Self::Custom(size, own) if own == unit => size,
            Self::Custom(..) if unit == PageUnit::Point => points(self.points()),
            Self::Custom(size, own) => size.map(|v| unit.of_points(v * own.points())),
            Self::Preset(preset) => match unit {
                PageUnit::Millimeter => preset.millimeters(),
                PageUnit::Inch => preset.inches(),
                PageUnit::Point => points(preset.points()),
                _ => points(preset.points()).map(|v| unit.of_points(v)),
            },
        }
    }
}

/// `QPagePreview`'s rectangles, as `[x, y, width, height]` in whole points of
/// the preview.
#[derive(Clone, Copy, PartialEq, Debug)]
struct PagePreview {
    page: [i32; 4],
    /// Empty or negative where the margins leave no room.
    margins: [i32; 4],
}

impl PagePreview {
    /// The size in points of `QPagePreview`'s font: a quarter of the 9 pt
    /// application font, at 96 dpi.
    const FONT: f32 = 9.0 * 0.25 * 96.0 / 72.0;

    /// `QPagePreview::paintEvent` (qpagesetupdialog_unix.cpp:109-190) with its
    /// top left at `origin`.
    fn paint(&self, painter: &egui::Painter, origin: egui::Pos2) {
        // A mesh: the tessellator drops a filled rectangle of one pixel.
        let fill = |x: i32, y: i32, w: i32, h: i32, colour| {
            let min = origin + vec2(x as f32, y as f32);
            let rect = egui::Rect::from_min_size(min, vec2(w as f32, h as f32));
            let mut mesh = egui::Mesh::default();
            mesh.add_colored_rect(rect, colour);
            painter.add(mesh);
        };
        let [x, y, w, h] = self.page;
        for i in 1..6 {
            let alpha = (180 - i * 30) as u8;
            let shadow = egui::Color32::from_rgba_unmultiplied(MID, MID, MID, alpha);
            let (right, bottom) = (x + w - 1 + i, y + h - 1 + i);
            fill(x + i, bottom, w, 1, shadow);
            fill(right, y + i, 1, h - 1, shadow);
        }
        fill(x, y, w, h, egui::Color32::WHITE);

        let [x, y, w, h] = self.margins;
        if w <= 0 || h <= 0 {
            return;
        }
        let dark = egui::Color32::from_gray(DARK);
        // `Qt::DotLine`: a pixel in three along `drawRect`'s outline.
        for dx in (0..=w).step_by(3) {
            fill(x + dx, y, 1, 1, dark);
            fill(x + dx, y + h, 1, 1, dark);
        }
        for dy in (0..=h).step_by(3) {
            fill(x, y + dy, 1, 1, dark);
            fill(x + w, y + dy, 1, 1, dark);
        }

        let (x, y, w, h) = (x + 2, y + 2, w - 3, h - 3);
        if w <= 0 || h <= 0 {
            return;
        }
        let min = origin + vec2(x as f32, y as f32);
        let text = egui::Rect::from_min_size(min, vec2(w as f32, h as f32));
        let galley = painter.layout(
            LOREM.repeat(8),
            egui::FontId::proportional(Self::FONT),
            dark,
            text.width(),
        );
        // `Qt::AlignVCenter`: text taller than the margins is cut at both ends.
        let at = text_origin(text, galley.size().y);
        painter.with_clip_rect(text).galley(at, galley, dark);
    }
}

/// Where the text block of height `line` starts in `text`: `AlignVCenter`
/// through `drawItemText` rounds the half-line offset (qpainter.cpp:7424).
fn text_origin(text: egui::Rect, line: f32) -> egui::Pos2 {
    egui::pos2(
        text.left(),
        text.top() + crate::widget::qt_font_metrics::drawn_text_offset(text.height(), line),
    )
}

/// The printer's `QPageLayout`.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) struct PageLayout {
    paper: Paper,
    landscape: bool,
    unit: PageUnit,
    /// Left, top, right and bottom, in `unit`; so is `max`.
    margins: [f64; 4],
    max: [f64; 4],
    /// `QPageLayout::FullPageMode`: the page bounds no margin.
    full_page: bool,
}

impl PageLayout {
    /// A new PDF printer's layout of `paper`, in points.
    pub(crate) fn new(paper: Paper, landscape: bool) -> Self {
        let mut layout = Self {
            paper,
            landscape,
            unit: PageUnit::Point,
            margins: [DEFAULT_MARGIN; 4],
            max: [0.0; 4],
            full_page: false,
        };
        layout.set_paper(paper);
        layout
    }

    /// The oriented page, in points (`fullRectPoints`).
    pub(crate) fn points(&self) -> (u32, u32) {
        let (w, h) = self.paper.points();
        if self.landscape { (h, w) } else { (w, h) }
    }

    /// The page in pixels at 96 dpi, as [`PagePreset::size_px`].
    pub(crate) fn size_px(&self) -> (u32, u32) {
        let (w, h) = self.points();
        (w * 96 / 72, h * 96 / 72)
    }

    /// The oriented page, in `unit` (`fullRect`).
    fn full(&self) -> [f64; 2] {
        let [w, h] = self.paper.size(self.unit);
        if self.landscape { [h, w] } else { [w, h] }
    }

    /// `QPageLayout::setUnits` (qpagelayout.cpp:521-531): the margins and
    /// their maxima convert from the previous unit.
    fn set_unit(&mut self, unit: PageUnit) {
        let from = self.unit;
        self.margins = self.margins.map(|v| from.margin_to(v, unit));
        self.max = self.max.map(|v| from.margin_to(v, unit));
        self.unit = unit;
    }

    /// `QPrinter::setFullPage(true)`: the margins stay as they are.
    pub(crate) fn set_full_page(&mut self) {
        self.full_page = true;
    }

    /// The largest value of margin `k` (`QPageSetupWidget::updateWidget`,
    /// qpagesetupdialog_unix.cpp:444-450).
    fn margin_max(&self, k: usize) -> f64 {
        if self.full_page {
            9999.9999
        } else {
            self.max[k]
        }
    }

    /// `QPageLayout::setPageSize`: unless the page is full, the margins are
    /// clamped to the new one. A size without area is none.
    fn set_paper(&mut self, paper: Paper) {
        let (w, h) = paper.points();
        if w == 0 || h == 0 {
            return;
        }
        self.paper = paper;
        let [w, h] = self.full();
        self.max = [w, h, w, h];
        if !self.full_page {
            for (margin, max) in self.margins.iter_mut().zip(self.max) {
                *margin = margin.min(max).max(0.0);
            }
        }
    }

    /// `QPageLayout::setOrientation` (qpagelayout.cpp:490-506): the margins
    /// stay and the maxima move by the change in width.
    fn set_landscape(&mut self, landscape: bool) {
        if landscape == self.landscape {
            return;
        }
        self.landscape = landscape;
        let [w, h] = self.full();
        let change = w - h;
        for (max, sign) in self.max.iter_mut().zip([1.0, -1.0, 1.0, -1.0]) {
            *max += sign * change;
        }
    }

    /// Where `QPagePreview` draws this layout in a preview of `size`.
    fn preview(&self, [width, height]: [i32; 2]) -> PagePreview {
        let (page_w, page_h) = self.points();
        let (page_w, page_h) = (i64::from(page_w), i64::from(page_h));
        let (room_w, room_h) = (i64::from(width - 10), i64::from(height - 10));
        // `QSize::scaled` with `KeepAspectRatio`, in whole numbers.
        let across = room_h * page_w / page_h;
        let (w, h) = if across <= room_w {
            (across, room_h)
        } else {
            (room_w, room_w * page_h / page_w)
        };
        let (w, h) = (w as i32, h as i32);
        // `moveCenter(rect().center())`.
        let x = (width - 1) / 2 - (w - 1) / 2;
        let y = (height - 1) / 2 - (h - 1) / 2;
        let across = f64::from(w) / page_w as f64;
        let down = f64::from(h) / page_h as f64;
        let scaled = |k: usize, factor: f64| {
            let points = self.unit.margin_to(self.margins[k], PageUnit::Point);
            (points * factor).round() as i32
        };
        let (left, top) = (scaled(0, across), scaled(1, down));
        let (right, bottom) = (scaled(2, across), scaled(3, down));
        PagePreview {
            page: [x, y, w, h],
            margins: [
                x + left,
                y + top,
                w - (left + right + 1),
                h - (top + bottom + 1),
            ],
        }
    }

    /// `QPageSetupWidget`'s fields.
    fn ui(&mut self, ui: &mut egui::Ui) {
        let mut unit = self.unit;
        egui::ComboBox::from_id_salt("print_setup_unit")
            .selected_text(unit.label())
            .show_ui(ui, |ui| {
                for entry in PageUnit::ALL {
                    ui.selectable_value(&mut unit, entry, entry.label());
                }
            });
        if unit != self.unit {
            self.set_unit(unit);
        }
        ui.label("Paper");
        form::group(ui, |ui| self.paper_ui(ui));
        let column = (ui.available_width() - ui.spacing().item_spacing.x) / 2.0;
        ui.horizontal_top(|ui| {
            let fields = ui.vertical(|ui| {
                ui.set_width(column);
                ui.label("Orientation");
                let mut landscape = self.landscape;
                form::group(ui, |ui| {
                    ui.radio_value(&mut landscape, false, "Portrait");
                    ui.radio_value(&mut landscape, true, "Landscape");
                });
                self.set_landscape(landscape);
                ui.label("Margins");
                form::group(ui, |ui| self.margins_ui(ui));
            });
            self.preview_ui(ui, vec2(column, fields.response.rect.height()));
        });
        // `updateWidget` enables the group for a native printer alone.
        ui.fusion_enabled_ui(false, page_layout_ui);
    }

    /// The `QPagePreview`, at least 50x50.
    fn preview_ui(&self, ui: &mut egui::Ui, size: egui::Vec2) {
        let size = size.max(egui::Vec2::splat(50.0)).floor();
        let (rect, response) = ui.allocate_exact_size(size, egui::Sense::hover());
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Image, true, "Page preview"));
        let preview = self.preview([size.x as i32, size.y as i32]);
        preview.paint(ui.painter(), rect.min.round());
    }

    fn paper_ui(&mut self, ui: &mut egui::Ui) {
        let label = |paper| match paper {
            Some(Paper::Preset(preset)) => preset.label(),
            _ => "Custom",
        };
        let mut picked = None;
        ui.horizontal(|ui| {
            let caption = ui.label("Page size:").id;
            let row = ui.spacing().interact_size.y + ui.spacing().item_spacing.y;
            egui::ComboBox::from_id_salt("print_setup_page_size")
                .selected_text(label(Some(self.paper)))
                .width(ui.available_width())
                .height(VISIBLE_ENTRIES * row)
                .show_ui(ui, |ui| {
                    // The list opens scrolled to the paper in use.
                    let opened = ui.is_sizing_pass();
                    let (before, after) = PagePreset::ALL.split_at(PagePreset::BEFORE_CUSTOM);
                    let listed = |p: &PagePreset| Some(Paper::Preset(*p));
                    let entries = before.iter().map(listed).chain([None]);
                    for entry in entries.chain(after.iter().map(listed)) {
                        let current = match self.paper {
                            Paper::Preset(_) => entry == Some(self.paper),
                            Paper::Custom(..) => entry.is_none(),
                        };
                        let row = ui.selectable_label(current, label(entry));
                        if current && opened {
                            row.scroll_to_me(Some(egui::Align::Center));
                        }
                        if row.clicked() {
                            // "Custom" starts from the size on show.
                            let unit = self.unit;
                            picked = Some(
                                entry.unwrap_or_else(|| Paper::Custom(self.paper.size(unit), unit)),
                            );
                        }
                    }
                })
                .response
                .labelled_by(caption);
        });
        if let Some(paper) = picked {
            self.set_paper(paper);
        }
        let custom = matches!(self.paper, Paper::Custom(..));
        let mut full = self.full();
        let mut typed = false;
        ui.add_enabled_ui(custom, |ui| {
            ui.horizontal(|ui| {
                // The row is the spin boxes' height from its first label on.
                ui.set_min_height(form::body_spin_box_height(ui));
                for (value, name) in full.iter_mut().zip(["Width:", "Height:"]) {
                    let caption = ui.label(name).id;
                    typed |= dimension(ui, value, 9999.99, self.unit, (caption, "")).changed();
                }
            });
        });
        if custom && typed {
            let [w, h] = full;
            let portrait = if self.landscape { [h, w] } else { [w, h] };
            self.set_paper(Paper::Custom(portrait, self.unit));
        }
    }

    /// The top margin above the left and right ones, the bottom one below.
    fn margins_ui(&mut self, ui: &mut egui::Ui) {
        let unit = self.unit;
        let mut field = |ui: &mut egui::Ui, k: usize, name: &str| {
            // The spin box's ids and accessible name come from its caption.
            let caption = ui.scope_id().with(name);
            let at = egui::Rect::from_min_size(ui.cursor().min, egui::Vec2::ZERO);
            ui.interact(at, caption, egui::Sense::hover())
                .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, name));
            let mut value = self.margins[k];
            let max = self.margin_max(k);
            let spin = ui.horizontal(|ui| dimension(ui, &mut value, max, unit, (caption, name)));
            if spin.inner.changed() {
                self.margins[k] = value;
            }
        };
        // Top and bottom centred, left and right at the box's two ends.
        ui.horizontal(|ui| placed(ui, 0.5, |ui| field(ui, 1, "top margin")));
        ui.horizontal_top(|ui| {
            field(ui, 0, "left margin");
            placed(ui, 1.0, |ui| field(ui, 2, "right margin"));
        });
        ui.horizontal(|ui| placed(ui, 0.5, |ui| field(ui, 3, "bottom margin")));
    }
}

/// `row`, pushed along the rest of its line by `share` of the room beside it,
/// by its width of the pass before.
fn placed(ui: &mut egui::Ui, share: f32, row: impl FnOnce(&mut egui::Ui)) {
    let id = ui.next_auto_id();
    let width = ui.data(|data| data.get_temp::<f32>(id)).unwrap_or(0.0);
    ui.add_space(((ui.available_width() - width) * share).max(0.0));
    let start = ui.cursor().left();
    row(ui);
    let shown = ui.min_rect().right() - start;
    if shown != width {
        ui.data_mut(|data| data.insert_temp(id, shown));
        ui.ctx().request_discard("a margin field's width");
    }
}

/// qpagesetupwidget.ui's "Page Layout" group as `initPagesPerSheet` fills it.
fn page_layout_ui(ui: &mut egui::Ui) {
    ui.label("Page Layout");
    form::group(ui, |ui| {
        egui::Grid::new("print_setup_page_layout").show(ui, |ui| {
            for (name, value) in [
                ("Pages per sheet:", "1 (1x1)"),
                ("Page order:", "Left to Right, Top to Bottom"),
            ] {
                let caption = ui.label(name).id;
                egui::ComboBox::from_id_salt(name)
                    .selected_text(value)
                    .show_ui(ui, |_| {})
                    .response
                    .labelled_by(caption);
                ui.end_row();
            }
        });
    });
}

/// A `QDoubleSpinBox` of 2 decimals with the unit's suffix after it.
fn dimension(
    ui: &mut egui::Ui,
    value: &mut f64,
    max: f64,
    unit: PageUnit,
    (caption, tooltip): (egui::Id, &str),
) -> egui::Response {
    let spec = SpinSpec {
        range: 0.0..=max.max(0.0),
        decimals: Some(2),
        step: |v: f64, up| if up { v + 1.0 } else { v - 1.0 },
        caption,
        tooltip,
        up_label: "Increase",
        down_label: "Decrease",
    };
    let response = spin_box_by(ui, value, &spec);
    ui.label(unit.suffix());
    response
}

/// The file `QPrintDialog` offers a printer without one: "print.pdf" in the
/// working directory, or in the home directory if that is not under it.
fn default_output(cwd: &Path, home: &Path) -> PathBuf {
    let dir = if cwd.starts_with(home) { cwd } else { home };
    dir.join("print.pdf")
}

fn home_dir() -> PathBuf {
    let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"));
    home.map(PathBuf::from).unwrap_or_default()
}

/// The file named by `text`, a relative name being under `home`
/// (qprintdialog_unix.cpp `setupPrinter`). The printer choice sets its format,
/// so the name is taken as it is.
fn output_path(text: &str, home: &Path) -> PathBuf {
    home.join(text)
}

/// The folder and file name the "..." file dialog starts with. Qt gives
/// `getSaveFileName` the name as typed (qprintdialog_unix.cpp:1219), which
/// looks a relative one up from the current directory, and stays there for a
/// folder that does not exist.
#[cfg(not(target_arch = "wasm32"))]
fn browse_start(text: &str, cwd: &Path) -> (PathBuf, Option<String>) {
    let path = cwd.join(text);
    if path.is_dir() {
        return (path, None);
    }
    let dir = path.parent().filter(|dir| dir.is_dir()).unwrap_or(cwd);
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned());
    (dir.to_path_buf(), name)
}

/// What `checkFields` (qprintdialog_unix.cpp:1231-1262) says about the output
/// file before "Print" is accepted.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum OutputCheck {
    Directory,
    NotWritable,
    /// A question: "Yes" overwrites.
    Exists,
}

impl OutputCheck {
    /// The check of the name as typed, so a relative one is looked up from
    /// the current directory although [`output_path`] writes it under home:
    /// Qt's `QFile f(file)` (qprintdialog_unix.cpp:1234-1235) against its
    /// `setupPrinter` (:1337-1338). Writability is tried by opening the file,
    /// which leaves none behind.
    fn of(text: &str) -> Option<Self> {
        let path = Path::new(text);
        if path.is_dir() {
            return Some(Self::Directory);
        }
        let exists = path.exists();
        let mut options = std::fs::OpenOptions::new();
        if options.append(true).create(true).open(path).is_err() {
            return Some(Self::NotWritable);
        }
        if !exists {
            // A probe that cannot be removed is overwritten by the page.
            let _ = std::fs::remove_file(path);
        }
        exists.then_some(Self::Exists)
    }

    fn text(self, file: &str) -> String {
        match self {
            Self::Directory => {
                format!("{file} is a directory.\nPlease choose a different file name.")
            }
            Self::NotWritable => {
                format!("File {file} is not writable.\nPlease choose a different file name.")
            }
            Self::Exists => format!("{file} already exists.\nDo you want to overwrite it?"),
        }
    }
}

/// A tab of the "Options" pane (qprintsettingsoutput.ui).
#[derive(Clone, Copy, PartialEq, Debug)]
enum OptionsTab {
    Copies,
    Options,
}

/// What the "Options" pane's widgets are left at. silx keeps one
/// `QPrintDialog`, so they are there again at its next opening. Only
/// "Grayscale" changes the file: a PDF `QPrinter` leaves copies and pages to
/// the application, and silx `_print` renders its page once.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) struct PrintOptions {
    shown: bool,
    /// The dialog has shown the pane, and so is as wide.
    widened: bool,
    tab: OptionsTab,
    grayscale: bool,
    copies: u32,
    collate: bool,
    reverse: bool,
    /// "Pages from" instead of "Print all", and its two page numbers.
    ranged: bool,
    pages: [u32; 2],
}

impl Default for PrintOptions {
    fn default() -> Self {
        Self {
            shown: false,
            widened: false,
            tab: OptionsTab::Copies,
            grayscale: false,
            copies: 1,
            collate: true,
            reverse: false,
            ranged: false,
            pages: [1; 2],
        }
    }
}

impl PrintOptions {
    fn ui(&mut self, ui: &mut egui::Ui) {
        // A `QTabWidget` is as high as its highest page.
        let page = ui.scope_id().with("print_setup_page");
        let height = ui.data(|data| data.get_temp::<f32>(page));
        let tabs = [OptionsTab::Copies, OptionsTab::Options];
        let mut current = tabs.iter().position(|&tab| tab == self.tab).unwrap_or(0);
        let shown = form::tab_widget(
            ui,
            ui.scope_id().with("print_setup_tabs"),
            &["Copies", "Options"],
            &mut current,
            |ui, shown| {
                self.tab = tabs[shown];
                egui::Frame::NONE
                    .inner_margin(egui::Margin::same(9))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.set_min_height(height.unwrap_or(0.0));
                        self.page_ui(ui);
                        ui.min_rect().height()
                    })
            },
        );
        let shown = shown.inner;
        ui.data_mut(|data| data.insert_temp(page, shown.max(height.unwrap_or(0.0))));
    }

    fn page_ui(&mut self, ui: &mut egui::Ui) {
        match self.tab {
            OptionsTab::Copies => two_groups(
                ui,
                RANGE_SHARE,
                ["Print range", "Output Settings"],
                |ui, side| match side {
                    0 => self.range_ui(ui),
                    _ => self.output_ui(ui),
                },
            ),
            OptionsTab::Options => two_groups(
                ui,
                0.5,
                ["Double Sided Printing", "Color Mode"],
                |ui, side| match side {
                    0 => duplex_ui(ui),
                    _ => {
                        ui.radio_value(&mut self.grayscale, false, "Color");
                        ui.radio_value(&mut self.grayscale, true, "Grayscale");
                    }
                },
            ),
        }
    }

    fn range_ui(&mut self, ui: &mut egui::Ui) {
        ui.radio_value(&mut self.ranged, false, "Print all");
        ui.horizontal(|ui| {
            let from = ui.radio_value(&mut self.ranged, true, "Pages from").id;
            let [first, last] = &mut self.pages;
            ui.fusion_enabled_ui(self.ranged, |ui| page_spin(ui, first, MAX_PAGE, from));
            let to = ui.label("to").id;
            ui.fusion_enabled_ui(self.ranged, |ui| page_spin(ui, last, MAX_PAGE, to));
        });
        // `selectPrinter`: a PDF printer takes no page list and no page set.
        ui.horizontal(|ui| {
            ui.fusion_enabled_ui(false, |ui| {
                let caption = ui.radio(false, "Pages").id;
                let size = vec2(ui.available_width(), form::body_line_edit_height(ui));
                let spec = LineEditSpec {
                    size: Some(size),
                    align: egui::Align::Min,
                    ..LineEditSpec::FLOAT_EDIT
                };
                let id = ui.make_persistent_id("print_setup_pages");
                form::line_edit_with(ui, id, &mut String::new(), spec).labelled_by(caption);
            });
        });
        ui.horizontal(|ui| {
            let caption = ui.label("Page Set:").id;
            ui.fusion_enabled_ui(false, |ui| {
                egui::ComboBox::from_id_salt("print_setup_page_set")
                    .selected_text("All Pages")
                    .width(ui.available_width())
                    .show_ui(ui, |_| {})
                    .response
                    .labelled_by(caption);
            });
        });
    }

    fn output_ui(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            let caption = ui.label("Copies:").id;
            page_spin(ui, &mut self.copies, MAX_COPIES, caption);
        });
        ui.checkbox(&mut self.collate, "Collate");
        ui.checkbox(&mut self.reverse, "Reverse");
    }
}

/// A tab's two titled groups, the first `share` of the width; `contents`
/// fills group 0 and then group 1.
fn two_groups(
    ui: &mut egui::Ui,
    share: f32,
    [left, right]: [&str; 2],
    mut contents: impl FnMut(&mut egui::Ui, usize),
) {
    ui.horizontal_top(|ui| {
        let spacing = ui.spacing().item_spacing.x;
        let width = (ui.available_width() - spacing) * share;
        ui.allocate_ui_with_layout(
            vec2(width, 0.0),
            egui::Layout::top_down(egui::Align::Min),
            |ui| {
                ui.set_width(width);
                ui.label(left);
                form::group(ui, |ui| contents(ui, 0));
            },
        );
        ui.vertical(|ui| {
            ui.label(right);
            form::group(ui, |ui| contents(ui, 1));
        });
    });
}

/// "Double Sided Printing": `selectPrinter` finds a PDF printer one-sided.
fn duplex_ui(ui: &mut egui::Ui) {
    let _ = ui.radio(true, "Off");
    ui.fusion_enabled_ui(false, |ui| {
        let _ = ui.radio(false, "Long side binding");
        let _ = ui.radio(false, "Short side binding");
    });
}

/// A `QSpinBox` from 1 to `max`.
fn page_spin(ui: &mut egui::Ui, value: &mut u32, max: u32, caption: egui::Id) {
    qt_spin_box(ui, value, 1..=max, step_by_one, caption, "").labelled_by(caption);
}

/// What the dialog hands the printer on "Print".
pub(crate) struct PrinterSetup {
    pub layout: PageLayout,
    pub output: PathBuf,
    /// The "Keep aspect" the selected items are to take, if it was changed.
    pub keep_ratio: Option<bool>,
    /// "Color Mode" was left at "Grayscale".
    pub grayscale: bool,
}

/// What is open over the print dialog.
enum Child {
    /// `checkFields`' message box.
    Check(OutputCheck, Modal),
    /// The "Printer Properties" dialog, editing a copy of the layout.
    Properties(PageLayout, DetachedWindow, Modal),
}

/// The print dialog's buttons.
#[derive(Clone, Copy)]
enum Press {
    Print,
    /// "Cancel" or Escape.
    Cancel,
    Properties,
    /// "Options >>" or "Options <<".
    Options,
}

/// The open dialog, editing a copy of the printer's state.
pub(crate) struct PrintSetup {
    modal: Modal,
    layout: PageLayout,
    output: String,
    /// The selected items' keep-aspect flag; `None` without a selection.
    selected: Option<bool>,
    keep_ratio: Option<bool>,
    options: PrintOptions,
    /// The options the dialog opened with.
    opened_with: PrintOptions,
    child: Option<Child>,
    win: DetachedWindow,
}

impl PrintSetup {
    pub(crate) fn new(
        layout: PageLayout,
        output: Option<&Path>,
        selected: Option<bool>,
        options: PrintOptions,
    ) -> Self {
        let output = match output {
            Some(path) => path.to_owned(),
            None => default_output(&std::env::current_dir().unwrap_or_default(), &home_dir()),
        };
        Self {
            modal: Modal::open(),
            layout,
            output: output.display().to_string(),
            selected,
            keep_ratio: None,
            options,
            opened_with: options,
            child: None,
            win: DetachedWindow::new(egui::Id::unique("rsplot_print_setup"), SIZE),
        }
    }

    /// The options to open the next dialog with, this one having ended
    /// `accepted` or not: the printer takes a page range only on "Print".
    pub(crate) fn options_left(&self, accepted: bool) -> PrintOptions {
        let mut options = self.options;
        if accepted {
            let [from, to] = options.pages;
            options.pages = [from, to.max(from)];
        } else {
            options.ranged = self.opened_with.ranged;
            options.pages = self.opened_with.pages;
        }
        options
    }

    fn size(&self) -> egui::Vec2 {
        let width = if self.options.widened {
            OPTIONS_SIZE.x
        } else {
            self.win.size().x
        };
        let pane = if self.options.shown {
            OPTIONS_SIZE.y
        } else {
            0.0
        };
        vec2(width, self.win.size().y + pane)
    }

    /// Show the modal dialog: `Some(Some(_))` once "Print" accepts it,
    /// `Some(None)` once it is rejected.
    pub(crate) fn show(&mut self, ctx: &egui::Context) -> Option<Option<PrinterSetup>> {
        let pos = self.win.position(ctx);
        let (id, size) = (self.win.id(), self.size());
        // A child is drawn from the pass after a button raised it, so that the
        // key doing so is not its answer; under it the buttons do nothing.
        let under = self.child.is_some();
        let mut pressed = None;
        let mut accepted = None;
        let modal = self.modal.id();
        let signals = show_modal_detached(ctx, modal, id, "Print", size, pos, |ui| {
            pressed = self.ui(ui).filter(|_| !under);
            if self.check_ui(ui.ctx()) {
                accepted = Some(true);
            }
        });
        let mut open = true;
        self.win.apply_signals(&signals, &mut open);
        if under && matches!(self.child, Some(Child::Properties(..))) {
            self.properties_ui(ctx);
        }
        match pressed {
            Some(Press::Print) => {
                self.child =
                    OutputCheck::of(&self.output).map(|check| Child::Check(check, Modal::open()));
                accepted = self.child.is_none().then_some(true);
            }
            Some(Press::Cancel) => accepted = Some(false),
            Some(Press::Properties) => self.open_properties(),
            Some(Press::Options) => {
                self.options.shown = !self.options.shown;
                self.options.widened = true;
                ctx.request_repaint();
            }
            None => {}
        }
        if self.child.is_some() && !under {
            ctx.request_repaint();
        }
        match accepted {
            Some(true) => Some(Some(PrinterSetup {
                layout: self.layout,
                output: output_path(&self.output, &home_dir()),
                keep_ratio: self.keep_ratio,
                grayscale: self.options.grayscale,
            })),
            None if open => None,
            _ => Some(None),
        }
    }

    /// `QPageSetupWidget::setPrinter` shows a layout in points in the locale's
    /// unit; the printer takes that once the dialog exists.
    fn open_properties(&mut self) {
        if self.layout.unit == PageUnit::Point {
            self.layout.set_unit(PageUnit::system());
        }
        let id = egui::Id::unique("rsplot_print_setup_properties");
        let win = DetachedWindow::new(id, PROPERTIES_SIZE);
        self.child = Some(Child::Properties(self.layout, win, Modal::open()));
    }

    /// The modal "Printer Properties" dialog: "OK" keeps its layout, "Cancel"
    /// drops it.
    fn properties_ui(&mut self, ctx: &egui::Context) {
        let Some(Child::Properties(layout, win, modal)) = &mut self.child else {
            return;
        };
        let pos = win.position(ctx);
        let (id, size) = (win.id(), win.size());
        let modal = modal.id();
        let mut keep = None;
        let signals = show_modal_detached(ctx, modal, id, "Printer Properties", size, pos, |ui| {
            let mut cancel = escape_rejects(ui);
            let mut ok = enter_presses_default(ui);
            layout.ui(ui);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
                cancel |= push_button(ui, "Cancel", None, false, false).clicked();
                ok |= push_button(ui, "OK", None, false, true).clicked();
            });
            if cancel || ok {
                keep = Some(!cancel);
            }
        });
        let mut open = true;
        win.apply_signals(&signals, &mut open);
        let edited = *layout;
        if keep == Some(true) {
            self.layout = edited;
        }
        if keep.is_some() || !open {
            self.child = None;
        }
    }

    /// The open check's `QMessageBox`; whether "Yes" accepts the dialog.
    fn check_ui(&mut self, ctx: &egui::Context) -> bool {
        let Some(Child::Check(check, modal)) = &self.child else {
            return false;
        };
        let (check, modal) = (*check, modal.id());
        let mut open = true;
        let mut yes = false;
        let mut closed = false;
        let window = egui::Window::new("Print")
            .id(egui::Id::unique("rsplot_print_setup_check"))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .pivot(egui::Align2::CENTER_CENTER)
            .default_pos(ctx.content_rect().center())
            .show(ctx, |ui| {
                crate::widget::palette::qwidget_defaults(ui);
                // Escape and Enter press "No" of the question, its default.
                closed = escape_rejects(ui) || enter_presses_default(ui);
                ui.label(check.text(&self.output));
                ui.horizontal(|ui| {
                    if check == OutputCheck::Exists {
                        yes = push_button(ui, "Yes", None, false, false).clicked();
                        closed |= push_button(ui, "No", None, false, true).clicked();
                    } else {
                        closed |= push_button(ui, "OK", None, false, true).clicked();
                    }
                });
            });
        if let Some(window) = window {
            exec_message_box(ctx, modal, &window.response);
        }
        if yes || closed || !open {
            self.child = None;
        }
        yes
    }

    /// The dialog's contents; the button pressed.
    fn ui(&mut self, ui: &mut egui::Ui) -> Option<Press> {
        let reject = escape_rejects(ui);
        let mut accept = enter_presses_default(ui);
        let mut properties = false;
        ui.label("Printer");
        form::group(ui, |ui| {
            let (entered, pressed) = self.printer_ui(ui);
            accept |= entered;
            properties = pressed;
        });
        // rsplot only: the flag silx's `PrintGeometryDialog` gives a new item.
        let mut keep = self.keep_ratio.or(self.selected).unwrap_or(true);
        let checkbox = egui::Checkbox::new(&mut keep, "Keep aspect");
        if ui
            .fusion_enabled(self.selected.is_some(), checkbox)
            .changed()
        {
            self.keep_ratio = Some(keep);
        }
        if self.options.shown {
            self.options.ui(ui);
        }
        let label = if self.options.shown {
            "Options <<"
        } else {
            "Options >>"
        };
        let (mut cancel, mut options) = (false, false);
        ui.horizontal(|ui| {
            options = push_button(ui, label, None, false, false).clicked();
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
                cancel = push_button(ui, "Cancel", None, false, false).clicked();
                accept |= push_button(ui, "Print", None, false, true).clicked();
            });
        });
        if reject || cancel {
            Some(Press::Cancel)
        } else if properties {
            Some(Press::Properties)
        } else if options {
            Some(Press::Options)
        } else {
            accept.then_some(Press::Print)
        }
    }

    /// `QPrintDialog`'s printer box; whether Enter ended the file name, and
    /// whether "Properties" was pressed.
    fn printer_ui(&mut self, ui: &mut egui::Ui) -> (bool, bool) {
        let properties = ui
            .horizontal(|ui| {
                let caption = ui.label("Name:").id;
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let pressed = push_button(ui, "Properties", None, false, false).clicked();
                    egui::ComboBox::from_id_salt("print_setup_printer")
                        .selected_text("Print to File (PDF)")
                        .width(ui.available_width())
                        .show_ui(ui, |ui| {
                            let _ = ui.selectable_label(true, "Print to File (PDF)");
                        })
                        .response
                        .labelled_by(caption);
                    pressed
                })
                .inner
            })
            .inner;
        for (name, value) in [("Location:", "Local file"), ("Type:", "Write PDF file")] {
            ui.horizontal(|ui| {
                ui.label(name);
                ui.label(value);
            });
        }
        let entered = ui.horizontal(|ui| {
            let caption = ui.label("Output file:").id;
            let browse = ui.spacing().interact_size.x + ui.spacing().item_spacing.x;
            let size = vec2(
                ui.available_width() - browse,
                form::body_line_edit_height(ui),
            );
            let spec = LineEditSpec {
                size: Some(size),
                align: egui::Align::Min,
                ..LineEditSpec::FLOAT_EDIT
            };
            let id = ui.make_persistent_id("print_setup_output");
            let field = form::line_edit_with(ui, id, &mut self.output, spec);
            let entered = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            field.labelled_by(caption);
            #[cfg(not(target_arch = "wasm32"))]
            if ui.button("...").clicked() {
                self.browse();
            }
            entered
        });
        (entered.inner, properties)
    }

    /// The "..." button's "Print To File ..." file dialog.
    #[cfg(not(target_arch = "wasm32"))]
    fn browse(&mut self) {
        let cwd = std::env::current_dir().unwrap_or_default();
        let (dir, name) = browse_start(&self.output, &cwd);
        let mut dialog = rfd::FileDialog::new()
            .set_title("Print To File ...")
            .set_directory(dir);
        if let Some(name) = name {
            dialog = dialog.set_file_name(name);
        }
        if let Some(path) = dialog.save_file() {
            self.output = path.display().to_string();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_text_block_in_an_even_margin_starts_a_rounded_half_line_down() {
        // 100 px margin, 17 px line: 41.5 rounds to 42, not the floor 41.
        let text = egui::Rect::from_min_size(egui::pos2(10.0, 20.0), vec2(80.0, 100.0));
        assert_eq!(text_origin(text, 17.0), egui::pos2(10.0, 20.0 + 42.0));
        // A line taller than the margins is cut at both ends.
        assert_eq!(text_origin(text, 120.0).y, 20.0 - 10.0);
    }

    fn a4() -> PageLayout {
        PageLayout::new(Paper::Preset(PagePreset::A4), false)
    }

    /// The values a `QPageSetupDialog` of an A4 PDF printer shows, offscreen,
    /// as its unit combo is walked.
    #[test]
    fn margins_and_their_maxima_convert_from_the_previous_unit() {
        let mut layout = a4();
        layout.set_unit(PageUnit::Inch);
        assert_eq!(layout.margins, [0.14; 4]);
        assert_eq!(layout.max, [8.26, 11.69, 8.26, 11.69]);
        layout.set_unit(PageUnit::Millimeter);
        assert_eq!(layout.margins, [3.56; 4]);
        assert_eq!(layout.max, [209.8, 296.93, 209.8, 296.93]);
        layout.set_unit(PageUnit::Point);
        assert_eq!(layout.margins, [10.1; 4]);
    }

    #[test]
    fn a_paper_size_in_each_unit_is_qpagesizes() {
        let paper = Paper::Preset(PagePreset::A4);
        let sizes = PageUnit::ALL.map(|unit| paper.size(unit));
        let expected = [
            [210.0, 297.0],
            [8.27, 11.69],
            [595.0, 842.0],
            [49.58, 70.17],
            [558.25, 790.0],
            [46.52, 65.83],
        ];
        assert_eq!(sizes, expected);
    }

    #[test]
    fn custom_takes_the_size_on_show_and_the_orientation_turns_the_maxima() {
        let mut layout = a4();
        layout.set_unit(PageUnit::Millimeter);
        let unit = layout.unit;
        layout.set_paper(Paper::Custom(layout.paper.size(unit), unit));
        assert_eq!(layout.max, [210.0, 297.0, 210.0, 297.0]);
        assert_eq!(layout.points(), (595, 842));
        let margins = layout.margins;
        layout.set_landscape(true);
        assert_eq!(layout.full(), [297.0, 210.0]);
        assert_eq!(layout.max, [297.0, 210.0, 297.0, 210.0]);
        assert_eq!(layout.margins, margins);
        assert_eq!(layout.size_px(), (1122, 793));
    }

    #[test]
    fn a_smaller_paper_clamps_the_margins_and_an_empty_one_is_refused() {
        let mut layout = a4();
        layout.margins = [500.0; 4];
        layout.set_paper(Paper::Preset(PagePreset::A10));
        assert_eq!(layout.margins, [73.0, 105.0, 73.0, 105.0]);
        layout.set_paper(Paper::Custom([0.0, 5.0], PageUnit::Inch));
        assert_eq!(layout.paper, Paper::Preset(PagePreset::A10));
    }

    #[test]
    fn the_unit_follows_the_locales_measurement_system() {
        for (locale, unit) in [
            ("en_US.UTF-8", PageUnit::Inch),
            ("es_US", PageUnit::Inch),
            ("en_GB.UTF-8", PageUnit::Inch),
            ("ko_KR.UTF-8", PageUnit::Millimeter),
            ("en_LR", PageUnit::Millimeter),
            ("C.UTF-8", PageUnit::Millimeter),
            ("", PageUnit::Millimeter),
        ] {
            assert_eq!(PageUnit::of_locale(locale), unit, "{locale:?}");
        }
    }

    #[test]
    fn the_output_file_defaults_and_resolves_as_qprintdialog() {
        let home = Path::new("/home/u");
        let at = |cwd| default_output(Path::new(cwd), home);
        assert_eq!(at("/home/u/work"), Path::new("/home/u/work/print.pdf"));
        assert_eq!(at("/home/under"), Path::new("/home/u/print.pdf"));
        let named = |text| output_path(text, home);
        assert_eq!(named("a.pdf"), Path::new("/home/u/a.pdf"));
        assert_eq!(named("/tmp/a.v2"), Path::new("/tmp/a.v2"));
    }

    type Dialog = (PrintSetup, Option<Option<PrinterSetup>>);

    /// The dialog on `output`, with what it last reported.
    fn dialog(output: &Path) -> egui_kittest::Harness<'static, Dialog> {
        let setup = PrintSetup::new(a4(), Some(output), None, PrintOptions::default());
        egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .with_size(vec2(700.0, 800.0))
            .with_max_steps(60)
            .build_ui_state(
                |ui, (setup, result): &mut Dialog| {
                    if result.is_none() {
                        *result = setup.show(ui.ctx());
                    }
                },
                (setup, None),
            )
    }

    /// Click `button`, the lowest of that name: a child's is below the print
    /// dialog's.
    fn press(h: &mut egui_kittest::Harness<'static, Dialog>, button: &str) {
        use egui::accesskit::Role;
        use egui_kittest::kittest::Queryable;
        h.get_all_by_role_and_label(Role::Button, button)
            .max_by(|a, b| a.rect().top().total_cmp(&b.rect().top()))
            .expect("the button")
            .click();
        h.run();
    }

    /// A file of this test's own in the temporary directory.
    fn temp(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("rsplot-setup-{name}-{}", std::process::id()))
    }

    /// qprintdialog_unix.cpp `checkFields`: a name that cannot be written is
    /// warned about and keeps the dialog open.
    #[test]
    fn an_output_that_cannot_be_written_is_warned_about() {
        use egui_kittest::kittest::Queryable;
        let directory = std::env::temp_dir();
        let missing = temp("no-dir").join("page.pdf");
        for (output, says) in [
            (directory.as_path(), "is a directory."),
            (missing.as_path(), "is not writable."),
            (Path::new(""), "is not writable."),
        ] {
            for key in [egui::Key::Escape, egui::Key::Enter] {
                let mut h = dialog(output);
                press(&mut h, "Print");
                h.get_by_label_contains(says);
                h.get_by_label_contains("Please choose a different file name.");
                h.key_press(key);
                h.run();
                assert!(h.query_by_label_contains(says).is_none(), "{key:?}");
                assert!(h.state().1.is_none(), "{says} {key:?}");
            }
        }
    }

    /// `checkFields`: an existing file is overwritten only on "Yes"; "No" is
    /// the default, and Escape's.
    #[test]
    fn an_existing_output_is_overwritten_only_on_yes() {
        use egui_kittest::kittest::Queryable;
        let path = temp("exists");
        std::fs::write(&path, b"old").expect("write");
        let mut h = dialog(&path);
        for answer in [Some("No"), None, Some("Yes")] {
            press(&mut h, "Print");
            h.get_by_label_contains("already exists.");
            assert!(h.state().1.is_none(), "before {answer:?}");
            match answer {
                Some(button) => press(&mut h, button),
                None => {
                    h.key_press(egui::Key::Escape);
                    h.run();
                }
            }
            assert!(h.query_by_label_contains("already exists.").is_none());
            assert_eq!(h.state().1.is_some(), answer == Some("Yes"), "{answer:?}");
        }
        // The Enter that answers takes the default.
        let mut h = dialog(&path);
        press(&mut h, "Print");
        h.key_press(egui::Key::Enter);
        h.run();
        assert!(h.query_by_label_contains("already exists.").is_none());
        assert!(h.state().1.is_none());
        assert_eq!(std::fs::read(&path).expect("read"), b"old");
        std::fs::remove_file(&path).expect("remove");
    }

    #[test]
    fn a_new_output_is_accepted_without_leaving_the_probe_behind() {
        let path = temp("new");
        let mut h = dialog(&path);
        press(&mut h, "Print");
        assert!(matches!(&h.state().1, Some(Some(s)) if s.output == path));
        assert!(!path.exists());
    }

    /// `checkFields`' `QFile` looks a relative name up from the current
    /// directory, here the crate's root.
    #[test]
    fn the_file_dialog_starts_where_the_name_points_from_the_current_directory() {
        let cwd = std::env::current_dir().unwrap();
        let start = |text: &str| browse_start(text, &cwd);
        assert_eq!(start("page.pdf"), (cwd.clone(), Some("page.pdf".into())));
        assert_eq!(
            start("src/page.pdf"),
            (cwd.join("src"), Some("page.pdf".into()))
        );
        assert_eq!(start("src"), (cwd.join("src"), None));
        assert_eq!(start(""), (cwd.clone(), None));
        assert_eq!(
            start("nowhere/page.pdf"),
            (cwd.clone(), Some("page.pdf".into()))
        );
    }

    #[test]
    fn a_relative_output_is_checked_against_the_current_directory() {
        use egui_kittest::kittest::Queryable;
        for (output, says) in [
            ("src/widget", "src/widget is a directory."),
            (
                "src/widget/print_setup.rs",
                "print_setup.rs already exists.",
            ),
        ] {
            let mut h = dialog(Path::new(output));
            press(&mut h, "Print");
            h.get_by_label_contains(says);
            assert!(h.state().1.is_none(), "{output}");
        }
    }

    /// The page's layout has the style's 9 px margin
    /// (`PM_LayoutLeftMargin`, qcommonstyle.cpp:4735-4747; the .ui sets none
    /// for `copiesTab`) inside the pane's 2 px inset.
    #[test]
    fn the_options_page_is_inset_by_the_layout_margin() {
        use egui_kittest::kittest::Queryable;
        let mut options = PrintOptions::default();
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .with_size(vec2(520.0, 240.0))
            .with_pixels_per_point(1.0)
            .build_ui(move |ui| {
                options.ui(ui);
            });
        h.run();
        let pane_left = h.ctx.content_rect().left() + 8.0;
        let label = h.get_by_label("Print range").rect().left();
        assert_eq!(label - pane_left, 2.0 + 9.0);
    }

    fn shows(h: &egui_kittest::Harness<'static, Dialog>, label: &str) -> bool {
        use egui_kittest::kittest::Queryable;
        h.query_all_by_label(label).next().is_some()
    }

    /// `_q_collapseOrExpandDialog` (qprintdialog_unix.cpp): "Options >>" shows
    /// qprintsettingsoutput.ui's "Copies" tab, and "Options <<" hides it.
    #[test]
    fn the_options_button_shows_and_hides_the_copies_tab() {
        let mut h = dialog(&temp("options"));
        assert!(!shows(&h, "Copies:") && !shows(&h, "Reverse"));
        press(&mut h, "Options >>");
        for label in [
            "Copies",
            "Print range",
            "Print all",
            "Pages from",
            "Pages",
            "Page Set:",
            "Output Settings",
            "Copies:",
            "Collate",
            "Reverse",
        ] {
            assert!(shows(&h, label), "{label}");
        }
        press(&mut h, "Options <<");
        assert!(!shows(&h, "Reverse") && shows(&h, "Options >>"));
        assert!(h.state().1.is_none(), "the print dialog stays");
    }

    /// qprintsettingsoutput.ui's "Options" tab; `selectPrinter` leaves a PDF
    /// printer no side to bind.
    #[test]
    fn the_options_tab_offers_colour_but_no_second_side() {
        use egui::accesskit::Role;
        use egui_kittest::kittest::{NodeT, Queryable};
        let mut h = dialog(&temp("tabs"));
        press(&mut h, "Options >>");
        assert!(!shows(&h, "Grayscale"));
        h.get_by_role_and_label(Role::Tab, "Options").click();
        h.run();
        assert!(!shows(&h, "Copies:"));
        for label in ["Double Sided Printing", "Color Mode", "Color", "Grayscale"] {
            assert!(shows(&h, label), "{label}");
        }
        for (label, disabled) in [
            ("Off", false),
            ("Long side binding", true),
            ("Short side binding", true),
        ] {
            let node = h.get_by_role_and_label(Role::RadioButton, label);
            assert_eq!(node.accesskit_node().is_disabled(), disabled, "{label}");
        }
        h.get_by_role_and_label(Role::Tab, "Copies").click();
        h.run();
        assert!(shows(&h, "Copies:"));
    }

    /// qprintsettingsoutput.ui's connections, and `selectPrinter`: a PDF
    /// printer takes no page list.
    #[test]
    fn the_page_numbers_are_enabled_by_pages_from_alone() {
        use egui::accesskit::Role;
        use egui_kittest::kittest::{NodeT, Queryable};
        let mut h = dialog(&temp("range"));
        press(&mut h, "Options >>");
        let disabled = |h: &egui_kittest::Harness<'static, Dialog>, role, label| {
            h.get_by_role_and_label(role, label)
                .accesskit_node()
                .is_disabled()
        };
        assert!(disabled(&h, Role::RadioButton, "Pages"));
        assert!(disabled(&h, Role::SpinButton, "Pages from"));
        assert!(disabled(&h, Role::SpinButton, "to"));
        h.get_by_role_and_label(Role::RadioButton, "Pages from")
            .click();
        h.run();
        assert!(!disabled(&h, Role::SpinButton, "Pages from"));
        assert!(!disabled(&h, Role::SpinButton, "to"));
        assert!(!disabled(&h, Role::SpinButton, "Copies:"));
    }

    #[test]
    fn the_dialog_is_large_enough_for_its_widgets() {
        for (shown, tab) in [
            (false, OptionsTab::Copies),
            (true, OptionsTab::Copies),
            (true, OptionsTab::Options),
        ] {
            let mut setup = PrintSetup::new(a4(), None, None, PrintOptions::default());
            setup.options.tab = tab;
            setup.options.shown = shown;
            setup.options.widened = shown;
            let size = setup.size();
            let used = std::rc::Rc::new(std::cell::Cell::new(egui::Vec2::ZERO));
            let out = used.clone();
            let mut h = egui_kittest::Harness::builder()
                .with_accessibility_check(false)
                .with_size(vec2(900.0, 900.0))
                .build_ui(move |ui| {
                    crate::widget::palette::qwidget_defaults(ui);
                    let inner = size - egui::Vec2::splat(16.0);
                    let area = egui::Rect::from_min_size(ui.cursor().min, inner);
                    let child = egui::UiBuilder::new().max_rect(area);
                    ui.scope_builder(child, |ui| {
                        setup.ui(ui);
                        out.set(ui.min_rect().size() - inner);
                    });
                });
            h.run();
            let over = used.get();
            assert!(over.x <= 0.5 && over.y <= 0.5, "{shown}: over by {over}");
        }
    }

    /// qprintwidget.ui: the page settings are in the "Properties" button's
    /// dialog, not in the print dialog.
    #[test]
    fn the_page_settings_are_behind_the_properties_button() {
        let mut h = dialog(&temp("behind"));
        assert!(!shows(&h, "Landscape") && !shows(&h, "Page size:"));
        press(&mut h, "Properties");
        assert!(shows(&h, "Landscape") && shows(&h, "Page size:"));
        press(&mut h, "OK");
        assert!(!shows(&h, "Landscape"));
        assert!(h.state().1.is_none(), "the print dialog stays");
    }

    /// `QPrintPropertiesDialog` (qprintdialog_unix.cpp:310-352): "OK" keeps
    /// the settings, "Cancel" reverts to the ones kept last. Enter and Escape
    /// answer it, not the print dialog under it.
    #[test]
    fn the_properties_dialog_keeps_on_ok_and_reverts_on_cancel() {
        use egui_kittest::kittest::Queryable;
        for (answers, landscape) in [
            (&[Ok("OK")][..], true),
            (&[Ok("Cancel")], false),
            (&[Err(egui::Key::Enter)], true),
            (&[Err(egui::Key::Escape)], false),
            (&[Ok("OK"), Ok("Cancel")], true),
        ] {
            let mut h = dialog(&temp("properties"));
            for (n, answer) in answers.iter().enumerate() {
                press(&mut h, "Properties");
                let turn = if n == 0 { "Landscape" } else { "Portrait" };
                h.get_by_label(turn).click();
                h.run();
                match *answer {
                    Ok(button) => press(&mut h, button),
                    Err(key) => {
                        h.key_press(key);
                        h.run();
                    }
                }
                assert!(!shows(&h, "Landscape"), "{answers:?}");
                assert!(h.state().1.is_none(), "{answers:?}");
            }
            press(&mut h, "Print");
            let setup = h.state().1.as_ref().and_then(Option::as_ref);
            assert_eq!(
                setup.map(|s| s.layout.landscape),
                Some(landscape),
                "{answers:?}"
            );
        }
    }

    /// `QPageSetupWidget::setPrinter` shows a layout in points in the locale's
    /// unit, and the printer takes it only once the properties dialog exists.
    #[test]
    fn the_layout_changes_unit_only_once_properties_are_opened() {
        for opened in [false, true] {
            let mut h = dialog(&temp("unit"));
            if opened {
                press(&mut h, "Properties");
                press(&mut h, "Cancel");
            }
            press(&mut h, "Print");
            let setup = h
                .state()
                .1
                .as_ref()
                .and_then(Option::as_ref)
                .expect("accepted");
            let unit = if opened {
                PageUnit::system()
            } else {
                PageUnit::Point
            };
            assert_eq!(setup.layout.unit, unit, "opened {opened}");
        }
    }

    /// `QPagePreview::paintEvent`: where an offscreen `QPrintPropertiesDialog`
    /// draws an A4 page and its dotted margins in a 193x216 preview.
    #[test]
    fn the_preview_places_the_page_and_its_margins_as_qpagepreview() {
        let mut layout = a4();
        layout.set_unit(PageUnit::Inch);
        let portrait = PagePreview {
            page: [24, 5, 145, 206],
            margins: [26, 7, 140, 201],
        };
        assert_eq!(layout.preview([193, 216]), portrait);
        layout.set_landscape(true);
        layout.margins = [1.0, 0.5, 0.25, 0.75];
        let landscape = PagePreview {
            page: [5, 43, 183, 129],
            margins: [21, 51, 162, 108],
        };
        assert_eq!(layout.preview([193, 216]), landscape);
    }

    /// qpagesetupwidget.ui: the preview stands beside "Orientation" and
    /// "Margins".
    #[test]
    fn the_properties_dialog_draws_the_preview_beside_its_fields() {
        use egui_kittest::kittest::Queryable;
        let mut h = dialog(&temp("preview"));
        press(&mut h, "Properties");
        let preview = h.get_by_label("Page preview").rect();
        let orientation = h.get_by_label("Landscape").rect();
        let margins = h.get_by_label_contains("bottom margin").rect();
        assert!(preview.left() > orientation.right() && preview.left() > margins.right());
        assert!(preview.top() <= orientation.top() && preview.bottom() >= margins.bottom());
    }

    /// `updateWidget`: only a native printer takes several pages per sheet.
    #[test]
    fn a_pdf_printer_leaves_the_pages_per_sheet_disabled() {
        use egui::accesskit::Role;
        use egui_kittest::kittest::{NodeT, Queryable};
        let mut h = dialog(&temp("sheet"));
        press(&mut h, "Properties");
        let margins = h.get_by_label_contains("bottom margin").rect();
        assert!(h.get_by_label("Page Layout").rect().top() > margins.bottom());
        for (label, value) in [
            ("Pages per sheet:", "1 (1x1)"),
            ("Page order:", "Left to Right, Top to Bottom"),
        ] {
            let combo = h.get_by_role_and_label(Role::ComboBox, label);
            assert!(combo.accesskit_node().is_disabled(), "{label}");
            assert_eq!(combo.accesskit_node().value().as_deref(), Some(value));
        }
    }

    #[test]
    fn the_properties_dialog_is_large_enough_for_its_widgets() {
        let used = std::rc::Rc::new(std::cell::Cell::new(egui::Vec2::ZERO));
        let out = used.clone();
        let mut layout = a4();
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .with_size(vec2(900.0, 900.0))
            .build_ui(move |ui| {
                crate::widget::palette::qwidget_defaults(ui);
                let inner = PROPERTIES_SIZE - egui::Vec2::splat(16.0);
                let area = egui::Rect::from_min_size(ui.cursor().min, inner);
                let child = egui::UiBuilder::new().max_rect(area);
                ui.scope_builder(child, |ui| {
                    layout.ui(ui);
                    // The button row under the page.
                    ui.add_space(ui.spacing().item_spacing.y);
                    let _ = push_button(ui, "OK", None, false, true);
                    out.set(ui.min_rect().size() - inner);
                });
            });
        h.run();
        let over = used.get();
        assert!(over.x <= 0.5 && over.y <= 0.5, "over by {over}");
        // The top and bottom margins stand between the left and right ones.
        use egui_kittest::kittest::Queryable;
        let [top, left, right, bottom] =
            ["top margin", "left margin", "right margin", "bottom margin"].map(|name| {
                h.get_by_role_and_label(egui::accesskit::Role::SpinButton, name)
                    .rect()
            });
        assert!(left.right() < top.left() && top.right() < right.left());
        assert_eq!(left.top(), right.top());
        assert!((top.center().x - bottom.center().x).abs() <= 1.0);
        let between = (left.left() + right.right()) / 2.0;
        assert!((top.center().x - between).abs() <= 30.0, "{top} {between}");
    }
}
