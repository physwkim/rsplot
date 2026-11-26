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
    SaveToFile,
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
    open: bool,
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
    /// A closed dialog with no printers captured.
    pub fn new() -> Self {
        Self {
            open: false,
            printer_names: Vec::new(),
            selected: 0,
            win: crate::widget::detached::DetachedWindow::new(
                egui::Id::new("rsplot_print_dialog"),
                vec2(300.0, 110.0),
            ),
        }
    }

    /// Whether the dialog is currently open.
    pub fn is_open(&self) -> bool {
        self.open
    }

    /// Open the dialog over the given printer list, preselecting
    /// `default_index` (the system default) when valid. The list may be empty;
    /// the dialog then disables Print and only offers "Save to file…".
    pub fn open_with(&mut self, printer_names: Vec<String>, default_index: Option<usize>) {
        self.selected = preselected_printer_index(printer_names.len(), default_index);
        self.printer_names = printer_names;
        self.open = true;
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
        if !self.open {
            return None;
        }
        let mut action = None;
        let pos = self.win.position(ctx);
        let id = self.win.id();
        let size = self.win.size();

        let signals = crate::widget::detached::show_detached(ctx, id, "Print", size, pos, |ui| {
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
                if ui
                    .add_enabled(can_print, egui::Button::new("Print"))
                    .clicked()
                    && let Some(name) = self.printer_names.get(self.selected)
                {
                    action = Some(PrintDialogAction::Print {
                        printer: name.clone(),
                    });
                }
                if ui
                    .button("Save to file…")
                    .on_hover_text("Save the figure as PNG / JPEG / TIFF / PDF / … instead")
                    .clicked()
                {
                    action = Some(PrintDialogAction::SaveToFile);
                }
                if ui.button("Cancel").clicked() {
                    action = None;
                    self.open = false;
                }
            });
        });

        if action.is_some() {
            self.open = false;
        }
        let mut open = self.open;
        self.win.apply_signals(&signals, &mut open);
        self.open = open;
        action
    }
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
}
