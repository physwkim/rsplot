//! The dialog silx `PrintPreviewDialog.setup` opens: a unix `QPrintDialog`,
//! limited to what rsplot acts on. Its printer is "Print to File (PDF)"
//! (qprintdialog_unix.cpp:1117, 1171-1172), and the page settings are
//! `QPageSetupWidget`'s (qpagesetupwidget.ui), which Qt puts behind the
//! printer's "Properties" button.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use egui::vec2;

use crate::widget::detached::{DetachedWindow, show_modal_detached};
use crate::widget::form::{self, LineEditSpec, SpinSpec, spin_box_by};
use crate::widget::icons::push_button;
use crate::widget::palette::FusionEnabled;
use crate::widget::print_dialog::{enter_presses_default, escape_rejects};
use crate::widget::print_preview::PagePreset;

/// `QDialog` size of the dialog's two parts.
const SIZE: egui::Vec2 = vec2(400.0, 600.0);
/// `QComboBox::maxVisibleItems`.
const VISIBLE_ENTRIES: f32 = 10.0;
/// qpagelayout.cpp:176: a PDF printer's default margin, in points.
const DEFAULT_MARGIN: f64 = 10.0;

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

/// The printer's `QPageLayout`.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) struct PageLayout {
    paper: Paper,
    landscape: bool,
    unit: PageUnit,
    /// Left, top, right and bottom, in `unit`; so is `max`.
    margins: [f64; 4],
    max: [f64; 4],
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

    /// `QPageLayout::setPageSize`: the margins are clamped to the new page. A
    /// size without area is none.
    fn set_paper(&mut self, paper: Paper) {
        let (w, h) = paper.points();
        if w == 0 || h == 0 {
            return;
        }
        self.paper = paper;
        let [w, h] = self.full();
        self.max = [w, h, w, h];
        for (margin, max) in self.margins.iter_mut().zip(self.max) {
            *margin = margin.min(max).max(0.0);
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
        ui.label("Orientation");
        let mut landscape = self.landscape;
        form::group(ui, |ui| {
            ui.radio_value(&mut landscape, false, "Portrait");
            ui.radio_value(&mut landscape, true, "Landscape");
        });
        self.set_landscape(landscape);
        ui.label("Margins");
        form::group(ui, |ui| self.margins_ui(ui));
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
            let caption = ui.id().with(name);
            let at = egui::Rect::from_min_size(ui.cursor().min, egui::Vec2::ZERO);
            ui.interact(at, caption, egui::Sense::hover())
                .widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, name));
            let mut value = self.margins[k];
            let max = self.max[k];
            let spin = ui.horizontal(|ui| dimension(ui, &mut value, max, unit, (caption, name)));
            if spin.inner.changed() {
                self.margins[k] = value;
            }
        };
        egui::Grid::new("print_setup_margins").show(ui, |ui| {
            ui.label("");
            field(ui, 1, "top margin");
            ui.end_row();
            field(ui, 0, "left margin");
            ui.label("");
            field(ui, 2, "right margin");
            ui.end_row();
            ui.label("");
            field(ui, 3, "bottom margin");
            ui.end_row();
        });
    }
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

/// The PDF file named by `text`, a relative name being under `home`
/// (qprintdialog_unix.cpp `setupPrinter`); none for an empty name.
fn output_path(text: &str, home: &Path) -> Option<PathBuf> {
    if text.trim().is_empty() {
        return None;
    }
    let path = home.join(text);
    if is_pdf(&path) {
        return Some(path);
    }
    let mut name = OsString::from(path);
    name.push(".pdf");
    Some(name.into())
}

/// Whether `path` names a PDF file.
pub(crate) fn is_pdf(path: &Path) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("pdf"))
}

/// What the dialog hands the printer on "Print".
pub(crate) struct PrinterSetup {
    pub layout: PageLayout,
    pub output: Option<PathBuf>,
    /// The "Keep aspect" the selected items are to take, if it was changed.
    pub keep_ratio: Option<bool>,
}

/// The open dialog, editing a copy of the printer's state.
pub(crate) struct PrintSetup {
    layout: PageLayout,
    output: String,
    /// The selected items' keep-aspect flag; `None` without a selection.
    selected: Option<bool>,
    keep_ratio: Option<bool>,
    win: DetachedWindow,
}

impl PrintSetup {
    pub(crate) fn new(
        mut layout: PageLayout,
        output: Option<&Path>,
        selected: Option<bool>,
    ) -> Self {
        // `setPrinter` shows a layout in points in the locale's unit.
        if layout.unit == PageUnit::Point {
            layout.set_unit(PageUnit::system());
        }
        let output = match output.filter(|path| is_pdf(path)) {
            Some(path) => path.to_owned(),
            None => default_output(&std::env::current_dir().unwrap_or_default(), &home_dir()),
        };
        Self {
            layout,
            output: output.display().to_string(),
            selected,
            keep_ratio: None,
            win: DetachedWindow::new(egui::Id::new("rsplot_print_setup"), SIZE),
        }
    }

    /// Show the modal dialog: `Some(Some(_))` once "Print" accepts it,
    /// `Some(None)` once it is rejected.
    pub(crate) fn show(&mut self, ctx: &egui::Context) -> Option<Option<PrinterSetup>> {
        let pos = self.win.position(ctx);
        let (id, size) = (self.win.id(), self.win.size());
        let mut accepted = None;
        let signals = show_modal_detached(ctx, id, "Print", size, pos, |ui| {
            accepted = self.ui(ui);
        });
        let mut open = true;
        self.win.apply_signals(&signals, &mut open);
        match accepted {
            Some(true) => Some(Some(PrinterSetup {
                layout: self.layout,
                output: output_path(&self.output, &home_dir()),
                keep_ratio: self.keep_ratio,
            })),
            None if open => None,
            _ => Some(None),
        }
    }

    /// `Some(true)` for "Print", `Some(false)` for "Cancel" or Escape.
    fn ui(&mut self, ui: &mut egui::Ui) -> Option<bool> {
        let reject = escape_rejects(ui);
        let mut accept = enter_presses_default(ui);
        ui.label("Printer");
        form::group(ui, |ui| accept |= self.printer_ui(ui));
        self.layout.ui(ui);
        // rsplot only: the flag silx's `PrintGeometryDialog` gives a new item.
        let mut keep = self.keep_ratio.or(self.selected).unwrap_or(true);
        let checkbox = egui::Checkbox::new(&mut keep, "Keep aspect");
        if ui
            .fusion_enabled(self.selected.is_some(), checkbox)
            .changed()
        {
            self.keep_ratio = Some(keep);
        }
        let mut cancel = false;
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
            cancel = push_button(ui, "Cancel", None, false, false).clicked();
            accept |= push_button(ui, "Print", None, false, true).clicked();
        });
        if reject || cancel {
            Some(false)
        } else {
            accept.then_some(true)
        }
    }

    /// `QPrintDialog`'s printer box; whether Enter ended the file name.
    fn printer_ui(&mut self, ui: &mut egui::Ui) -> bool {
        ui.horizontal(|ui| {
            let caption = ui.label("Name:").id;
            egui::ComboBox::from_id_salt("print_setup_printer")
                .selected_text("Print to File (PDF)")
                .width(ui.available_width())
                .show_ui(ui, |ui| {
                    let _ = ui.selectable_label(true, "Print to File (PDF)");
                })
                .response
                .labelled_by(caption);
        });
        for (name, value) in [("Location:", "Local file"), ("Type:", "Write PDF file")] {
            ui.horizontal(|ui| {
                ui.label(name);
                ui.label(value);
            });
        }
        ui.horizontal(|ui| {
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
            if ui.button("...").clicked() {
                self.browse();
            }
            entered
        })
        .inner
    }

    /// The "..." button's "Print To File ..." file dialog.
    fn browse(&mut self) {
        let current = home_dir().join(&self.output);
        let mut dialog = rfd::FileDialog::new().set_title("Print To File ...");
        if let Some(dir) = current.parent() {
            dialog = dialog.set_directory(dir);
        }
        if let Some(name) = current.file_name() {
            dialog = dialog.set_file_name(name.to_string_lossy());
        }
        if let Some(path) = dialog.save_file() {
            self.output = path.display().to_string();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        assert_eq!(named("a.pdf"), Some("/home/u/a.pdf".into()));
        assert_eq!(named("/tmp/a.v2"), Some("/tmp/a.v2.pdf".into()));
        assert_eq!(named(" "), None);
    }
}
