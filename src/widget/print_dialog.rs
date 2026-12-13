//! Printer-selection dialog for the toolbar Print action.
//!
//! silx's `PrintAction` opens Qt's `QPrintDialog`, where the user picks a
//! system printer (or "Print to File"). [`PrintDialog`] is the rsplot
//! analogue: a small window listing the system printers with the default
//! preselected, a Print button, and a "Save to file…" button that diverts to
//! the figure save dialog (format choice — PNG/JPEG/TIFF/PDF/… — happens in
//! that dialog's file-type filters).
//!
//! The dialog only *signals* the choice via [`PrintDialogAction`]; the owning
//! [`PlotWidget`](crate::PlotWidget) performs the print / save (the same
//! single-owner pattern as the plot context menu and the colorbar drag).

#[cfg(not(target_arch = "wasm32"))]
use crate::widget::detached::exec_message_box;
use crate::widget::detached::{Modal, blocked_by_modal, show_modal_detached};
use crate::widget::form::{DoubleValidator, LineEditSpec, committed_line_edit, float_edit_value};
#[cfg(not(target_arch = "wasm32"))]
use crate::widget::icons;
use crate::widget::palette::FusionEnabled;
use egui::{Rect, pos2, vec2};

/// Units of a [`PrintGeometry`] (silx `units`: "page", "inch"/"inches",
/// "cm"/"centimeters"; anything else is page units).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum PrintUnits {
    /// Fractions of the printable page (silx default).
    #[default]
    Page,
    /// Inches, converted through the printer dpi.
    Inch,
    /// Centimeters, converted through the printer dpi.
    Cm,
}

/// Where and how large the plot lands on the page (silx
/// `PrintPreviewToolButton._printGeometry`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PrintGeometry {
    /// Left offset, in [`Self::units`].
    pub x_offset: f32,
    /// Top offset, in [`Self::units`].
    pub y_offset: f32,
    /// Requested width; `None` (or 0) takes all the room left of the offset.
    pub width: Option<f32>,
    /// Requested height; `None` (or 0) takes all the room below the offset.
    pub height: Option<f32>,
    /// Unit of the four values above.
    pub units: PrintUnits,
    /// Keep the plot's aspect ratio instead of filling the requested box.
    pub keep_aspect_ratio: bool,
}

impl Default for PrintGeometry {
    /// silx's initial `_printGeometry`: offsets 0.1, size 0.9, page units,
    /// aspect ratio kept.
    fn default() -> Self {
        Self {
            x_offset: 0.1,
            y_offset: 0.1,
            width: Some(0.9),
            height: Some(0.9),
            units: PrintUnits::Page,
            keep_aspect_ratio: true,
        }
    }
}

/// The page rectangle (dots) the plot is drawn into (silx
/// `PrintPreviewToolButton._getViewBox`). `dpi` is the printer's logical
/// (x, y) dpi, `page` its printable (width, height) in dots and `aspect` the
/// plot's height / width. Errs, with silx's message, when the requested size
/// does not fit after the offset (0.1 dot tolerance).
pub fn print_view_box(
    geometry: &PrintGeometry,
    dpi: (f32, f32),
    page: (f32, f32),
    aspect: f32,
) -> Result<Rect, String> {
    let (dpix, dpiy) = dpi;
    let (page_w, page_h) = page;
    let (x_offset, y_offset, width, height) = match geometry.units {
        PrintUnits::Inch => (
            geometry.x_offset * dpix,
            geometry.y_offset * dpiy,
            geometry.width.map(|w| w * dpix),
            geometry.height.map(|h| h * dpiy),
        ),
        PrintUnits::Cm => (
            geometry.x_offset / 2.54 * dpix,
            geometry.y_offset / 2.54 * dpiy,
            geometry.width.map(|w| w / 2.54 * dpix),
            geometry.height.map(|h| h / 2.54 * dpiy),
        ),
        PrintUnits::Page => (
            page_w * geometry.x_offset,
            page_h * geometry.y_offset,
            geometry.width.map(|w| page_w * w),
            geometry.height.map(|h| page_h * h),
        ),
    };
    let avail_w = page_w - x_offset;
    let avail_h = page_h - y_offset;
    if let Some(w) = width
        && avail_w + 0.1 < w
    {
        return Err(format!(
            "Available width  {avail_w:.6} is less than requested width {w:.6}"
        ));
    }
    if let Some(h) = height
        && avail_h + 0.1 < h
    {
        return Err(format!(
            "Available height  {avail_h:.6} is less than requested height {h:.6}"
        ));
    }
    // Python `width or available`: a zero size counts as unset.
    let width = width.filter(|&w| w != 0.0).unwrap_or(avail_w);
    let height = height.filter(|&h| h != 0.0).unwrap_or(avail_h);
    let (body_w, body_h) = if geometry.keep_aspect_ratio {
        let body_w = width;
        let body_h = body_w * aspect;
        if body_h > avail_h {
            (avail_h / aspect, avail_h)
        } else {
            (body_w, body_h)
        }
    } else {
        (width, height)
    };
    Ok(Rect::from_min_size(
        pos2(x_offset, y_offset),
        vec2(body_w, body_h),
    ))
}

/// What the user chose in the print dialog this frame. The owner acts on it;
/// the dialog never prints or saves itself.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PrintDialogAction {
    /// Print the figure to the named system printer.
    Print {
        /// The chosen printer's system name.
        printer: String,
    },
    /// Open the figure save dialog instead (QPrintDialog's "Print to File").
    /// Absent on wasm32, which has no file dialog.
    #[cfg(not(target_arch = "wasm32"))]
    SaveToFile,
}

/// `QDialog::keyPressEvent`: Escape rejects a dialog, unless a popup menu,
/// which takes the key first, is open. Ask with a `Ui` of the dialog's own,
/// before drawing the contents.
pub(crate) fn escape_rejects(ui: &egui::Ui) -> bool {
    !blocked_by_modal(ui)
        && !egui::Popup::is_any_open(ui.ctx())
        && ui.input_mut(|i| {
            i.modifiers.is_none() && i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)
        })
}

/// `QDialog::keyPressEvent`: Enter or Return presses the default button,
/// unless a focused widget or a popup menu takes the key first.
pub(crate) fn enter_presses_default(ui: &egui::Ui) -> bool {
    !blocked_by_modal(ui)
        && !egui::Popup::is_any_open(ui.ctx())
        && ui.memory(|m| m.focused()).is_none()
        && ui.input_mut(|i| {
            i.modifiers.is_none() && i.consume_key(egui::Modifiers::NONE, egui::Key::Enter)
        })
}

/// The index the printer combo preselects: the system default when present,
/// else the first printer, clamped to the list (0 for an empty list).
pub fn preselected_printer_index(count: usize, default_index: Option<usize>) -> usize {
    default_index
        .filter(|&i| i < count)
        .unwrap_or(0)
        .min(count.saturating_sub(1))
}

/// Printer-selection dialog state (see the module docs). Owned by
/// [`PlotWidget`](crate::PlotWidget); opened by the toolbar Print button via
/// [`Self::open_with_system_printers`].
pub struct PrintDialog {
    /// Held while the dialog is open.
    modal: Option<Modal>,
    title: String,
    /// System printer names captured when the dialog opened (a native
    /// enumeration; not refreshed per frame).
    printer_names: Vec<String>,
    /// Index into [`Self::printer_names`] of the combo selection.
    selected: usize,
    win: crate::widget::detached::DetachedWindow,
}

impl Default for PrintDialog {
    fn default() -> Self {
        Self::new()
    }
}

impl PrintDialog {
    /// A closed dialog with no printers captured, titled "Print Plot"
    /// (silx `PrintAction`).
    pub fn new() -> Self {
        Self::with_title("Print Plot")
    }

    /// [`Self::new`] under another window title.
    pub fn with_title(title: impl Into<String>) -> Self {
        Self {
            modal: None,
            title: title.into(),
            printer_names: Vec::new(),
            selected: 0,
            win: crate::widget::detached::DetachedWindow::new(
                egui::Id::unique("rsplot_print_dialog"),
                vec2(300.0, 110.0),
            ),
        }
    }

    /// Whether the dialog is currently open.
    pub fn is_open(&self) -> bool {
        self.modal.is_some()
    }

    /// Open the dialog over the given printer list, preselecting
    /// `default_index` (the system default) when valid. The list may be empty;
    /// the dialog then disables Print and only offers "Save to file…".
    pub fn open_with(&mut self, printer_names: Vec<String>, default_index: Option<usize>) {
        self.selected = preselected_printer_index(printer_names.len(), default_index);
        self.printer_names = printer_names;
        self.modal.get_or_insert_with(Modal::open);
    }

    /// Open the dialog over the live system printer list (`lpstat` enumeration,
    /// untestable shim — the list/selection logic it feeds is [`Self::open_with`]).
    pub fn open_with_system_printers(&mut self) {
        let names = crate::print_cli::system_printers();
        let default =
            crate::print_cli::default_printer().and_then(|d| names.iter().position(|n| *n == d));
        self.open_with(names, default);
    }

    /// Render the dialog (when open) and report the user's choice this frame.
    /// Print and "Save to file…" both close the dialog; so do Cancel and the
    /// window close button.
    pub fn show(&mut self, ctx: &egui::Context) -> Option<PrintDialogAction> {
        let modal = self.modal.as_ref()?.id();
        let mut action = None;
        let mut open = true;
        let pos = self.win.position(ctx);
        let id = self.win.id();
        let size = self.win.size();

        let title = self.title.clone();
        let signals = show_modal_detached(ctx, modal, id, &title, size, pos, |ui| {
            crate::widget::palette::qwidget_defaults(ui);
            if escape_rejects(ui) {
                open = false;
            }
            let enter = enter_presses_default(ui);
            ui.horizontal(|ui| {
                crate::widget::form::label(ui, 60.0, "Printer:");
                if self.printer_names.is_empty() {
                    ui.label("No printers found");
                } else {
                    let current = self
                        .printer_names
                        .get(self.selected)
                        .cloned()
                        .unwrap_or_default();
                    egui::ComboBox::from_id_salt("print_dialog_printer")
                        .selected_text(current)
                        .width(ui.available_width())
                        .show_ui(ui, |ui| {
                            for (i, name) in self.printer_names.iter().enumerate() {
                                ui.selectable_value(&mut self.selected, i, name);
                            }
                        });
                }
            });

            ui.separator();

            ui.horizontal(|ui| {
                let can_print = !self.printer_names.is_empty();
                let print = ui.fusion_enabled(can_print, egui::Button::new("Print"));
                if (print.clicked() || enter)
                    && let Some(name) = self.printer_names.get(self.selected)
                {
                    action = Some(PrintDialogAction::Print {
                        printer: name.clone(),
                    });
                }
                #[cfg(not(target_arch = "wasm32"))]
                if ui
                    .button("Save to file…")
                    .on_hover_text("Save the figure as PNG / JPEG / TIFF / PDF / … instead")
                    .clicked()
                {
                    action = Some(PrintDialogAction::SaveToFile);
                }
                if ui.button("Cancel").clicked() {
                    action = None;
                    open = false;
                }
            });
        });

        self.win.apply_signals(&signals, &mut open);
        if action.is_some() || !open {
            self.modal = None;
        }
        action
    }
}

/// What the user chose in the geometry dialog (silx `QDialog.exec` result
/// plus `getPrintGeometry`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PrintGeometryAction {
    /// "Accept": the geometry the fields hold.
    Accept(PrintGeometry),
    /// "Dismiss" or the window close button.
    Dismiss,
}

/// silx `PrintGeometryDialog`: units, offsets, size and the aspect-ratio
/// check box, with Accept / Dismiss. The dialog only reports the choice; the
/// owner validates and stores the geometry (silx `_setPrintConfiguration`).
pub struct PrintGeometryDialog {
    /// Held while the dialog is open.
    modal: Option<Modal>,
    /// Counts [`Self::set_print_geometry`]: a field's editing state is keyed on
    /// it, so text typed before does not commit over the new geometry.
    set_count: u64,
    units: PrintUnits,
    x_offset: String,
    y_offset: String,
    width: String,
    height: String,
    keep_aspect_ratio: bool,
    win: crate::widget::detached::DetachedWindow,
}

impl Default for PrintGeometryDialog {
    fn default() -> Self {
        Self::new()
    }
}

/// Python's `"%s" % float(v)`, from the shortest digits that read back as `v`.
fn float_text(v: f32) -> String {
    let shortest = v.to_string().parse().expect("a printed float parses");
    crate::widget::stats_widget::python_repr_float(shortest)
}

impl PrintGeometryDialog {
    /// A closed dialog holding silx's default geometry.
    pub fn new() -> Self {
        let mut dlg = Self {
            modal: None,
            set_count: 0,
            units: PrintUnits::Page,
            x_offset: String::new(),
            y_offset: String::new(),
            width: String::new(),
            height: String::new(),
            keep_aspect_ratio: true,
            win: crate::widget::detached::DetachedWindow::new(
                egui::Id::unique("rsplot_print_geometry_dialog"),
                vec2(300.0, 150.0),
            ),
        };
        dlg.set_print_geometry(&PrintGeometry::default());
        dlg
    }

    /// Whether the dialog is open.
    pub fn is_open(&self) -> bool {
        self.modal.is_some()
    }

    /// Open the dialog on `geometry` (silx `setPrintGeometry` then `exec`).
    pub fn open_with(&mut self, geometry: &PrintGeometry) {
        self.set_print_geometry(geometry);
        self.modal.get_or_insert_with(Modal::open);
    }

    /// silx `setPrintGeometry`; a missing width or height shows 0.0.
    pub fn set_print_geometry(&mut self, g: &PrintGeometry) {
        self.set_count += 1;
        self.units = g.units;
        self.x_offset = float_text(g.x_offset);
        self.y_offset = float_text(g.y_offset);
        self.width = float_text(g.width.unwrap_or(0.0));
        self.height = float_text(g.height.unwrap_or(0.0));
        self.keep_aspect_ratio = g.keep_aspect_ratio;
    }

    /// silx `getPrintGeometry`: the width and height are always set.
    pub fn print_geometry(&mut self) -> PrintGeometry {
        PrintGeometry {
            x_offset: float_edit_value(&mut self.x_offset) as f32,
            y_offset: float_edit_value(&mut self.y_offset) as f32,
            width: Some(float_edit_value(&mut self.width) as f32),
            height: Some(float_edit_value(&mut self.height) as f32),
            units: self.units,
            keep_aspect_ratio: self.keep_aspect_ratio,
        }
    }

    /// The dialog's fields and buttons; the choice made this frame.
    fn ui(&mut self, ui: &mut egui::Ui) -> Option<PrintGeometryAction> {
        crate::widget::palette::qwidget_defaults(ui);
        let rejected = escape_rejects(ui);
        ui.vertical_centered(|ui| ui.label("Units"));
        ui.horizontal(|ui| {
            ui.radio_value(&mut self.units, PrintUnits::Page, "Page");
            ui.radio_value(&mut self.units, PrintUnits::Inch, "Inches");
            ui.radio_value(&mut self.units, PrintUnits::Cm, "Centimeters");
        });
        egui::Grid::new("print_geometry_fields").show(ui, |ui| {
            for row in [
                [
                    ("X Offset:", &mut self.x_offset),
                    ("Y Offset:", &mut self.y_offset),
                ],
                [("Width:", &mut self.width), ("Height:", &mut self.height)],
            ] {
                for (label, text) in row {
                    ui.label(label);
                    // silx `FloatEdit`, unbounded (PrintGeometryDialog.py:73-95).
                    let id = ui.make_persistent_id((label, self.set_count));
                    let spec = LineEditSpec::FLOAT_EDIT.at_size_hint(ui);
                    let validator = DoubleValidator::UNBOUNDED;
                    if let (_, Some((typed, _))) =
                        committed_line_edit(ui, id, text, &validator, spec)
                    {
                        *text = typed;
                    }
                }
                ui.end_row();
            }
        });
        ui.checkbox(&mut self.keep_aspect_ratio, "Keep screen aspect ratio");
        let mut action = rejected.then_some(PrintGeometryAction::Dismiss);
        ui.horizontal(|ui| {
            if ui.button("Accept").clicked() {
                action = Some(PrintGeometryAction::Accept(self.print_geometry()));
            }
            if ui.button("Dismiss").clicked() {
                action = Some(PrintGeometryAction::Dismiss);
            }
        });
        action
    }

    /// Render the dialog (when open) and report the choice this frame.
    /// Accept, Dismiss and the window close button all close it.
    pub fn show(&mut self, ctx: &egui::Context) -> Option<PrintGeometryAction> {
        let modal = self.modal.as_ref()?.id();
        let mut action = None;
        let pos = self.win.position(ctx);
        let id = self.win.id();
        let size = self.win.size();
        let title = "Set print size preferences";
        let signals =
            show_modal_detached(ctx, modal, id, title, size, pos, |ui| action = self.ui(ui));
        let mut open = true;
        self.win.apply_signals(&signals, &mut open);
        if !open && action.is_none() {
            action = Some(PrintGeometryAction::Dismiss);
        }
        if action.is_some() {
            self.modal = None;
        }
        action
    }
}

#[cfg(not(target_arch = "wasm32"))]
const INVALID_PRINT_SIZE: &str = "Invalid print size";
/// rsplot only: silx's `saveGraph` has no failure path.
#[cfg(not(target_arch = "wasm32"))]
const GRAB_FAILED: &str = "Unable to grab the plot";

/// A print preview several tool buttons feed (silx
/// `SingletonPrintPreviewDialog`).
pub type SharedPrintPreview = std::rc::Rc<std::cell::RefCell<crate::PrintPreview>>;

#[cfg(not(target_arch = "wasm32"))]
thread_local! {
    static SINGLETON_PREVIEW: SharedPrintPreview = SharedPrintPreview::default();
}

/// silx `PrintPreviewToolButton`: a menu with "Print geometry" (opens the
/// [`PrintGeometryDialog`]) and "Print preview" (sends the plot to the
/// preview). [`Self::singleton`] is silx `SingletonPrintPreviewToolButton`:
/// every such button feeds one shared preview.
///
/// The page is the preview's own; silx's `ensurePrinterIsSet` (a Qt printer
/// chooser) is not run, the preview's Setup button opens that dialog.
#[cfg(not(target_arch = "wasm32"))]
pub struct PrintPreviewToolButton {
    preview: SharedPrintPreview,
    geometry: PrintGeometry,
    geometry_dialog: PrintGeometryDialog,
    title: Option<String>,
    comment: Option<(String, crate::CommentPosition)>,
    /// The "Invalid print size" message box, while shown.
    warning: Option<(&'static str, String, Modal)>,
}

#[cfg(not(target_arch = "wasm32"))]
impl Default for PrintPreviewToolButton {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl PrintPreviewToolButton {
    /// A button with its own preview.
    pub fn new() -> Self {
        Self::with_preview(SharedPrintPreview::default())
    }

    /// A button feeding the preview shared by all singleton buttons.
    pub fn singleton() -> Self {
        Self::with_preview(SINGLETON_PREVIEW.with(SharedPrintPreview::clone))
    }

    fn with_preview(preview: SharedPrintPreview) -> Self {
        Self {
            preview,
            geometry: PrintGeometry::default(),
            geometry_dialog: PrintGeometryDialog::new(),
            title: None,
            comment: None,
            warning: None,
        }
    }

    /// The preview this button sends to.
    pub fn preview(&self) -> &SharedPrintPreview {
        &self.preview
    }

    /// The geometry the plot is placed with (silx `_printGeometry`).
    pub fn print_geometry(&self) -> &PrintGeometry {
        &self.geometry
    }

    /// silx `getTitle`: the title printed above the plot.
    pub fn set_title(&mut self, title: Option<String>) {
        self.title = title;
    }

    /// silx `getCommentAndPosition`: the legend printed below the plot.
    pub fn set_comment(&mut self, comment: Option<(String, crate::CommentPosition)>) {
        self.comment = comment;
    }

    /// The text of the "Invalid print size" message box, while it is shown.
    pub fn warning(&self) -> Option<&str> {
        self.warning.as_ref().map(|(_, text, _)| text.as_str())
    }

    /// The title of the message box [`Self::warning`] is shown in.
    pub fn warning_title(&self) -> Option<&'static str> {
        self.warning.as_ref().map(|(title, ..)| *title)
    }

    /// The tail of silx `_setPrintConfiguration`: keep `geometry` only when
    /// the page fits it, else show the "Invalid print size" warning.
    pub fn apply_print_geometry(&mut self, geometry: PrintGeometry) {
        let checked = self.preview.borrow().check_print_geometry(&geometry);
        match checked {
            Ok(()) => self.geometry = geometry,
            Err(e) => self.warn(INVALID_PRINT_SIZE, e),
        }
    }

    /// Open the message box titled `title`.
    fn warn(&mut self, title: &'static str, text: String) {
        self.warning = Some((title, text, Modal::open()));
    }

    /// silx `_plotToPrintPreview`: snapshot `plot`, add it to the preview in
    /// this button's geometry and show the preview. A geometry the page does
    /// not fit shows the warning instead.
    pub fn send_plot(&mut self, plot: &crate::widget::high_level::PlotWidget) {
        let (w, h, rgba) = match plot.grab_rgba(plot.snapshot_size()) {
            Ok(img) => img,
            Err(e) => {
                self.warn(GRAB_FAILED, format!("Unable to grab the plot: {e}"));
                return;
            }
        };
        let (comment, position) = self
            .comment
            .clone()
            .unwrap_or((String::new(), crate::CommentPosition::Center));
        let mut preview = self.preview.borrow_mut();
        let sent = preview.add_plot_image(
            rgba,
            w,
            h,
            (self.title.clone().unwrap_or_default(), comment, position),
            &self.geometry,
        );
        match sent {
            Ok(()) => preview.set_open(true),
            Err(e) => {
                drop(preview);
                self.warn(INVALID_PRINT_SIZE, e);
            }
        }
    }

    /// The button with its menu, and the dialogs it opens.
    pub fn ui(&mut self, ui: &mut egui::Ui, plot: &crate::widget::high_level::PlotWidget) {
        let mut send = false;
        let mut configure = false;
        // silx sets no tooltip; the name is for accessibility.
        let text = icons::ButtonText {
            name: "Print preview",
            tooltip: None,
        };
        let face = icons::popup_icon_button(ui, "document-print", false, true, text);
        egui::Popup::menu(&face).show(|ui| {
            configure = menu_entry(ui, "shape-rectangle", "Print geometry");
            send = menu_entry(ui, "document-print", "Print preview");
        });
        if configure {
            self.geometry_dialog.open_with(&self.geometry);
        }
        if send {
            self.send_plot(plot);
        }
        if let Some(PrintGeometryAction::Accept(g)) = self.geometry_dialog.show(ui.ctx()) {
            self.apply_print_geometry(g);
        }
        if let Some((title, text, modal)) = &self.warning {
            let mut open = true;
            let mut pressed = false;
            let window = egui::Window::new(*title)
                .open(&mut open)
                .collapsible(false)
                .show(ui.ctx(), |ui| {
                    crate::widget::palette::qwidget_defaults(ui);
                    pressed = escape_rejects(ui) || enter_presses_default(ui);
                    ui.label(text);
                    pressed |= ui.button("OK").clicked();
                });
            if let Some(window) = window {
                exec_message_box(ui.ctx(), modal.id(), &window.response);
            }
            if !open || pressed {
                self.warning = None;
            }
        }
        self.preview.borrow_mut().show(ui.ctx());
    }
}

/// A menu action with its icon, true when it is triggered. A `QMenu` shows no
/// action tool tips.
#[cfg(not(target_arch = "wasm32"))]
fn menu_entry(ui: &mut egui::Ui, icon: &'static str, text: &str) -> bool {
    ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(egui::Vec2::splat(16.0), egui::Sense::hover());
        icons::paint_icon(ui, rect, icon, icons::IconMode::Normal);
        let clicked = ui.button(text).clicked();
        if clicked {
            ui.close();
        }
        clicked
    })
    .inner
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::HeadlessRun;

    fn vb(g: PrintGeometry, page: (f32, f32), aspect: f32) -> Result<Rect, String> {
        print_view_box(&g, (100.0, 100.0), page, aspect)
    }

    #[test]
    fn view_box_default_geometry_keeps_the_plot_aspect() {
        // page 800x1000: offsets (80, 100), room 720x900; plot h/w = 0.5.
        let r = vb(PrintGeometry::default(), (800.0, 1000.0), 0.5).unwrap();
        assert_eq!(
            r,
            Rect::from_min_size(pos2(80.0, 100.0), vec2(720.0, 360.0))
        );
        // A tall plot (h/w = 4) is height-bound: 900 high, 225 wide.
        let r = vb(PrintGeometry::default(), (800.0, 1000.0), 4.0).unwrap();
        assert_eq!(
            r,
            Rect::from_min_size(pos2(80.0, 100.0), vec2(225.0, 900.0))
        );
    }

    #[test]
    fn view_box_inch_and_cm_go_through_the_printer_dpi() {
        let inch = PrintGeometry {
            x_offset: 1.0,
            y_offset: 2.0,
            width: Some(3.0),
            height: None,
            units: PrintUnits::Inch,
            keep_aspect_ratio: false,
        };
        let r = vb(inch, (800.0, 1000.0), 0.5).unwrap();
        assert_eq!(
            r,
            Rect::from_min_size(pos2(100.0, 200.0), vec2(300.0, 800.0))
        );
        let cm = PrintGeometry {
            x_offset: 2.54,
            y_offset: 2.54,
            width: Some(5.08),
            height: Some(2.54),
            units: PrintUnits::Cm,
            keep_aspect_ratio: false,
        };
        let r = vb(cm, (800.0, 1000.0), 0.5).unwrap();
        let want = Rect::from_min_size(pos2(100.0, 100.0), vec2(200.0, 100.0));
        assert!((r.min - want.min).length() < 1e-3 && (r.size() - want.size()).length() < 1e-3);
    }

    #[test]
    fn view_box_rejects_a_size_larger_than_the_room_left() {
        let g = PrintGeometry {
            width: Some(0.95),
            ..PrintGeometry::default()
        };
        assert_eq!(
            vb(g, (800.0, 1000.0), 0.5).unwrap_err(),
            "Available width  720.000000 is less than requested width 760.000000"
        );
        let g = PrintGeometry {
            height: Some(0.95),
            ..PrintGeometry::default()
        };
        assert_eq!(
            vb(g, (800.0, 1000.0), 0.5).unwrap_err(),
            "Available height  900.000000 is less than requested height 950.000000"
        );
        // Within the 0.1-dot tolerance the size is accepted.
        let g = PrintGeometry {
            width: Some(0.9 + 0.05 / 800.0),
            ..PrintGeometry::default()
        };
        assert!(vb(g, (800.0, 1000.0), 0.5).is_ok());
    }

    #[test]
    fn view_box_zero_or_missing_size_takes_the_room_left() {
        for w in [None, Some(0.0)] {
            let g = PrintGeometry {
                width: w,
                height: w,
                keep_aspect_ratio: false,
                ..PrintGeometry::default()
            };
            let r = vb(g, (800.0, 1000.0), 0.5).unwrap();
            assert_eq!(r.size(), vec2(720.0, 900.0));
        }
    }

    #[test]
    fn geometry_dialog_round_trips_and_reads_text_like_floatedit() {
        let mut d = PrintGeometryDialog::new();
        assert_eq!(d.print_geometry(), PrintGeometry::default());
        let g = PrintGeometry {
            x_offset: 1.5,
            y_offset: 2.0,
            width: Some(3.0),
            height: Some(4.25),
            units: PrintUnits::Cm,
            keep_aspect_ratio: false,
        };
        d.set_print_geometry(&g);
        assert_eq!(d.x_offset, "1.5");
        assert_eq!(d.y_offset, "2.0");
        assert_eq!(d.print_geometry(), g);
        d.width = "abc".into();
        assert_eq!(d.print_geometry().width, Some(0.0));
        assert_eq!(d.width, "0");
        // A missing size shows as 0.0, which print_view_box treats as unset.
        d.set_print_geometry(&PrintGeometry { width: None, ..g });
        assert_eq!(d.print_geometry().width, Some(0.0));
    }

    /// silx `FloatEdit.value` (FloatEdit.py:62-68) hands on what `float`
    /// reads, infinite or not a number included.
    #[test]
    fn set_print_geometry_shows_python_float_str() {
        // `"%s" % float(v)` in CPython.
        for (v, text) in [
            (0.0, "0.0"),
            (100.0, "100.0"),
            (0.1, "0.1"),
            (1e-4, "0.0001"),
            (1e-5, "1e-05"),
            (1.25e-7, "1.25e-07"),
            (1e15, "1000000000000000.0"),
            (1e16, "1e+16"),
            (-1.5e16, "-1.5e+16"),
            (f32::MAX, "3.4028235e+38"),
        ] {
            assert_eq!(float_text(v), text, "{v:?}");
        }
    }

    #[test]
    fn geometry_fields_read_inf_and_nan() {
        let mut d = PrintGeometryDialog::new();
        d.x_offset = "inf".into();
        d.y_offset = "-inf".into();
        d.width = "nan".into();
        d.height = "+Inf".into();
        let g = d.print_geometry();
        assert_eq!((g.x_offset, g.y_offset), (f32::INFINITY, f32::NEG_INFINITY));
        assert!(g.width.unwrap().is_nan());
        assert_eq!(g.height, Some(f32::INFINITY));
        assert_eq!((&*d.width, &*d.height), ("nan", "+Inf"));
        // `"%s" % float(v)`.
        d.set_print_geometry(&g);
        assert_eq!(
            [&*d.x_offset, &d.y_offset, &d.width, &d.height],
            ["inf", "-inf", "nan", "inf"]
        );
    }

    fn geometry_harness() -> egui_kittest::Harness<'static, PrintGeometryDialog> {
        let mut d = PrintGeometryDialog::new();
        d.open_with(&PrintGeometry::default());
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .build_ui_state(
                |ui, d: &mut PrintGeometryDialog| {
                    if d.is_open() {
                        d.ui(ui);
                    }
                },
                d,
            );
        h.run();
        h
    }

    /// silx's `FloatEdit` fields (PrintGeometryDialog.py:73-95) take only what
    /// their `QDoubleValidator` accepts, and `value` reads it in en_US.
    #[test]
    fn geometry_fields_commit_valid_typed_text_only() {
        use crate::widget::form::line_edit_keys::{shown, type_into};
        use egui_kittest::kittest::Queryable;
        let mut h = geometry_harness();
        type_into(&mut h, 2, "x");
        assert_eq!(shown(&h, 2), "0.9");
        type_into(&mut h, 2, "1,000");
        h.get_by_label("Keep screen aspect ratio").click();
        h.run();
        assert_eq!(h.state_mut().print_geometry().width, Some(1000.0));
        // An unfinished number commits nothing.
        type_into(&mut h, 3, "-");
        h.get_by_label("Keep screen aspect ratio").click();
        h.run();
        assert_eq!(
            (shown(&h, 3), h.state_mut().print_geometry().height),
            ("-".to_owned(), Some(0.0))
        );
    }

    #[test]
    fn geometry_dialog_labels_are_not_selectable() {
        use egui_kittest::kittest::Queryable;
        let mut h = geometry_harness();
        h.get_by_label("Width:").hover();
        h.run();
        assert_eq!(
            h.output().platform_output.cursor_icon,
            egui::CursorIcon::Default
        );
    }

    #[test]
    fn print_dialog_labels_are_not_selectable() {
        use egui_kittest::kittest::Queryable;
        let mut d = PrintDialog::new();
        d.open_with(Vec::new(), None);
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .build_ui_state(
                |ui, d: &mut PrintDialog| {
                    d.show(ui.ctx());
                },
                d,
            );
        h.run();
        h.get_by_label("No printers found").hover();
        h.run();
        assert_eq!(
            h.output().platform_output.cursor_icon,
            egui::CursorIcon::Default
        );
    }

    /// silx `setPrintGeometry` replaces the fields' text, whatever was typed
    /// into them (PrintGeometryDialog.py:148-151).
    #[test]
    fn a_new_geometry_replaces_text_left_uncommitted() {
        use crate::widget::form::line_edit_keys::{shown, type_into};
        let mut h = geometry_harness();
        type_into(&mut h, 2, "5");
        // Closed without the field losing focus, as by the window's close
        // button, then opened again.
        h.state_mut().modal = None;
        h.run();
        h.state_mut().open_with(&PrintGeometry::default());
        h.run();
        assert_eq!(shown(&h, 2), "0.9");
        assert_eq!(h.state_mut().print_geometry(), PrintGeometry::default());
    }

    /// The four fields are silx's `FloatEdit`: `QLineEdit::sizeHint` boxes
    /// (17 'x' advances + 6 wide, 25 high at F=17).
    #[test]
    fn geometry_fields_are_float_edit_boxes() {
        use egui_kittest::kittest::Queryable;
        let noto = crate::test_util::NOTO_SANS;
        let mut d = PrintGeometryDialog::new();
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .build_ui(|ui| {
                d.ui(ui);
            });
        let mut defs = egui::FontDefinitions::default();
        defs.font_data.insert(
            "noto".into(),
            std::sync::Arc::new(egui::FontData::from_static(noto)),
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
        let sizes: Vec<egui::Vec2> = h
            .get_all_by_role(egui::accesskit::Role::TextInput)
            .map(|n| n.rect().size())
            .collect();
        assert_eq!(sizes, [egui::vec2(108.0, 25.0); 4]);
    }

    fn click_in_geometry_dialog(d: &mut PrintGeometryDialog, label: &str) -> PrintGeometryAction {
        use egui_kittest::kittest::Queryable;
        let mut got = None;
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .build_ui(|ui| {
                if let Some(a) = d.ui(ui) {
                    got = Some(a);
                }
            });
        h.get_by_label(label).click();
        h.run();
        drop(h);
        got.expect("the button reports its choice")
    }

    #[test]
    fn geometry_dialog_accept_reports_the_edited_geometry() {
        let mut d = PrintGeometryDialog::new();
        d.open_with(&PrintGeometry::default());
        d.x_offset = "0.25".into();
        d.units = PrintUnits::Inch;
        let want = PrintGeometry {
            x_offset: 0.25,
            units: PrintUnits::Inch,
            ..PrintGeometry::default()
        };
        assert_eq!(
            click_in_geometry_dialog(&mut d, "Accept"),
            PrintGeometryAction::Accept(want)
        );
    }

    #[test]
    fn geometry_dialog_dismiss_and_closed_state() {
        let mut d = PrintGeometryDialog::new();
        assert!(d.show(&egui::Context::default()).is_none());
        d.open_with(&PrintGeometry::default());
        assert_eq!(
            click_in_geometry_dialog(&mut d, "Dismiss"),
            PrintGeometryAction::Dismiss
        );
    }

    fn plot_widget() -> crate::widget::high_level::PlotWidget {
        let rs = crate::test_util::render_state();
        crate::install(&rs);
        let mut plot = crate::widget::high_level::PlotWidget::new(&rs, 0);
        plot.add_curve(&[1.0, 2.0, 3.0], &[10.0, 20.0, 30.0], egui::Color32::RED);
        // One frame, so the scene is on the GPU for the readback.
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .build_ui(|ui| {
                plot.show(ui);
            });
        h.run();
        drop(h);
        plot
    }

    #[test]
    fn send_plot_adds_it_to_the_preview_in_the_buttons_geometry() {
        let plot = plot_widget();
        let mut b = PrintPreviewToolButton::new();
        b.set_title(Some("T".into()));
        b.apply_print_geometry(PrintGeometry {
            keep_aspect_ratio: false,
            ..PrintGeometry::default()
        });
        b.send_plot(&plot);
        assert_eq!(b.warning(), None);
        let preview = b.preview().borrow();
        assert_eq!(preview.item_count(), 1);
        assert!(preview.is_open());
        assert!(!preview.item_keeps_ratio(0));
    }

    /// `PrintGeometryDialog.exec` and the "Invalid print size" box are
    /// application modal: the preview takes no click while either is open.
    #[test]
    fn the_buttons_dialogs_keep_the_preview_from_input() {
        use egui_kittest::kittest::Queryable;
        let plot = plot_widget();
        for dialog in ["geometry", "warning"] {
            let mut b = PrintPreviewToolButton::new();
            let shared = b.preview().clone();
            {
                let mut preview = shared.borrow_mut();
                let texts = (String::new(), String::new(), crate::CommentPosition::Left);
                preview.add_image(vec![0; 4], 1, 1, texts.0, texts.1, texts.2);
                preview.set_open(true);
            }
            if dialog == "geometry" {
                b.geometry_dialog.open_with(&PrintGeometry::default());
            } else {
                b.warn(INVALID_PRINT_SIZE, "too large".into());
            }
            let mut h = egui_kittest::Harness::builder()
                .with_accessibility_check(false)
                .with_size(egui::vec2(1400.0, 900.0))
                .build_ui_state(|ui, b: &mut PrintPreviewToolButton| b.ui(ui, &plot), b);
            h.run();
            h.get_by_label("Clear All").click();
            h.run();
            assert_eq!(shared.borrow().item_count(), 1, "{dialog}");
            let close = if dialog == "geometry" {
                "Dismiss"
            } else {
                "OK"
            };
            h.get_by_label(close).click();
            h.run();
            h.get_by_label("Clear All").click();
            h.run();
            assert_eq!(shared.borrow().item_count(), 0, "{dialog}");
        }
    }

    /// silx: an icon-only `QToolButton` on "document-print" whose two menu
    /// actions carry their icons (PrintPreviewToolButton.py:137-155).
    #[test]
    fn the_button_and_its_menu_entries_draw_silxs_icons() {
        use egui_kittest::kittest::Queryable;
        let plot = plot_widget();
        let mut b = PrintPreviewToolButton::new();
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .build_ui(|ui| b.ui(ui, &plot));
        let textured = |h: &egui_kittest::Harness<'_>| {
            let shapes = &h.output().shapes;
            let is_icon = |c: &&egui::epaint::ClippedShape| match &c.shape {
                egui::Shape::Mesh(m) => m.texture_id != egui::TextureId::default(),
                egui::Shape::Rect(r) => r.fill_texture_id() != egui::TextureId::default(),
                _ => false,
            };
            shapes.iter().filter(is_icon).count()
        };
        let face = h.get_by_label("Print preview").rect();
        assert_eq!(face.size(), egui::vec2(32.0, 31.0));
        assert_eq!(textured(&h), 1);
        h.get_by_label("Print preview").click();
        h.run();
        assert_eq!(textured(&h), 3);
    }

    #[test]
    fn the_print_geometry_entry_opens_the_geometry_dialog() {
        use egui_kittest::kittest::Queryable;
        let plot = plot_widget();
        let mut b = PrintPreviewToolButton::new();
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .build_ui(|ui| b.ui(ui, &plot));
        h.get_by_label("Print preview").click();
        h.run();
        h.get_by_label("Print geometry").click();
        h.run();
        drop(h);
        assert!(b.geometry_dialog.is_open());
    }

    /// silx's two actions set a tool tip (PrintPreviewToolButton.py:138-146),
    /// which a `QMenu` never shows without `setToolTipsVisible`.
    #[test]
    fn the_menu_entries_show_no_tooltip() {
        use egui_kittest::kittest::Queryable;
        let plot = plot_widget();
        let mut b = PrintPreviewToolButton::new();
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .build_ui(|ui| b.ui(ui, &plot));
        h.get_by_label("Print preview").click();
        h.run();
        let entry = h.get_by_label("Print geometry");
        entry.hover();
        h.run_steps(8);
        let tip = "Define a print geometry";
        assert!(h.query_by_label_contains(tip).is_none());
    }

    /// silx sets no tooltip on the button itself
    /// (PrintPreviewToolButton.py:137).
    #[test]
    fn the_button_shows_no_tooltip() {
        use egui_kittest::kittest::{NodeT, Queryable};
        let plot = plot_widget();
        let mut b = PrintPreviewToolButton::new();
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .build_ui(|ui| b.ui(ui, &plot));
        h.get_by_label("Print preview").hover();
        h.run_steps(8);
        let named: Vec<_> = h
            .root()
            .children_recursive()
            .filter(|node| {
                let node = node.accesskit_node();
                [node.label(), node.value()]
                    .iter()
                    .any(|t| t.as_deref() == Some("Print preview"))
            })
            .collect();
        assert_eq!(named.len(), 1, "only the button itself: {named:?}");
    }

    #[test]
    fn a_failed_grab_is_not_an_invalid_print_size() {
        let rs = crate::test_util::render_state();
        crate::install(&rs);
        let plot = crate::widget::high_level::PlotWidget::new(&rs, 0);
        // Without its GPU resources the readback fails.
        rs.renderer
            .write()
            .callback_resources
            .remove::<crate::render::backend_wgpu::WgpuResources>();
        let mut b = PrintPreviewToolButton::new();
        b.send_plot(&plot);
        assert!(b.warning().unwrap().starts_with("Unable to grab"));
        assert_eq!(b.warning_title(), Some("Unable to grab the plot"));
    }

    #[test]
    fn an_unfit_geometry_warns_and_is_not_kept() {
        let mut b = PrintPreviewToolButton::new();
        b.apply_print_geometry(PrintGeometry {
            width: Some(0.95),
            ..PrintGeometry::default()
        });
        assert!(b.warning().unwrap().starts_with("Available width"));
        assert_eq!(*b.print_geometry(), PrintGeometry::default());
    }

    #[test]
    fn a_stale_geometry_warns_when_sending_after_a_page_change() {
        let plot = plot_widget();
        let mut b = PrintPreviewToolButton::new();
        b.apply_print_geometry(PrintGeometry {
            width: Some(8.0),
            height: Some(10.0),
            units: PrintUnits::Inch,
            keep_aspect_ratio: false,
            x_offset: 0.0,
            y_offset: 0.0,
        });
        assert_eq!(b.warning(), None);
        b.preview().borrow_mut().set_page_size(400, 500);
        b.send_plot(&plot);
        assert!(b.warning().is_some());
        assert_eq!(b.preview().borrow().item_count(), 0);
    }

    #[test]
    fn singleton_buttons_share_one_preview_and_plain_ones_do_not() {
        let (a, b) = (
            PrintPreviewToolButton::singleton(),
            PrintPreviewToolButton::singleton(),
        );
        assert!(std::rc::Rc::ptr_eq(a.preview(), b.preview()));
        let (c, d) = (PrintPreviewToolButton::new(), PrintPreviewToolButton::new());
        assert!(!std::rc::Rc::ptr_eq(c.preview(), d.preview()));
        assert!(!std::rc::Rc::ptr_eq(a.preview(), c.preview()));
    }

    #[test]
    fn preselected_index_uses_default_when_valid() {
        assert_eq!(preselected_printer_index(3, Some(2)), 2);
    }

    #[test]
    fn preselected_index_falls_back_to_first_when_default_missing_or_invalid() {
        assert_eq!(preselected_printer_index(3, None), 0);
        assert_eq!(preselected_printer_index(3, Some(7)), 0);
    }

    #[test]
    fn preselected_index_empty_list_is_zero() {
        assert_eq!(preselected_printer_index(0, None), 0);
        assert_eq!(preselected_printer_index(0, Some(1)), 0);
    }

    #[test]
    fn open_with_sets_state_and_clamps_selection() {
        let mut dlg = PrintDialog::new();
        assert!(!dlg.is_open());
        dlg.open_with(vec!["a".into(), "b".into()], Some(1));
        assert!(dlg.is_open());
        assert_eq!(dlg.selected, 1);
        dlg.open_with(vec!["a".into()], Some(5));
        assert_eq!(dlg.selected, 0);
    }

    #[test]
    fn show_closed_returns_none_without_rendering() {
        let ctx = egui::Context::default();
        let mut dlg = PrintDialog::new();
        let _ = ctx.run_headless(egui::RawInput::default(), |ui| {
            assert!(dlg.show(ui.ctx()).is_none());
        });
    }

    #[test]
    fn show_open_renders_without_panic_and_stays_open() {
        // No input this frame: nothing is clicked, so no action and the dialog
        // stays open (exercises the full render path incl. the empty-list arm).
        let ctx = egui::Context::default();
        let mut dlg = PrintDialog::new();
        dlg.open_with(Vec::new(), None);
        let _ = ctx.run_headless(egui::RawInput::default(), |ui| {
            assert!(dlg.show(ui.ctx()).is_none());
        });
        assert!(dlg.is_open());

        let mut dlg = PrintDialog::new();
        dlg.open_with(vec!["Office".into(), "Lab".into()], Some(1));
        let _ = ctx.run_headless(egui::RawInput::default(), |ui| {
            assert!(dlg.show(ui.ctx()).is_none());
        });
        assert!(dlg.is_open());
    }

    #[test]
    fn escape_rejects_the_print_dialog() {
        let mut dlg = PrintDialog::new();
        dlg.open_with(vec!["Office".into()], None);
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .build_ui_state(
                |ui, d: &mut PrintDialog| assert_eq!(d.show(ui.ctx()), None),
                dlg,
            );
        h.key_press(egui::Key::Escape);
        h.run();
        assert!(!h.state().is_open());
    }

    #[test]
    fn escape_dismisses_the_geometry_dialog() {
        let mut got = Vec::new();
        let mut d = PrintGeometryDialog::new();
        d.open_with(&PrintGeometry::default());
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .build_ui(|ui| got.extend(d.show(ui.ctx())));
        h.key_press(egui::Key::Escape);
        h.run();
        drop(h);
        assert_eq!(got, [PrintGeometryAction::Dismiss]);
        assert!(!d.is_open());
    }

    #[test]
    fn escape_closes_the_message_box() {
        let plot = plot_widget();
        let mut b = PrintPreviewToolButton::new();
        b.apply_print_geometry(PrintGeometry {
            width: Some(0.95),
            ..PrintGeometry::default()
        });
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .build_ui_state(|ui, b: &mut PrintPreviewToolButton| b.ui(ui, &plot), b);
        h.key_press(egui::Key::Escape);
        h.run();
        assert_eq!(h.state().warning(), None);
    }

    #[test]
    fn enter_presses_print_on_the_print_dialog() {
        let mut dlg = PrintDialog::new();
        dlg.open_with(vec!["Office".into()], None);
        let mut got = Vec::new();
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .build_ui(|ui| got.extend(dlg.show(ui.ctx())));
        h.key_press(egui::Key::Enter);
        h.run();
        drop(h);
        let printer = "Office".to_owned();
        assert_eq!(got, [PrintDialogAction::Print { printer }]);
    }

    #[test]
    fn enter_presses_ok_on_the_message_box() {
        let plot = plot_widget();
        let mut b = PrintPreviewToolButton::new();
        b.apply_print_geometry(PrintGeometry {
            width: Some(0.95),
            ..PrintGeometry::default()
        });
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .build_ui_state(|ui, b: &mut PrintPreviewToolButton| b.ui(ui, &plot), b);
        h.key_press(egui::Key::Enter);
        h.run();
        assert_eq!(h.state().warning(), None);
    }

    #[test]
    fn the_print_dialog_is_titled_as_silx_print_action() {
        use egui_kittest::kittest::Queryable;
        let mut dlg = PrintDialog::new();
        dlg.open_with(Vec::new(), None);
        let h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .build_ui(|ui| {
                dlg.show(ui.ctx());
            });
        h.get_by_label("Print Plot");
    }

    #[test]
    fn a_titled_print_dialog_shows_its_title() {
        use egui_kittest::kittest::Queryable;
        let mut dlg = PrintDialog::with_title("Print Plot3D snapshot");
        dlg.open_with(Vec::new(), None);
        let h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .build_ui(|ui| {
                dlg.show(ui.ctx());
            });
        h.get_by_label("Print Plot3D snapshot");
        assert!(h.query_by_label("Print Plot").is_none());
    }
}
