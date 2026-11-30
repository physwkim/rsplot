use egui_wgpu::RenderState;

use crate::core::background::{
    Background, BackgroundAlgorithm, BackgroundConfig, BackgroundParams,
};
use crate::core::fitting::{
    BackgroundPeakFit, Constraint, DEFAULT_FIT_SENSITIVITY, FitConstraintFlags, FitError,
    FitResult, FitSeed, IterativeFitResult, PeakModel, SolverOptions, fit_peak_from,
    fit_peak_from_with_background,
};
use crate::core::peaks::{YScaling, guess_fwhm};
use crate::core::plot::PlotId;
use crate::widget::background_widget::{ANCHOR_MAX, SNIP_WIDTH_RANGE};
use crate::widget::detached::{Modal, exec_message_box};
use crate::widget::form::{self, DoubleValidator, LineEditSpec, committed_line_edit};
use crate::widget::icons;
use crate::widget::palette::FusionEnabled;
use crate::widget::print_dialog::{enter_presses_default, escape_rejects};
use crate::widget::qt_font_metrics;
use crate::widget::stats_widget::python_repr_float;
use std::collections::HashMap;

/// Format a fitted parameter value together with its estimated error as
/// `value ± error`, mirroring the silx `FitWidget` results table which shows a
/// value and its sigma (the square root of the covariance diagonal).
///
/// A non-finite error is rendered without the `±` term (silx leaves the
/// uncertainty blank when it cannot be computed).
pub fn format_param_value_error(value: f64, error: f64) -> String {
    if error.is_finite() {
        format!("{value:.6} ± {error:.6}")
    } else {
        format!("{value:.6}")
    }
}

/// `FitManager.state` after a failed estimate / fit.
const ESTIMATE_FAILED: &str = "Estimate failed";
const FIT_FAILED: &str = "Fit failed";

/// What silx `FitWidget.sigFitWidgetSignal` emits (FitWidget.py:553-643); the
/// results it carries are read from the widget.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FitWidgetEvent {
    EstimateStarted,
    EstimateFinished,
    EstimateFailed,
    FitStarted,
    FitFinished,
    FitFailed,
}

/// The chi-square status text of silx `FitWidget.fitStatus`: `"%6.2f"`, or a
/// single space when there is none.
pub fn format_reduced_chisq(reduced_chisq: Option<f64>) -> String {
    match reduced_chisq {
        None => " ".to_string(),
        Some(v) if v.is_nan() => "   nan".to_string(),
        Some(v) => format!("{v:6.2}"),
    }
}

/// A background fit as the result to show: the total curve with the
/// background's parameters first.
fn total_curve(bp: BackgroundPeakFit) -> IterativeFitResult {
    let mut peak = bp.peak;
    peak.fit.y_fit = bp.total;
    peak
}

/// The row under the pane's outline that [`parameters_tab`] reserves.
const PANE_SHADOW: f32 = 1.0;

/// Margin around the fit widget's layout, from its client-area edge.
const LAYOUT_MARGIN: i8 = 11;

/// Spacing of silx's grid layouts under Fusion, both ways.
const FORM_ROW_SPACING: f32 = 6.0;

/// silx `FitConfigWidget`: Function and Background rows share the label,
/// combo and Configure columns; "Weighted fit" sits right of the first
/// Configure button. Returns `(function Configure, background Configure, combo
/// entry activated)`.
fn config_rows(
    ui: &mut egui::Ui,
    choice: &mut FitModelChoice,
    background: &mut Background,
    weight_box: &mut bool,
) -> (bool, bool, bool) {
    let mut activated = false;
    // The checkbox spans both rows (`addWidget(.., 0, 3, 2, 1)`), so it sits
    // beside the grid, centred on its height.
    // Both combos fill their grid column, which is as wide as the wider size
    // hint (the widest item of either).
    let combo_width = icons::fusion_combo_hint_width(
        ui,
        FitModelChoice::ALL
            .iter()
            .map(|c| c.label())
            .chain(BACKGROUND_CHOICES.iter().map(|(_, l)| *l)),
        false,
    );
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = FORM_ROW_SPACING;
        let spacing = egui::vec2(FORM_ROW_SPACING, FORM_ROW_SPACING);
        let grid = egui::Grid::new("fit_config_grid")
            .num_columns(3)
            .spacing(spacing)
            .show(ui, |ui| {
                icons::qt_label(ui, "Function");
                icons::fusion_combo(
                    ui,
                    "fit_function_combo",
                    Some(combo_width),
                    None,
                    choice.label(),
                    |ui| {
                        for c in FitModelChoice::ALL {
                            activated |= ui
                                .selectable_value(choice, c, c.label())
                                .on_hover_text(c.description())
                                .clicked();
                        }
                    },
                );
                let function = icons::push_button(ui, "Configure", None, false, false)
                    .on_hover_text("Open a configuration dialog for the selected function")
                    .clicked();
                ui.end_row();

                icons::qt_label(ui, "Background");
                icons::fusion_combo(
                    ui,
                    "fit_background_combo",
                    Some(combo_width),
                    None,
                    background_label(*background),
                    |ui| {
                        for (bg, label) in BACKGROUND_CHOICES {
                            activated |= ui
                                .selectable_value(background, bg, label)
                                .on_hover_text(background_description(bg))
                                .clicked();
                        }
                    },
                );
                let bg = icons::push_button(ui, "Configure", None, false, false)
                    .on_hover_text("Open a configuration dialog for the selected background")
                    .clicked();
                ui.end_row();
                (function, bg)
            });
        ui.allocate_ui_with_layout(
            egui::vec2(0.0, grid.response.rect.height()),
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| weight_checkbox(ui, weight_box),
        );
        let (function, bg) = grid.inner;
        (function, bg, activated)
    })
    .inner
}

/// The widths of the two equally stretching fields over `free` px. Qt's
/// layout rounds each item's right edge half up, so the first field takes
/// the odd pixel (265 px split 133 + 132) and the row ends on its edge.
fn status_field_widths(free: f32) -> (f32, f32) {
    let first = (free / 2.0).round();
    (first.max(40.0), (free - first).max(40.0))
}

/// silx `FitStatusLines`: the read-only "Status:" and "Reduced chisq:" fields.
fn status_row(ui: &mut egui::Ui, status: &str, chisq: &str) {
    // The 25 px fields set the row height, so the labels centre on them.
    let font = egui::TextStyle::Body.resolve(ui.style());
    let height = form::line_edit_height(qt_font_metrics::height(ui.ctx(), &font));
    let size = egui::vec2(ui.available_width(), height);
    ui.allocate_ui_with_layout(
        size,
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            icons::qt_label(ui, "Status:");
            let second_label = qt_font_metrics::text_width(
                ui.ctx(),
                &egui::TextStyle::Body.resolve(ui.style()),
                "Reduced chisq:",
            );
            // Both fields stretch equally over what the labels leave (QHBoxLayout).
            let free = ui.available_width() - second_label - 2.0 * 6.0;
            let (first, second) = status_field_widths(free);
            icons::read_only_line_edit(ui, status, first);
            icons::qt_label(ui, "Reduced chisq:");
            icons::read_only_line_edit(ui, chisq, second);
        },
    );
}

/// What was clicked among silx `FitActionsButtons`.
#[derive(Default)]
struct ActionClicks {
    estimate: bool,
    start_fit: bool,
    dismiss: bool,
}

/// silx `ParametersTab`: a [`tab_widget`] of the one tab `title`.
fn parameters_tab<R>(ui: &mut egui::Ui, title: &str, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    tab_widget(ui, &[title], 0, None, add).1
}

/// A `QTabWidget` under Fusion (measured over window 239): the tabs `titles`
/// on the top-left of a pane that holds the `current` page's `add`, filled with
/// `pane_fill`. All are outlined at `darker(140)` (171) but the unselected
/// tabs (188), which are 2 px lower; the selected tab's fill runs 255 to 251,
/// the pane has a 251 line inside its outline and a 225 shadow row under it.
/// Returns the tab clicked.
fn tab_widget<R>(
    ui: &mut egui::Ui,
    titles: &[&str],
    current: usize,
    pane_fill: Option<egui::Color32>,
    add: impl FnOnce(&mut egui::Ui) -> R,
) -> (Option<usize>, R) {
    let bg = ui.visuals().panel_fill;
    let outline = egui::Stroke::new(1.0, icons::scaled(bg, 100, 140));
    let font = egui::TextStyle::Button.resolve(ui.style());
    // `QTabBar::tabSizeHint` (`qtabbar.cpp:1640`) is the font height plus
    // `PM_TabBarTabVSpace` (`qfusionstyle.cpp:2618`); the last of those rows
    // lies under the pane.
    let height = qt_font_metrics::height(ui.ctx(), &font) + 11.0;
    // The label plus `PM_TabBarTabHSpace`; neighbours share a border column.
    let widths: Vec<f32> = titles
        .iter()
        .map(|title| qt_font_metrics::text_width(ui.ctx(), &font, title) + 24.0)
        .collect();
    let total = widths.iter().map(|w| w - 1.0).sum::<f32>() + 1.0;
    let spacing = ui.spacing().item_spacing.y;
    ui.spacing_mut().item_spacing.y = 0.0;
    let (bar, _) = ui.allocate_exact_size(egui::vec2(total, height), egui::Sense::hover());
    // The pane's outline starts on the tab's base row.
    ui.add_space(-1.0);
    ui.spacing_mut().item_spacing.y = spacing;
    let mut x = bar.left();
    let mut rects = Vec::with_capacity(titles.len());
    let mut clicked = None;
    for (i, (title, width)) in titles.iter().zip(widths).enumerate() {
        let rect = egui::Rect::from_min_size(egui::pos2(x, bar.top()), egui::vec2(width, height));
        x += width - 1.0;
        let response = ui.interact(rect, ui.id().with(("tab", title)), egui::Sense::click());
        ui.ctx().accesskit_node_builder(response.id, |node| {
            node.set_role(egui::accesskit::Role::Tab);
            node.set_label(*title);
            node.set_selected(i == current);
        });
        if response.clicked() {
            clicked = Some(i);
        }
        rects.push(rect);
    }
    let top_round = egui::CornerRadius {
        nw: 3,
        ne: 3,
        sw: 0,
        se: 0,
    };
    let color = ui.visuals().text_color();
    // `SE_TabBarTabText` is the tab less 6 px above and below.
    let caption = |ui: &egui::Ui, rect: egui::Rect, title: &str, top: f32| {
        let (text_x, galley) = icons::centred_line(ui.ctx(), rect.x_range(), title, &font, color);
        let y = rect.top() + top + qt_font_metrics::galley_shift(ui.ctx(), &font);
        ui.painter().galley(egui::pos2(text_x, y), galley, color);
    };
    // The selected tab last: its outline covers the columns it shares.
    for (i, &rect) in rects.iter().enumerate().filter(|&(i, _)| i != current) {
        let low = rect.with_min_y(rect.top() + 2.0);
        ui.painter().add(unselected_tab_fill(low, bg));
        // Its bottom line is the row the pane's outline paints over.
        ui.painter().rect_stroke(
            low,
            top_round,
            egui::Stroke::new(1.0, icons::scaled(bg, 188, 239)),
            egui::StrokeKind::Inside,
        );
        caption(ui, rect, titles[i], 7.0);
    }
    let rect = rects[current];
    ui.painter().add(tab_fill(rect, bg));
    ui.painter()
        .rect_stroke(rect, top_round, outline, egui::StrokeKind::Inside);
    caption(ui, rect, titles[current], 6.0);
    let bottom = icons::scaled(bg, 251, 239);
    let pane = egui::Frame::new()
        .fill(pane_fill.unwrap_or(egui::Color32::TRANSPARENT))
        .stroke(outline)
        .inner_margin(egui::Margin {
            left: 1,
            right: 1,
            top: 1,
            bottom: 0,
        })
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui)
        });
    let (pane_rect, out) = (pane.response.rect, pane.inner);
    let painter = ui.painter();
    // The 251 line inside the outline runs along the left, top and right
    // only; at the bottom the table's frame meets the outline directly.
    let (l, t, r, b) = (
        pane_rect.left() + 1.5,
        pane_rect.top() + 1.5,
        pane_rect.right() - 1.5,
        pane_rect.bottom() - 1.0,
    );
    painter.line(
        vec![
            egui::pos2(l, b),
            egui::pos2(l, t),
            egui::pos2(r, t),
            egui::pos2(r, b),
        ],
        egui::Stroke::new(1.0, icons::scaled(bg, 251, 239)),
    );
    let shadow = pane_rect.bottom() + 0.5;
    painter.line_segment(
        [
            egui::pos2(pane_rect.left() + 1.0, shadow),
            egui::pos2(pane_rect.right() - 1.0, shadow),
        ],
        egui::Stroke::new(1.0, icons::scaled(bg, 225, 239)),
    );
    // The selected tab is open towards the pane: wipe the pane border under it.
    let y = pane_rect.top() + 0.5;
    painter.line_segment(
        [
            egui::pos2(rect.left() + 1.0, y),
            egui::pos2(rect.right() - 1.0, y),
        ],
        egui::Stroke::new(1.0, bottom),
    );
    ui.add_space(PANE_SHADOW);
    (clicked, out)
}

/// An unselected tab's fill inside the outline of `rect`, whose last row lies
/// under the pane: a 235 line below the outline, then 232 darkening to 224.
fn unselected_tab_fill(rect: egui::Rect, window: egui::Color32) -> egui::Shape {
    let inner = egui::Rect::from_min_max(
        rect.min + egui::vec2(1.0, 1.0),
        egui::pos2(rect.max.x - 1.0, rect.max.y),
    );
    let rows = inner.height().round() as usize;
    icons::row_gradient(inner, |row| {
        let value = match (row, rows.saturating_sub(row)) {
            (0, _) => 235,
            (_, 1) => 224,
            (_, 2) => 228,
            (_, 3) => 231,
            _ => 232,
        };
        icons::scaled(window, value, 239)
    })
}

/// The selected tab's fill inside the outline of `rect`: its gradient runs
/// from the tab's top row to the row above the one under the pane
/// (`CE_TabBarTabShape`, `qfusionstyle.cpp:1580`).
fn tab_fill(rect: egui::Rect, window: egui::Color32) -> egui::Shape {
    let (top, bottom) = (
        icons::scaled(window, 255, 239),
        icons::scaled(window, 251, 239),
    );
    let span = rect.height() - 2.0;
    icons::row_gradient(rect.shrink(1.0), |row| {
        icons::mix(top, bottom, (row + 1) as f32 / span)
    })
}

/// silx `FitActionsButtons`: Estimate and Start Fit need data, Dismiss is
/// always enabled. The buttons keep their natural size; two equal expanding
/// spacers (the layout's `QSpacerItem`s) spread them over the row.
fn action_buttons(ui: &mut egui::Ui, has_data: bool) -> ActionClicks {
    let font = egui::TextStyle::Button.resolve(ui.style());
    let labels = ["Estimate", "Start Fit", "Dismiss"];
    let total: f32 = labels
        .iter()
        .map(|label| icons::push_button_width(qt_font_metrics::text_width(ui.ctx(), &font, label)))
        .sum();
    // The buttons' own grid margins, inside the dialog's.
    egui::Frame::NONE
        .inner_margin(egui::Margin::same(LAYOUT_MARGIN))
        .show(ui, |ui| {
            let gaps = action_gaps(ui.available_width(), total);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                let click = |ui: &mut egui::Ui, enabled: bool, label: &str| {
                    ui.fusion_enabled_ui(enabled, |ui| {
                        icons::push_button(ui, label, None, false, false)
                    })
                    .inner
                    .clicked()
                };
                let estimate = click(ui, has_data, labels[0]);
                ui.add_space(gaps[0]);
                let start_fit = click(ui, has_data, labels[1]);
                ui.add_space(gaps[1]);
                let dismiss = click(ui, true, labels[2]);
                ActionClicks {
                    estimate,
                    start_fit,
                    dismiss,
                }
            })
            .inner
        })
        .inner
}

/// The two gaps of silx's `button, spacer, button, spacer, button` row in a
/// `content` wide box: layout spacing (6) either side of each expanding
/// spacer, and Qt's `qGeomCalc` hands the spacers whole pixels, the second
/// taking what the first's rounding leaves.
fn action_gaps(content: f32, buttons: f32) -> [f32; 2] {
    let free = (content.floor() - buttons - 4.0 * FORM_ROW_SPACING).max(0.0);
    let first = (free / 2.0 + 0.5).floor();
    [
        FORM_ROW_SPACING + first + FORM_ROW_SPACING,
        FORM_ROW_SPACING + (free - first) + FORM_ROW_SPACING,
    ]
}

/// silx `FitConfigWidget.WeightCheckBox`.
fn weight_checkbox(ui: &mut egui::Ui, flag: &mut bool) {
    icons::fusion_checkbox(ui, flag, "Weighted fit").on_hover_text(
        "Enable usage of weights in the least-square problem.\n Use the \
         uncertainties (sigma) if provided, else use sqrt(y).",
    );
}

/// One arrow press of a `QSpinBox` with a single step of 1.
pub(crate) fn step_by_one<T: egui::emath::Numeric>(value: T, up: bool) -> T {
    T::from_f64(value.to_f64() + if up { 1.0 } else { -1.0 })
}

/// One arrow press of a `QSpinBox` with `setSingleStep(2)`.
pub(crate) fn step_by_two<T: egui::emath::Numeric>(value: T, up: bool) -> T {
    T::from_f64(value.to_f64() + if up { 2.0 } else { -2.0 })
}

/// A `QSpinBox` over `range` as Fusion sizes it (`form::spin_box_width` over
/// the range's end texts), captioned by the label `caption` was drawn for and
/// stepped by its arrows and the wheel.
pub(crate) fn qt_spin_box<T: egui::emath::Numeric>(
    ui: &mut egui::Ui,
    value: &mut T,
    range: std::ops::RangeInclusive<T>,
    step: fn(T, bool) -> T,
    caption: egui::Id,
    tooltip: &str,
) -> egui::Response {
    let font = egui::TextStyle::Body.resolve(ui.style());
    let text = |v: T| format!("{}", v.to_f64());
    let width = form::spin_box_width(ui.ctx(), &font, &text(*range.start()), &text(*range.end()));
    qt_spin_box_sized(ui, value, range, step, caption, tooltip, width)
}

/// [`qt_spin_box`] stretched by its layout to `width`.
pub(crate) fn qt_spin_box_sized<T: egui::emath::Numeric>(
    ui: &mut egui::Ui,
    value: &mut T,
    range: std::ops::RangeInclusive<T>,
    step: fn(T, bool) -> T,
    caption: egui::Id,
    tooltip: &str,
    width: f32,
) -> egui::Response {
    form::spin_box_by_width(
        ui,
        value,
        &form::SpinSpec {
            range,
            decimals: None,
            step,
            caption,
            tooltip,
            up_label: "Increase value",
            down_label: "Decrease value",
        },
        width,
    )
}

/// The texts of the `FitConfig` dialog's float entries.
#[derive(Clone, Debug, PartialEq)]
struct EntryTexts {
    yscaling: String,
    sensitivity: String,
    strip_threshold: String,
}

impl EntryTexts {
    /// silx `setDefault`'s `str(float)` (FitConfig.py:365-368, :472).
    fn new(yscaling: f64, sensitivity: f64, strip_threshold: f64) -> Self {
        Self {
            yscaling: python_repr_float(yscaling),
            sensitivity: python_repr_float(sensitivity),
            strip_threshold: python_repr_float(strip_threshold),
        }
    }
}

const Y_SCALING: &str = "Y Scaling";
const SENSITIVITY: &str = "Sensitivity";
const STRIP_THRESHOLD: &str = "Strip threshold factor";

fn entry_id(label: &str) -> egui::Id {
    egui::Id::new(("fit_config_entry", label))
}

/// silx `setDefault`'s `setText` on every entry (FitConfig.py:363-365): a
/// field still holding typed text shows the draft again.
fn reset_entries(ctx: &egui::Context) {
    for label in [Y_SCALING, SENSITIVITY, STRIP_THRESHOLD] {
        form::reset_field(ctx, entry_id(label));
    }
}

/// A field's label in a layout column of `width` (its text's width if
/// narrower), centred on the field's row.
fn field_label(ui: &mut egui::Ui, label: &str, width: f32) -> egui::Id {
    let font = egui::TextStyle::Body.resolve(ui.style());
    let width = width.max(qt_font_metrics::text_width(ui.ctx(), &font, label));
    let height = form::body_line_edit_height(ui);
    ui.allocate_ui_with_layout(
        egui::vec2(width, height),
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            ui.set_min_size(egui::vec2(width, height));
            icons::qt_label(ui, label).id
        },
    )
    .inner
}

/// A labelled `QLineEdit` with a `QDoubleValidator`. A commit returns its text
/// as silx's `safe_float` reads it (FitConfig.py:491): `1,000` is 1.0.
fn float_entry(
    ui: &mut egui::Ui,
    label: &str,
    column: f32,
    text: &mut String,
    validator: &DoubleValidator,
    tooltip: &str,
) -> Option<f64> {
    let caption = field_label(ui, label, column);
    let spec = LineEditSpec {
        align: egui::Align::LEFT,
        ..LineEditSpec::FLOAT_EDIT
    };
    let id = entry_id(label);
    let (response, committed) = committed_line_edit(ui, id, text, validator, spec);
    response.labelled_by(caption).on_hover_text(tooltip);
    committed.map(|(committed, _)| {
        *text = committed;
        text.trim().parse().unwrap_or(1.0)
    })
}

/// `QLayout`'s margins and spacing in the `FitConfig` pages (Fusion).
const PAGE_MARGIN: i8 = 9;
const PAGE_SPACING: f32 = 6.0;

/// silx `SearchPage`: the "Define FWHM manually" and "Define scaling manually"
/// group boxes (checked = manual), "Sensitivity" and "Force peak presence".
fn peak_search_group(
    ui: &mut egui::Ui,
    c: &mut PeakSearchConfig,
    flags: &mut FitConstraintFlags,
    yscaling: &mut f64,
    texts: &mut EntryTexts,
) {
    let margin = |ui: &mut egui::Ui, add: &mut dyn FnMut(&mut egui::Ui)| {
        egui::Frame::NONE
            .inner_margin(egui::Margin::same(PAGE_MARGIN))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                add(ui);
            });
    };
    margin(ui, &mut |ui| {
        ui.spacing_mut().item_spacing = egui::Vec2::splat(PAGE_SPACING);
        let mut manual = !c.auto_fwhm;
        let title = form::checkable_group_box(ui, "Define FWHM manually", &mut manual, |ui| {
            ui.horizontal(|ui| {
                // The label and the spin box share the row.
                let half = ((ui.available_width() - PAGE_SPACING) / 2.0).floor();
                let caption = field_label(ui, "Fwhm Points", half);
                let width = ui.available_width();
                qt_spin_box_sized(
                    ui,
                    &mut c.fwhm_points,
                    0..=999_999,
                    step_by_one,
                    caption,
                    "Typical peak fwhm (number of data points)",
                    width,
                );
            });
        });
        if title
            .response
            .on_hover_text(
                "If disabled, the FWHM parameter used for peak search is estimated based on \
                 the highest peak in the data",
            )
            .changed()
        {
            c.auto_fwhm = !manual;
        }
        let mut manual = matches!(flags.yscaling, YScaling::Fixed(_));
        let title = form::checkable_group_box(ui, "Define scaling manually", &mut manual, |ui| {
            ui.horizontal(|ui| {
                let committed = float_entry(
                    ui,
                    Y_SCALING,
                    0.0,
                    &mut texts.yscaling,
                    &DoubleValidator::UNBOUNDED,
                    "Data values will be multiplied by this value prior to peak search",
                );
                if let Some(factor) = committed {
                    *yscaling = factor;
                    // Unchecking the box takes focus, which commits too.
                    if let YScaling::Fixed(fixed) = &mut flags.yscaling {
                        *fixed = factor;
                    }
                }
            });
        });
        if title
            .response
            .on_hover_text(
                "If disabled, the Y scaling used for peak search is estimated automatically",
            )
            .changed()
        {
            flags.yscaling = if manual {
                YScaling::Fixed(*yscaling)
            } else {
                YScaling::Auto
            };
        }
        // "Sensitivity" sits in a plain widget with its own layout margins.
        margin(ui, &mut |ui| {
            ui.horizontal(|ui| {
                let committed = float_entry(
                    ui,
                    SENSITIVITY,
                    0.0,
                    &mut texts.sensitivity,
                    &DoubleValidator { bottom: 1.0 },
                    "Peak search sensitivity threshold, expressed as a multiple of the \
                     standard deviation of the noise.\nMinimum value is 1 (to be detected, \
                     peak must be higher than the estimated noise)",
                );
                if let Some(sensitivity) = committed {
                    c.sensitivity = sensitivity;
                }
            });
        });
        icons::fusion_checkbox(ui, &mut flags.force_peak_presence, "Force peak presence")
            .on_hover_text(
                "If peak search algorithm is unsuccessful, place one peak at the maximum of \
                 the curve",
            );
    });
}

/// silx `ConstraintsPage`: the checkable "Set constraints" group box; its
/// force-checkboxes stay visible but disabled while it is unchecked.
fn constraints_group(ui: &mut egui::Ui, c: &mut FitConstraintFlags) {
    let mut set = !c.no_constraints;
    let title = form::checkable_group_box(ui, "Set constraints", &mut set, |ui| {
        icons::fusion_checkbox(
            ui,
            &mut c.positive_height_area,
            "Force positive height/area",
        )
        .on_hover_text("Fit must find positive peaks");
        icons::fusion_checkbox(ui, &mut c.quoted_position, "Force position in interval")
            .on_hover_text("Fit must position peak within X limits");
        icons::fusion_checkbox(ui, &mut c.positive_fwhm, "Force positive FWHM")
            .on_hover_text("Fit must find a positive FWHM");
        icons::fusion_checkbox(ui, &mut c.same_fwhm, "Force same FWHM for all peaks")
            .on_hover_text("Fit must find same FWHM for all peaks");
        icons::fusion_checkbox(ui, &mut c.quoted_eta, "Force Eta between 0 and 1")
            .on_hover_text("Fit must find Eta between 0 and 1 for pseudo-Voigt function");
        // The group box is the page: it takes its height.
        ui.set_min_height(ui.available_height());
    });
    if title
        .response
        .on_hover_text("Disable 'Set constraints' to remove all constraints on all fit parameters")
        .changed()
    {
        c.no_constraints = !set;
    }
}

/// silx `ParametersTab` column headers and tooltips (`Parameters.py:116-132`).
const PARAMETER_HEADERS: [(&str, &str); 7] = [
    ("Parameter", "Fit parameter name"),
    (
        "Estimation",
        "Estimated value for fit parameter. You can edit this column.",
    ),
    ("Fit Value", "Actual value for parameter, after fit"),
    ("Sigma", "Uncertainty (same unit as the parameter)"),
    (
        "Constraints",
        "Constraint to be applied to the parameter for fit",
    ),
    (
        "Min/Parame",
        "First parameter for constraint (name of another param or min value)",
    ),
    (
        "Max/Factor/Delta",
        "Second parameter for constraint (max value, or factor/delta)",
    ),
];
/// The `PARAMETER_HEADERS` columns the table shows, in silx's order.
const TABLE_COLUMNS: [usize; 7] = [0, 1, 2, 3, 4, 5, 6];

/// C `printf("%{width}.{precision}g", v)` as Python formats it: silx
/// `Parameters.configureLine` writes the estimation, fit value and the
/// QUOTED/FACTOR/DELTA/SUM value cells with `%8g` and the sigma with `%6.3g`.
fn format_g(v: f64, width: usize, precision: usize) -> String {
    let body = if v.is_nan() {
        "nan".to_string()
    } else if v.is_infinite() {
        if v < 0.0 { "-inf" } else { "inf" }.to_string()
    } else if v == 0.0 {
        if v.is_sign_negative() { "-0" } else { "0" }.to_string()
    } else {
        let p = precision.max(1);
        let sci = format!("{:.*e}", p - 1, v);
        let (mantissa, exp) = sci.split_once('e').expect("`e` format has an exponent");
        let exp: i32 = exp.parse().expect("`e` format exponent is an integer");
        let trim = |t: &str| {
            if t.contains('.') {
                t.trim_end_matches('0').trim_end_matches('.').to_string()
            } else {
                t.to_string()
            }
        };
        if exp < -4 || exp >= p as i32 {
            let sign = if exp < 0 { '-' } else { '+' };
            format!("{}e{sign}{:02}", trim(mantissa), exp.abs())
        } else {
            trim(&format!("{:.*}", (p as i32 - 1 - exp) as usize, v))
        }
    };
    format!("{body:>width$}")
}

/// A value cell of the table: silx's `%8g`.
fn value_cell_text(v: f64) -> String {
    format_g(v, 8, 6)
}

/// Widths of the row-number column and the `PARAMETER_HEADERS` columns, as
/// silx's `Parameters` sizes them: Parameter, Estimation, Sigma and the two
/// value columns to their header text (`resizeColumnToContents` while the
/// table is empty), Fit Value and Constraints at the 100 px default section.
/// The last two are the header text plus 7 px; silx's window clips them.
const COLUMN_WIDTHS: [f32; 8] = [11.0, 69.0, 69.0, 100.0, 41.0, 100.0, 78.0, 108.0];
pub(crate) const HEADER_HEIGHT: f32 = 21.0;
pub(crate) const ROW_HEIGHT: f32 = 30.0;

/// Left padding of the text in a cell: Qt's item-view text margin (3 px) for
/// the body, 5 px for a header section; measured on silx's table.
fn cell_margin(header: bool) -> f32 {
    if header { 5.0 } else { 3.0 }
}

/// Left padding of a row number in the vertical header: its sections are the
/// number plus 2 px of margin either side, and the number starts at the first.
pub(crate) const ROW_HEADER_MARGIN: f32 = 2.0;

/// One cell of silx's `QTableWidget`: `col` wide, with its right and bottom
/// edges drawn as the grid line. Header cells draw nothing of their own (the
/// header strip is painted by `item_table_header`); column 0 of a body row is
/// a row-header section.
fn table_cell<R>(
    ui: &mut egui::Ui,
    col: usize,
    height: f32,
    header: bool,
    add: impl FnOnce(&mut egui::Ui) -> R,
) -> R {
    let inset = if col == 0 && !header {
        ROW_HEADER_MARGIN
    } else {
        cell_margin(header)
    };
    table_cell_inset(ui, col, height, header, inset, add)
}

/// `table_cell` with `inset` px between the cell edge and its content; a cell
/// widget (silx `setCellWidget`) fills the cell less 1 px, not the text margin.
fn table_cell_inset<R>(
    ui: &mut egui::Ui,
    col: usize,
    height: f32,
    header: bool,
    inset: f32,
    add: impl FnOnce(&mut egui::Ui) -> R,
) -> R {
    item_table_cell(ui, &COLUMN_WIDTHS, col, height, header, inset, add)
}

/// [`table_cell_inset`] in a table of column `widths`, the row header's first.
pub(crate) fn item_table_cell<R>(
    ui: &mut egui::Ui,
    widths: &[f32],
    col: usize,
    height: f32,
    header: bool,
    inset: f32,
    add: impl FnOnce(&mut egui::Ui) -> R,
) -> R {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(widths[col], height), egui::Sense::hover());
    // A `QTableView` keeps its vertical header in place while the columns
    // scroll under it: a row number follows the viewport's left edge and the
    // columns are clipped where that header ends.
    let view = ui.clip_rect();
    let row_header = col == 0 && !header;
    // The horizontal header likewise keeps the viewport's top while the rows
    // scroll under it, and the rows are clipped where it ends.
    let rect = if row_header {
        rect.translate(egui::vec2((view.min.x - rect.min.x).max(0.0), 0.0))
    } else if header {
        rect.translate(egui::vec2(0.0, (view.min.y - rect.min.y).max(0.0)))
    } else {
        rect
    };
    let visible = if col == 0 {
        view
    } else {
        view.with_min_x(view.min.x + widths[0])
    };
    let visible = if header {
        visible
    } else {
        visible.with_min_y(view.min.y + HEADER_HEIGHT)
    };
    let visuals = ui.visuals();
    let bg = visuals.panel_fill;
    // Fusion's `SH_Table_GridLineColor` (`qfusionstyle.cpp:3212`).
    let line = egui::Stroke::new(1.0, icons::scaled(bg, 100, 120));
    let chrome = if header {
        Vec::new()
    } else if col == 0 {
        icons::row_header_shapes(bg, rect)
    } else {
        let half = line.width / 2.0;
        vec![
            egui::Shape::line_segment(
                [
                    egui::pos2(rect.right() - half, rect.top()),
                    egui::pos2(rect.right() - half, rect.bottom()),
                ],
                line,
            ),
            egui::Shape::line_segment(
                [
                    egui::pos2(rect.left(), rect.bottom() - half),
                    egui::pos2(rect.right(), rect.bottom() - half),
                ],
                line,
            ),
        ]
    };
    ui.painter().with_clip_rect(visible).extend(chrome);
    let mut cell = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(rect.shrink2(egui::vec2(inset, 0.0)))
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    cell.set_clip_rect(visible);
    add(&mut cell)
}

/// Item text of a table cell, placed as Qt's item view does: a text box of
/// `QFontMetrics::height` centred (rounding down) in the row, the glyphs
/// starting `galley_shift` below its top.
fn item_label(ui: &mut egui::Ui, text: &str) {
    let font = egui::TextStyle::Body.resolve(ui.style());
    let color = ui.visuals().text_color();
    let galley = ui.painter().layout_no_wrap(
        text.to_owned(),
        crate::widget::qt_font_metrics::text_font(ui.ctx(), &font),
        color,
    );
    let (rect, response) = ui.allocate_exact_size(
        egui::vec2(galley.size().x, ui.available_height()),
        egui::Sense::hover(),
    );
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, text));
    let height = crate::widget::qt_font_metrics::height(ui.ctx(), &font);
    let top = rect.top()
        + ((rect.height() - height) / 2.0).floor()
        + crate::widget::qt_font_metrics::galley_shift(ui.ctx(), &font);
    ui.painter()
        .galley(egui::pos2(rect.left(), top), galley, color);
}

/// One header row of a parameter table, then `end_row`.
fn parameters_header(ui: &mut egui::Ui, columns: &[usize]) {
    let columns: Vec<usize> = columns.iter().map(|c| c + 1).collect();
    item_table_header(ui, &COLUMN_WIDTHS, &columns, |ui, col| {
        let (label, tip) = PARAMETER_HEADERS[col - 1];
        // QHeaderView's default alignment is `Qt::AlignCenter`.
        let cell = ui.max_rect();
        let font = egui::TextStyle::Body.resolve(ui.style());
        let color = ui.visuals().text_color();
        let (x, galley) = icons::centred_line(ui.ctx(), cell.x_range(), label, &font, color);
        let size = egui::vec2(
            qt_font_metrics::horizontal_advance(ui.ctx(), &font, label),
            galley.size().y,
        );
        let response = ui.allocate_rect(
            egui::Rect::from_center_size(cell.center(), size),
            egui::Sense::hover(),
        );
        response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, label));
        let pos = egui::pos2(x, cell.center().y - galley.size().y / 2.0);
        ui.painter().galley(pos, galley, color);
        response.on_hover_text(tip);
    });
}

/// The header row of an item table of column `widths` (the row header's
/// first) showing `columns`, `section` filling each one, then `end_row`.
pub(crate) fn item_table_header(
    ui: &mut egui::Ui,
    widths: &[f32],
    columns: &[usize],
    mut section: impl FnMut(&mut egui::Ui, usize),
) {
    let strip = ui.painter().add(egui::Shape::Noop);
    let row_header = widths[0];
    // Corner above the row-number header; its cell gives the table origin.
    let origin = item_table_cell(ui, widths, 0, HEADER_HEIGHT, true, 0.0, |cell| {
        cell.max_rect().min
    });
    for &c in columns {
        item_table_cell(ui, widths, c, HEADER_HEIGHT, true, 0.0, |ui| section(ui, c));
    }
    let mut edge = origin.x + row_header;
    let separators: Vec<f32> = columns[..columns.len() - 1]
        .iter()
        .map(|&c| {
            edge += widths[c];
            edge - 1.0
        })
        .collect();
    let total = row_header + columns.iter().map(|&c| widths[c]).sum::<f32>();
    let header = egui::Rect::from_min_size(origin, egui::vec2(total, HEADER_HEIGHT - 1.0));
    let shapes = icons::header_view_shapes(
        ui.visuals().panel_fill,
        header,
        &separators,
        origin.y + HEADER_HEIGHT - 0.5,
        origin.x..origin.x + total,
    );
    ui.painter()
        .with_clip_rect(
            ui.clip_rect()
                .with_min_x(origin.x.max(ui.clip_rect().min.x) + row_header),
        )
        .set(strip, egui::Shape::Vec(shapes));
    // The corner stays at the viewport's left edge with the row numbers; Qt's is
    // a lone section, without a separator (`qtableview.cpp:573`).
    let shift = (ui.clip_rect().min.x - origin.x).max(0.0);
    let corner = egui::Rect::from_min_size(
        origin + egui::vec2(shift, 0.0),
        egui::vec2(row_header, HEADER_HEIGHT - 1.0),
    );
    ui.painter().extend(icons::header_view_shapes(
        ui.visuals().panel_fill,
        corner,
        &[],
        origin.y + HEADER_HEIGHT - 0.5,
        corner.min.x..corner.max.x,
    ));
    ui.end_row();
}

/// Select the fit-ready `(x, y)` pairs: drop any pair with a non-finite
/// member, and keep only in-range points when `range` is set (bounds
/// normalized, inclusive). silx FitManager builds
/// `_finite_mask = isfinite(x) & isfinite(y)` once (fitmanager.py:803-808)
/// and every estimation and fit runs on the masked arrays (:434-436,
/// :884-885) — a stray NaN sample never aborts the fit. The engines
/// themselves still reject non-finite input, as silx `leastsq`'s
/// `asarray_chkfinite` does; the filtering belongs to this manager layer.
fn fit_ready_data(
    x_data: &[f64],
    y_data: &[f64],
    range: Option<(f64, f64)>,
) -> (Vec<f64>, Vec<f64>) {
    let idx = fit_ready_indices(x_data, y_data, range);
    (
        idx.iter().map(|&i| x_data[i]).collect(),
        idx.iter().map(|&i| y_data[i]).collect(),
    )
}

/// Indices of the samples [`fit_ready_data`] keeps.
fn fit_ready_indices(x_data: &[f64], y_data: &[f64], range: Option<(f64, f64)>) -> Vec<usize> {
    let range = range.map(|(a, b)| if a <= b { (a, b) } else { (b, a) });
    x_data
        .iter()
        .zip(y_data.iter())
        .enumerate()
        .filter(|&(_, (&xi, &yi))| {
            xi.is_finite() && yi.is_finite() && range.is_none_or(|(lo, hi)| xi >= lo && xi <= hi)
        })
        .map(|(i, _)| i)
        .collect()
}

/// Per-sample uncertainties of [`fit_ready_data`]'s samples, as silx
/// `FitManager` sets them: `None` (all weights 1) without `weight_flag`, else
/// the given `sigma`, else `sqrt(y)`. `Err` means the fit must fail: a non-finite sigma (a negative `y`
/// under `sqrt`) makes silx's `leastsq` raise.
fn fit_ready_sigma(
    x_data: &[f64],
    y_data: &[f64],
    sigma: Option<&[f64]>,
    weight_flag: bool,
    range: Option<(f64, f64)>,
) -> Result<Option<Vec<f64>>, ()> {
    if !weight_flag {
        return Ok(None);
    }
    let idx = fit_ready_indices(x_data, y_data, range);
    let out: Vec<f64> = match sigma {
        Some(s) => idx
            .iter()
            .map(|&i| s.get(i).copied().unwrap_or(f64::NAN))
            .collect(),
        None => idx.iter().map(|&i| y_data[i].sqrt()).collect(),
    };
    if out.iter().all(|s| s.is_finite()) {
        Ok(Some(out))
    } else {
        Err(())
    }
}

/// The fit curve to draw, one point per in-range finite-x sample: silx
/// `FitManager.gendata()` is NaN where `ydata` is not finite, so the curve
/// breaks there (silx PR #4854). `y_fit` is the model over [`fit_ready_data`]'s
/// pairs, in order.
fn fit_curve_with_gaps(
    x_data: &[f64],
    y_data: &[f64],
    range: Option<(f64, f64)>,
    y_fit: &[f64],
) -> (Vec<f64>, Vec<f64>) {
    let range = range.map(|(a, b)| if a <= b { (a, b) } else { (b, a) });
    let mut fitted = y_fit.iter();
    let mut xs = Vec::new();
    let mut ys = Vec::new();
    for (&xi, &yi) in x_data.iter().zip(y_data.iter()) {
        if !xi.is_finite() || range.is_some_and(|(lo, hi)| xi < lo || xi > hi) {
            continue;
        }
        xs.push(xi);
        ys.push(if yi.is_finite() {
            fitted.next().copied().unwrap_or(f64::NAN)
        } else {
            f64::NAN
        });
    }
    (xs, ys)
}

/// The background theories offered by the [`FitWidget`] background combo, in
/// silx `bgtheories.THEORY` order, each paired with its silx display label.
const BACKGROUND_CHOICES: [(Background, &str); 9] = [
    (Background::None, "No Background"),
    (Background::Constant, "Constant"),
    (Background::Linear, "Linear"),
    (Background::Strip, "Strip"),
    (Background::Snip, "Snip"),
    (Background::Polynomial { degree: 2 }, "Degree 2 Polynomial"),
    (Background::Polynomial { degree: 3 }, "Degree 3 Polynomial"),
    (Background::Polynomial { degree: 4 }, "Degree 4 Polynomial"),
    (Background::Polynomial { degree: 5 }, "Degree 5 Polynomial"),
];

/// The values silx's `FitConfig` dialog edits: its Peak search, Constraints
/// and Background pages.
#[derive(Clone, Debug, PartialEq)]
struct FitConfigDraft {
    peak_search: PeakSearchConfig,
    flags: FitConstraintFlags,
    background: BackgroundConfig,
    /// The "Y Scaling" entry, which `flags.yscaling` takes while manual.
    yscaling: f64,
    texts: EntryTexts,
}

/// The tabs of silx `getFitConfigDialog`, in its order.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum ConfigTab {
    #[default]
    Constraints,
    PeakSearch,
    Background,
}

/// An open `QMessageBox`.
struct MessageBox {
    title: &'static str,
    text: String,
    modal: Modal,
}

impl MessageBox {
    fn open(title: &'static str, text: String) -> Self {
        Self {
            title,
            text,
            modal: Modal::open(),
        }
    }
}

/// An open `FitConfig` dialog: the page shown, the values it opened with
/// ("Undo changes") and the edits so far.
struct ConfigDialogState {
    modal: Modal,
    tab: ConfigTab,
    opened: FitConfigDraft,
    draft: FitConfigDraft,
    /// Not drawn yet: silx calls `setDefault` before showing the dialog
    /// (FitWidget.py:496-498).
    fresh: bool,
}

const CONFIG_TABS: [(ConfigTab, &str); 3] = [
    (ConfigTab::Constraints, "Constraints"),
    (ConfigTab::PeakSearch, "Peak search"),
    (ConfigTab::Background, "Background"),
];

/// The room inside the dialog's page frame at silx's size hint (a 330x326
/// dialog); a page that needs more widens it.
const CONFIG_PAGE: egui::Vec2 = egui::vec2(304.0, 242.0);

/// The body of silx `FitConfig`'s dialog. `opened` is what "Undo changes"
/// restores. Returns `Some(true)` on OK and `Some(false)` on Cancel.
fn fit_config_dialog_ui(
    ui: &mut egui::Ui,
    tab: &mut ConfigTab,
    draft: &mut FitConfigDraft,
    opened: &FitConfigDraft,
) -> Option<bool> {
    // The window's own margin is part of the dialog's.
    let margin = egui::Margin::same(LAYOUT_MARGIN) - ui.spacing().window_margin;
    egui::Frame::NONE
        .inner_margin(margin)
        .show(ui, |ui| config_dialog_layout(ui, tab, draft, opened))
        .inner
}

/// The tab widget over the button row, in silx `TabsDialog`'s layout.
fn config_dialog_layout(
    ui: &mut egui::Ui,
    tab: &mut ConfigTab,
    draft: &mut FitConfigDraft,
    opened: &FitConfigDraft,
) -> Option<bool> {
    ui.spacing_mut().item_spacing.y = FORM_ROW_SPACING;
    let titles = CONFIG_TABS.map(|(_, label)| label);
    let current = CONFIG_TABS
        .iter()
        .position(|(t, _)| t == tab)
        .unwrap_or_default();
    let fill = icons::scaled(ui.visuals().panel_fill, 251, 239);
    // The pane takes the width it is given; a window offers more than silx's.
    ui.set_max_width(CONFIG_PAGE.x + 4.0);
    let (clicked, ()) = tab_widget(ui, &titles, current, Some(fill), |ui| {
        ui.set_min_size(CONFIG_PAGE);
        config_page(ui, *tab, draft);
    });
    if let Some(i) = clicked {
        *tab = CONFIG_TABS[i].0;
        ui.ctx().request_repaint();
    }
    ui.allocate_ui(egui::vec2(CONFIG_PAGE.x + 4.0, 25.0), |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            let button = |ui: &mut egui::Ui, text, default| {
                icons::push_button(ui, text, None, false, default).clicked()
            };
            // The first auto-default button is the dialog's default.
            if button(ui, "Undo changes", true) {
                *draft = opened.clone();
                reset_entries(ui.ctx());
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if button(ui, "Cancel", false) {
                    return Some(false);
                }
                button(ui, "OK", false).then_some(true)
            })
            .inner
        })
        .inner
    })
    .inner
}

fn config_page(ui: &mut egui::Ui, tab: ConfigTab, draft: &mut FitConfigDraft) {
    match tab {
        // The page is the group box: it is given the page to fill.
        ConfigTab::Constraints => {
            ui.allocate_ui(CONFIG_PAGE, |ui| constraints_group(ui, &mut draft.flags));
        }
        ConfigTab::PeakSearch => {
            peak_search_group(
                ui,
                &mut draft.peak_search,
                &mut draft.flags,
                &mut draft.yscaling,
                &mut draft.texts,
            );
        }
        ConfigTab::Background => show_background_config(
            ui,
            &mut draft.background,
            &mut draft.flags.strip.enabled,
            &mut draft.texts.strip_threshold,
        ),
    }
}

/// The editors for every [`BackgroundConfig`] field. silx `BackgroundPage`
/// is the checkable "Subtract strip background prior to estimation" group
/// (`strip`) holding the strip and smoothing fields, disabled while unchecked.
fn show_background_config(
    ui: &mut egui::Ui,
    c: &mut BackgroundConfig,
    strip: &mut bool,
    threshold_text: &mut String,
) {
    let font = egui::TextStyle::Body.resolve(ui.style());
    let labels = [
        "Strip width (in samples)",
        "Number of iterations",
        STRIP_THRESHOLD,
    ];
    // The grid's label column is its widest label.
    let column = labels
        .iter()
        .map(|label| qt_font_metrics::text_width(ui.ctx(), &font, label))
        .fold(0.0, f32::max);
    let mut on = *strip;
    let title = form::checkable_group_box(
        ui,
        "Subtract strip background prior to estimation",
        &mut on,
        |ui| {
            ui.spacing_mut().item_spacing.x = PAGE_SPACING;
            let spin_row = |ui: &mut egui::Ui, label, value: &mut usize, tooltip| {
                ui.horizontal(|ui| {
                    let caption = field_label(ui, label, column);
                    let width = ui.available_width();
                    qt_spin_box_sized(ui, value, 1..=999_999, step_by_one, caption, tooltip, width);
                });
            };
            spin_row(
                ui,
                labels[0],
                &mut c.strip_width,
                "Width, in number of samples, of the strip operator",
            );
            spin_row(
                ui,
                labels[1],
                &mut c.strip_iterations,
                "Number of iterations of the strip algorithm",
            );
            ui.horizontal(|ui| {
                let committed = float_entry(
                    ui,
                    STRIP_THRESHOLD,
                    column,
                    threshold_text,
                    &DoubleValidator::UNBOUNDED,
                    "Factor used by the strip algorithm to decide whether a sample value \
                     should be stripped.\nThe value must be higher than the average of the \
                     2 samples at +- w times this factor.\n",
                );
                if let Some(factor) = committed {
                    c.strip_threshold_factor = factor;
                }
            });
            let mut smoothing = c.smoothing;
            let title = form::checkable_group_box(
                ui,
                "Apply smoothing prior to strip",
                &mut smoothing,
                |ui| {
                    ui.horizontal(|ui| {
                        let caption =
                            icons::qt_label(ui, "Smoothing width (Savitsky-Golay)").id;
                        let width = ui.available_width();
                        qt_spin_box_sized(
                            ui,
                            &mut c.smoothing_width,
                            3..=101,
                            step_by_two,
                            caption,
                            "Width parameter for Savitsky-Golay smoothing (number of samples, must be odd)",
                            width,
                        );
                    });
                },
            );
            if title
                .response
                .on_hover_text(
                    "Apply a smoothing before subtracting strip background in fit and estimate processes",
                )
                .changed()
            {
                c.smoothing = smoothing;
            }
        },
    );
    if title
        .response
        .on_hover_text(
            "The strip algorithm strips away peaks to compute the signal background.\n\n\
             Use these controls to configure the strip algorithm.",
        )
        .changed()
    {
        *strip = on;
    }
    ui.horizontal(|ui| {
        let caption = icons::qt_label(ui, "Snip Width").id;
        qt_spin_box(
            ui,
            &mut c.snip_width,
            SNIP_WIDTH_RANGE.0..=SNIP_WIDTH_RANGE.1,
            step_by_one,
            caption,
            "",
        );
    });
    icons::fusion_checkbox(
        ui,
        &mut c.estimate_poly_on_strip,
        "Fit polynomials on the strip background",
    );
    let mut anchors_on = c.anchors.is_some();
    if icons::fusion_checkbox(ui, &mut anchors_on, "Anchors").changed() {
        c.anchors = anchors_on.then(Vec::new);
    }
    if let Some(list) = c.anchors.as_mut() {
        let mut remove = None;
        for (i, a) in list.iter_mut().enumerate() {
            ui.horizontal(|ui| {
                let caption = icons::qt_label(ui, "x").id;
                // The `QSpinBox` holds the integer part; the anchor is
                // rewritten only by an edit.
                let mut at = a.clamp(0.0, f64::from(ANCHOR_MAX)) as u32;
                if qt_spin_box(ui, &mut at, 0..=ANCHOR_MAX, step_by_one, caption, "").changed() {
                    *a = f64::from(at);
                }
                if ui.small_button("−").clicked() {
                    remove = Some(i);
                }
            });
        }
        if let Some(i) = remove {
            list.remove(i);
        }
        if ui.small_button("+ anchor").clicked() {
            list.push(list.last().copied().unwrap_or(0.0));
        }
    }
}

/// The theory description silx shows as the background combo item's tooltip
/// (`bgtheories.THEORY[name].description`).
fn background_description(background: Background) -> &'static str {
    match background {
        Background::None => "No background function",
        Background::Constant => "Constant background",
        Background::Linear => "Linear background, parameters 'Constant' and 'Slope'",
        Background::Strip => {
            "Compute background using a strip filter\nParameters 'StripWidth', 'StripIterations'"
        }
        Background::Snip => "Compute background using a snip filter\nParameter 'SnipWidth'",
        Background::Polynomial { degree: 2 } => {
            "Quadratic polynomial background, Parameters 'a', 'b' and 'c'\ny = a*x^2 + b*x +c"
        }
        Background::Polynomial { degree: 3 } => {
            "Cubic polynomial background, Parameters 'a', 'b', 'c' and 'd'\n\
             y = a*x^3 + b*x^2 + c*x + d"
        }
        Background::Polynomial { degree: 4 } => {
            "Quartic polynomial background\ny = a*x^4 + b*x^3 + c*x^2 + d*x + e"
        }
        Background::Polynomial { .. } => {
            "Quaintic polynomial background\ny = a*x^5 + b*x^4 + c*x^3 + d*x^2 + e*x + f"
        }
    }
}

/// The combo label for `background`: its [`BACKGROUND_CHOICES`] entry, or the
/// generic [`Background::name`] when it is a non-default parameterisation.
fn background_label(background: Background) -> &'static str {
    BACKGROUND_CHOICES
        .iter()
        .find(|(bg, _)| *bg == background)
        .map(|(_, label)| *label)
        .unwrap_or_else(|| background.name())
}

/// Adopt the strip/snip configuration dialog's output (silx `FitWidget` takes
/// the `BackgroundDialog` output for its Strip / Snip theory and the shared
/// `fitconfig` keys): the filter settings go into `config`, the algorithm picks
/// the returned theory.
fn adopt_background_params(p: BackgroundParams, config: &mut BackgroundConfig) -> Background {
    config.strip_width = p.strip_width;
    config.strip_iterations = p.strip_iterations;
    config.strip_threshold_factor = p.strip_threshold;
    config.snip_width = p.snip_width;
    config.smoothing = p.smoothing;
    config.smoothing_width = p.smoothing_width;
    config.anchors = p.anchors_enabled.then(|| {
        p.anchors
            .iter()
            .filter(|&&a| a != 0)
            .map(|&a| f64::from(a))
            .collect()
    });
    match p.algorithm {
        BackgroundAlgorithm::Strip => Background::Strip,
        BackgroundAlgorithm::Snip => Background::Snip,
    }
}

/// The dialog parameters that reproduce `background` under `config`.
fn params_for_background(background: Background, config: &BackgroundConfig) -> BackgroundParams {
    let mut anchors = [0u32; 4];
    for (slot, a) in anchors
        .iter_mut()
        .zip(config.anchors.iter().flatten().copied())
    {
        *slot = a.round().max(0.0) as u32;
    }
    BackgroundParams {
        algorithm: if background == Background::Snip {
            BackgroundAlgorithm::Snip
        } else {
            BackgroundAlgorithm::Strip
        },
        strip_width: config.strip_width,
        strip_iterations: config.strip_iterations,
        strip_threshold: config.strip_threshold_factor,
        snip_width: config.snip_width,
        smoothing: config.smoothing,
        smoothing_width: config.smoothing_width,
        anchors_enabled: config.anchors.is_some(),
        anchors,
    }
}

/// A constraint "code" the user picks in the parameter table, without its
/// payload — silx `Parameters.code_options` (`Parameters.py:205-215`). This is
/// what the combo selects; the payload (`QUOTED` min/max, `FACTOR`/`DELTA`/`SUM`
/// reference + value) is then edited in the adjacent fields.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ConstraintKind {
    /// `FREE` — no restriction.
    Free,
    /// `POSITIVE` — kept positive.
    Positive,
    /// `QUOTED` — confined to a `[min, max]` interval.
    Quoted,
    /// `FIXED` — held at its starting value.
    Fixed,
    /// `FACTOR` — tied to another parameter by a multiplier.
    Factor,
    /// `DELTA` — tied to another parameter by an additive offset.
    Delta,
    /// `SUM` — the pair tied to a constant sum.
    Sum,
    /// `IGNORE` — held and stripped from the model call.
    Ignore,
    /// `ADD` — not a constraint: clones the row's peak group
    /// ([`FitWidget::add_peak_group`]).
    Add,
}

/// silx `Parameters.code_options` display string for a [`ConstraintKind`].
fn constraint_kind_label(kind: ConstraintKind) -> &'static str {
    match kind {
        ConstraintKind::Free => "FREE",
        ConstraintKind::Positive => "POSITIVE",
        ConstraintKind::Quoted => "QUOTED",
        ConstraintKind::Fixed => "FIXED",
        ConstraintKind::Factor => "FACTOR",
        ConstraintKind::Delta => "DELTA",
        ConstraintKind::Sum => "SUM",
        ConstraintKind::Ignore => "IGNORE",
        ConstraintKind::Add => "ADD",
    }
}

/// The code of an existing [`Constraint`] (drops its payload).
fn constraint_kind(constraint: Constraint) -> ConstraintKind {
    match constraint {
        Constraint::Free => ConstraintKind::Free,
        Constraint::Positive => ConstraintKind::Positive,
        Constraint::Quoted { .. } => ConstraintKind::Quoted,
        Constraint::Fixed => ConstraintKind::Fixed,
        Constraint::Factor { .. } => ConstraintKind::Factor,
        Constraint::Delta { .. } => ConstraintKind::Delta,
        Constraint::Sum { .. } => ConstraintKind::Sum,
        Constraint::Ignored => ConstraintKind::Ignore,
    }
}

/// The codes offered in the editor combo: silx `Parameters.code_options`.
const UI_CONSTRAINT_KINDS: [ConstraintKind; 9] = [
    ConstraintKind::Free,
    ConstraintKind::Positive,
    ConstraintKind::Quoted,
    ConstraintKind::Fixed,
    ConstraintKind::Factor,
    ConstraintKind::Delta,
    ConstraintKind::Sum,
    ConstraintKind::Ignore,
    ConstraintKind::Add,
];

/// Whether `constraint` ties a parameter to another (`FACTOR`/`DELTA`/`SUM`) or
/// drops it (`IGNORE`) — such a parameter cannot itself be the *reference* of a
/// tie (silx `getRelatedCandidates` excludes these, `Parameters.py:578-583`).
fn is_tied(constraint: Constraint) -> bool {
    matches!(
        constraint,
        Constraint::Factor { .. }
            | Constraint::Delta { .. }
            | Constraint::Sum { .. }
            | Constraint::Ignored
    )
}

/// The "best" related parameter for a `FACTOR`/`DELTA`/`SUM` tie on
/// `param_index`, mirroring silx `Parameters.getRelatedCandidates`
/// (`Parameters.py:565-600`): the first *other* parameter whose own constraint
/// is not itself a tie or `IGNORE` (you cannot chain ties). Returns `None` when
/// no candidate exists — silx `setCodeValue` rejects the change in that case
/// (`Parameters.py:477-479`).
///
/// silx additionally prefers the previous `relatedto` or a parameter sharing the
/// same base name; the single-peak models this editor serves have distinct
/// parameter names, so that refinement collapses to the first candidate.
fn default_related_reference(param_index: usize, constraints: &[Constraint]) -> Option<usize> {
    (0..constraints.len()).find(|&j| j != param_index && !is_tied(constraints[j]))
}

/// Build the [`Constraint`] for a newly-selected [`ConstraintKind`] on
/// parameter `param_index`, seeding silx defaults. `FACTOR`/`DELTA`/`SUM` need a
/// related parameter ([`default_related_reference`]); when none exists this
/// returns `None`, mirroring silx `setCodeValue` rejecting the selection. The
/// `QUOTED` seed `[0, 1]` is a placeholder the user edits in the min/max fields
/// (silx seeds from the fit theory's estimate, which this manual editor lacks).
fn make_constraint(
    kind: ConstraintKind,
    param_index: usize,
    constraints: &[Constraint],
) -> Option<Constraint> {
    Some(match kind {
        ConstraintKind::Free => Constraint::Free,
        ConstraintKind::Positive => Constraint::Positive,
        ConstraintKind::Quoted => Constraint::Quoted { min: 0.0, max: 1.0 },
        ConstraintKind::Fixed => Constraint::Fixed,
        ConstraintKind::Ignore => Constraint::Ignored,
        ConstraintKind::Add => return None,
        ConstraintKind::Factor => Constraint::Factor {
            reference: default_related_reference(param_index, constraints)?,
            factor: 1.0,
        },
        ConstraintKind::Delta => Constraint::Delta {
            reference: default_related_reference(param_index, constraints)?,
            delta: 0.0,
        },
        ConstraintKind::Sum => Constraint::Sum {
            reference: default_related_reference(param_index, constraints)?,
            sum: 0.0,
        },
    })
}

/// Apply the code picked for row `i`, silx `Parameters.setCodeValue`:
/// `IGNORE` ignores every parameter of the row's `group` (the rows of one
/// peak); any other code on a row that was ignored frees the rest of the
/// group. A tie with no candidate is rejected and changes nothing.
fn apply_constraint_kind(
    kind: ConstraintKind,
    i: usize,
    constraints: &mut [Constraint],
    group: std::ops::Range<usize>,
) {
    if kind == ConstraintKind::Ignore {
        constraints[group].fill(Constraint::Ignored);
        return;
    }
    let Some(new) = make_constraint(kind, i, constraints) else {
        return;
    };
    if constraints[i] == Constraint::Ignored {
        for j in group.filter(|&j| j != i) {
            constraints[j] = Constraint::Free;
        }
    }
    constraints[i] = new;
}

/// The Constraints cell of silx's `Parameters` table for parameter `i`: the
/// code combo (`UI_CONSTRAINT_KINDS`). Returns true when `ADD` was picked,
/// which silx treats as an action: the row keeps its code.
fn constraint_cell(
    ui: &mut egui::Ui,
    i: usize,
    constraints: &mut [Constraint],
    group: std::ops::Range<usize>,
) -> bool {
    let current = constraint_kind(constraints[i]);
    let mut kind = current;
    // The cell widget fills the cell's visual rect: the cell less its grid
    // line (right and bottom edges).
    let cell = ui.max_rect();
    let mut inner = ui.new_child(egui::UiBuilder::new().max_rect(egui::Rect::from_min_size(
        cell.min,
        cell.size() - egui::vec2(1.0, 1.0),
    )));
    icons::fusion_combo_sized(
        &mut inner,
        ("fit_constraint_combo", i),
        cell.size() - egui::vec2(1.0, 1.0),
        None,
        constraint_kind_label(kind),
        |ui| {
            for choice in UI_CONSTRAINT_KINDS {
                ui.selectable_value(&mut kind, choice, constraint_kind_label(choice));
            }
        },
    );
    if kind == ConstraintKind::Add {
        return true;
    }
    if kind != current {
        apply_constraint_kind(kind, i, constraints, group);
    }
    false
}

/// The two editable value columns of a constraint row (silx `val1`, `val2`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ValueColumn {
    /// "Min/Parame": the QUOTED minimum, or the FACTOR/DELTA/SUM reference name.
    Val1,
    /// "Max/Factor/Delta": the QUOTED maximum, or the FACTOR/DELTA/SUM value.
    Val2,
}

/// What silx stores for a number typed into a cell: `float(text)` written back
/// as `"%8g"` and read again; `None` when the text is not a number (silx
/// `Parameters.validate`).
fn parse_cell_number(text: &str) -> Option<f64> {
    let v: f64 = text.trim().parse().ok()?;
    Some(round_to_cell(v))
}

/// `v` as the table keeps it: written as `"%8g"` text and read back.
fn round_to_cell(v: f64) -> f64 {
    format_g(v, 0, 6).parse().unwrap_or(v)
}

/// `c` with its numeric payload rounded as the table cells hold it
/// (silx `fillFromFit` formats `val1`/`val2` with `%8g` before `cons1`/`cons2`
/// are read from them).
fn round_constraint(c: Constraint) -> Constraint {
    match c {
        Constraint::Quoted { min, max } => Constraint::Quoted {
            min: round_to_cell(min),
            max: round_to_cell(max),
        },
        Constraint::Factor { reference, factor } => Constraint::Factor {
            reference,
            factor: round_to_cell(factor),
        },
        Constraint::Delta { reference, delta } => Constraint::Delta {
            reference,
            delta: round_to_cell(delta),
        },
        Constraint::Sum { reference, sum } => Constraint::Sum {
            reference,
            sum: round_to_cell(sum),
        },
        other => other,
    }
}

/// The texts the QUOTED cells of a row show: the typed `(val1, val2)` while
/// they still describe `constraint`'s bounds, else the bounds themselves.
/// silx keeps `val1`/`val2` as typed and swaps only `cons1`/`cons2`.
fn quoted_cell_values(constraint: Constraint, typed: Option<&(f64, f64)>) -> (f64, f64) {
    let Constraint::Quoted { min, max } = constraint else {
        return (0.0, 0.0);
    };
    match typed {
        Some(&(a, b)) if (a.min(b), a.max(b)) == (min, max) => (a, b),
        _ => (min, max),
    }
}

/// Apply the text typed into a value cell of row `i`, as silx `onCellChanged`
/// does: unparsable text, or a reference that is not a candidate name, leaves
/// the constraint as it was. QUOTED remembers the typed pair in `typed` and
/// sets the bounds to its min and max (`configureLine` swaps `cons1`/`cons2`).
fn apply_value_text(
    constraints: &mut [Constraint],
    i: usize,
    column: ValueColumn,
    text: &str,
    names: &[String],
    typed: &mut HashMap<usize, (f64, f64)>,
) {
    let tieable: Vec<bool> = constraints
        .iter()
        .enumerate()
        .map(|(j, c)| j != i && !is_tied(*c))
        .collect();
    let shown = quoted_cell_values(constraints[i], typed.get(&i));
    match (&mut constraints[i], column) {
        (Constraint::Quoted { min, max }, col) => {
            let Some(v) = parse_cell_number(text) else {
                return;
            };
            let pair = match col {
                ValueColumn::Val1 => (v, shown.1),
                ValueColumn::Val2 => (shown.0, v),
            };
            (*min, *max) = (pair.0.min(pair.1), pair.0.max(pair.1));
            typed.insert(i, pair);
        }
        (
            Constraint::Factor { reference, .. }
            | Constraint::Delta { reference, .. }
            | Constraint::Sum { reference, .. },
            ValueColumn::Val1,
        ) => {
            if let Some(j) = names
                .iter()
                .enumerate()
                .position(|(j, n)| n == text && tieable[j])
            {
                *reference = j;
            }
        }
        (
            Constraint::Factor { factor: v, .. }
            | Constraint::Delta { delta: v, .. }
            | Constraint::Sum { sum: v, .. },
            ValueColumn::Val2,
        ) => {
            if let Some(n) = parse_cell_number(text) {
                *v = n;
            }
        }
        _ => {}
    }
}

/// A text cell: plain text like silx's table cells until it has focus (silx's
/// editor), keeps what the user types meanwhile, and returns the text when
/// editing finishes with a change.
fn text_cell(ui: &mut egui::Ui, id: egui::Id, shown: &str) -> Option<String> {
    let buffer = id.with("buffer");
    let mut text = ui
        .data_mut(|d| d.get_temp::<String>(buffer))
        .unwrap_or_else(|| shown.to_string());
    let editing = ui.memory(|m| m.has_focus(id));
    let response = ui.add(
        egui::TextEdit::singleline(&mut text)
            .id(id)
            .frame(egui::Frame::NONE.fill(if editing {
                ui.visuals().extreme_bg_color
            } else {
                egui::Color32::TRANSPARENT
            }))
            .desired_width(ui.available_width()),
    );
    if response.has_focus() {
        ui.data_mut(|d| d.insert_temp(buffer, text.clone()));
    } else {
        ui.data_mut(|d| d.remove_temp::<String>(buffer));
    }
    (response.lost_focus() && text != shown).then_some(text)
}

/// The "Min/Parame" and "Max/Factor/Delta" cells of parameter `i` (silx
/// `val1`/`val2`): the QUOTED min and max, or the FACTOR/DELTA/SUM reference
/// parameter name and its value, edited as text; empty for the other codes.
fn constraint_value_cells(
    ui: &mut egui::Ui,
    i: usize,
    names: &[String],
    constraints: &mut [Constraint],
    typed: &mut HashMap<usize, (f64, f64)>,
) {
    let (val1, val2) = match constraints[i] {
        Constraint::Quoted { .. } => {
            let (a, b) = quoted_cell_values(constraints[i], typed.get(&i));
            (value_cell_text(a), value_cell_text(b))
        }
        Constraint::Factor {
            reference,
            factor: v,
        }
        | Constraint::Delta {
            reference,
            delta: v,
        }
        | Constraint::Sum { reference, sum: v } => (
            names.get(reference).cloned().unwrap_or_default(),
            value_cell_text(v),
        ),
        _ => {
            for col in [6, 7] {
                table_cell(ui, col, ROW_HEIGHT, false, |_| {});
            }
            return;
        }
    };
    for (column, shown) in [(ValueColumn::Val1, val1), (ValueColumn::Val2, val2)] {
        let id = egui::Id::new(("fit_value_cell", i, column as u8));
        let col = 6 + column as usize;
        if let Some(text) = table_cell(ui, col, ROW_HEIGHT, false, |ui| text_cell(ui, id, &shown)) {
            apply_value_text(constraints, i, column, &text, names, typed);
        }
    }
}

/// The fit functions of the [`FitWidget`] combo: silx `fittheories.THEORY`,
/// in its order. `Gaussians` is the multi-peak Gaussian fit with peak search;
/// the other peak theories fit one peak.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FitModelChoice {
    /// silx theory "Gaussians".
    Gaussians,
    /// silx theory "Lorentz".
    Lorentz,
    /// silx theory "Area Gaussians".
    AreaGaussians,
    /// silx theory "Area Lorentz".
    AreaLorentz,
    /// silx theory "Pseudo-Voigt Line".
    PseudoVoigtLine,
    /// silx theory "Area Pseudo-Voigt".
    AreaPseudoVoigt,
    /// silx theory "Split Gaussian".
    SplitGaussian,
    /// silx theory "Split Lorentz".
    SplitLorentz,
    /// silx theory "Split Pseudo-Voigt".
    SplitPseudoVoigt,
    /// silx theory "Split Pseudo-Voigt 2".
    SplitPseudoVoigt2,
    /// silx theory "Step Down".
    StepDown,
    /// silx theory "Step Up".
    StepUp,
    /// silx theory "Slit".
    Slit,
    /// silx theory "Atan".
    Atan,
    /// silx theory "Hypermet".
    Hypermet,
    /// silx theory "Degree 2 Polynomial".
    Polynomial2,
    /// silx theory "Degree 3 Polynomial".
    Polynomial3,
    /// silx theory "Degree 4 Polynomial".
    Polynomial4,
    /// silx theory "Degree 5 Polynomial".
    Polynomial5,
}

impl FitModelChoice {
    /// All choices, in display order.
    pub const ALL: [FitModelChoice; 19] = [
        FitModelChoice::Gaussians,
        FitModelChoice::Lorentz,
        FitModelChoice::AreaGaussians,
        FitModelChoice::AreaLorentz,
        FitModelChoice::PseudoVoigtLine,
        FitModelChoice::AreaPseudoVoigt,
        FitModelChoice::SplitGaussian,
        FitModelChoice::SplitLorentz,
        FitModelChoice::SplitPseudoVoigt,
        FitModelChoice::SplitPseudoVoigt2,
        FitModelChoice::StepDown,
        FitModelChoice::StepUp,
        FitModelChoice::Slit,
        FitModelChoice::Atan,
        FitModelChoice::Hypermet,
        FitModelChoice::Polynomial2,
        FitModelChoice::Polynomial3,
        FitModelChoice::Polynomial4,
        FitModelChoice::Polynomial5,
    ];

    /// Display name for the combo box (the silx theory name).
    pub fn label(self) -> &'static str {
        match self {
            FitModelChoice::Gaussians => "Gaussians",
            FitModelChoice::Lorentz => "Lorentz",
            FitModelChoice::AreaGaussians => "Area Gaussians",
            FitModelChoice::AreaLorentz => "Area Lorentz",
            FitModelChoice::PseudoVoigtLine => "Pseudo-Voigt Line",
            FitModelChoice::AreaPseudoVoigt => "Area Pseudo-Voigt",
            FitModelChoice::SplitGaussian => "Split Gaussian",
            FitModelChoice::SplitLorentz => "Split Lorentz",
            FitModelChoice::SplitPseudoVoigt => "Split Pseudo-Voigt",
            FitModelChoice::SplitPseudoVoigt2 => "Split Pseudo-Voigt 2",
            FitModelChoice::StepDown => "Step Down",
            FitModelChoice::StepUp => "Step Up",
            FitModelChoice::Slit => "Slit",
            FitModelChoice::Atan => "Atan",
            FitModelChoice::Hypermet => "Hypermet",
            FitModelChoice::Polynomial2 => "Degree 2 Polynomial",
            FitModelChoice::Polynomial3 => "Degree 3 Polynomial",
            FitModelChoice::Polynomial4 => "Degree 4 Polynomial",
            FitModelChoice::Polynomial5 => "Degree 5 Polynomial",
        }
    }

    /// The theory description silx shows as the combo item's tooltip
    /// (`fittheories.THEORY[name].description`).
    pub fn description(self) -> &'static str {
        match self {
            FitModelChoice::Gaussians => "Gaussian functions",
            FitModelChoice::Lorentz => "Lorentzian functions",
            FitModelChoice::AreaGaussians => "Gaussian functions (area)",
            FitModelChoice::AreaLorentz => "Lorentzian functions (area)",
            FitModelChoice::PseudoVoigtLine => "Pseudo-Voigt functions",
            FitModelChoice::AreaPseudoVoigt => "Pseudo-Voigt functions (area)",
            FitModelChoice::SplitGaussian => "Asymmetric gaussian functions",
            FitModelChoice::SplitLorentz => "Asymmetric lorentzian functions",
            FitModelChoice::SplitPseudoVoigt => "Asymmetric pseudo-Voigt functions",
            FitModelChoice::SplitPseudoVoigt2 => "Asymmetric pseudo-Voigt functions",
            FitModelChoice::StepDown => "Step down function",
            FitModelChoice::StepUp => "Step up function",
            FitModelChoice::Slit => "Slit function",
            FitModelChoice::Atan => "Arctan step up function",
            FitModelChoice::Hypermet => "Hypermet functions",
            FitModelChoice::Polynomial2 => "Degree 2 polynomial\ny = a*x^2 + b*x +c",
            FitModelChoice::Polynomial3 => "Degree 3 polynomial\ny = a*x^3 + b*x^2 + c*x + d",
            FitModelChoice::Polynomial4 => {
                "Degree 4 polynomial\ny = a*x^4 + b*x^3 + c*x^2 + d*x + e"
            }
            FitModelChoice::Polynomial5 => {
                "Degree 5 polynomial\ny = a*x^5 + b*x^4 + c*x^3 + d*x^2 + e*x + f"
            }
        }
    }

    /// The [`PeakModel`] this choice fits (every theory has one).
    pub fn peak_model(self) -> Option<PeakModel> {
        match self {
            FitModelChoice::Gaussians => Some(PeakModel::Gaussian),
            FitModelChoice::Lorentz => Some(PeakModel::Lorentzian),
            FitModelChoice::AreaGaussians => Some(PeakModel::GaussianArea),
            FitModelChoice::AreaLorentz => Some(PeakModel::LorentzianArea),
            FitModelChoice::PseudoVoigtLine => Some(PeakModel::PseudoVoigt),
            FitModelChoice::AreaPseudoVoigt => Some(PeakModel::AreaPseudoVoigt),
            FitModelChoice::SplitGaussian => Some(PeakModel::SplitGaussian),
            FitModelChoice::SplitLorentz => Some(PeakModel::SplitLorentzian),
            FitModelChoice::SplitPseudoVoigt => Some(PeakModel::SplitPseudoVoigt),
            FitModelChoice::SplitPseudoVoigt2 => Some(PeakModel::SplitPseudoVoigt2),
            FitModelChoice::StepDown => Some(PeakModel::StepDown),
            FitModelChoice::StepUp => Some(PeakModel::StepUp),
            FitModelChoice::Slit => Some(PeakModel::Slit),
            FitModelChoice::Atan => Some(PeakModel::AtanStepUp),
            FitModelChoice::Hypermet => Some(PeakModel::Hypermet),
            FitModelChoice::Polynomial2 => Some(PeakModel::Polynomial2),
            FitModelChoice::Polynomial3 => Some(PeakModel::Polynomial3),
            FitModelChoice::Polynomial4 => Some(PeakModel::Polynomial4),
            FitModelChoice::Polynomial5 => Some(PeakModel::Polynomial5),
        }
    }
}

/// The "Peak search" part of silx `FitConfig` (`AutoFwhm`, `FwhmPoints`,
/// `Sensitivity`; defaults from `fittheories.CONFIG`): how the multi-gaussian
/// estimation searches peaks.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PeakSearchConfig {
    /// Guess the search FWHM from the data instead of using `fwhm_points`.
    pub auto_fwhm: bool,
    pub fwhm_points: u32,
    pub sensitivity: f64,
}

impl Default for PeakSearchConfig {
    fn default() -> Self {
        Self {
            auto_fwhm: true,
            fwhm_points: 8,
            sensitivity: DEFAULT_FIT_SENSITIVITY,
        }
    }
}

impl PeakSearchConfig {
    /// Search width in samples (silx `estimate_height_position_fwhm`: below 3
    /// is raised to 3).
    pub fn search_fwhm(&self, y: &[f64]) -> f64 {
        let fwhm = if self.auto_fwhm {
            guess_fwhm(y)
        } else {
            f64::from(self.fwhm_points)
        };
        fwhm.max(3.0)
    }

    /// Sensitivity, raised to 1 when lower (silx lower limit that filters
    /// noise peaks).
    pub fn search_sensitivity(&self) -> f64 {
        self.sensitivity.max(1.0)
    }
}

/// A window widget to perform curve fitting on 1D data and display the result.
pub struct FitWidget {
    win: crate::widget::detached::DetachedWindow,
    open: bool,
    /// Whether [`Self::show`] draws the floating window (silx's FitWidget is a
    /// window); a host that lays out [`Self::ui`] itself turns it off.
    popup: bool,
    /// The window title (silx `FitAction` sets it from the fitted item and range).
    title: String,

    // Data
    x_data: Vec<f64>,
    y_data: Vec<f64>,

    // Fit state
    fit_result: Option<FitResult>,
    /// The last successful fit's drawn points `(x, y_fit)`: the ranged, finite-x
    /// samples with the model over them, NaN where the data's y is not finite. Exposed via
    /// [`Self::fit_curve`] so the source plot can overlay the result (silx
    /// FitAction `handle_signal`, actions/fit.py:429-451). Cleared on new
    /// data and on a failed fit.
    fit_points: Option<(Vec<f64>, Vec<f64>)>,

    // Iterative-fit state (Wave 5, additive).
    selected_choice: FitModelChoice,
    iterative_result: Option<IterativeFitResult>,
    /// Optional fit range `[xmin, xmax]`; `None` fits the whole curve
    /// (silx `FitWidget` xmin/xmax).
    fit_range: Option<(f64, f64)>,
    /// Background theory fitted together with the function (silx `FitWidget`
    /// background combo).
    background: Background,
    /// Strip/Snip parameter dialog opened by the Background "Configure" button.
    background_dialog: crate::widget::background_widget::BackgroundDialog,
    /// The text of silx's "Status:" line (`FitManager.state`).
    status: &'static str,
    /// silx `FitManager.chisq`, the "Reduced chisq:" field. With `status` it
    /// is written only where Estimate and Start Fit run (silx `fitStatus`).
    chisq: Option<f64>,
    /// silx `QMessageBox` raised by Estimate / Start Fit: window title and text.
    message: Option<MessageBox>,
    /// silx `FitConfig` dialog while open (`Some`); edits a draft until OK.
    config_dialog: Option<ConfigDialogState>,
    /// Per-parameter constraints for the current single-peak model (silx
    /// `FitWidget` parameter table). Resynced (cleared to all-`Free`) whenever
    /// the selected model's parameter count changes; empty until first synced.
    constraints: Vec<Constraint>,
    /// What the estimate last produced for `constraints`; when a fresh estimate
    /// differs (model, switches or data changed) the table is refilled from it,
    /// as silx's estimate step does, and edits survive until then.
    estimated_constraints: Vec<Constraint>,
    /// The `(val1, val2)` pair typed into each QUOTED row, by row ([`quoted_cell_values`]).
    quoted_typed: HashMap<usize, (f64, f64)>,
    /// The table's Estimation column: the background's parameters, then the
    /// function's (silx `FitManager.fit_results`). `None` until the first fit
    /// populates it; the next fit then starts from these (possibly edited)
    /// values. Reset on data or model change.
    initial_params: Option<Vec<f64>>,
    /// `initial_params` was estimated or entered since the data was set, so
    /// [`Self::perform_fit_choice`] fits it as it is.
    seeded: bool,
    /// Row names of the estimation table for choices without a fixed
    /// parameter list (Linear, Gaussian estimate, multi-peak Gaussians);
    /// filled with `initial_params` by [`FitWidget::estimate`].
    estimation_names: Vec<String>,
    /// silx `bgtheories.CONFIG`: the settings the background theory runs with.
    background_config: BackgroundConfig,
    /// Peak search settings of the multi-gaussian choice (silx `FitConfig`).
    peak_search: PeakSearchConfig,
    /// Constraint switches for the multi-gaussian estimate (silx `FitConfig`).
    fit_flags: FitConstraintFlags,
    /// silx `Yscaling` as last configured, kept while the scaling is automatic.
    yscaling: f64,
    /// silx `WeightFlag`: weight the fit.
    weight_flag: bool,
    /// silx `WeightCheckBox`: unchecked until clicked, and no setter or data
    /// moves it; a click writes its state to `weight_flag`.
    weight_box: bool,
    /// Per-sample uncertainties of `y_data` (silx `sigmay0`), the weights in
    /// place of `sqrt(y)`.
    sigma_data: Option<Vec<f64>>,
    /// Signals not yet taken by [`Self::drain_events`].
    events: Vec<FitWidgetEvent>,
}

/// Plot id of the background preview: `plot_id` with a bit no caller's id sets.
const BACKGROUND_PLOT_ID_BIT: PlotId = 1 << 60;

impl FitWidget {
    /// Create a new FitWidget. The fit result is shown on the plot that owns it
    /// as the `Fit <legend>` curve (silx `FitAction`); `render_state` and
    /// `plot_id` serve the preview plot of the background dialog.
    pub fn new(render_state: &RenderState, plot_id: PlotId) -> Self {
        Self {
            win: crate::widget::detached::DetachedWindow::new(
                egui::Id::new(plot_id).with("fit_widget"),
                egui::vec2(430.0, 393.0),
            ),
            open: false,
            popup: true,
            title: "Fit Widget".to_owned(),
            x_data: Vec::new(),
            y_data: Vec::new(),
            fit_result: None,
            fit_points: None,
            selected_choice: FitModelChoice::Gaussians,
            iterative_result: None,
            fit_range: None,
            background: Background::None,
            background_dialog: crate::widget::background_widget::BackgroundDialog::new(
                render_state,
                plot_id | BACKGROUND_PLOT_ID_BIT,
            ),
            config_dialog: None,
            status: "Ready",
            chisq: None,
            message: None,
            constraints: Vec::new(),
            estimated_constraints: Vec::new(),
            quoted_typed: HashMap::new(),
            initial_params: None,
            seeded: false,
            estimation_names: Vec::new(),
            background_config: BackgroundConfig::default(),
            peak_search: PeakSearchConfig::default(),
            fit_flags: FitConstraintFlags::default(),
            yscaling: 1.0,
            weight_flag: false,
            weight_box: false,
            sigma_data: None,
            events: Vec::new(),
        }
    }

    /// The events of the Estimate and Start Fit runs since the last call, in
    /// order. [`Self::perform_fit_choice`] emits none, as silx `FitManager.fit`.
    pub fn drain_events(&mut self) -> Vec<FitWidgetEvent> {
        std::mem::take(&mut self.events)
    }

    /// Whether the fit is weighted (silx `WeightFlag`).
    pub fn weight_flag(&self) -> bool {
        self.weight_flag
    }

    /// Weight the fit by the data's `sigma`, or `sqrt(y)` without one (silx
    /// `configure(WeightFlag=)`, which leaves the "Weighted fit" box as is).
    pub fn set_weight_flag(&mut self, flag: bool) {
        self.weight_flag = flag;
    }

    /// Set the fit range `[xmin, xmax]`; only points inside it are fitted
    /// (silx `FitWidget` xmin/xmax). Pass `None` to fit the whole curve.
    pub fn set_fit_range(&mut self, range: Option<(f64, f64)>) {
        self.fit_range = range;
    }

    /// The configured fit range, if any (silx `FitAction.getXRange`).
    pub fn fit_range(&self) -> Option<(f64, f64)> {
        self.fit_range
    }

    /// The last successful fit's `(x, y_fit)` points — the ranged, finite-x
    /// samples with the fitted model over them, NaN where the data's y is not
    /// finite (silx `gendata`). `None` while
    /// no fit has run, after a failed fit, or after new data. This is what
    /// silx overlays on the source plot as the `Fit <legend>` curve
    /// ([`PlotWidget::sync_fit_overlay`]; silx actions/fit.py:429-451).
    ///
    /// [`PlotWidget::sync_fit_overlay`]: crate::PlotWidget::sync_fit_overlay
    pub fn fit_curve(&self) -> Option<(&[f64], &[f64])> {
        self.fit_points
            .as_ref()
            .map(|(x, y)| (x.as_slice(), y.as_slice()))
    }

    /// The multi-gaussian peak search settings (silx `FitConfig`).
    pub fn peak_search(&self) -> PeakSearchConfig {
        self.peak_search
    }

    /// The flags a fit runs with: [`Self::constraint_flags`] with the
    /// estimation strip's smoothing/width/iterations/threshold taken from the
    /// background settings — silx shares those `fitconfig` keys between the
    /// theory estimators and the background theories.
    fn estimator_flags(&self) -> FitConstraintFlags {
        let bg = &self.background_config;
        let mut flags = self.fit_flags;
        flags.strip.smoothing = bg.smoothing;
        flags.strip.smoothing_width = bg.smoothing_width;
        flags.strip.width = bg.strip_width;
        flags.strip.iterations = bg.strip_iterations;
        flags.strip.threshold_factor = bg.strip_threshold_factor;
        flags
    }

    /// The multi-gaussian constraint switches (silx `FitConfig` constraints).
    pub fn constraint_flags(&self) -> FitConstraintFlags {
        self.fit_flags
    }

    /// The per-parameter constraint table of the selected single-peak model.
    pub fn parameter_constraints(&self) -> &[Constraint] {
        &self.constraints
    }

    /// Replace the multi-gaussian constraint switches.
    pub fn set_constraint_flags(&mut self, flags: FitConstraintFlags) {
        self.fit_flags = flags;
    }

    /// Replace the peak search settings.
    pub fn set_peak_search(&mut self, config: PeakSearchConfig) {
        self.peak_search = config;
    }

    /// The currently selected fit model choice.
    pub fn selected_choice(&self) -> FitModelChoice {
        self.selected_choice
    }

    /// Set the selected fit model choice.
    pub fn set_selected_choice(&mut self, choice: FitModelChoice) {
        if choice != self.selected_choice {
            self.selected_choice = choice;
            self.clear_estimate();
        }
    }

    /// The background theory fitted together with the function (silx
    /// `FitWidget` background combo).
    pub fn fit_background(&self) -> Background {
        self.background
    }

    /// Set the background theory. Its parameters are fitted together with the
    /// function's and the displayed curve is their sum.
    pub fn set_fit_background(&mut self, background: Background) {
        if background != self.background {
            self.background = background;
            self.clear_estimate();
        }
    }

    /// The background settings (silx `bgtheories.CONFIG`).
    pub fn background_config(&self) -> &BackgroundConfig {
        &self.background_config
    }

    /// Replace the background settings used by the next fit.
    pub fn set_background_config(&mut self, config: BackgroundConfig) {
        self.background_config = config;
    }

    /// The constraint of each table row, the background's rows first (silx
    /// `FitWidget` parameter table). Empty until first synced.
    pub fn param_constraints(&self) -> &[Constraint] {
        &self.constraints
    }

    /// Set the constraint of each table row. The vector is resynced to
    /// all-`Free` if its length stops matching the number of rows.
    pub fn set_param_constraints(&mut self, constraints: Vec<Constraint>) {
        self.constraints = constraints;
    }

    /// The table's Estimation column, the background's rows first, once an
    /// estimate or an edit has filled it.
    pub fn initial_params(&self) -> Option<&[f64]> {
        self.initial_params.as_deref()
    }

    /// Set the Estimation column the next fit starts from, the background's
    /// rows first. Dropped if the length stops matching the table's rows.
    pub fn set_initial_params(&mut self, params: Option<Vec<f64>>) {
        self.seeded = true;
        self.initial_params = params;
    }

    /// The parameter names of the table's rows (silx `FitManager.get_names`):
    /// the background's, then the function's.
    pub fn parameter_names(&self) -> Vec<String> {
        if !self.estimation_names.is_empty() {
            return self.estimation_names.clone();
        }
        let model = self
            .selected_choice
            .peak_model()
            .expect("every choice has a model");
        // silx lists one peak's rows before any estimate.
        let n = self
            .initial_params
            .as_ref()
            .and_then(|p| p.len().checked_sub(self.background_rows()))
            .unwrap_or(model.param_names().len());
        self.row_names(model, n)
    }

    /// How many rows the background theory puts ahead of the function's.
    fn background_rows(&self) -> usize {
        self.background.param_names().len()
    }

    /// The names of the table with `n` function parameters.
    fn row_names(&self, model: PeakModel, n: usize) -> Vec<String> {
        let mut names = self.background.param_names();
        names.extend(model.param_names_for(n));
        names
    }

    /// The Fit Value column (silx `FitManager.get_fitted_parameters`): the
    /// fitted value of each table row, `None` before a fit.
    pub fn fitted_parameters(&self) -> Option<Vec<f64>> {
        let r = self.fit_result.as_ref()?;
        Some(self.table_column(&r.parameters))
    }

    /// The Sigma column (silx `fit_results["sigma"]`): the uncertainty of each
    /// table row's fitted value, `None` before a fit.
    pub fn parameter_sigmas(&self) -> Option<Vec<f64>> {
        Some(self.table_column(self.iterative_result.as_ref()?.uncertainties()))
    }

    /// A per-fit-parameter `column` over the table's rows: 0 for rows added
    /// since the fit (silx `addGroup` leaves the other rows' results alone).
    fn table_column(&self, column: &[f64]) -> Vec<f64> {
        let mut out = column.to_vec();
        out.resize(self.parameter_names().len(), 0.0);
        out
    }

    /// Keep the table's per-parameter state sized for `model` without
    /// re-estimating (silx refills it only on Estimate).
    fn sync_table_len(&mut self, model: PeakModel) {
        let nb = self.background_rows();
        if self.initial_params.as_ref().is_some_and(|p| {
            p.len()
                .checked_sub(nb)
                .is_none_or(|n| !model.fits_parameter_count(n))
        }) {
            self.initial_params = None;
        }
        let n = self.parameter_names().len();
        if self.constraints.len() != n {
            self.constraints = vec![Constraint::Free; n];
            self.estimated_constraints.clear();
        }
    }

    /// silx `FitWidget.__initialParameters`: a new theory or background
    /// empties the parameter table. It emits nothing, so the fit curve stays.
    fn clear_estimate(&mut self) {
        self.fit_result = None;
        self.iterative_result = None;
        self.initial_params = None;
        self.estimation_names.clear();
        self.constraints.clear();
        self.estimated_constraints.clear();
    }

    /// The result (covariance / chi-square) of the fit whose values the table
    /// shows: the last successful one, kept through a failed Estimate or fit.
    pub fn iterative_result(&self) -> Option<&IterativeFitResult> {
        self.iterative_result.as_ref()
    }

    /// The window title.
    pub fn title(&self) -> &str {
        &self.title
    }

    /// Set the window title (silx `FitAction.__updateFitWidget`).
    pub fn set_title(&mut self, title: impl Into<String>) {
        self.title = title.into();
    }

    /// Is the window currently open?
    pub fn is_open(&self) -> bool {
        self.open
    }

    /// Open or close the window.
    pub fn set_open(&mut self, open: bool) {
        self.open = open;
    }

    /// Does [`Self::show`] draw the floating window? Default `true`.
    pub fn popup(&self) -> bool {
        self.popup
    }

    /// Turn the floating window off for a host that draws [`Self::ui`] itself;
    /// the widget stays open and synced.
    pub fn set_popup(&mut self, popup: bool) {
        self.popup = popup;
    }

    /// Set the data to fit. The parameter table and the status line stay
    /// (silx `setData`); [`Self::fit_curve`] is `None` until the next fit.
    pub fn set_data(&mut self, x: &[f64], y: &[f64]) {
        self.set_data_with_sigma(x, y, None);
    }

    /// The X data being fitted, `None` before any data is set (silx
    /// `FitAction.getXData`).
    pub fn x_data(&self) -> Option<&[f64]> {
        (!self.x_data.is_empty()).then_some(self.x_data.as_slice())
    }

    /// The Y data being fitted, `None` before any data is set (silx
    /// `FitAction.getYData`).
    pub fn y_data(&self) -> Option<&[f64]> {
        (!self.y_data.is_empty()).then_some(self.y_data.as_slice())
    }

    /// Set the data to fit with per-sample uncertainties `sigma` (silx
    /// `setData(sigmay=...)`), which turn the weight flag on.
    pub fn set_data_with_sigma(&mut self, x: &[f64], y: &[f64], sigma: Option<&[f64]>) {
        self.x_data = x.to_vec();
        self.y_data = y.to_vec();
        self.sigma_data = sigma.map(<[f64]>::to_vec);
        self.weight_flag |= sigma.is_some();

        self.fit_points = None;
        self.seeded = false;
    }

    /// Restrict the data to the configured fit range, if any, keeping only
    /// finite samples. Returns owned `(xs, ys)` of the fit-ready points (silx
    /// `FitWidget` xmin/xmax plus FitManager's `_finite_mask`).
    fn ranged_data(&self) -> (Vec<f64>, Vec<f64>) {
        fit_ready_data(&self.x_data, &self.y_data, self.fit_range)
    }

    /// The weights of [`Self::ranged_data`]; `Err` when the fit must fail.
    fn ranged_sigma(&self) -> Result<Option<Vec<f64>>, ()> {
        fit_ready_sigma(
            &self.x_data,
            &self.y_data,
            self.sigma_data.as_deref(),
            self.weight_flag,
            self.fit_range,
        )
    }

    /// silx `FitWidget.estimate`: fill the estimation column and the
    /// constraints from the selected function's estimator, without fitting. A
    /// failure opens silx's "Estimate Error" message box.
    pub fn estimate(&mut self) {
        if self.x_data.is_empty() {
            return;
        }
        self.events.push(FitWidgetEvent::EstimateStarted);
        match self.run_estimate(true) {
            Ok(()) => self.events.push(FitWidgetEvent::EstimateFinished),
            Err(e) => {
                let text = format!("Error on estimate: {e}");
                self.message = Some(MessageBox::open("Estimate Error", text));
                self.events.push(FitWidgetEvent::EstimateFailed);
            }
        }
    }

    /// [`Self::estimate`]; `as_table_text` rounds the values as the table
    /// cells hold them (silx `FitWidget.estimate` fills the table, which keeps
    /// `"%8g"` text), where `FitManager.fit` keeps the estimator's values.
    fn run_estimate(&mut self, as_table_text: bool) -> Result<(), FitError> {
        if self.x_data.is_empty() {
            return Ok(());
        }
        self.begin_run("Estimate in progress");
        // silx `FitManager.estimate` hands the background and the function
        // estimators the same data.
        let (xs, ys) = self.ranged_data();
        let model = self
            .selected_choice
            .peak_model()
            .expect("every choice has a model");
        let seed = model
            .estimate_peaks(
                &xs,
                &ys,
                self.peak_search.search_fwhm(&ys),
                self.peak_search.search_sensitivity(),
                &self.estimator_flags(),
            )
            .map(|(p0, constraints)| {
                FitSeed {
                    names: model.param_names_for(p0.len()),
                    p0,
                    constraints,
                }
                .over_background(
                    self.background.with(&self.background_config),
                    &xs,
                    &ys,
                )
            });
        match seed {
            Ok(FitSeed {
                names,
                mut p0,
                mut constraints,
            }) => {
                if as_table_text {
                    p0.iter_mut().for_each(|v| *v = round_to_cell(*v));
                    constraints
                        .iter_mut()
                        .for_each(|c| *c = round_constraint(*c));
                }
                self.estimation_names = names;
                self.initial_params = Some(p0);
                self.seeded = true;
                self.constraints = constraints.clone();
                self.estimated_constraints = constraints;
                // The new rows have no fit value; the fit curve stays.
                self.fit_result = None;
                self.iterative_result = None;
                self.status = "Ready to Fit";
                Ok(())
            }
            Err(e) => {
                // silx sets "Estimate failed" only for the LinAlgError it
                // catches; any other exception leaves it "in progress".
                if e.is_lin_alg_error() {
                    self.status = ESTIMATE_FAILED;
                }
                Err(e)
            }
        }
    }

    /// silx `Parameters.addGroup` (the combo's `ADD`): append one more parameter
    /// group to the table, named with the next group number, estimated 0 and
    /// FREE. Only the multi-peak models have a group to clone; for the others
    /// (one fixed parameter set) nothing is added.
    pub fn add_peak_group(&mut self) {
        let Some(model) = self.selected_choice.peak_model() else {
            return;
        };
        if !model.is_multi_peak() {
            return;
        }
        let group = model.param_names().len();
        let n = self.parameter_names().len();
        let new_n = n + group;
        let mut p0 = self
            .initial_params
            .take()
            .filter(|p| p.len() == n)
            .unwrap_or_else(|| vec![0.0; n]);
        p0.resize(new_n, 0.0);
        self.initial_params = Some(p0);
        self.constraints.resize(new_n, Constraint::Free);
        if !self.estimation_names.is_empty() {
            self.estimation_names = self.row_names(model, new_n - self.background_rows());
        }
    }

    /// silx `FitWidget.startFit`: fit the selected function from the table
    /// (`FitManager.runfit`): the Estimation column and the constraints seed
    /// the fit, which writes the Fit Value and Sigma columns only. An empty
    /// table fails, as silx's `runfit` does. A failure opens silx's "Fit
    /// Error" message box.
    pub fn start_fit(&mut self) {
        if self.x_data.is_empty() || self.y_data.is_empty() {
            return;
        }
        self.events.push(FitWidgetEvent::FitStarted);
        match self.run_fit() {
            Ok(()) => self.events.push(FitWidgetEvent::FitFinished),
            Err(e) => {
                let text = format!("Error on Fit: {e}");
                self.message = Some(MessageBox::open("Fit Error", text));
                self.events.push(FitWidgetEvent::FitFailed);
            }
        }
    }

    /// The fit of [`Self::start_fit`], returning the text of the exception silx would
    /// show in its "Fit Error" box. Like silx, only a singular matrix sets the
    /// "Fit failed" status; with no free row the status stays "Fit in progress".
    fn run_fit(&mut self) -> Result<(), FitError> {
        if self.x_data.is_empty() || self.y_data.is_empty() {
            return Ok(());
        }
        self.begin_run("Fit in progress");
        // silx hides the fit curve on `FitStarted` (actions/fit.py:449-451);
        // only a successful fit draws it again.
        self.fit_points = None;
        let Some(p0) = self.initial_params.clone() else {
            self.fail_fit();
            return Err(FitError::SingularMatrix);
        };
        let Ok(sigma) = self.ranged_sigma() else {
            self.fail_fit();
            return Err(FitError::SingularMatrix);
        };
        let rows_free = (0..p0.len()).any(|i| {
            self.constraints
                .get(i)
                .is_none_or(|c| !matches!(c, Constraint::Fixed) && !is_tied(*c))
        });
        if !rows_free {
            return Err(FitError::NoFreeParameters);
        }
        let (xs, ys) = self.ranged_data();
        let opts = SolverOptions::weighted(sigma.as_deref());
        let constraints = if self.constraints.len() == p0.len() {
            self.constraints.clone()
        } else {
            vec![Constraint::Free; p0.len()]
        };
        let background = self.background.with(&self.background_config);
        // The fit curve is drawn over the in-range points so the displayed fit
        // matches what was fitted. With a background theory the curve is the
        // total and the solver keeps the background's parameters first.
        let model = self
            .selected_choice
            .peak_model()
            .expect("every choice has a model");
        let fitted: Result<IterativeFitResult, FitError> = if self.background == Background::None {
            fit_peak_from(model, &xs, &ys, &p0, &constraints, opts)
        } else {
            fit_peak_from_with_background(model, background, &xs, &ys, &p0, &constraints, opts)
                .map(total_curve)
        };
        match fitted {
            Ok(ir) => {
                let fit = ir.fit.clone();
                self.iterative_result = Some(ir);
                self.chisq = self
                    .iterative_result
                    .as_ref()
                    .map(IterativeFitResult::reduced_chisq);
                self.show_fit(fit);
                Ok(())
            }
            Err(e) => {
                // silx sets "Fit failed" only for the LinAlgError it catches;
                // any other exception leaves it "in progress".
                if e.is_lin_alg_error() {
                    self.fail_fit();
                }
                Err(e)
            }
        }
    }

    /// silx `fitStatus` as an estimate or a fit starts: its state, and no
    /// chi-square until it has one.
    fn begin_run(&mut self, status: &'static str) {
        self.status = status;
        self.chisq = None;
    }

    /// Draw `result` as the fit curve and report "Ready".
    fn show_fit(&mut self, result: FitResult) {
        let (cx, cy) =
            fit_curve_with_gaps(&self.x_data, &self.y_data, self.fit_range, &result.y_fit);
        self.fit_points = Some((cx, cy));
        self.fit_result = Some(result);
        self.status = "Ready";
    }

    /// silx `FitManager.state == "Fit failed"`; the table is not refilled.
    fn fail_fit(&mut self) {
        self.status = FIT_FAILED;
    }

    /// Estimate and fit in one step (silx `FitManager.fit`). A table filled
    /// for the current data (by Estimate, by hand or by
    /// [`Self::set_initial_params`]) is fitted as it is; otherwise the
    /// function is estimated first.
    pub fn perform_fit_choice(&mut self) {
        if self.x_data.is_empty() || self.y_data.is_empty() {
            return;
        }
        if !self.seeded || self.initial_params.is_none() {
            let estimate = self.run_estimate(false);
            if estimate.is_err() || self.initial_params.is_none() {
                self.fit_points = None;
                self.fail_fit();
                return;
            }
        }
        let _ = self.run_fit();
    }

    /// Open the strip/snip parameter dialog on the current background theory
    /// and the fit data (silx `FitWidget` Configure button).
    pub fn open_background_dialog(&mut self) {
        let dialog = &mut self.background_dialog;
        let widget = dialog.widget_mut();
        widget.set_parameters(params_for_background(
            self.background,
            &self.background_config,
        ));
        widget.set_data(self.x_data.clone(), self.y_data.clone(), self.fit_range);
        dialog.open();
    }

    /// Open silx's `FitConfig` dialog on `tab` with the current settings.
    fn open_config_dialog(&mut self, tab: ConfigTab) {
        if let YScaling::Fixed(factor) = self.fit_flags.yscaling {
            self.yscaling = factor;
        }
        let current = FitConfigDraft {
            yscaling: self.yscaling,
            texts: EntryTexts::new(
                self.yscaling,
                self.peak_search.sensitivity,
                self.background_config.strip_threshold_factor,
            ),
            peak_search: self.peak_search,
            flags: self.fit_flags,
            background: self.background_config.clone(),
        };
        // Opening the open dialog again keeps its place in the modal stack.
        let modal = self.config_dialog.take().map(|open| open.modal);
        self.config_dialog = Some(ConfigDialogState {
            modal: modal.unwrap_or_else(Modal::open),
            tab,
            opened: current.clone(),
            draft: current,
            fresh: true,
        });
    }

    /// Whether the `FitConfig` dialog is open.
    pub fn config_dialog_is_open(&self) -> bool {
        self.config_dialog.is_some()
    }

    /// Draw the `FitConfig` dialog; OK adopts its draft, Cancel drops it.
    fn show_config_dialog(&mut self, ctx: &egui::Context) {
        let Some(state) = self.config_dialog.as_mut() else {
            return;
        };
        if std::mem::take(&mut state.fresh) {
            reset_entries(ctx);
        }
        let mut outcome = None;
        let mut open = true;
        let window = egui::Window::new("Fit configuration")
            .open(&mut open)
            .collapsible(false)
            .auto_sized()
            .show(ctx, |ui| {
                crate::widget::palette::qwidget_defaults(ui);
                let rejected = escape_rejects(ui);
                outcome = fit_config_dialog_ui(ui, &mut state.tab, &mut state.draft, &state.opened);
                if rejected {
                    outcome = Some(false);
                }
            });
        if let Some(window) = window {
            exec_message_box(ctx, state.modal.id(), &window.response);
        }
        // The title-bar close button is QDialog's reject.
        if !open {
            outcome = Some(false);
        }
        match outcome {
            Some(true) => {
                let draft = state.draft.clone();
                self.peak_search = draft.peak_search;
                self.fit_flags = draft.flags;
                self.background_config = draft.background;
                self.yscaling = draft.yscaling;
                self.config_dialog = None;
                self.clear_estimate();
            }
            Some(false) => {
                self.config_dialog = None;
                self.clear_estimate();
            }
            None => {}
        }
    }

    /// Draw the open message box; OK or the close button dismisses it.
    fn show_message(&mut self, ctx: &egui::Context) {
        let Some(message) = &self.message else {
            return;
        };
        let mut open = true;
        let mut accepted = false;
        let window = egui::Window::new(message.title)
            .open(&mut open)
            .collapsible(false)
            .show(ctx, |ui| {
                crate::widget::palette::qwidget_defaults(ui);
                let key = escape_rejects(ui) || enter_presses_default(ui);
                ui.label(&message.text);
                // `QMessageBox`: its one button is both default and escape.
                accepted = ui.button("OK").clicked() || key;
            });
        if let Some(window) = window {
            exec_message_box(ctx, message.modal.id(), &window.response);
        }
        if !open || accepted {
            self.message = None;
        }
    }

    /// The text of the message box left by a failed Estimate or Start Fit.
    pub fn message(&self) -> Option<&str> {
        self.message.as_ref().map(|message| message.text.as_str())
    }

    /// The title of the message box [`Self::message`] is shown in.
    pub fn message_title(&self) -> Option<&'static str> {
        self.message.as_ref().map(|message| message.title)
    }

    /// The strip/snip parameter dialog.
    pub fn background_dialog(&self) -> &crate::widget::background_widget::BackgroundDialog {
        &self.background_dialog
    }

    /// Whether the strip/snip parameter dialog is open.
    pub fn background_dialog_is_open(&self) -> bool {
        self.background_dialog.is_open()
    }

    /// Draw the dialog and adopt its parameters when accepted.
    fn show_background_dialog(&mut self, ctx: &egui::Context) {
        use crate::widget::background_widget::BackgroundDialogResult;
        match self.background_dialog.show(ctx) {
            Some(BackgroundDialogResult::Accepted(p)) => {
                self.background = adopt_background_params(p, &mut self.background_config);
                self.clear_estimate();
            }
            Some(BackgroundDialogResult::Rejected) => self.clear_estimate(),
            None => {}
        }
    }

    /// Show the fit widget using the given egui context.
    pub fn show(&mut self, ctx: &egui::Context) {
        if !self.open || !self.popup {
            return;
        }
        let pos = self.win.position(ctx);
        let id = self.win.id();
        let size = self.win.size();
        let signals =
            crate::widget::detached::show_detached(ctx, id, &self.title.clone(), size, pos, |ui| {
                self.ui(ui);
            });
        self.win.apply_signals(&signals, &mut self.open);
    }

    /// The fit widget's content without window chrome (silx `FitWidget` client
    /// area), for hosts that lay it out themselves; [`Self::show`] draws it in a
    /// floating window. The Configure dialogs and fit messages it opens are
    /// shown through `ui`'s context. "Dismiss" clears [`Self::is_open`].
    pub fn ui(&mut self, ui: &mut egui::Ui) {
        // The dialog's own 11 px layout margin (`QGridLayout` under Fusion).
        egui::Frame::NONE
            .inner_margin(egui::Margin::same(LAYOUT_MARGIN))
            .show(ui, |ui| self.content(ui));
    }

    fn content(&mut self, ui: &mut egui::Ui) {
        crate::widget::palette::qwidget_defaults(ui);
        ui.spacing_mut().item_spacing.y = FORM_ROW_SPACING;
        let mut choice = self.selected_choice;
        let mut background = self.background;
        let mut weight = self.weight_box;
        let (configure_function, configure_background, activated) =
            config_rows(ui, &mut choice, &mut background, &mut weight);
        // silx `stateChanged` (FitWidget.py:220).
        if weight != self.weight_box {
            self.weight_box = weight;
            self.weight_flag = weight;
        }
        self.set_selected_choice(choice);
        // silx connects the combos' `textActivated` (FitWidgets.py:226-227),
        // so re-picking the current entry starts over too.
        if activated {
            self.clear_estimate();
        }
        if configure_function {
            self.open_config_dialog(ConfigTab::Constraints);
        }
        self.set_fit_background(background);
        if configure_background {
            // silx: Strip and Snip have the BackgroundDialog, every
            // other theory the FitConfig dialog.
            if matches!(self.background, Background::Strip | Background::Snip) {
                self.open_background_dialog();
            } else {
                self.open_config_dialog(ConfigTab::Background);
            }
        }

        // silx `Parameters`: one table, Parameter / Estimation / Fit Value
        // / Sigma / Constraints. Estimation is the editable start of the
        // next fit and Constraints drives `leastsq_constrained`; both
        // exist for the single-peak iterative models only. Sigma is the
        // constraint-propagated uncertainty silx shows
        // (`infodict["uncertainties"]`, fitmanager.py:904-909).
        let peak_model = self.selected_choice.peak_model();
        if let Some(model) = peak_model {
            self.sync_table_len(model);
        }
        let names = self.parameter_names();
        let background_rows = self.background_rows();
        // silx tab widget: the parameter table lives on the "Fit" tab.
        parameters_tab(ui, "Fit", |ui| {
            let n = names.len();
            // The rows of the group a row belongs to (silx "group"): the
            // background's, then one per peak; single-peak models are one.
            let per_peak = match peak_model {
                Some(m) if m.is_multi_peak() => m.param_names().len(),
                _ => n.max(1),
            };
            let group = |i: usize| {
                if i < background_rows {
                    return 0..background_rows;
                }
                let start = i - (i - background_rows) % per_peak;
                start..(start + per_peak).min(n)
            };
            let fitted = self.fitted_parameters();
            let errors = self.parameter_sigmas();
            let mut new_estimation: Option<Vec<f64>> = None;
            let mut add_requested = false;
            // What the dialog keeps under the tab widget (6 + the 25 px status row
            // + 6 + the 47 px buttons) and the pane's shadow row.
            let table_height = (ui.available_height() - 84.0 - PANE_SHADOW).max(120.0);
            icons::fusion_scroll_area(
                ui,
                "fit_params_scroll",
                egui::vec2(ui.available_width(), table_height),
                Some(&COLUMN_WIDTHS),
                |ui| {
                    egui::Grid::new("fit_params_grid")
                        .num_columns(TABLE_COLUMNS.len() + 1)
                        .spacing(egui::Vec2::ZERO)
                        .min_col_width(0.0)
                        .show(ui, |ui| {
                            parameters_header(ui, &TABLE_COLUMNS);
                            for (i, name) in names.iter().enumerate() {
                                let cell = |ui: &mut egui::Ui,
                                            col: usize,
                                            add: &mut dyn FnMut(&mut egui::Ui)| {
                                    table_cell(ui, col, ROW_HEIGHT, false, add)
                                };
                                cell(ui, 0, &mut |ui| {
                                    ui.label((i + 1).to_string());
                                });
                                cell(ui, 1, &mut |ui| {
                                    item_label(ui, name);
                                });
                                match self.initial_params.as_mut() {
                                    Some(p0) if p0.len() == n => {
                                        let id = egui::Id::new(("fit_estimation_cell", i));
                                        let typed = table_cell(ui, 2, ROW_HEIGHT, false, |ui| {
                                            text_cell(ui, id, &value_cell_text(p0[i]))
                                        });
                                        if let Some(v) = typed.and_then(|t| parse_cell_number(&t)) {
                                            p0[i] = v;
                                            self.seeded = true;
                                        }
                                    }
                                    _ => {
                                        let id = egui::Id::new(("fit_estimation_cell", i));
                                        // silx edits the table before any
                                        // estimate: the other rows are 0.
                                        let typed = table_cell(ui, 2, ROW_HEIGHT, false, |ui| {
                                            text_cell(ui, id, &value_cell_text(0.0))
                                        });
                                        if let Some(v) = typed.and_then(|t| parse_cell_number(&t)) {
                                            let mut p0 = vec![0.0; n];
                                            p0[i] = v;
                                            new_estimation = Some(p0);
                                        }
                                    }
                                }
                                let (value, sigma) = match &fitted {
                                    Some(values) => (
                                        values[i],
                                        errors
                                            .as_ref()
                                            .and_then(|e| e.get(i))
                                            .copied()
                                            .unwrap_or(0.0),
                                    ),
                                    None => (0.0, 0.0),
                                };
                                cell(ui, 3, &mut |ui| {
                                    item_label(ui, &value_cell_text(value));
                                });
                                cell(ui, 4, &mut |ui| {
                                    item_label(ui, &format_g(sigma, 6, 3));
                                });
                                if self.constraints.len() == n {
                                    let add =
                                        table_cell_inset(ui, 5, ROW_HEIGHT, false, 0.0, |ui| {
                                            constraint_cell(ui, i, &mut self.constraints, group(i))
                                        });
                                    // silx: "One cannot add a background group".
                                    add_requested |= add && i >= background_rows;
                                    constraint_value_cells(
                                        ui,
                                        i,
                                        &names,
                                        &mut self.constraints,
                                        &mut self.quoted_typed,
                                    );
                                } else {
                                    for col in [5, 6, 7] {
                                        cell(ui, col, &mut |_| {});
                                    }
                                }
                                ui.end_row();
                            }
                        });
                },
            );
            if new_estimation.is_some() {
                self.initial_params = new_estimation;
                self.seeded = true;
            }
            if add_requested {
                self.add_peak_group();
            }
        });

        let chisq = format_reduced_chisq(self.chisq);
        status_row(ui, self.status, &chisq);
        let clicks = action_buttons(ui, !self.x_data.is_empty());
        if clicks.estimate {
            self.estimate();
        }
        if clicks.start_fit {
            self.start_fit();
        }
        if clicks.dismiss {
            self.open = false;
        }
        let ctx = ui.ctx().clone();
        self.show_background_dialog(&ctx);
        self.show_config_dialog(&ctx);
        self.show_message(&ctx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::fitting::{IterativeFit, LeastSqResult, PeakModel};

    fn new_fit(plot_id: PlotId) -> FitWidget {
        let rs = egui_kittest::wgpu::create_render_state(
            egui_kittest::wgpu::default_wgpu_setup(),
            egui_wgpu::RendererOptions::default(),
        );
        crate::install(&rs);
        FitWidget::new(&rs, plot_id)
    }

    fn row_harness(add: impl FnMut(&mut egui::Ui) + 'static) -> egui_kittest::Harness<'static> {
        let mut h = egui_kittest::Harness::builder()
            .with_size(egui::vec2(500.0, 200.0))
            .build_ui(add);
        h.run();
        h
    }

    /// silx `FitWidget` sets each combo item's tooltip to the theory
    /// description (`fitmanager.theories[name].description`).
    #[test]
    fn combo_items_carry_the_theory_descriptions() {
        use egui_kittest::kittest::Queryable;
        let mut choice = FitModelChoice::Gaussians;
        let mut bg = Background::None;
        let mut weight = false;
        let mut h = row_harness(move |ui| {
            config_rows(ui, &mut choice, &mut bg, &mut weight);
        });
        let combos = |h: &egui_kittest::Harness<'_>| {
            h.get_all_by_role(egui::accesskit::Role::ComboBox).count()
        };
        assert_eq!(combos(&h), 2);
        for (combo, item, tip) in [
            (0, "Split Gaussian", "Asymmetric gaussian functions"),
            (0, "Area Lorentz", "Lorentzian functions (area)"),
            (1, "Snip", "Compute background using a snip filter"),
            (
                1,
                "Linear",
                "Linear background, parameters 'Constant' and 'Slope'",
            ),
        ] {
            h.get_all_by_role(egui::accesskit::Role::ComboBox)
                .nth(combo)
                .unwrap()
                .click();
            h.run();
            h.get_by_label(item).hover();
            h.run_steps(10);
            assert!(h.query_by_label_contains(tip).is_some(), "{item}: {tip}");
            h.key_press(egui::Key::Escape);
            h.run();
        }
    }

    /// silx `FitConfigWidget`: labels "Function" / "Background", the weight
    /// checkbox "Weighted fit", and the Configure buttons' tooltips.
    #[test]
    fn config_rows_carry_the_silx_labels_and_tooltips() {
        use egui_kittest::kittest::Queryable;
        let mut choice = FitModelChoice::ALL[0];
        let mut bg = Background::Strip;
        let mut weight = false;
        let mut h = row_harness(move |ui| {
            config_rows(ui, &mut choice, &mut bg, &mut weight);
        });
        assert!(h.query_by_label("Function").is_some());
        assert!(h.query_by_label("Background").is_some());
        assert!(h.query_by_label("Weighted fit").is_some());
        h.get_by_label("Weighted fit").hover();
        h.run();
        assert!(
            h.query_by_label_contains(
                "Use the uncertainties (sigma) if provided, else use sqrt(y)."
            )
            .is_some()
        );
    }

    /// A host lays the fit content out itself through [`FitWidget::ui`]: no
    /// window (so no title bar), and "Dismiss" still closes the widget.
    #[test]
    fn ui_draws_the_fit_content_without_window_chrome() {
        use egui_kittest::kittest::Queryable;
        let fit = std::rc::Rc::new(std::cell::RefCell::new(new_fit(1)));
        fit.borrow_mut().set_open(true);
        fit.borrow_mut().set_title("Fitting curve");
        let host = fit.clone();
        let mut h = egui_kittest::Harness::builder()
            .with_size(egui::vec2(430.0, 393.0))
            .build_ui(move |ui| host.borrow_mut().ui(ui));
        h.run();
        for label in [
            "Function",
            "Background",
            "Weighted fit",
            "Estimate",
            "Dismiss",
        ] {
            assert!(h.query_by_label(label).is_some(), "{label}");
        }
        assert!(h.query_by_label("Fitting curve").is_none(), "window title");
        h.get_by_label("Dismiss").click();
        h.run();
        assert!(!fit.borrow().is_open());
    }

    /// silx's client area keeps an 11 px layout margin: "Function" starts 12 px
    /// from the left edge and its combo 11 px from the top (measured on the
    /// 429x393 window).
    #[test]
    fn hosted_content_keeps_the_silx_layout_margin() {
        use egui_kittest::kittest::Queryable;
        let fit = std::rc::Rc::new(std::cell::RefCell::new(new_fit(1)));
        fit.borrow_mut().set_open(true);
        let host = fit.clone();
        let mut h = egui_kittest::Harness::builder()
            .with_size(egui::vec2(429.0, 393.0))
            .build_ui(move |ui| {
                let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, ui.max_rect().size());
                let mut client = ui.new_child(egui::UiBuilder::new().max_rect(rect));
                host.borrow_mut().ui(&mut client);
            });
        h.run();
        let function = h.get_by_label("Function").rect();
        assert!((function.min.x - 12.0).abs() <= 1.5, "{function:?}");
        assert!((function.center().y - 23.0).abs() <= 1.5, "{function:?}");
    }

    /// silx sizes the table columns once, to their header text
    /// (`resizeColumnToContents`), and its header section is 21 px: measured on
    /// the 429x393 window, the column edges are 69, 69, 100 and 41 px apart.
    #[test]
    fn parameter_table_uses_the_silx_column_and_header_sizes() {
        use egui_kittest::kittest::Queryable;
        let fit = std::rc::Rc::new(std::cell::RefCell::new(new_fit(1)));
        fit.borrow_mut().set_open(true);
        let host = fit.clone();
        let mut h = egui_kittest::Harness::builder()
            .with_size(egui::vec2(429.0, 393.0))
            .build_ui(move |ui| {
                let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, ui.max_rect().size());
                let mut client = ui.new_child(egui::UiBuilder::new().max_rect(rect));
                host.borrow_mut().ui(&mut client);
            });
        h.run();
        let x = |label: &str| h.get_by_label(label).rect().center().x;
        let steps = [
            x("Estimation") - x("Parameter"),
            x("Fit Value") - x("Estimation"),
            x("Sigma") - x("Fit Value"),
            x("Constraints") - x("Sigma"),
        ];
        for (got, want) in steps.into_iter().zip([69.0, 84.5, 70.5, 70.5]) {
            assert!((got - want).abs() <= 1.5, "{got} vs {want}");
        }
        let header = h.get_by_label("Parameter").rect().center().y;
        let row = h.get_by_label("Height1").rect().center().y;
        assert!((row - header - 25.5).abs() <= 1.0, "{header} {row}");
    }

    /// Qt's tab widget: the tab bar is the tab box plus its 1 px base, the
    /// pane's 2 px frame (outline + inner line) starts on that base row, and
    /// the table inside has a 1 px frame, so the header starts 30 px under the
    /// tab's top and the vertical header 3 px right of the tab's left.
    #[test]
    fn parameter_table_origin_follows_the_tab_widget_frame() {
        use egui_kittest::kittest::Queryable;
        let fit = std::rc::Rc::new(std::cell::RefCell::new(new_fit(1)));
        fit.borrow_mut().set_open(true);
        let host = fit.clone();
        let mut h = egui_kittest::Harness::builder()
            .with_size(egui::vec2(429.0, 393.0))
            .build_ui(move |ui| {
                let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(429.0, 393.0));
                let mut client = ui.new_child(egui::UiBuilder::new().max_rect(rect));
                host.borrow_mut().ui(&mut client);
            });
        h.run();
        let tab = h.get_by_label("Fit").rect();
        let header_top = tab.min.y + (tab.height() + 1.0) + 1.0;
        let header = h.get_by_label("Parameter").rect().center().y;
        assert!(
            (header - (header_top + HEADER_HEIGHT / 2.0)).abs() <= 0.75,
            "{header} vs header top {header_top}"
        );
        let column = h.get_by_label("Parameter").rect().center().x - COLUMN_WIDTHS[1] / 2.0;
        let want = tab.min.x + 2.0 + 1.0 + COLUMN_WIDTHS[0];
        assert!((column - want).abs() <= 0.5, "{column} vs {want}");
    }

    /// The row numbers start 2 px into the vertical header section, as silx's
    /// first row's "1" does (its stem lands 1 px left of a 3 px margin's).
    #[test]
    fn row_numbers_start_2px_into_the_row_header() {
        use egui_kittest::kittest::Queryable;
        let fit = std::rc::Rc::new(std::cell::RefCell::new(new_fit(1)));
        fit.borrow_mut().set_open(true);
        let host = fit.clone();
        let mut h = egui_kittest::Harness::builder()
            .with_size(egui::vec2(429.0, 393.0))
            .build_ui(move |ui| {
                let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(429.0, 393.0));
                let mut client = ui.new_child(egui::UiBuilder::new().max_rect(rect));
                host.borrow_mut().ui(&mut client);
            });
        h.run();
        let section = h.get_by_label("Parameter").rect().center().x
            - COLUMN_WIDTHS[1] / 2.0
            - COLUMN_WIDTHS[0];
        let number = h.get_by_label("1").rect().min.x;
        assert!(
            (number - (section + 2.0)).abs() <= 0.5,
            "{number} vs {section}"
        );
    }

    /// A `QTableView` keeps its vertical header in place while the columns
    /// scroll: after a horizontal scroll the row number is where it was and
    /// the Estimation column starts right after it.
    #[test]
    fn row_numbers_stay_put_when_the_table_scrolls_sideways() {
        use egui_kittest::kittest::Queryable;
        let fit = std::rc::Rc::new(std::cell::RefCell::new(new_fit(1)));
        fit.borrow_mut().set_open(true);
        let host = fit.clone();
        let mut h = egui_kittest::Harness::builder()
            .with_size(egui::vec2(300.0, 393.0))
            .build_ui(move |ui| {
                let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(300.0, 393.0));
                let mut client = ui.new_child(egui::UiBuilder::new().max_rect(rect));
                host.borrow_mut().ui(&mut client);
            });
        h.run();
        let number = h.get_by_label("1").rect().min.x;
        let parameter = h.get_by_label("Parameter").rect().center().x;
        h.hover_at(egui::pos2(150.0, 200.0));
        h.event(egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(-200.0, 0.0),
            phase: egui::TouchPhase::Move,
            modifiers: egui::Modifiers::NONE,
        });
        h.run();
        h.run();
        assert!(
            (h.get_by_label("Parameter").rect().center().x - parameter).abs() > 30.0,
            "the columns did not scroll"
        );
        assert_eq!(h.get_by_label("1").rect().min.x, number);
    }

    /// A `QTableView`'s horizontal header stays at the top of the viewport
    /// while the rows scroll vertically under it, and the rows are clipped
    /// where it ends.
    #[test]
    fn the_column_header_stays_put_when_the_table_scrolls_vertically() {
        use egui_kittest::kittest::Queryable;
        let mut h = egui_kittest::Harness::builder()
            .with_size(egui::vec2(500.0, 200.0))
            .build_ui(|ui| {
                icons::fusion_scroll_area(
                    ui,
                    "t",
                    egui::vec2(480.0, 120.0),
                    Some(&COLUMN_WIDTHS),
                    |ui| {
                        egui::Grid::new("g")
                            .num_columns(TABLE_COLUMNS.len() + 1)
                            .spacing(egui::Vec2::ZERO)
                            .min_col_width(0.0)
                            .show(ui, |ui| {
                                parameters_header(ui, &TABLE_COLUMNS);
                                for i in 0..10 {
                                    table_cell(ui, 0, ROW_HEIGHT, false, |ui| {
                                        ui.label((i + 1).to_string());
                                    });
                                    ui.end_row();
                                }
                            });
                    },
                );
            });
        h.run();
        h.run();
        let top = h.get_by_label("Parameter").rect().min.y;
        h.hover_at(egui::pos2(100.0, 60.0));
        h.event(egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0.0, -100.0),
            phase: egui::TouchPhase::Move,
            modifiers: egui::Modifiers::NONE,
        });
        h.run();
        h.run();
        assert_eq!(h.get_by_label("Parameter").rect().min.y, top);
        assert!(
            h.get_by_label("1").rect().min.y < top,
            "the rows did not scroll"
        );
    }

    /// QHeaderView's default alignment is `Qt::AlignCenter` and silx does not
    /// change it: every header label is centred in its section.
    #[test]
    fn header_labels_are_centred_in_their_sections() {
        use egui_kittest::kittest::Queryable;
        let fit = std::rc::Rc::new(std::cell::RefCell::new(new_fit(1)));
        fit.borrow_mut().set_open(true);
        let host = fit.clone();
        let mut h = egui_kittest::Harness::builder()
            .with_size(egui::vec2(429.0, 393.0))
            .build_ui(move |ui| {
                let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(429.0, 393.0));
                let mut client = ui.new_child(egui::UiBuilder::new().max_rect(rect));
                host.borrow_mut().ui(&mut client);
            });
        h.run();
        let tab = h.get_by_label("Fit").rect();
        let mut left = tab.min.x + 2.0 + 1.0 + COLUMN_WIDTHS[0];
        for &c in &TABLE_COLUMNS {
            let width = COLUMN_WIDTHS[c + 1];
            let label = h.get_by_label(PARAMETER_HEADERS[c].0).rect();
            let got = label.center().x;
            assert!(
                (got - (left + width / 2.0)).abs() <= 0.75,
                "{} at {got}, section {left}+{width}",
                PARAMETER_HEADERS[c].0
            );
            left += width;
        }
    }

    /// The tab's and the header sections' captions are centred as
    /// `drawText` centres them: [`icons::centred_line`], measured as in
    /// `a_push_button_label_starts_at_the_quarter_pixel_below_its_centre`.
    #[test]
    fn the_tab_and_header_captions_start_at_the_quarter_pixel_below_their_centre() {
        use egui_kittest::kittest::Queryable;
        // The ink's centroid x in device pixels inside `area`.
        fn centroid(h: &mut egui_kittest::Harness<'_>, ppp: f32, area: egui::Rect) -> f32 {
            let img = h.render().expect("headless wgpu render");
            let grey = |x: u32, y: u32| {
                let p = img.get_pixel(x, y);
                let a = f64::from(p[3]);
                (f64::from(p[0]) * a + 239.0 * (255.0 - a)) / 255.0
            };
            let px = |v: f32| (v * ppp) as u32;
            let (mut ink, mut moment) = (0.0_f64, 0.0_f64);
            for y in px(area.top())..px(area.bottom()) {
                let fill = grey(px(area.left()), y);
                for x in px(area.left())..px(area.right()) {
                    let dark = (fill - grey(x, y)).max(0.0);
                    ink += dark;
                    moment += dark * f64::from(x);
                }
            }
            (moment / ink) as f32
        }
        for ppp in [1.0_f32, 2.0] {
            let fit = std::rc::Rc::new(std::cell::RefCell::new(new_fit(1)));
            fit.borrow_mut().set_open(true);
            let host = fit.clone();
            let mut h = egui_kittest::Harness::builder()
                .with_size(egui::vec2(429.0, 393.0))
                .with_pixels_per_point(ppp)
                .wgpu()
                .build_ui(move |ui| {
                    ui.ctx()
                        .set_visuals(crate::widget::palette::fusion_visuals());
                    let rect =
                        egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(429.0, 393.0));
                    let mut client = ui.new_child(egui::UiBuilder::new().max_rect(rect));
                    host.borrow_mut().ui(&mut client);
                });
            h.run();
            let tab = h
                .get_all_by_role(egui::accesskit::Role::Tab)
                .map(|n| n.rect())
                .next()
                .expect("the Fit tab");
            // (caption, section left, section width, its text rows)
            let rows = tab.y_range().shrink(3.0);
            let mut sections = vec![("Fit", tab.min.x, tab.width(), rows)];
            let mut left = tab.min.x + 2.0 + 1.0 + COLUMN_WIDTHS[0];
            for &c in &TABLE_COLUMNS {
                let label = PARAMETER_HEADERS[c].0;
                let rows = h.get_by_label(label).rect().y_range();
                sections.push((label, left, COLUMN_WIDTHS[c + 1], rows));
                left += COLUMN_WIDTHS[c + 1];
            }
            // The later sections lie past the viewport.
            sections.retain(|(_, left, width, _)| left + width <= 429.0);
            assert!(sections.len() > 3, "{sections:?}");
            for (text, left, width, rows) in sections {
                let area = egui::Rect::from_x_y_ranges(left + 1.0..=left + width - 2.0, rows);
                let got = centroid(&mut h, ppp, area);
                let advance = std::rc::Rc::new(std::cell::Cell::new(0.0));
                let seen = advance.clone();
                let mut plain = egui_kittest::Harness::builder()
                    .with_size(egui::vec2(160.0, 45.0))
                    .with_pixels_per_point(ppp)
                    .wgpu()
                    .build_ui(move |ui| {
                        ui.ctx()
                            .set_visuals(crate::widget::palette::fusion_visuals());
                        let font = egui::TextStyle::Body.resolve(ui.style());
                        seen.set(qt_font_metrics::horizontal_advance_f(ui.ctx(), &font, text));
                        let font = qt_font_metrics::text_font(ui.ctx(), &font);
                        let galley =
                            ui.painter()
                                .layout_no_wrap(text.into(), font, egui::Color32::BLACK);
                        ui.painter()
                            .galley(egui::pos2(20.0, 15.0), galley, egui::Color32::BLACK);
                    });
                plain.run();
                let band =
                    egui::Rect::from_min_max(egui::pos2(13.0, 14.0), egui::pos2(150.0, 33.0));
                let whole = centroid(&mut plain, ppp, band) - 20.0 * ppp;
                let start = ((width - advance.get()) / 2.0 * ppp * 4.0).floor() / 4.0;
                let off = got - left * ppp - start - whole;
                assert!(off.abs() < 0.12, "{text} @{ppp}: {off}");
            }
        }
    }

    /// silx sets the Constraints combo as the cell widget, so it fills the
    /// cell's visual rect: the 100x30 cell less its grid line (99x29).
    #[test]
    fn constraint_combo_fills_the_cells_visual_rect() {
        use egui_kittest::kittest::Queryable;
        let fit = std::rc::Rc::new(std::cell::RefCell::new(new_fit(1)));
        fit.borrow_mut().set_open(true);
        let host = fit.clone();
        let mut h = egui_kittest::Harness::builder()
            .with_size(egui::vec2(429.0, 393.0))
            .build_ui(move |ui| {
                let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(429.0, 393.0));
                let mut client = ui.new_child(egui::UiBuilder::new().max_rect(rect));
                host.borrow_mut().ui(&mut client);
            });
        h.run();
        let column = h.get_by_label("Constraints").rect().center().x - COLUMN_WIDTHS[5] / 2.0;
        let combo = h
            .get_all_by_role(egui::accesskit::Role::ComboBox)
            .map(|n| n.rect())
            .find(|r| r.min.x > column - 0.5 && r.min.x < column + 10.0)
            .expect("a Constraints combo");
        assert!((combo.min.x - column).abs() <= 0.5, "{combo:?} {column}");
        assert!((combo.width() - 99.0).abs() <= 0.5, "{combo:?}");
        assert!((combo.height() - 29.0).abs() <= 0.5, "{combo:?}");
    }

    /// The fit widget's disabled "Estimate" button (no data) takes Fusion's
    /// disabled palette, not egui's fade: its outline is Fusion's
    /// `lighter(115)` 196 (qfusionstyle.cpp:768), not the faded 205.
    #[test]
    fn a_disabled_fit_button_is_drawn_at_full_opacity() {
        use egui_kittest::kittest::{NodeT, Queryable};
        let fit = std::rc::Rc::new(std::cell::RefCell::new(new_fit(1)));
        fit.borrow_mut().set_open(true);
        let host = fit.clone();
        let mut h = egui_kittest::Harness::builder()
            .with_size(egui::vec2(429.0, 393.0))
            .wgpu()
            .build_ui(move |ui| {
                ui.ctx()
                    .set_visuals(crate::widget::palette::fusion_visuals());
                let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(429.0, 393.0));
                let mut client = ui.new_child(egui::UiBuilder::new().max_rect(rect));
                host.borrow_mut().ui(&mut client);
            });
        h.run();
        let button = h.get_by_role_and_label(egui::accesskit::Role::Button, "Estimate");
        assert!(button.accesskit_node().is_disabled());
        let r = button.rect();
        let img = h.render().expect("headless wgpu render");
        let w = img.width();
        let raw = img.into_raw();
        let (x, y) = (r.min.x as u32, r.center().y as u32);
        let i = ((y * w + x) * 4) as usize;
        let a = i32::from(raw[i + 3]);
        let outline = (i32::from(raw[i]) * a + 239 * (255 - a)) / 255;
        assert!(
            (195..=197).contains(&outline),
            "{outline} at {x},{y} in {r:?}"
        );
    }

    /// silx's grid layouts space columns by 6 px under Fusion: the
    /// Background label's column, the combos, the Configure buttons and the
    /// "Weighted fit" checkbox follow each other 6 px apart.
    #[test]
    fn config_row_columns_are_six_pixels_apart() {
        use egui_kittest::kittest::Queryable;
        let fit = std::rc::Rc::new(std::cell::RefCell::new(new_fit(1)));
        fit.borrow_mut().set_open(true);
        let host = fit.clone();
        let mut h = egui_kittest::Harness::builder()
            .with_size(egui::vec2(429.0, 393.0))
            .build_ui(move |ui| {
                let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(429.0, 393.0));
                let mut client = ui.new_child(egui::UiBuilder::new().max_rect(rect));
                host.borrow_mut().ui(&mut client);
            });
        h.run();
        let label = h.get_by_label("Background").rect();
        let combo = h.get_by_label("No Background").rect();
        let configure = h
            .get_all_by_label("Configure")
            .map(|n| n.rect())
            .next()
            .unwrap();
        let weighted = h.get_by_label("Weighted fit").rect();
        let close = |a: f32, b: f32| (a - b).abs() <= 0.01;
        assert!(close(combo.min.x - label.max.x, 6.0), "{label:?} {combo:?}");
        assert!(
            close(configure.min.x - combo.max.x, 6.0),
            "{combo:?} {configure:?}"
        );
        assert!(
            close(weighted.min.x - configure.max.x, 6.0),
            "{configure:?} {weighted:?}"
        );
    }

    /// A combo's size hint is its widest item, and the Function and
    /// Background combos share one grid column: both are as wide as the
    /// widest item of either list, not as their current text.
    #[test]
    fn config_combos_are_as_wide_as_the_widest_item() {
        use egui_kittest::kittest::Queryable;
        let fit = std::rc::Rc::new(std::cell::RefCell::new(new_fit(1)));
        fit.borrow_mut().set_open(true);
        let host = fit.clone();
        let widest = std::rc::Rc::new(std::cell::Cell::new(0.0_f32));
        let seen = widest.clone();
        let mut h = egui_kittest::Harness::builder()
            .with_size(egui::vec2(429.0, 393.0))
            .build_ui(move |ui| {
                seen.set(icons::fusion_combo_hint_width(
                    ui,
                    FitModelChoice::ALL
                        .iter()
                        .map(|c| c.label())
                        .chain(BACKGROUND_CHOICES.iter().map(|(_, l)| *l)),
                    false,
                ));
                let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(429.0, 393.0));
                let mut client = ui.new_child(egui::UiBuilder::new().max_rect(rect));
                host.borrow_mut().ui(&mut client);
            });
        h.run();
        for label in ["Gaussians", "No Background"] {
            let w = h.get_by_label(label).rect().width();
            assert!(
                (w - widest.get()).abs() <= 0.01,
                "{label}: {w} {}",
                widest.get()
            );
        }
        assert!(widest.get() > h.get_by_label("Gaussians").rect().width() - 0.01);
    }

    /// The two status fields stretch equally over what the labels leave, the
    /// first taking the odd pixel (silx: 265 px as 133 + 132).
    #[test]
    fn status_fields_split_the_free_width_with_the_odd_pixel_first() {
        assert_eq!(status_field_widths(265.0), (133.0, 132.0));
        assert_eq!(status_field_widths(264.0), (132.0, 132.0));
    }

    /// The action buttons' spacers take whole pixels (silx 385 px of content
    /// and 80 px buttons: Start Fit at +153, Dismiss at +305).
    #[test]
    fn action_spacers_take_whole_pixels_with_the_odd_one_first() {
        assert_eq!(action_gaps(385.0, 240.0), [73.0, 72.0]);
        assert_eq!(action_gaps(385.7, 240.0), [73.0, 72.0]);
    }

    /// Every action button sits on a whole pixel in a box of fractional width.
    #[test]
    fn action_buttons_sit_on_whole_pixels() {
        use egui_kittest::kittest::{NodeT, Queryable};
        let mut h = egui_kittest::Harness::builder()
            .with_size(egui::vec2(407.4, 60.0))
            .build_ui(|ui| {
                action_buttons(ui, true);
            });
        h.run();
        for label in ["Estimate", "Start Fit", "Dismiss"] {
            let r = h.get_by_label(label).accesskit_node().raw_bounds().unwrap();
            assert_eq!(r.x0, r.x0.round(), "{label} {}", r.x0);
        }
    }

    /// silx's tab widget is 225 px high from the tab's top: the pane's
    /// outline is on row 223 directly under the table's frame (no 251 line
    /// between them) and the 225 shadow on row 224.
    #[test]
    fn the_pane_bottom_is_outline_then_shadow_under_the_table_frame() {
        use egui_kittest::kittest::Queryable;
        let fit = std::rc::Rc::new(std::cell::RefCell::new(new_fit(1)));
        fit.borrow_mut().set_open(true);
        let host = fit.clone();
        let mut h = egui_kittest::Harness::builder()
            .with_size(egui::vec2(429.0, 393.0))
            .wgpu()
            .build_ui(move |ui| {
                ui.ctx()
                    .set_visuals(crate::widget::palette::fusion_visuals());
                let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(429.0, 393.0));
                let mut client = ui.new_child(egui::UiBuilder::new().max_rect(rect));
                host.borrow_mut().ui(&mut client);
            });
        h.run();
        let top = h.get_by_label("Fit").rect().min.y as u32;
        let img = h.render().expect("headless wgpu render");
        let w = img.width();
        let raw = img.into_raw();
        let x = 150;
        let gray = |y: u32| raw[((y * w + x) * 4) as usize];
        assert_eq!(gray(top + 223), 171, "outline");
        assert_eq!(gray(top + 224), 225, "shadow");
        assert_eq!(gray(top + 222), 184, "table frame");
    }

    /// The table is as wide as its columns (11 + 69 + 69 + 100 + 41 + 100 +
    /// 78 + 108), so the horizontal scroll range reaches silx's last column.
    #[test]
    fn value_columns_follow_the_constraints_column_at_silx_offsets() {
        use egui_kittest::kittest::Queryable;
        let fit = std::rc::Rc::new(std::cell::RefCell::new(new_fit(1)));
        fit.borrow_mut().set_open(true);
        let host = fit.clone();
        let mut h = egui_kittest::Harness::builder()
            .with_size(egui::vec2(429.0, 393.0))
            .build_ui(move |ui| {
                let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(429.0, 393.0));
                let mut client = ui.new_child(egui::UiBuilder::new().max_rect(rect));
                host.borrow_mut().ui(&mut client);
            });
        h.run();
        let x = |label: &str| h.get_by_label(label).rect().center().x;
        let min = x("Min/Parame") - x("Constraints");
        let max = x("Max/Factor/Delta") - x("Min/Parame");
        assert!((min - 89.0).abs() <= 1.5, "{min}");
        assert!((max - 93.0).abs() <= 1.5, "{max}");
    }

    /// `PE_FrameTabWidget` leaves no outline between the selected tab and its
    /// pane: from inside the tab to the table the column crosses no 171 row.
    #[test]
    fn the_selected_fit_tab_opens_into_its_pane() {
        use egui_kittest::kittest::Queryable;
        let mut h = egui_kittest::Harness::builder()
            .with_size(egui::vec2(300.0, 100.0))
            .wgpu()
            .build_ui(|ui| {
                ui.ctx()
                    .set_visuals(crate::widget::palette::fusion_visuals());
                parameters_tab(ui, "Fit", |ui| ui.add_space(20.0));
            });
        h.run();
        let tab = h.get_by_label("Fit").rect();
        let img = h.render().expect("headless wgpu render");
        let x = tab.min.x as u32 + 3;
        let column: Vec<u8> = (tab.min.y as u32 + 20..tab.max.y as u32 + 6)
            .map(|y| img.get_pixel(x, y)[0])
            .collect();
        assert!(!column.contains(&171), "{column:?}");
    }

    // `QWidget::grab()` of silx's `ParametersTab`, window 239, 28 px tab.
    #[test]
    fn the_tab_fill_is_qts_row_for_row() {
        let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(40.0, 28.0));
        let egui::Shape::Mesh(mesh) = tab_fill(rect, egui::Color32::from_gray(239)) else {
            panic!("a mesh");
        };
        let rows: Vec<u8> = mesh
            .vertices
            .chunks(4)
            .map(|quad| {
                assert!(quad.iter().all(|v| v.color == quad[0].color), "flat rows");
                quad[0].color.r()
            })
            .collect();
        let qt = [(255, 3), (254, 6), (253, 7), (252, 6), (251, 4)];
        let qt: Vec<u8> = qt.iter().flat_map(|&(v, n)| vec![v; n]).collect();
        assert_eq!(rows, qt);
    }

    /// Qt centres the tab text between `PM_TabBarTabVSpace`'s 6 px margins
    /// (`qcommonstyle.cpp:1206`) of a tab its font height plus 12 tall: the
    /// text line starts 6 px below the tab's top.
    #[test]
    fn the_fit_tab_text_line_starts_six_pixels_down() {
        use egui_kittest::kittest::Queryable;
        let shift = std::rc::Rc::new(std::cell::Cell::new(0.0));
        let seen = shift.clone();
        let h = row_harness(move |ui| {
            let font = egui::TextStyle::Button.resolve(ui.style());
            seen.set(qt_font_metrics::galley_shift(ui.ctx(), &font));
            parameters_tab(ui, "Fit", |ui| ui.add_space(20.0));
        });
        let top = h.get_by_label("Fit").rect().min.y;
        let text_y = h
            .output()
            .shapes
            .iter()
            .find_map(|c| match &c.shape {
                egui::Shape::Text(t) if t.galley.text() == "Fit" => Some(t.pos.y),
                _ => None,
            })
            .expect("tab text");
        assert_eq!(text_y - top, 6.0 + shift.get());
    }

    /// `SH_Table_GridLineColor` is the window colour `darker(120)`
    /// (`qfusionstyle.cpp:3212`): 199 over the 239 window, under silx's three
    /// 30 px parameter rows.
    #[test]
    fn the_parameter_table_grid_is_fusions_grid_line_colour() {
        use egui_kittest::kittest::Queryable;
        let fit = std::rc::Rc::new(std::cell::RefCell::new(new_fit(1)));
        fit.borrow_mut().set_open(true);
        let host = fit.clone();
        let mut h = egui_kittest::Harness::builder()
            .with_size(egui::vec2(429.0, 393.0))
            .wgpu()
            .build_ui(move |ui| {
                ui.ctx()
                    .set_visuals(crate::widget::palette::fusion_visuals());
                let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(429.0, 393.0));
                let mut client = ui.new_child(egui::UiBuilder::new().max_rect(rect));
                host.borrow_mut().ui(&mut client);
            });
        h.run();
        let top = h.get_by_label("Fit").rect().min.y as u32;
        let img = h.render().expect("headless wgpu render");
        // Column 180 runs through the "Fit Value" cells, clear of their text.
        let lines: Vec<u8> = (top + 60..top + 160)
            .map(|y| img.get_pixel(180, y)[0])
            .filter(|&v| v != 255)
            .collect();
        assert_eq!(lines, [199; 3]);
    }

    /// `QTabBar::tabSizeHint` (`qtabbar.cpp:1640`): a tab is its font height
    /// plus `PM_TabBarTabVSpace` 12 high; the pane takes its last row.
    #[test]
    fn the_fit_tab_height_follows_the_font() {
        use egui_kittest::kittest::Queryable;
        for px in [9.0_f32, 12.0, 19.0] {
            let height = std::rc::Rc::new(std::cell::Cell::new(0.0));
            let seen = height.clone();
            let h = row_harness(move |ui| {
                ui.style_mut()
                    .text_styles
                    .insert(egui::TextStyle::Button, egui::FontId::proportional(px));
                let font = egui::TextStyle::Button.resolve(ui.style());
                seen.set(qt_font_metrics::height(ui.ctx(), &font));
                parameters_tab(ui, "Fit", |ui| ui.add_space(20.0));
            });
            let tab = h.get_by_label("Fit").rect();
            assert_eq!(tab.height(), height.get() + 11.0, "{px} px");
        }
    }

    /// silx's `FitConfigWidget` grid spaces its rows 6 px (Fusion layout
    /// spacing): the Function and Background labels are 31 px apart.
    #[test]
    fn function_and_background_rows_are_31px_apart() {
        use egui_kittest::kittest::Queryable;
        let fit = std::rc::Rc::new(std::cell::RefCell::new(new_fit(1)));
        let host = fit.clone();
        let mut h = egui_kittest::Harness::builder()
            .with_size(egui::vec2(429.0, 393.0))
            .build_ui(move |ui| host.borrow_mut().ui(ui));
        h.run();
        let function = h.get_by_label("Function").rect().center().y;
        let background = h.get_by_label("Background").rect().center().y;
        assert!(
            (background - function - 31.0).abs() <= 1.0,
            "{function} {background}"
        );
    }

    /// In silx's 429x393 window the "Status:" field's text sits at y 316 and
    /// the Dismiss button ends at y 370: the dialog's layout spaces its rows
    /// 6 px, and the table takes the height left over.
    #[test]
    fn status_row_and_buttons_sit_where_silx_puts_them() {
        use egui_kittest::kittest::Queryable;
        let fit = std::rc::Rc::new(std::cell::RefCell::new(new_fit(1)));
        let host = fit.clone();
        let mut h = egui_kittest::Harness::builder()
            .with_size(egui::vec2(429.0, 393.0))
            .build_ui(move |ui| {
                let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(429.0, 393.0));
                let mut client = ui.new_child(egui::UiBuilder::new().max_rect(rect));
                host.borrow_mut().ui(&mut client);
            });
        // silx's capture is Noto Sans at 9 pt (12 px), whose 17 px font height
        // makes the line edits 25 px; egui's own default font is 14 px high.
        let Ok(bytes) = std::fs::read("/usr/share/fonts/truetype/noto/NotoSans-Regular.ttf") else {
            eprintln!("Noto Sans is not installed; skipped");
            return;
        };
        let mut defs = egui::FontDefinitions::default();
        defs.font_data
            .insert("noto".into(), egui::FontData::from_owned(bytes).into());
        defs.families
            .entry(egui::FontFamily::Proportional)
            .or_default()
            .insert(0, "noto".into());
        h.ctx.set_fonts(defs);
        h.ctx.all_styles_mut(|s| {
            for style in [egui::TextStyle::Body, egui::TextStyle::Button] {
                s.text_styles
                    .insert(style, egui::FontId::proportional(12.0));
            }
        });
        h.run();
        let status = h.get_by_label("Status:").rect().center().y;
        let dismiss = h.get_by_label("Dismiss").rect();
        let fit_tab = h.get_by_label("Fit").rect();
        assert!((fit_tab.min.y - 73.0).abs() <= 1.5, "tab {fit_tab:?}");
        assert!((status - 316.0).abs() <= 1.5, "status {status}");
        assert!((dismiss.max.y - 370.0).abs() <= 1.5, "dismiss {dismiss:?}");
    }

    /// silx adds the weight checkbox to grid rows 0-1 (`addWidget(.., 0, 3, 2, 1)`),
    /// so it is centred between the Function and Background rows, not on the first.
    #[test]
    fn weighted_fit_is_centred_across_both_config_rows() {
        use egui_kittest::kittest::Queryable;
        let mut choice = FitModelChoice::ALL[0];
        let mut bg = Background::Strip;
        let mut weight = false;
        let h = row_harness(move |ui| {
            config_rows(ui, &mut choice, &mut bg, &mut weight);
        });
        let mid = |label: &str| {
            let r = h.get_by_label(label).rect();
            r.center().y
        };
        let rows = (mid("Function") + mid("Background")) / 2.0;
        let check = mid("Weighted fit");
        assert!((check - rows).abs() <= 1.0, "checkbox {check}, rows {rows}");
    }

    /// silx `FitActionsButtons`: the three buttons keep their own size and are
    /// spread over the row by two equal spacers, not stretched to a third of
    /// the width each.
    #[test]
    fn action_buttons_keep_their_size_with_equal_gaps() {
        use egui_kittest::kittest::{NodeT, Queryable};
        let h = row_harness(|ui| {
            action_buttons(ui, true);
        });
        let rect = |label: &str| h.get_by_label(label).accesskit_node().raw_bounds().unwrap();
        let (a, b, c) = (rect("Estimate"), rect("Start Fit"), rect("Dismiss"));
        for r in [a, b, c] {
            assert!(r.x1 - r.x0 <= 100.0, "button stays normal size: {r:?}");
        }
        let (g1, g2) = (b.x0 - a.x1, c.x0 - b.x1);
        assert!(g1 > 20.0, "gap between buttons: {g1}");
        assert!((g1 - g2).abs() < 1.0, "equal gaps: {g1} vs {g2}");
    }

    /// Qt centres item text as a `QFontMetrics::height` box rounded down in the
    /// row, so silx's name, value and sigma cells sit 1 px above egui's
    /// galley-centred label.
    #[test]
    fn item_text_is_placed_as_a_qt_text_box_in_the_row() {
        let seen = std::rc::Rc::new(std::cell::Cell::new((0.0, 0.0)));
        let out = seen.clone();
        let _h = row_harness(move |ui| {
            let font = egui::TextStyle::Body.resolve(ui.style());
            let top = ui.cursor().min.y;
            table_cell(ui, 1, ROW_HEIGHT, false, |c| item_label(c, "Height1"));
            let want = top
                + ((ROW_HEIGHT - crate::widget::qt_font_metrics::height(ui.ctx(), &font)) / 2.0)
                    .floor()
                + crate::widget::qt_font_metrics::galley_shift(ui.ctx(), &font);
            let got = ui.ctx().graphics_mut(|g| {
                g.entry(ui.layer_id())
                    .all_entries()
                    .filter_map(|s| match &s.shape {
                        egui::Shape::Text(t) => Some(t.pos.y),
                        _ => None,
                    })
                    .last()
            });
            out.set((got.unwrap_or(f32::NAN), want));
        });
        let (got, want) = seen.get();
        assert_eq!(got, want);
    }

    /// Qt's item-view text margin: body text starts 3 px into its cell and
    /// header text 5 px (first dark pixel 4 and 6 px past the grid line, measured
    /// on silx's table).
    #[test]
    fn table_cell_text_has_the_qt_item_view_margin() {
        let seen = std::rc::Rc::new(std::cell::Cell::new((0.0, 0.0, 0.0)));
        let out = seen.clone();
        let _h = row_harness(move |ui| {
            ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
            ui.horizontal(|ui| {
                let left = ui.cursor().min.x;
                let body = table_cell(ui, 1, ROW_HEIGHT, false, |c| c.max_rect().min.x);
                let header = table_cell(ui, 1, HEADER_HEIGHT, true, |c| c.max_rect().min.x);
                let header_left = left + COLUMN_WIDTHS[1];
                out.set((body - left, header - header_left, 0.0));
            });
        });
        let (body, header, _) = seen.get();
        assert_eq!((body, header), (3.0, 5.0));
    }

    /// silx `FitActionsButtons` has its own 11 px grid margins: over the 407 px
    /// content of a 430 px window the buttons sit 11 px in from each edge, with
    /// the gaps 73 and 74 px (measured).
    #[test]
    fn action_buttons_sit_inside_the_silx_grid_margins() {
        use egui_kittest::kittest::{NodeT, Queryable};
        let area = std::rc::Rc::new(std::cell::Cell::new(egui::Rect::NOTHING));
        let seen = area.clone();
        let h = row_harness(move |ui| {
            let ui = &mut ui.new_child(egui::UiBuilder::new().max_rect(egui::Rect::from_min_size(
                ui.max_rect().min,
                egui::vec2(407.0, 100.0),
            )));
            seen.set(ui.max_rect());
            action_buttons(ui, true);
        });
        let row = area.get();
        let x = |l: &str| h.get_by_label(l).accesskit_node().raw_bounds().unwrap();
        let (a, b, c) = (x("Estimate"), x("Start Fit"), x("Dismiss"));
        let rel = |v: f64| (v - f64::from(row.min.x)).round();
        assert_eq!(rel(a.x0), 11.0);
        assert_eq!(rel(c.x1), 407.0 - 11.0);
        let gap = rel(b.x0) - rel(a.x1);
        assert!((gap - 72.5).abs() <= 1.0, "gap {gap}");
    }

    /// silx `FitConfigWidget` Function and Background are `QComboBox`es, drawn
    /// by Fusion F + 8 px tall (25 px for Noto Sans 12 px, whose F is 17).
    #[test]
    fn function_and_background_are_fusion_combos() {
        use egui_kittest::kittest::{NodeT, Queryable};
        let mut choice = FitModelChoice::Gaussians;
        let mut bg = Background::None;
        let mut weight = false;
        let h = row_harness(move |ui| {
            config_rows(ui, &mut choice, &mut bg, &mut weight);
        });
        let heights: Vec<f64> = h
            .get_all_by_role(egui::accesskit::Role::ComboBox)
            .map(|n| {
                let r = n.accesskit_node().raw_bounds().unwrap();
                r.y1 - r.y0
            })
            .collect();
        let font = egui::TextStyle::Button.resolve(&h.ctx.global_style());
        let f = f64::from(qt_font_metrics::height(&h.ctx, &font));
        assert_eq!(heights, [f + 8.0, f + 8.0]);
    }

    /// silx's Configure, Estimate, Start Fit and Dismiss are `QPushButton`s:
    /// 25 px high under Fusion.
    #[test]
    fn fit_buttons_are_fusion_push_buttons() {
        use egui_kittest::kittest::{NodeT, Queryable};
        let mut choice = FitModelChoice::Gaussians;
        let mut bg = Background::None;
        let mut weight = false;
        let h = row_harness(move |ui| {
            config_rows(ui, &mut choice, &mut bg, &mut weight);
            action_buttons(ui, true);
        });
        for label in ["Configure", "Estimate", "Start Fit", "Dismiss"] {
            for n in h.get_all_by_label(label) {
                let r = n.accesskit_node().raw_bounds().unwrap();
                assert_eq!(r.y1 - r.y0, 25.0, "{label}");
            }
        }
    }

    /// silx's "Weighted fit" is a `QCheckBox`: Fusion draws a 14 px white box
    /// with a grey outline, and the label 6 px to its right.
    #[test]
    fn weighted_fit_is_a_fusion_checkbox() {
        let ctx = egui::Context::default();
        ctx.set_visuals(crate::widget::palette::fusion_visuals());
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(400.0, 200.0),
            )),
            ..Default::default()
        };
        let mut flag = false;
        let mut out = ctx.run_ui(input, |ui| weight_checkbox(ui, &mut flag));
        out.textures_delta.clear();
        let boxes: Vec<_> = out
            .shapes
            .iter()
            .filter_map(|c| match &c.shape {
                egui::Shape::Rect(r) if r.fill == egui::Color32::WHITE => Some(r.rect),
                _ => None,
            })
            .collect();
        assert_eq!(boxes.len(), 1, "{boxes:?}");
        assert_eq!(boxes[0].size(), egui::vec2(14.0, 14.0));
    }

    /// silx's Status and Reduced chisq fields are read-only `QLineEdit`s:
    /// Fusion draws each framed and a line edit high, sharing the row.
    #[test]
    fn status_fields_are_fusion_line_edits() {
        let ctx = egui::Context::default();
        ctx.set_visuals(crate::widget::palette::fusion_visuals());
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(430.0, 200.0),
            )),
            ..Default::default()
        };
        let mut want = 0.0;
        let mut out = ctx.run_ui(input, |ui| {
            status_row(ui, "Ready", "");
            let font = egui::TextStyle::Body.resolve(ui.style());
            want = form::line_edit_height(qt_font_metrics::height(ui.ctx(), &font));
        });
        out.textures_delta.clear();
        let boxes: Vec<_> = out
            .shapes
            .iter()
            .filter_map(|c| match &c.shape {
                egui::Shape::Mesh(_) => Some(c.shape.visual_bounding_rect()),
                _ => None,
            })
            .collect();
        assert_eq!(boxes.len(), 2, "{boxes:?}");
        for b in &boxes {
            assert_eq!(b.height(), want);
        }
        assert!(
            (boxes[0].width() - boxes[1].width()).abs() <= 1.0,
            "{boxes:?}"
        );
    }

    /// silx's table cells are plain text until a double click opens the
    /// editor: an idle Estimation cell draws no text-edit box.
    #[test]
    fn an_idle_estimation_cell_has_no_edit_box() {
        let ctx = egui::Context::default();
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(200.0, 100.0),
            )),
            ..Default::default()
        };
        let mut out = ctx.run_ui(input, |ui| {
            text_cell(ui, egui::Id::new("cell"), "       0");
        });
        out.textures_delta.clear();
        let white = ctx.global_style().visuals.extreme_bg_color;
        assert!(!out.shapes.iter().any(|c| matches!(
            &c.shape,
            egui::Shape::Rect(r) if r.fill == white
        )));
    }

    /// silx's "Fit" tab under Fusion is outlined at `darker(140)`
    /// (171 over the 239 window) like the pane under it.
    #[test]
    fn the_fit_tab_and_pane_use_the_fusion_outline() {
        let ctx = egui::Context::default();
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(300.0, 200.0),
            )),
            ..Default::default()
        };
        ctx.set_visuals(crate::widget::palette::fusion_visuals());
        let mut height = 0.0;
        let mut out = ctx.run_ui(input, |ui| {
            let font = egui::TextStyle::Button.resolve(ui.style());
            height = qt_font_metrics::height(ui.ctx(), &font) + 11.0;
            parameters_tab(ui, "Fit", |ui| {
                ui.label("x");
            });
        });
        out.textures_delta.clear();
        let outline = egui::Color32::from_gray(171);
        let outlined: Vec<_> = out
            .shapes
            .iter()
            .filter_map(|c| match &c.shape {
                egui::Shape::Rect(r) if r.stroke.color == outline => Some(r.rect),
                _ => None,
            })
            .collect();
        assert!(
            outlined.iter().any(|r| r.height() == height),
            "{outlined:?}"
        );
        assert!(outlined.iter().any(|r| r.width() > 100.0), "{outlined:?}");
    }

    /// `QTabBar::tabSizeHint` (`qtabbar.cpp:1632`): `fm.size(TextShowMnemonic,
    /// text).width()` (the label width) plus `PM_TabBarTabHSpace` 24, so
    /// silx's "Fit" tab is 39 px wide at Noto Sans 12 px, not advance + 24.
    #[test]
    fn the_fit_tab_is_the_label_width_plus_24() {
        let Ok(bytes) = std::fs::read("/usr/share/fonts/truetype/noto/NotoSans-Regular.ttf") else {
            eprintln!("Noto Sans is not installed; skipped");
            return;
        };
        let ctx = egui::Context::default();
        let mut defs = egui::FontDefinitions::default();
        defs.font_data
            .insert("noto".into(), egui::FontData::from_owned(bytes).into());
        defs.families
            .entry(egui::FontFamily::Proportional)
            .or_default()
            .insert(0, "noto".into());
        ctx.set_fonts(defs);
        ctx.all_styles_mut(|s| {
            s.text_styles
                .insert(egui::TextStyle::Button, egui::FontId::proportional(12.0));
        });
        ctx.set_visuals(crate::widget::palette::fusion_visuals());
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(300.0, 200.0),
            )),
            ..Default::default()
        };
        let mut width = 0.0;
        for _ in 0..2 {
            let mut height = 0.0;
            let mut out = ctx.run_ui(input.clone(), |ui| {
                let font = egui::TextStyle::Button.resolve(ui.style());
                height = qt_font_metrics::height(ui.ctx(), &font) + 11.0;
                parameters_tab(ui, "Fit", |ui| {
                    ui.label("x");
                });
            });
            out.textures_delta.clear();
            let outline = egui::Color32::from_gray(171);
            width = out
                .shapes
                .iter()
                .filter_map(|c| match &c.shape {
                    egui::Shape::Rect(r)
                        if r.stroke.color == outline && r.rect.height() == height =>
                    {
                        Some(r.rect.width())
                    }
                    _ => None,
                })
                .next()
                .unwrap_or(0.0);
        }
        assert_eq!(width, 39.0);
    }

    /// silx `BgConfigureButton` is never disabled, whatever the background.
    #[test]
    fn background_configure_is_enabled_for_every_background() {
        use egui_kittest::kittest::{NodeT, Queryable};
        let mut choice = FitModelChoice::Gaussians;
        let mut bg = Background::None;
        let mut weight = false;
        let h = row_harness(move |ui| {
            config_rows(ui, &mut choice, &mut bg, &mut weight);
        });
        assert!(
            h.get_all_by_label("Configure")
                .all(|n| !n.accesskit_node().is_disabled())
        );
    }

    fn labels_of(add: impl FnMut(&mut egui::Ui) + 'static) -> egui_kittest::Harness<'static> {
        let mut h = egui_kittest::Harness::builder()
            .with_size(egui::vec2(600.0, 400.0))
            .build_ui(add);
        h.run();
        h
    }

    /// A `QCheckBox` toggles on Space; Enter is the dialog's.
    #[test]
    fn enter_does_not_toggle_a_focused_checkbox() {
        use egui_kittest::kittest::Queryable;
        let mut h = egui_kittest::Harness::builder()
            .with_size(egui::vec2(600.0, 400.0))
            .build_ui_state(constraints_group, FitConstraintFlags::default());
        h.run();
        for label in ["Set constraints", "Force positive height/area"] {
            let before = *h.state();
            h.get_by_label(label).focus();
            h.run();
            h.key_press(egui::Key::Enter);
            h.run();
            assert_eq!(h.state(), &before, "{label}");
            h.key_press(egui::Key::Space);
            h.run();
            assert_ne!(h.state(), &before, "{label}");
            h.key_press(egui::Key::Space);
            h.run();
        }
    }

    /// silx `ConstraintsPage`: a checkable "Set constraints" group box holding
    /// the five force-checkboxes, disabled while the group is unchecked.
    #[test]
    fn constraints_group_is_the_silx_set_constraints_page() {
        use egui_kittest::kittest::{NodeT, Queryable};
        let mut flags = FitConstraintFlags {
            no_constraints: true,
            ..Default::default()
        };
        let h = labels_of(move |ui| constraints_group(ui, &mut flags));
        for label in [
            "Set constraints",
            "Force positive height/area",
            "Force position in interval",
            "Force positive FWHM",
            "Force same FWHM for all peaks",
            "Force Eta between 0 and 1",
        ] {
            assert!(h.query_by_label(label).is_some(), "{label}");
        }
        assert!(
            h.get_by_label("Force positive FWHM")
                .accesskit_node()
                .is_disabled()
        );
    }

    /// silx `SearchPage`: "Define FWHM manually" and "Define scaling manually"
    /// group boxes (checked = manual), "Sensitivity" and "Force peak presence".
    #[test]
    fn peak_search_group_is_the_silx_search_page() {
        use egui_kittest::kittest::{NodeT, Queryable};
        let mut search = PeakSearchConfig::default();
        let mut flags = FitConstraintFlags::default();
        let h = labels_of(move |ui| {
            let mut texts = EntryTexts::new(1.0, 1.0, 1.0);
            peak_search_group(ui, &mut search, &mut flags, &mut 1.0, &mut texts)
        });
        for label in [
            "Define FWHM manually",
            "Fwhm Points",
            "Define scaling manually",
            "Sensitivity",
            "Force peak presence",
        ] {
            assert!(h.query_by_label(label).is_some(), "{label}");
        }
        // silx defaults: AutoFwhm True (manual unchecked), AutoScaling False
        // (manual checked).
        let toggled = |l: &str| h.get_by_label(l).accesskit_node().toggled();
        assert_eq!(
            toggled("Define FWHM manually"),
            Some(egui::accesskit::Toggled::False)
        );
        assert_eq!(
            toggled("Define scaling manually"),
            Some(egui::accesskit::Toggled::True)
        );
    }

    /// silx's "Y Scaling" entry keeps its value while "Define scaling
    /// manually" is unchecked, disabled, across openings of the dialog
    /// (`SearchPage.setDefault` / `get`, FitConfig.py:365, :378).
    #[test]
    fn y_scaling_survives_automatic_scaling() {
        use egui_kittest::kittest::Queryable;
        let mut widget = gaussian_fit_widget();
        widget.set_open(true);
        widget.set_constraint_flags(FitConstraintFlags {
            yscaling: YScaling::Fixed(2.5),
            ..FitConstraintFlags::default()
        });
        let fit = std::rc::Rc::new(std::cell::RefCell::new(widget));
        let host = fit.clone();
        let mut h = egui_kittest::Harness::builder()
            .with_size(egui::vec2(700.0, 900.0))
            .build_ui(move |ui| host.borrow_mut().show(ui.ctx()));
        h.run();
        for want in [YScaling::Auto, YScaling::Fixed(2.5)] {
            h.query_all_by_label("Configure").next().unwrap().click();
            h.run();
            h.get_by_label("Peak search").click();
            h.run();
            h.get_by_label("Define scaling manually").click();
            h.run();
            assert!(h.query_all_by_value("2.5").next().is_some(), "{want:?}");
            h.get_by_label("OK").click();
            h.run();
            assert_eq!(fit.borrow().constraint_flags().yscaling, want);
        }
    }

    /// An open `FitConfig` dialog on `tab` and its widget.
    fn config_dialog_harness(tab: &str) -> egui_kittest::Harness<'static, FitWidget> {
        use egui_kittest::kittest::Queryable;
        let mut widget = gaussian_fit_widget();
        widget.set_open(true);
        let mut h = egui_kittest::Harness::builder()
            .with_size(egui::vec2(700.0, 900.0))
            .build_ui_state(|ui, w: &mut FitWidget| w.show(ui.ctx()), widget);
        h.run();
        h.query_all_by_label("Configure").next().unwrap().click();
        h.run();
        h.get_by_role_and_label(egui::accesskit::Role::Tab, tab)
            .click();
        h.run();
        h
    }

    /// Types `text` into the line edit labelled `label`.
    fn type_entry(h: &mut egui_kittest::Harness<'_, FitWidget>, label: &str, text: &str) {
        use egui_kittest::kittest::Queryable;
        let role = egui::accesskit::Role::TextInput;
        h.get_by_role_and_label(role, label).click();
        h.run();
        h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
        h.run();
        for ch in text.chars() {
            h.get_by_role_and_label(role, label)
                .type_text(&ch.to_string());
            h.run();
        }
    }

    fn entry_text(h: &egui_kittest::Harness<'_, FitWidget>, label: &str) -> String {
        use egui_kittest::kittest::{NodeT, Queryable};
        let node = h.get_by_role_and_label(egui::accesskit::Role::TextInput, label);
        node.accesskit_node()
            .value()
            .unwrap_or_default()
            .to_string()
    }

    /// silx's "Y Scaling" and "Sensitivity" are `QLineEdit`s showing
    /// `str(float)`, Sensitivity with a bottom of 1 (FitConfig.py:314-368),
    /// read back by `safe_float`, which takes no group separator (:491).
    #[test]
    fn search_page_floats_are_validated_line_edits() {
        use egui_kittest::kittest::Queryable;
        let mut h = config_dialog_harness("Peak search");
        assert_eq!(entry_text(&h, "Y Scaling"), "1.0");
        assert_eq!(entry_text(&h, "Sensitivity"), "2.5");
        type_entry(&mut h, "Sensitivity", "3.50x");
        assert_eq!(entry_text(&h, "Sensitivity"), "3.50", "no letters");
        type_entry(&mut h, "Y Scaling", "-3e2");
        h.get_by_label("OK").click();
        h.run();
        assert_eq!(h.state().peak_search.sensitivity, 3.5);
        assert_eq!(h.state().yscaling, -300.0);
        assert_eq!(
            h.state().constraint_flags().yscaling,
            YScaling::Fixed(-300.0)
        );

        h.query_all_by_label("Configure").next().unwrap().click();
        h.run();
        h.get_by_label("Peak search").click();
        h.run();
        assert_eq!(entry_text(&h, "Sensitivity"), "3.5");
        assert_eq!(entry_text(&h, "Y Scaling"), "-300.0");
        type_entry(&mut h, "Y Scaling", "1,000");
        h.get_by_label("OK").click();
        h.run();
        assert_eq!(h.state().yscaling, 1.0);
    }

    /// Qt's field keeps a text its validator does not accept across a
    /// focus-out, and silx's `get` reads it (FitConfig.py:376-378): a
    /// Sensitivity below the bottom is taken as typed.
    #[test]
    fn a_search_page_float_keeps_an_unaccepted_text() {
        use egui_kittest::kittest::Queryable;
        let mut h = config_dialog_harness("Peak search");
        type_entry(&mut h, "Sensitivity", "0.5");
        type_entry(&mut h, "Y Scaling", "-");
        h.key_press(egui::Key::Tab);
        h.run();
        h.run();
        assert_eq!(entry_text(&h, "Sensitivity"), "0.5");
        assert_eq!(entry_text(&h, "Y Scaling"), "-");
        h.get_by_label("OK").click();
        h.run();
        assert_eq!(h.state().peak_search.sensitivity, 0.5);
        assert_eq!(h.state().yscaling, 1.0);
    }

    /// silx "Undo changes" is a `setDefault` too (FitConfig.py:179-180).
    #[test]
    fn undo_changes_resets_the_entry_texts() {
        use egui_kittest::kittest::Queryable;
        let mut h = config_dialog_harness("Peak search");
        type_entry(&mut h, "Y Scaling", "-3e2");
        h.get_by_label("Undo changes").click();
        h.run();
        assert_eq!(entry_text(&h, "Y Scaling"), "1.0");
    }

    /// Unchecking "Define scaling manually" while "Y Scaling" holds an edit
    /// leaves the scaling automatic (FitConfig.py:376-378).
    #[test]
    fn an_edited_y_scaling_stays_automatic_once_unchecked() {
        use egui_kittest::kittest::Queryable;
        let mut h = config_dialog_harness("Peak search");
        type_entry(&mut h, "Y Scaling", "4");
        h.get_by_label("Define scaling manually").click();
        h.run();
        h.get_by_label("OK").click();
        h.run();
        assert_eq!(h.state().constraint_flags().yscaling, YScaling::Auto);
        assert_eq!(h.state().yscaling, 4.0);
    }

    /// silx's "Strip threshold factor" is a `QLineEdit` with an unbounded
    /// `QDoubleValidator` (FitConfig.py:428-484).
    #[test]
    fn strip_threshold_is_a_validated_line_edit() {
        use egui_kittest::kittest::Queryable;
        let label = "Strip threshold factor";
        let mut h = config_dialog_harness("Background");
        assert_eq!(entry_text(&h, label), "1.0");
        type_entry(&mut h, label, "1.25");
        assert_eq!(entry_text(&h, label), "1.25");
        h.get_by_label("OK").click();
        h.run();
        assert_eq!(h.state().background_config.strip_threshold_factor, 1.25);
    }

    #[test]
    fn the_strip_threshold_keeps_an_unaccepted_text() {
        use egui_kittest::kittest::Queryable;
        let label = "Strip threshold factor";
        let mut h = config_dialog_harness("Background");
        type_entry(&mut h, label, "2e");
        h.key_press(egui::Key::Tab);
        h.run();
        h.run();
        assert_eq!(entry_text(&h, label), "2e");
        h.get_by_label("OK").click();
        h.run();
        assert_eq!(h.state().background_config.strip_threshold_factor, 1.0);
    }

    /// `QAbstractSpinBox::wheelEvent` (qabstractspinbox.cpp:1098-1120): one
    /// step per 120 eighths of a degree with the rest kept, ten with Ctrl, none
    /// while disabled, and the event stops at the box.
    #[test]
    fn the_wheel_steps_a_spin_box() {
        use egui_kittest::kittest::Queryable;
        struct State {
            value: i32,
            enabled: bool,
            offset: f32,
        }
        let state = State {
            value: 50,
            enabled: true,
            offset: 0.0,
        };
        let mut h = egui_kittest::Harness::builder()
            .with_size(egui::vec2(300.0, 100.0))
            .build_ui_state(
                |ui, s: &mut State| {
                    let scroll = egui::ScrollArea::vertical().show(ui, |ui| {
                        let caption = ui.label("Box").id;
                        ui.add_enabled_ui(s.enabled, |ui| {
                            qt_spin_box(ui, &mut s.value, 0..=75, step_by_two, caption, "");
                        });
                        ui.add_space(500.0);
                    });
                    s.offset = scroll.state.offset.y;
                },
                state,
            );
        h.run();
        let at = h
            .get_by_role_and_label(egui::accesskit::Role::SpinButton, "Box")
            .rect()
            .center();
        h.hover_at(at);
        let mut wheel = |unit, y, modifiers| {
            h.event(egui::Event::MouseWheel {
                unit,
                phase: egui::TouchPhase::Move,
                delta: egui::vec2(0.0, y),
                modifiers,
            });
            h.run();
            (h.state().value, h.state().offset)
        };
        let line = egui::MouseWheelUnit::Line;
        let none = egui::Modifiers::NONE;
        assert_eq!(wheel(line, -1.0, none), (48, 0.0));
        assert_eq!(wheel(line, 0.5, none), (48, 0.0));
        assert_eq!(wheel(line, 0.5, none), (50, 0.0));
        assert_eq!(wheel(line, 2.0, none), (54, 0.0));
        assert_eq!(wheel(line, 1.0, egui::Modifiers::COMMAND), (74, 0.0));
        assert_eq!(wheel(line, 1.0, none), (75, 0.0));
        let per_line = h.ctx.options(|o| o.input_options.line_scroll_speed);
        let mut wheel = |y| {
            h.event(egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                phase: egui::TouchPhase::Move,
                delta: egui::vec2(0.0, y),
                modifiers: egui::Modifiers::NONE,
            });
            h.run();
            h.state().value
        };
        assert_eq!(wheel(-per_line), 73);
        h.state_mut().enabled = false;
        h.run();
        h.event(egui::Event::MouseWheel {
            unit: line,
            phase: egui::TouchPhase::Move,
            delta: egui::vec2(0.0, -1.0),
            modifiers: none,
        });
        h.run();
        assert_eq!(h.state().value, 73);
        assert!(h.state().offset > 0.0, "a disabled box passes the wheel on");
    }

    /// The dialogs' `QSpinBox`es are `QSpinBox::sizeHint` wide.
    #[test]
    fn dialog_spin_boxes_follow_the_qt_spin_box_rules() {
        let ctx = egui::Context::default();
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(600.0, 400.0),
            )),
            ..Default::default()
        };
        let mut value = 5usize;
        let mut got = None;
        let mut want = 0.0;
        let mut out = ctx.run_ui(input, |ui| {
            let rect = qt_spin_box(
                ui,
                &mut value,
                3..=101,
                step_by_two,
                egui::Id::new("c"),
                "t",
            )
            .rect;
            let font = egui::TextStyle::Body.resolve(ui.style());
            want = form::spin_box_width(ui.ctx(), &font, "3", "101");
            got = Some(rect.width());
        });
        out.textures_delta.clear();
        assert_eq!(got, Some(want));
    }

    /// The dialogs' `QLabel`s are as wide as Qt's `horizontalAdvance`.
    #[test]
    fn dialog_labels_are_as_wide_as_their_bounding_width() {
        use egui_kittest::kittest::Queryable;
        let h = labels_of(|ui| {
            icons::qt_label(ui, "Snip Width");
        });
        let font = egui::TextStyle::Body.resolve(&h.ctx.global_style());
        let want = qt_font_metrics::text_width(&h.ctx, &font, "Snip Width");
        assert_eq!(h.get_by_label("Snip Width").rect().width(), want);
    }

    /// silx's SNIP width and anchors are `QSpinBox`es of 0..300 and 0..65536
    /// (BackgroundWidget.py:104-106, :136-143).
    #[test]
    fn the_snip_width_and_anchors_are_spin_boxes() {
        use egui_kittest::kittest::Queryable;
        let config = BackgroundConfig {
            snip_width: 1000,
            anchors: Some(vec![2.5, 7.0]),
            ..BackgroundConfig::default()
        };
        let mut h = egui_kittest::Harness::builder()
            .with_size(egui::vec2(600.0, 600.0))
            .build_ui_state(
                |ui, c: &mut BackgroundConfig| {
                    show_background_config(ui, c, &mut true, &mut String::new());
                },
                config,
            );
        h.run();
        // Strip width, iterations, smoothing width, SNIP width, two anchors.
        assert_eq!(h.query_all_by_label("Increase value").count(), 6);
        assert_eq!(h.state().snip_width, 300);
        h.query_all_by_label("Increase value")
            .nth(5)
            .unwrap()
            .click();
        h.run();
        // The untouched anchor keeps its fraction.
        assert_eq!(h.state().anchors, Some(vec![2.5, 8.0]));
    }

    /// silx `BackgroundPage` labels and ranges.
    #[test]
    fn background_page_carries_the_silx_labels() {
        use egui_kittest::kittest::Queryable;
        let mut c = BackgroundConfig::default();
        let mut on = true;
        let h =
            labels_of(move |ui| show_background_config(ui, &mut c, &mut on, &mut String::new()));
        for label in [
            "Strip width (in samples)",
            "Number of iterations",
            "Strip threshold factor",
            "Apply smoothing prior to strip",
            "Smoothing width (Savitsky-Golay)",
        ] {
            assert!(h.query_by_label(label).is_some(), "{label}");
        }
    }

    fn config_draft() -> FitConfigDraft {
        FitConfigDraft {
            yscaling: 1.0,
            texts: EntryTexts::new(1.0, 1.0, 1.0),
            peak_search: PeakSearchConfig::default(),
            flags: FitConstraintFlags::default(),
            background: BackgroundConfig::default(),
        }
    }

    /// silx `FitConfigDialog`: tabs Constraints / Peak search / Background and
    /// the buttons "Undo changes" (back to the values the dialog opened with),
    /// "OK" and "Cancel".
    #[test]
    fn fit_config_dialog_has_silx_tabs_and_buttons() {
        use egui_kittest::kittest::Queryable;
        use std::cell::{Cell, RefCell};
        use std::rc::Rc;
        let opened = config_draft();
        let draft = Rc::new(RefCell::new(opened.clone()));
        let outcome = Rc::new(Cell::new(None));
        let (d, o) = (draft.clone(), outcome.clone());
        let mut tab = ConfigTab::Constraints;
        let mut h = labels_of(move |ui| {
            if let Some(ok) = fit_config_dialog_ui(ui, &mut tab, &mut d.borrow_mut(), &opened) {
                o.set(Some(ok));
            }
        });
        for label in [
            "Constraints",
            "Peak search",
            "Background",
            "Undo changes",
            "OK",
            "Cancel",
        ] {
            assert!(h.query_all_by_label(label).next().is_some(), "{label}");
        }
        let was = draft.borrow().flags.positive_fwhm;
        h.get_by_label("Force positive FWHM").click();
        h.run();
        assert_ne!(draft.borrow().flags.positive_fwhm, was);
        h.get_by_label("Undo changes").click();
        h.run();
        assert_eq!(draft.borrow().flags.positive_fwhm, was);
        assert_eq!(outcome.get(), None);
        h.get_by_label("OK").click();
        h.run();
        assert_eq!(outcome.get(), Some(true));
    }

    /// silx `TabsDialog` is a `QTabWidget` under 11 px margins: tabs of the
    /// label plus 24, sharing a border column, the unselected ones 2 px lower,
    /// over a 308 px pane.
    #[test]
    fn the_fit_config_pages_are_qt_tabs() {
        use egui_kittest::kittest::{NodeT, Queryable};
        let opened = config_draft();
        let mut draft = opened.clone();
        let mut tab = ConfigTab::Constraints;
        let mut h = labels_of(move |ui| {
            ui.ctx()
                .set_visuals(crate::widget::palette::fusion_visuals());
            fit_config_dialog_ui(ui, &mut tab, &mut draft, &opened);
        });
        let tab = |h: &egui_kittest::Harness<'_>, label: &str| {
            let node = h.get_by_role_and_label(egui::accesskit::Role::Tab, label);
            (node.rect(), node.accesskit_node().is_selected())
        };
        let labels = ["Constraints", "Peak search", "Background"];
        let [a, b, c] = labels.map(|label| tab(&h, label).0);
        assert_eq!(b.min.x, a.max.x - 1.0);
        assert_eq!(c.min.x, b.max.x - 1.0);
        assert_eq!([a.min.y, b.min.y], [c.min.y; 2]);
        assert_eq!(a.min.x, h.get_by_label("Undo changes").rect().min.x);
        assert_eq!(tab(&h, "Constraints").1, Some(true));
        h.get_by_role_and_label(egui::accesskit::Role::Tab, "Peak search")
            .click();
        h.run();
        assert_eq!(tab(&h, "Constraints").1, Some(false));
        assert_eq!(tab(&h, "Peak search").1, Some(true));
    }

    /// The window is silx's 330 px dialog.
    #[test]
    fn the_fit_config_window_wraps_the_silx_dialog() {
        use egui_kittest::kittest::Queryable;
        let mut h = config_dialog_harness("Constraints");
        h.run();
        let window = h
            .get_by_role_and_label(egui::accesskit::Role::Window, "Fit configuration")
            .rect();
        let tab = h
            .get_by_role_and_label(egui::accesskit::Role::Tab, "Constraints")
            .rect();
        assert_eq!(tab.min.x - window.min.x, 12.0, "stroke and margin");
        assert_eq!(window.width(), 332.0);
    }

    /// silx's pages in the dialog's 304 px page: the checkable group boxes
    /// span it (`SearchPage` inside a 9 px margin), their rows 12 px in, and
    /// each field fills its row (FitConfig.py:90-300, :382-440).
    #[test]
    fn the_fit_config_pages_fill_silx_group_boxes() {
        use egui_kittest::kittest::Queryable;
        let page = |tab: ConfigTab| {
            let mut draft = config_draft();
            labels_of(move |ui| {
                let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, CONFIG_PAGE);
                let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(rect));
                config_page(&mut ui, tab, &mut draft);
            })
        };
        let input = egui::accesskit::Role::TextInput;
        let spin_ups = |h: &egui_kittest::Harness<'_>| -> Vec<f32> {
            h.query_all_by_label("Increase value")
                .map(|n| n.rect().right())
                .collect()
        };

        let h = page(ConfigTab::Constraints);
        let left = |l: &str| h.get_by_label(l).rect().left();
        assert_eq!(left("Set constraints"), 1.0);
        assert_eq!(left("Force positive FWHM"), 12.0);

        let h = page(ConfigTab::PeakSearch);
        let left = |l: &str| {
            h.get_by_role_and_label(egui::accesskit::Role::CheckBox, l)
                .rect()
                .left()
        };
        assert_eq!(left("Define FWHM manually"), 10.0);
        assert_eq!(left("Force peak presence"), 9.0);
        assert_eq!(spin_ups(&h), [304.0 - 9.0 - 12.0 - 1.0]);
        let right = |l: &str| h.get_by_role_and_label(input, l).rect().right();
        assert_eq!(right("Y Scaling"), 304.0 - 9.0 - 12.0);
        assert_eq!(right("Sensitivity"), 304.0 - 9.0 - 9.0);

        let h = page(ConfigTab::Background);
        assert_eq!(
            h.get_by_label("Subtract strip background prior to estimation")
                .rect()
                .left(),
            1.0
        );
        assert_eq!(
            h.get_by_label("Apply smoothing prior to strip")
                .rect()
                .left(),
            13.0
        );
        // Strip width, iterations, smoothing width.
        assert_eq!(spin_ups(&h)[..3], [291.0, 291.0, 279.0]);
        let threshold = h.get_by_role_and_label(input, STRIP_THRESHOLD).rect();
        assert_eq!(threshold.right(), 292.0);
    }

    /// silx `TabsDialog` ends in a `QHBoxLayout` of push buttons: "Undo
    /// changes" at the left, then OK and Cancel 6 px apart at the right
    /// (FitConfig.py:37).
    #[test]
    fn the_fit_config_buttons_are_qt_push_buttons() {
        use egui_kittest::kittest::Queryable;
        let opened = config_draft();
        let mut draft = opened.clone();
        let mut tab = ConfigTab::Constraints;
        let h = labels_of(move |ui| {
            fit_config_dialog_ui(ui, &mut tab, &mut draft, &opened);
        });
        let rect = |label| h.get_by_label(label).rect();
        let tab = h
            .get_by_role_and_label(egui::accesskit::Role::Tab, "Constraints")
            .rect();
        let [undo, ok, cancel] = ["Undo changes", "OK", "Cancel"].map(rect);
        assert_eq!(undo.size(), egui::vec2(96.0, 25.0));
        assert_eq!(ok.size(), egui::vec2(80.0, 25.0));
        assert_eq!(cancel.size(), egui::vec2(80.0, 25.0));
        assert_eq!(cancel.min.x - ok.max.x, 6.0);
        assert_eq!(cancel.max.x - undo.min.x, 308.0);
        // The 242 px page between them, as silx lays it out below a 28 px tab.
        assert_eq!(undo.min.y - tab.max.y, 251.0);
    }

    /// silx `BackgroundPage`: a checkable group titled "Subtract strip
    /// background prior to estimation" whose strip and smoothing fields are
    /// disabled while it is unchecked.
    #[test]
    fn background_page_is_the_subtract_strip_group() {
        use egui_kittest::kittest::{NodeT, Queryable};
        let mut c = BackgroundConfig::default();
        let mut on = false;
        let h =
            labels_of(move |ui| show_background_config(ui, &mut c, &mut on, &mut String::new()));
        let title = h.get_by_label("Subtract strip background prior to estimation");
        assert_eq!(
            title.accesskit_node().toggled(),
            Some(egui::accesskit::Toggled::False)
        );
        assert!(
            h.get_by_label("Apply smoothing prior to strip")
                .accesskit_node()
                .is_disabled()
        );
    }

    /// The fit table's header and row numbers are the same Fusion `QHeaderView`
    /// the ROI table paints: header gradient 251 to 236 with separators and a
    /// 171 rule, row sections 250 to 233.
    #[test]
    fn table_headers_are_fusion_header_views() {
        let ctx = egui::Context::default();
        ctx.set_visuals(crate::widget::palette::fusion_visuals());
        let mut shapes = Vec::new();
        let mut out = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(800.0, 400.0),
                )),
                ..Default::default()
            },
            |ui| {
                egui::Grid::new("g")
                    .spacing(egui::Vec2::ZERO)
                    .show(ui, |ui| {
                        parameters_header(ui, &TABLE_COLUMNS);
                        table_cell(ui, 0, ROW_HEIGHT, false, |_| {});
                    });
            },
        );
        out.textures_delta.clear();
        for clipped in out.shapes {
            shapes.push(clipped.shape);
        }
        let mut meshes = Vec::new();
        let mut lines = Vec::new();
        fn walk<'a>(
            s: &'a egui::Shape,
            meshes: &mut Vec<&'a egui::Mesh>,
            lines: &mut Vec<([egui::Pos2; 2], egui::Stroke)>,
        ) {
            match s {
                egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, meshes, lines)),
                egui::Shape::Mesh(m) => meshes.push(m),
                egui::Shape::LineSegment { points, stroke } => lines.push((*points, *stroke)),
                _ => {}
            }
        }
        shapes.iter().for_each(|s| walk(s, &mut meshes, &mut lines));
        // The sections are Qt's exact pixel grids, merged into rectangles:
        // read one column of quads at `x`, top to bottom.
        let column = |mesh: &egui::Mesh, x: f32| -> Vec<(f32, u8)> {
            let mut c: Vec<(f32, u8)> = mesh
                .vertices
                .chunks(4)
                .filter(|q| q[0].pos.x <= x && x < q[1].pos.x)
                .flat_map(|q| {
                    let (top, bottom) = (q[0].pos.y, q[2].pos.y);
                    (top as i32..bottom as i32).map(move |y| (y as f32, q[0].color.r()))
                })
                .collect();
            c.sort_by(|a, b| a.0.total_cmp(&b.0));
            c
        };
        let header = meshes
            .iter()
            .filter(|m| m.calc_bounds().width() > 100.0)
            .max_by(|a, b| a.calc_bounds().width().total_cmp(&b.calc_bounds().width()))
            .expect("the header grid");
        let b = header.calc_bounds();
        let col = column(header, b.min.x + 3.0);
        assert_eq!(col.first().map(|c| c.1), Some(251), "{col:?}");
        assert_eq!(
            col.last().map(|c| c.1),
            Some(171),
            "the line below the header"
        );
        assert!(col.windows(2).all(|w| w[0].1 >= w[1].1), "{col:?}");
        // `QTableCornerButton` is an `OnlyOneSection` header
        // (`qtableview.cpp:573`): no separator down its right edge.
        let corner = meshes
            .iter()
            .find(|m| {
                let r = m.calc_bounds();
                r.width() < 30.0 && r.min.y == b.min.y
            })
            .expect("the corner section");
        let r = corner.calc_bounds();
        assert_eq!(
            column(corner, r.max.x - 1.0),
            column(corner, r.min.x),
            "the corner's last column"
        );
        let rows: Vec<_> = meshes
            .iter()
            .filter(|m| {
                let r = m.calc_bounds();
                r.width() < 30.0 && r.min.y >= b.max.y
            })
            .collect();
        assert_eq!(rows.len(), 1, "the row-number section");
        let col = column(rows[0], 3.0);
        assert_eq!(col.first().map(|c| c.1), Some(251), "{col:?}");
        assert_eq!(col.last().map(|c| c.1), Some(171), "{col:?}");
    }

    /// silx's FitWidget has no explicit size: its layout hint is the 407 px
    /// FitConfigWidget grid plus the 11 px margins, 430 x 393 measured.
    #[test]
    fn the_fit_window_opens_at_the_silx_layout_size() {
        assert_eq!(new_fit(1).win.size(), egui::vec2(430.0, 393.0));
    }

    /// silx `ParametersTab` column headers and tooltips.
    #[test]
    fn parameter_tables_use_the_silx_column_headers() {
        use egui_kittest::kittest::Queryable;
        let mut h = labels_of(|ui| {
            egui::Grid::new("a").show(ui, |ui| parameters_header(ui, &TABLE_COLUMNS));
        });
        for label in [
            "Parameter",
            "Estimation",
            "Constraints",
            "Fit Value",
            "Sigma",
        ] {
            assert!(h.query_all_by_label(label).next().is_some(), "{label}");
        }
        h.get_by_label("Sigma").hover();
        h.run();
        assert!(
            h.query_by_label("Uncertainty (same unit as the parameter)")
                .is_some()
        );
    }

    #[test]
    fn format_value_error_with_finite_error() {
        assert_eq!(
            format_param_value_error(1.234_567_8, 0.012_345_6),
            "1.234568 ± 0.012346"
        );
    }

    #[test]
    fn format_value_error_with_nonfinite_error_drops_pm() {
        let s = format_param_value_error(2.5, f64::NAN);
        assert_eq!(s, "2.500000");
        assert!(!s.contains('±'));
    }

    #[test]
    fn format_reduced_chisq_some_and_none() {
        assert_eq!(format_reduced_chisq(Some(0.5)), "  0.50");
        assert_eq!(format_reduced_chisq(Some(1234.567)), "1234.57");
        assert_eq!(format_reduced_chisq(None), " ");
        assert_eq!(format_reduced_chisq(Some(f64::INFINITY)), "   inf");
        assert_eq!(format_reduced_chisq(Some(f64::NAN)), "   nan");
    }

    #[test]
    fn fit_ready_data_drops_each_non_finite_member() {
        // R2-33: silx fits `data[_finite_mask]` (fitmanager.py:803-808) — a
        // pair is dropped when EITHER member is non-finite, and every finite
        // pair survives.
        let xs = [1.0, 2.0, f64::NAN, 4.0, f64::INFINITY, 6.0];
        let ys = [10.0, f64::NAN, 30.0, 40.0, 50.0, f64::NEG_INFINITY];
        let (fx, fy) = fit_ready_data(&xs, &ys, None);
        assert_eq!(fx, vec![1.0, 4.0]);
        assert_eq!(fy, vec![10.0, 40.0]);
    }

    #[test]
    fn fit_curve_breaks_at_samples_with_non_finite_y() {
        let xs = [0.0, 1.0, 2.0, f64::NAN, 4.0, 5.0];
        let ys = [0.0, f64::NAN, 20.0, 30.0, 40.0, 50.0];
        let (fx, fy) = fit_ready_data(&xs, &ys, Some((0.0, 4.0)));
        let fitted: Vec<f64> = fy.iter().map(|y| y + 0.5).collect();
        let (cx, cy) = fit_curve_with_gaps(&xs, &ys, Some((0.0, 4.0)), &fitted);
        assert_eq!(fx, vec![0.0, 2.0, 4.0]);
        // x = 1 keeps its slot with a NaN gap; the NaN x is dropped.
        assert_eq!(cx, vec![0.0, 1.0, 2.0, 4.0]);
        assert_eq!(cy[0], 0.5);
        assert!(cy[1].is_nan());
        assert_eq!(&cy[2..], &[20.5, 40.5]);
    }

    #[test]
    fn fit_ready_data_all_non_finite_yields_empty() {
        let (fx, fy) = fit_ready_data(&[f64::NAN, f64::INFINITY], &[1.0, 2.0], None);
        assert!(fx.is_empty());
        assert!(fy.is_empty());
    }

    #[test]
    fn fit_ready_data_range_is_inclusive_normalized_and_composes_with_mask() {
        let xs = [0.0, 1.0, 2.0, 3.0, 4.0, 5.0];
        let ys = [0.0, 10.0, f64::NAN, 30.0, 40.0, 50.0];
        // Reversed bounds normalize; both endpoints inclusive; the in-range
        // NaN pair (x=2) is still dropped.
        let (fx, fy) = fit_ready_data(&xs, &ys, Some((4.0, 1.0)));
        assert_eq!(fx, vec![1.0, 3.0, 4.0]);
        assert_eq!(fy, vec![10.0, 30.0, 40.0]);
    }

    #[test]
    fn error_extraction_from_covariance_diagonal() {
        // std_errors() is sqrt(diag(covariance)) — the unconstrained sigma.
        let res = LeastSqResult {
            parameters: vec![1.0, 2.0],
            covariance: vec![vec![9.0, 0.0], vec![0.0, 25.0]],
            uncertainties: vec![3.0, 5.0],
            chisq: 0.0,
            reduced_chisq: 0.0,
            niter: 1,
            nfev: 1,
        };
        let errs = res.std_errors();
        assert!((errs[0] - 3.0).abs() < 1e-12);
        assert!((errs[1] - 5.0).abs() < 1e-12);
        // And formatting them.
        assert_eq!(
            format_param_value_error(res.parameters[0], errs[0]),
            "1.000000 ± 3.000000"
        );
    }

    #[test]
    fn results_table_errors_use_constraint_propagated_uncertainties() {
        // R2-32: silx's FitWidget sigma column shows infodict["uncertainties"]
        // (fitmanager.py:904-909) — constraint-propagated — not the raw
        // covariance-diagonal std_errors(). The two diverge for any constrained
        // fit (e.g. a FIXED parameter shows its value, a FACTOR tie scales).
        let ir = IterativeFitResult {
            fit: FitResult {
                y_fit: Vec::new(),
                parameters: vec![1.0, 2.0],
                param_names: vec!["a".to_string(), "b".to_string()],
            },
            solver: LeastSqResult {
                parameters: vec![1.0, 2.0],
                covariance: vec![vec![9.0, 0.0], vec![0.0, 25.0]],
                // Diverges from sqrt(diag) = [3, 5]: b is FIXED, so its
                // propagated uncertainty is the parameter value itself.
                uncertainties: vec![3.0, 2.0],
                chisq: 0.0,
                reduced_chisq: 0.0,
                niter: 1,
                nfev: 1,
            },
        };
        assert_eq!(ir.uncertainties(), &[3.0, 2.0]);
        assert_ne!(ir.uncertainties(), ir.std_errors().as_slice());
    }

    #[test]
    fn peak_model_mapping_for_iterative_choices() {
        assert_eq!(
            FitModelChoice::AreaGaussians.peak_model(),
            Some(PeakModel::GaussianArea)
        );
        assert_eq!(
            FitModelChoice::SplitGaussian.peak_model(),
            Some(PeakModel::SplitGaussian)
        );
        assert_eq!(
            FitModelChoice::Lorentz.peak_model(),
            Some(PeakModel::Lorentzian)
        );
        assert_eq!(
            FitModelChoice::AreaLorentz.peak_model(),
            Some(PeakModel::LorentzianArea)
        );
        assert_eq!(
            FitModelChoice::SplitLorentz.peak_model(),
            Some(PeakModel::SplitLorentzian)
        );
        assert_eq!(
            FitModelChoice::PseudoVoigtLine.peak_model(),
            Some(PeakModel::PseudoVoigt)
        );
        assert_eq!(
            FitModelChoice::AreaPseudoVoigt.peak_model(),
            Some(PeakModel::AreaPseudoVoigt)
        );
        assert_eq!(
            FitModelChoice::SplitPseudoVoigt.peak_model(),
            Some(PeakModel::SplitPseudoVoigt)
        );
        assert_eq!(
            FitModelChoice::SplitPseudoVoigt2.peak_model(),
            Some(PeakModel::SplitPseudoVoigt2)
        );
        assert_eq!(
            FitModelChoice::Hypermet.peak_model(),
            Some(PeakModel::Hypermet)
        );
        assert_eq!(
            FitModelChoice::Polynomial2.peak_model(),
            Some(PeakModel::Polynomial2)
        );
        assert_eq!(
            FitModelChoice::Polynomial5.peak_model(),
            Some(PeakModel::Polynomial5)
        );
        assert_eq!(
            FitModelChoice::Gaussians.peak_model(),
            Some(PeakModel::Gaussian)
        );
    }

    #[test]
    fn function_choices_are_the_silx_theory_list() {
        // silx `fittheories.THEORY` insertion order.
        let labels: Vec<&str> = FitModelChoice::ALL.iter().map(|c| c.label()).collect();
        assert_eq!(
            labels,
            [
                "Gaussians",
                "Lorentz",
                "Area Gaussians",
                "Area Lorentz",
                "Pseudo-Voigt Line",
                "Area Pseudo-Voigt",
                "Split Gaussian",
                "Split Lorentz",
                "Split Pseudo-Voigt",
                "Split Pseudo-Voigt 2",
                "Step Down",
                "Step Up",
                "Slit",
                "Atan",
                "Hypermet",
                "Degree 2 Polynomial",
                "Degree 3 Polynomial",
                "Degree 4 Polynomial",
                "Degree 5 Polynomial",
            ]
        );
        assert_eq!(FitModelChoice::ALL[0], FitModelChoice::Gaussians);
        assert_eq!(new_fit(0).selected_choice(), FitModelChoice::Gaussians);
    }

    #[test]
    fn background_choices_match_silx_theory_order() {
        // silx `bgtheories.THEORY` insertion order.
        let labels: Vec<&str> = BACKGROUND_CHOICES.iter().map(|(_, l)| *l).collect();
        assert_eq!(
            labels,
            vec![
                "No Background",
                "Constant",
                "Linear",
                "Strip",
                "Snip",
                "Degree 2 Polynomial",
                "Degree 3 Polynomial",
                "Degree 4 Polynomial",
                "Degree 5 Polynomial",
            ]
        );
        // The first entry is the no-background default.
        assert_eq!(BACKGROUND_CHOICES[0].0, Background::None);
    }

    #[test]
    fn background_dialog_params_map_to_the_strip_and_snip_theories() {
        let mut config = BackgroundConfig::default();
        let strip = BackgroundParams {
            algorithm: BackgroundAlgorithm::Strip,
            strip_width: 4,
            strip_iterations: 7,
            strip_threshold: 1.0,
            smoothing: true,
            smoothing_width: 5,
            anchors_enabled: true,
            anchors: [3, 0, 8, 0],
            ..Default::default()
        };
        assert_eq!(
            adopt_background_params(strip, &mut config),
            Background::Strip
        );
        assert_eq!(
            (
                config.strip_width,
                config.strip_iterations,
                config.smoothing_width
            ),
            (4, 7, 5)
        );
        assert!(config.smoothing);
        assert_eq!(config.anchors, Some(vec![3.0, 8.0]));
        let snip = BackgroundParams {
            algorithm: BackgroundAlgorithm::Snip,
            snip_width: 9,
            ..Default::default()
        };
        assert_eq!(adopt_background_params(snip, &mut config), Background::Snip);
        assert_eq!(config.snip_width, 9);
        assert_eq!(config.anchors, None);
        // The dialog opens on the current theory and configuration.
        let seeded = params_for_background(Background::Snip, &config);
        assert_eq!(seeded.algorithm, BackgroundAlgorithm::Snip);
        assert_eq!(seeded.snip_width, 9);
        config.strip_width = 4;
        config.strip_iterations = 7;
        let seeded = params_for_background(Background::Strip, &config);
        assert_eq!((seeded.strip_width, seeded.strip_iterations), (4, 7));
    }

    #[test]
    fn background_label_resolves_choices_and_falls_back() {
        // Each canonical choice round-trips to its silx label.
        for (bg, label) in BACKGROUND_CHOICES {
            assert_eq!(background_label(bg), label);
        }
        // A non-default parameterisation falls back to the generic name.
        let custom = Background::Polynomial { degree: 9 };
        assert_eq!(background_label(custom), custom.name());
    }

    #[test]
    fn the_atan_choice_is_labelled_with_silx_theory_name() {
        // silx has one "Atan" theory and no iterative variant.
        assert_eq!(FitModelChoice::Atan.label(), "Atan");
    }

    #[test]
    fn constraint_labels_match_silx_code_options() {
        // silx `Parameters.code_options` display strings.
        assert_eq!(constraint_kind_label(ConstraintKind::Free), "FREE");
        assert_eq!(constraint_kind_label(ConstraintKind::Positive), "POSITIVE");
        assert_eq!(constraint_kind_label(ConstraintKind::Quoted), "QUOTED");
        assert_eq!(constraint_kind_label(ConstraintKind::Fixed), "FIXED");
        assert_eq!(constraint_kind_label(ConstraintKind::Factor), "FACTOR");
        assert_eq!(constraint_kind_label(ConstraintKind::Delta), "DELTA");
        assert_eq!(constraint_kind_label(ConstraintKind::Sum), "SUM");
        assert_eq!(constraint_kind_label(ConstraintKind::Ignore), "IGNORE");
        // The combo exposes silx `code_options` minus the group-management
        // `ADD` pseudo-code.
        assert_eq!(
            UI_CONSTRAINT_KINDS,
            [
                ConstraintKind::Free,
                ConstraintKind::Positive,
                ConstraintKind::Quoted,
                ConstraintKind::Fixed,
                ConstraintKind::Factor,
                ConstraintKind::Delta,
                ConstraintKind::Sum,
                ConstraintKind::Ignore,
                ConstraintKind::Add,
            ]
        );
        assert_eq!(constraint_kind_label(ConstraintKind::Add), "ADD");
    }

    /// silx `Parameters.addGroup`: ADD clones the row's parameter group with
    /// the next group number, new rows FREE and estimated 0; the row's own
    /// code is unchanged.
    #[test]
    fn add_clones_a_peak_group_with_the_next_number() {
        let mut fit = new_fit(1);
        let x: Vec<f64> = (0..50).map(f64::from).collect();
        fit.set_data(&x, &x);
        fit.set_selected_choice(FitModelChoice::Gaussians);
        assert_eq!(fit.parameter_names().len(), 3);
        fit.set_initial_params(Some(vec![1.0, 2.0, 3.0]));
        fit.add_peak_group();
        assert_eq!(
            fit.parameter_names(),
            [
                "Height1",
                "Position1",
                "FWHM1",
                "Height2",
                "Position2",
                "FWHM2"
            ]
            .map(String::from)
        );
        assert_eq!(
            fit.initial_params().unwrap(),
            [1.0, 2.0, 3.0, 0.0, 0.0, 0.0]
        );
        assert_eq!(fit.constraints, vec![Constraint::Free; 6]);
    }

    /// silx `FitManager.runfit` writes `fitresult` and `sigma` for the ignored
    /// rows too (the table's integer code never equals `"IGNORE"`): leastsq
    /// returns 0 for both. The Fit Value and Sigma cells of an ignored peak
    /// read 0.
    #[test]
    fn an_ignored_peak_has_fit_value_and_sigma_zero_after_a_fit() {
        let x: Vec<f64> = (0..200).map(f64::from).collect();
        let y: Vec<f64> = x
            .iter()
            .map(|&x| {
                10.0 * (-((x - 60.0) / 8.0).powi(2) / 2.0).exp()
                    + 6.0 * (-((x - 140.0) / 8.0).powi(2) / 2.0).exp()
            })
            .collect();
        let mut fit = new_fit(1);
        fit.set_data(&x, &y);
        fit.set_selected_choice(FitModelChoice::Gaussians);
        fit.estimate();
        assert_eq!(fit.parameter_names().len(), 6, "two peaks estimated");
        fit.constraints[3..].fill(Constraint::Ignored);
        fit.start_fit();
        let values = fit.fitted_parameters().expect("fitted");
        assert_eq!(&values[3..], &[0.0; 3]);
        let sigmas = fit.iterative_result.as_ref().unwrap().uncertainties();
        assert_eq!(&sigmas[3..], &[0.0; 3]);
        assert!(values[..3].iter().all(|&v| v != 0.0));
    }

    /// silx `fillFromFit` writes the estimation into the table as `"%8g"`
    /// text and `startFit` reads the text back, so the fit starts from the
    /// rounded value the user sees.
    #[test]
    fn estimate_fills_the_table_with_the_rounded_text_values() {
        let x: Vec<f64> = (0..100).map(f64::from).collect();
        let y: Vec<f64> = x
            .iter()
            .map(|&x| 10.123456789 * (-((x - 50.3) / 8.7).powi(2) / 2.0).exp() + 1.0)
            .collect();
        let mut fit = new_fit(1);
        fit.set_data(&x, &y);
        fit.set_selected_choice(FitModelChoice::Gaussians);
        fit.estimate();
        let p0 = fit.initial_params().expect("estimated").to_vec();
        assert!(!p0.is_empty());
        for v in p0 {
            assert_eq!(Some(v), parse_cell_number(&value_cell_text(v)), "{v}");
        }
    }

    fn gaussian_fit_widget() -> FitWidget {
        let x: Vec<f64> = (0..100).map(f64::from).collect();
        let y: Vec<f64> = x
            .iter()
            .map(|&x| 10.0 * (-((x - 50.0) / 8.0).powi(2) / 2.0).exp() + 0.01 * (x * 7.0).sin())
            .collect();
        let mut fit = new_fit(1);
        fit.set_data(&x, &y);
        fit.set_selected_choice(FitModelChoice::Gaussians);
        fit
    }

    /// The status line's two fields are written only by Estimate and Start
    /// Fit (silx `fitStatus`, FitWidget.py:721-732): a new theory refills the
    /// table (:663) and leaves them, an estimate or a fit clears the chi-square
    /// before it runs (fitmanager.py:417-421, :874-878).
    #[test]
    fn status_line_changes_only_on_estimate_and_fit() {
        use egui_kittest::kittest::Queryable;
        let fit = std::rc::Rc::new(std::cell::RefCell::new(gaussian_fit_widget()));
        let host = fit.clone();
        let mut h = egui_kittest::Harness::builder()
            .with_size(egui::vec2(430.0, 393.0))
            .build_ui(move |ui| host.borrow_mut().ui(ui));
        let shows =
            |h: &egui_kittest::Harness<'_>, text: &str| h.query_all_by_value(text).next().is_some();
        h.run();
        h.get_by_label("Estimate").click();
        h.run();
        h.get_by_label("Start Fit").click();
        h.run();
        let chisq = format_reduced_chisq(Some(
            fit.borrow().iterative_result().unwrap().reduced_chisq(),
        ));
        assert!(shows(&h, "Ready") && shows(&h, &chisq), "{chisq:?}");

        fit.borrow_mut()
            .set_selected_choice(FitModelChoice::Lorentz);
        h.run();
        assert!(shows(&h, "Ready") && shows(&h, &chisq), "new theory");
        fit.borrow_mut()
            .set_selected_choice(FitModelChoice::Gaussians);
        h.run();
        h.get_by_label("Estimate").click();
        h.run();
        assert!(shows(&h, "Ready to Fit"));
        assert!(!shows(&h, &chisq), "chi-square after Estimate");
    }

    /// silx refills the table only after an estimate or a fit succeeds
    /// (FitWidget.py:550-554, :584-587): a failed one leaves every column,
    /// while `FitStarted` hides the fit curve (actions/fit.py:449-451).
    #[test]
    fn failed_estimate_and_fit_keep_the_table() {
        use egui_kittest::kittest::Queryable;
        let x: Vec<f64> = (0..200).map(f64::from).collect();
        let y: Vec<f64> = x
            .iter()
            .map(|&x| {
                let noise = if x < 40.0 {
                    0.0
                } else {
                    0.01 * (x * 7.0).sin()
                };
                3.0 + 10.0 * (-((x - 120.0) / 8.0).powi(2) / 2.0).exp() * f64::from(x >= 40.0)
                    + noise
            })
            .collect();
        let mut widget = new_fit(1);
        widget.set_data(&x, &y);
        let fit = std::rc::Rc::new(std::cell::RefCell::new(widget));
        let host = fit.clone();
        let mut h = egui_kittest::Harness::builder()
            .with_size(egui::vec2(430.0, 393.0))
            .build_ui(move |ui| host.borrow_mut().ui(ui));
        h.run();
        h.get_by_label("Estimate").click();
        h.run();
        h.get_by_label("Start Fit").click();
        h.run();
        let table = |fit: &FitWidget| {
            (
                fit.initial_params().map(<[f64]>::to_vec),
                fit.param_constraints().to_vec(),
                fit.fitted_parameters(),
                fit.parameter_sigmas(),
            )
        };
        let fitted = table(&fit.borrow());
        assert!(fitted.2.is_some() && fit.borrow().fit_curve().is_some());

        // Flat data: the estimate meets a singular matrix.
        fit.borrow_mut().set_fit_range(Some((0.0, 39.0)));
        h.get_by_label("Estimate").click();
        h.run();
        assert_eq!(fit.borrow().message_title(), Some("Estimate Error"));
        assert_eq!(table(&fit.borrow()), fitted, "failed estimate");

        h.get_by_label("OK").click();
        h.run();
        let n = fitted.1.len();
        fit.borrow_mut()
            .set_param_constraints(vec![Constraint::Fixed; n]);
        h.get_by_label("Start Fit").click();
        h.run();
        assert_eq!(fit.borrow().message_title(), Some("Fit Error"));
        let after = table(&fit.borrow());
        assert_eq!((after.2, after.3), (fitted.2.clone(), fitted.3.clone()));
        assert!(fit.borrow().fit_curve().is_none(), "no free parameter");

        // Zero estimates: "Fit failed".
        h.get_by_label("OK").click();
        h.run();
        fit.borrow_mut().set_param_constraints(fitted.1.clone());
        fit.borrow_mut().set_initial_params(Some(vec![0.0; n]));
        h.get_by_label("Start Fit").click();
        h.run();
        assert_eq!(fit.borrow().status, "Fit failed");
        let after = table(&fit.borrow());
        assert_eq!((after.2, after.3), (fitted.2, fitted.3));
    }

    /// A successful estimate refills every row with `fitresult` and `sigma` 0
    /// (fitmanager.py:495-508) and leaves the fit curve, which silx's
    /// FitAction changes on fit events only (actions/fit.py:429-451).
    #[test]
    fn estimate_zeroes_fit_value_and_sigma() {
        use egui_kittest::kittest::Queryable;
        let fit = std::rc::Rc::new(std::cell::RefCell::new(gaussian_fit_widget()));
        let host = fit.clone();
        let mut h = egui_kittest::Harness::builder()
            .with_size(egui::vec2(430.0, 393.0))
            .build_ui(move |ui| host.borrow_mut().ui(ui));
        h.run();
        h.get_by_label("Estimate").click();
        h.run();
        h.get_by_label("Start Fit").click();
        h.run();
        assert!(fit.borrow().fitted_parameters().is_some());
        h.get_by_label("Estimate").click();
        h.run();
        assert_eq!(fit.borrow().fitted_parameters(), None);
        assert_eq!(fit.borrow().parameter_sigmas(), None);
        assert!(fit.borrow().fit_curve().is_some(), "curve stays");
    }

    /// silx `setData` hands the data to `FitManager.setdata` alone
    /// (FitWidget.py:352-361): the table and the status line stay, Start Fit
    /// starts from them, and `FitManager.fit` estimates anew
    /// (fitmanager.py:518-523).
    #[test]
    fn new_data_keeps_the_table_and_start_fit_uses_it() {
        use egui_kittest::kittest::Queryable;
        let fit = std::rc::Rc::new(std::cell::RefCell::new(gaussian_fit_widget()));
        let host = fit.clone();
        let mut h = egui_kittest::Harness::builder()
            .with_size(egui::vec2(430.0, 393.0))
            .build_ui(move |ui| host.borrow_mut().ui(ui));
        h.run();
        h.get_by_label("Estimate").click();
        h.run();
        h.get_by_label("Start Fit").click();
        h.run();
        let table = |fit: &FitWidget| {
            (
                fit.parameter_names(),
                fit.initial_params().map(<[f64]>::to_vec),
                fit.param_constraints().to_vec(),
                fit.fitted_parameters(),
                fit.parameter_sigmas(),
                fit.chisq,
                fit.status,
            )
        };
        let before = table(&fit.borrow());
        let x = fit.borrow().x_data().unwrap().to_vec();
        let y: Vec<f64> = fit
            .borrow()
            .y_data()
            .unwrap()
            .iter()
            .map(|v| 2.0 * v)
            .collect();
        fit.borrow_mut().set_data(&x, &y);
        h.run();
        assert_eq!(table(&fit.borrow()), before);
        assert!(
            fit.borrow().fit_curve().is_none(),
            "no curve for the new data"
        );

        h.get_by_label("Start Fit").click();
        h.run();
        assert_eq!(fit.borrow().initial_params().map(<[f64]>::to_vec), before.1);
        let height = fit.borrow().fitted_parameters().expect("refitted")[0];
        assert!((height - 20.0).abs() < 0.1, "{height}");

        fit.borrow_mut().set_data(&x, &y);
        fit.borrow_mut().perform_fit_choice();
        let estimated = fit.borrow().initial_params().unwrap()[0];
        assert!((estimated - 20.0).abs() < 0.1, "{estimated}");
    }

    /// silx connects both combos' `textActivated` (FitWidgets.py:226-227):
    /// picking the current entry again reinitializes the table
    /// (FitWidget.py:663).
    #[test]
    fn picking_the_current_theory_again_empties_the_table() {
        use egui_kittest::kittest::Queryable;
        let fit = std::rc::Rc::new(std::cell::RefCell::new(gaussian_fit_widget()));
        let host = fit.clone();
        let mut h = egui_kittest::Harness::builder()
            .with_size(egui::vec2(430.0, 393.0))
            .build_ui(move |ui| host.borrow_mut().ui(ui));
        h.run();
        for (combo, entry) in [(0, "Gaussians"), (1, "No Background")] {
            h.get_by_label("Estimate").click();
            h.run();
            assert!(fit.borrow().initial_params().is_some());
            h.get_all_by_role(egui::accesskit::Role::ComboBox)
                .nth(combo)
                .unwrap()
                .click();
            h.run();
            h.get_by_role_and_label(egui::accesskit::Role::Button, entry)
                .click();
            h.run();
            assert_eq!(fit.borrow().initial_params(), None, "{entry}");
            assert!(
                fit.borrow()
                    .param_constraints()
                    .iter()
                    .all(|&c| c == Constraint::Free)
            );
        }
    }

    /// silx `__initialParameters` refills the table without a signal, so
    /// FitAction's curve stays on the plot (actions/fit.py:429-451).
    #[test]
    fn a_new_theory_keeps_the_fit_curve() {
        use egui_kittest::kittest::Queryable;
        let fit = std::rc::Rc::new(std::cell::RefCell::new(gaussian_fit_widget()));
        let host = fit.clone();
        let mut h = egui_kittest::Harness::builder()
            .with_size(egui::vec2(430.0, 393.0))
            .build_ui(move |ui| host.borrow_mut().ui(ui));
        h.run();
        h.get_by_label("Estimate").click();
        h.run();
        h.get_by_label("Start Fit").click();
        h.run();
        assert!(fit.borrow().fit_curve().is_some());
        h.get_all_by_role(egui::accesskit::Role::ComboBox)
            .next()
            .unwrap()
            .click();
        h.run();
        h.get_by_role_and_label(egui::accesskit::Role::Button, "Lorentz")
            .click();
        h.run();
        assert_eq!(fit.borrow().initial_params(), None);
        assert!(fit.borrow().iterative_result().is_none());
        assert!(fit.borrow().fit_curve().is_some());
    }

    /// silx `setData(sigmay=..)` turns `WeightFlag` on (fitmanager.py:788)
    /// and leaves "Weighted fit" as it was (FitWidget.py:216-220); only a
    /// click moves the box and the flag together (:665-674), so unchecking it
    /// drops the given weights too (fitmanager.py:826-830).
    #[test]
    fn weighted_fit_box_follows_clicks_not_the_given_sigma() {
        use egui::accesskit::Toggled;
        use egui_kittest::kittest::{NodeT, Queryable};
        let fitted = |fit: &FitWidget| fit.iterative_result().unwrap().fit.parameters.clone();
        // A shoulder no single Gaussian follows, so the weights move the fit.
        let x: Vec<f64> = (0..100).map(f64::from).collect();
        let y: Vec<f64> = x
            .iter()
            .map(|&x| {
                10.0 * (-((x - 50.0) / 8.0).powi(2) / 2.0).exp()
                    + 2.0 * (-((x - 70.0) / 5.0).powi(2) / 2.0).exp()
            })
            .collect();
        let mut plain = gaussian_fit_widget();
        plain.set_data(&x, &y);
        plain.perform_fit_choice();

        let mut fit = gaussian_fit_widget();
        let sigma: Vec<f64> = x.iter().map(|x| 0.01 + 0.01 * x).collect();
        fit.set_data_with_sigma(&x, &y, Some(&sigma));
        assert!(fit.weight_flag());
        fit.perform_fit_choice();
        let off = (fitted(&fit)[0] - fitted(&plain)[0]).abs();
        assert!(off > 1e-4, "weighted by sigma: {off}");

        let fit = std::rc::Rc::new(std::cell::RefCell::new(fit));
        let host = fit.clone();
        let mut h = egui_kittest::Harness::builder()
            .with_size(egui::vec2(430.0, 393.0))
            .build_ui(move |ui| host.borrow_mut().ui(ui));
        h.run();
        let state = |h: &egui_kittest::Harness| {
            let node = h.get_by_label("Weighted fit");
            node.accesskit_node().toggled()
        };
        assert_eq!(state(&h), Some(Toggled::False));
        h.get_by_label("Weighted fit").click();
        h.run();
        assert_eq!(state(&h), Some(Toggled::True));
        assert!(fit.borrow().weight_flag());
        h.get_by_label("Weighted fit").click();
        h.run();
        assert_eq!(state(&h), Some(Toggled::False));
        assert!(!fit.borrow().weight_flag());
        h.get_by_label("Estimate").click();
        h.run();
        h.get_by_label("Start Fit").click();
        h.run();
        for (got, want) in fitted(&fit.borrow()).iter().zip(fitted(&plain)) {
            assert!((got - want).abs() < 1e-6, "{got} vs unweighted {want}");
        }
    }

    /// silx `sigFitWidgetSignal`: a Started and a Finished or Failed event
    /// around each Estimate and Start Fit (FitWidget.py:553-643), none from
    /// the one-step `FitManager.fit`.
    #[test]
    fn estimate_and_start_fit_signal_their_start_and_outcome() {
        use FitWidgetEvent::*;
        let x: Vec<f64> = (0..100).map(f64::from).collect();
        let y: Vec<f64> = x
            .iter()
            .map(|&x| 10.0 * (-((x - 50.0) / 8.0).powi(2) / 2.0).exp())
            .collect();
        let mut fit = new_fit(1);
        fit.set_selected_choice(FitModelChoice::Gaussians);
        fit.estimate();
        fit.start_fit();
        assert_eq!(fit.drain_events(), [], "no data");
        fit.set_data(&x, &y);
        fit.perform_fit_choice();
        assert_eq!(fit.drain_events(), []);
        fit.estimate();
        fit.start_fit();
        assert_eq!(
            fit.drain_events(),
            [EstimateStarted, EstimateFinished, FitStarted, FitFinished]
        );
        fit.set_data(&x, &[3.0; 100]);
        fit.estimate();
        let n = fit.initial_params().expect("kept").len();
        fit.set_initial_params(Some(vec![0.0; n]));
        fit.start_fit();
        assert_eq!(
            fit.drain_events(),
            [EstimateStarted, EstimateFailed, FitStarted, FitFailed]
        );
    }

    /// Both are `QDialog`s, which Escape rejects.
    #[test]
    fn escape_rejects_the_config_dialog_and_the_message_box() {
        let mut fit = gaussian_fit_widget();
        fit.open_config_dialog(ConfigTab::Constraints);
        fit.message = Some(MessageBox::open("Fit Error", "Error on Fit: x".to_owned()));
        let mut h = egui_kittest::Harness::builder()
            .with_size(egui::vec2(900.0, 700.0))
            .build_ui_state(|ui, w: &mut FitWidget| w.ui(ui), fit);
        h.run();
        h.key_press(egui::Key::Escape);
        h.run();
        // One press closes one dialog.
        assert_ne!(
            h.state().config_dialog_is_open(),
            h.state().message.is_some()
        );
        h.key_press(egui::Key::Escape);
        h.run();
        assert!(!h.state().config_dialog_is_open() && h.state().message.is_none());
    }

    /// silx runs the `FitConfig` dialog and the message boxes with `exec`
    /// (FitWidget.py:501,538), which is application modal.
    #[test]
    fn the_open_config_dialog_and_message_box_keep_input_from_the_other_windows() {
        use crate::widget::background_widget::tests::other_window_takes_text;
        for message in [false, true] {
            let mut fit = gaussian_fit_widget();
            if message {
                fit.message = Some(MessageBox::open("Fit Error", "Error on Fit: x".to_owned()));
            } else {
                fit.open_config_dialog(ConfigTab::Constraints);
            }
            let mut h = egui_kittest::Harness::builder()
                .with_size(egui::vec2(900.0, 700.0))
                .build_ui_state(|ui, w: &mut FitWidget| w.ui(ui), fit);
            h.run();
            assert!(!other_window_takes_text(&h.ctx), "message {message}");
            h.key_press(egui::Key::Escape);
            h.run_steps(2);
            assert!(other_window_takes_text(&h.ctx), "message {message}");
        }
    }

    /// Qt's application-modal stack: the dialog opened last takes the input,
    /// the one under it takes it back, and the rest only once both are closed.
    #[test]
    fn stacked_dialogs_take_input_from_the_top_down() {
        use crate::widget::background_widget::tests::other_window_takes_text;
        use egui_kittest::kittest::Queryable;
        for background_on_top in [false, true] {
            let fit = std::rc::Rc::new(std::cell::RefCell::new(gaussian_fit_widget()));
            let host = fit.clone();
            let mut h = egui_kittest::Harness::builder()
                .with_size(egui::vec2(900.0, 700.0))
                .build_ui(move |ui| {
                    // The widget in the corner, clear of the centred dialogs.
                    let rect = egui::Rect::from_min_size(
                        egui::pos2(460.0, 290.0),
                        egui::vec2(430.0, 393.0),
                    );
                    ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
                        host.borrow_mut().ui(ui)
                    });
                });
            for background in [!background_on_top, background_on_top] {
                if background {
                    fit.borrow_mut().open_background_dialog();
                } else {
                    fit.borrow_mut().open_config_dialog(ConfigTab::Constraints);
                }
                h.run();
            }
            let open =
                |fit: &FitWidget| (fit.background_dialog_is_open(), fit.config_dialog_is_open());
            h.key_press(egui::Key::Escape);
            h.run();
            let under = (!background_on_top, background_on_top);
            assert_eq!(open(&fit.borrow()), under);
            assert!(!other_window_takes_text(&h.ctx));
            h.get_by_label("Estimate").click();
            h.run();
            assert_eq!(fit.borrow_mut().drain_events(), []);
            h.get_by_label("Cancel").click();
            h.run_steps(2);
            assert_eq!(open(&fit.borrow()), (false, false));
            assert!(other_window_takes_text(&h.ctx));
            h.get_by_label("Estimate").click();
            h.run();
            assert!(!fit.borrow_mut().drain_events().is_empty());
        }
    }

    /// Of two dialogs opened before a frame draws them the second is on top; a
    /// dialog opened over a drawn one takes the keys from its second frame.
    #[test]
    fn a_dialog_is_on_top_of_the_modal_stack_from_its_opening() {
        let open = |fit: &mut FitWidget, background: bool| {
            if background {
                fit.open_background_dialog();
            } else {
                fit.open_config_dialog(ConfigTab::Constraints);
            }
        };
        for same_pass in [true, false] {
            for background_on_top in [false, true] {
                let mut h = egui_kittest::Harness::builder()
                    .with_size(egui::vec2(900.0, 700.0))
                    .build_ui_state(|ui, w: &mut FitWidget| w.ui(ui), gaussian_fit_widget());
                open(h.state_mut(), !background_on_top);
                if !same_pass {
                    h.run();
                }
                open(h.state_mut(), background_on_top);
                if same_pass {
                    h.run();
                }
                h.key_press(egui::Key::Escape);
                h.run();
                let fit = h.state();
                let open = (fit.background_dialog_is_open(), fit.config_dialog_is_open());
                let under = (!background_on_top, background_on_top);
                // The keys of the new dialog's first frame are still the one's
                // under it.
                let on_top = (background_on_top, !background_on_top);
                let expected = if same_pass { under } else { on_top };
                assert_eq!(open, expected, "same pass {same_pass}, {background_on_top}");
            }
        }
    }

    /// Enter presses a `QMessageBox`'s only button; silx's `FitConfig` ignores
    /// it (FitConfig.py:146-153).
    #[test]
    fn enter_closes_the_message_box_but_not_the_config_dialog() {
        for message in [false, true] {
            let mut fit = gaussian_fit_widget();
            if message {
                fit.message = Some(MessageBox::open("Fit Error", "Error on Fit: x".to_owned()));
            } else {
                fit.open_config_dialog(ConfigTab::Constraints);
            }
            let mut h = egui_kittest::Harness::builder()
                .with_size(egui::vec2(900.0, 700.0))
                .build_ui_state(|ui, w: &mut FitWidget| w.ui(ui), fit);
            h.run();
            h.key_press(egui::Key::Enter);
            h.run();
            assert!(h.state().message.is_none(), "message {message}");
            assert_eq!(h.state().config_dialog_is_open(), !message);
        }
    }

    /// silx runs the `FitConfig` dialog and the message boxes with `exec()`
    /// (FitWidget.py:497-501, :546, :580), so the widget under them takes no click.
    #[test]
    fn an_open_dialog_or_message_box_takes_every_click() {
        use egui_kittest::kittest::Queryable;
        for message in [false, true] {
            let mut fit = gaussian_fit_widget();
            if message {
                fit.message = Some(MessageBox::open("Fit Error", "Error on Fit: x".to_owned()));
            } else {
                fit.open_config_dialog(ConfigTab::Constraints);
            }
            let fit = std::rc::Rc::new(std::cell::RefCell::new(fit));
            let host = fit.clone();
            let mut h = egui_kittest::Harness::builder()
                .with_size(egui::vec2(900.0, 700.0))
                .build_ui(move |ui| {
                    // The widget in the corner, clear of the centred dialogs.
                    let rect = egui::Rect::from_min_size(
                        egui::pos2(460.0, 290.0),
                        egui::vec2(430.0, 393.0),
                    );
                    ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
                        host.borrow_mut().ui(ui)
                    });
                });
            h.run();
            h.get_by_label("Estimate").click();
            h.run();
            assert_eq!(fit.borrow_mut().drain_events(), [], "message {message}");
            let close = if message { "OK" } else { "Cancel" };
            h.get_by_label(close).click();
            h.run();
            h.get_by_label("Estimate").click();
            h.run();
            assert!(!fit.borrow_mut().drain_events().is_empty(), "closed");
        }
    }

    /// silx `__initialParameters` and `estimate` list the background theory's
    /// parameters as the table's first rows, estimated from the data and FREE
    /// (FIXED for strip and snip), and `runfit` fits what those rows hold.
    #[test]
    fn background_parameters_are_the_first_table_rows() {
        let mut fit = gaussian_fit_widget();
        fit.set_fit_background(Background::Linear);
        assert_eq!(
            fit.parameter_names(),
            ["Constant", "Slope", "Height1", "Position1", "FWHM1"]
        );
        fit.estimate();
        let mut p0 = fit.initial_params().expect("estimated").to_vec();
        assert_eq!(p0.len(), 5);
        assert_eq!(&fit.constraints[..2], &[Constraint::Free; 2]);

        p0[0] = 2.0;
        p0[1] = 0.0;
        fit.set_initial_params(Some(p0));
        fit.constraints[..2].fill(Constraint::Fixed);
        fit.start_fit();
        let values = fit.fitted_parameters().expect("fitted");
        assert_eq!(values.len(), 5);
        assert_eq!(&values[..2], &[2.0, 0.0]);

        fit.set_fit_background(Background::Strip);
        fit.estimate();
        assert_eq!(
            fit.parameter_names()[..2],
            ["StripWidth", "StripIterations"]
        );
        assert_eq!(&fit.constraints[..2], &[Constraint::Fixed; 2]);
    }

    /// silx `estimate` offsets the function estimator's FACTOR/DELTA/SUM
    /// references by the number of background rows.
    #[test]
    fn estimated_ties_point_past_the_background_rows() {
        let x: Vec<f64> = (0..200).map(f64::from).collect();
        let y: Vec<f64> = x
            .iter()
            .map(|&x| {
                10.0 * (-((x - 60.0) / 8.0).powi(2) / 2.0).exp()
                    + 6.0 * (-((x - 140.0) / 8.0).powi(2) / 2.0).exp()
            })
            .collect();
        let mut fit = new_fit(1);
        fit.set_data(&x, &y);
        fit.set_fit_background(Background::Constant);
        fit.set_constraint_flags(FitConstraintFlags {
            same_fwhm: true,
            ..Default::default()
        });
        fit.estimate();
        assert_eq!(fit.parameter_names().len(), 7);
        let references: Vec<usize> = fit
            .constraints
            .iter()
            .filter_map(|c| match *c {
                Constraint::Factor { reference, .. } => Some(reference),
                _ => None,
            })
            .collect();
        assert_eq!(references.len(), 1);
        assert!(fit.parameter_names()[references[0]].starts_with("FWHM"));
    }

    /// silx `estimate_fun` hands the function estimator the data itself, not
    /// the data minus the background (fitmanager.py:993).
    #[test]
    fn the_function_is_estimated_on_the_data_under_a_background() {
        let x: Vec<f64> = (0..101).map(f64::from).collect();
        let y: Vec<f64> = x
            .iter()
            .map(|&x| 100.0 + 2.0 * x + 50.0 * (-0.5 * ((x - 40.0) / 4.0).powi(2)).exp())
            .collect();
        let mut fit = new_fit(1);
        fit.set_data(&x, &y);
        fit.set_selected_choice(FitModelChoice::StepUp);
        fit.set_fit_background(Background::Linear);
        fit.estimate();
        let p0 = fit.initial_params().expect("estimated");
        // silx FitManager.estimate, "Step Up" over "Linear".
        for (p, silx) in p0
            .iter()
            .zip([100.0, 2.0, 402.571_672, 34.789_002, 9.773_343])
        {
            assert!((p - silx).abs() < 1e-3, "{p0:?}");
        }
    }

    /// silx `addGroup` clones a function group; the background rows (group 0)
    /// stay as they are.
    #[test]
    fn add_leaves_the_background_rows_alone() {
        let mut fit = gaussian_fit_widget();
        fit.set_fit_background(Background::Constant);
        fit.add_peak_group();
        assert_eq!(
            fit.parameter_names(),
            [
                "Constant",
                "Height1",
                "Position1",
                "FWHM1",
                "Height2",
                "Position2",
                "FWHM2"
            ]
        );
    }

    /// silx `startFit` on the zeros the table shows before any estimate:
    /// `leastsq` meets a singular matrix.
    #[test]
    fn fit_on_the_empty_table_reports_the_singular_matrix() {
        let mut fit = gaussian_fit_widget();
        fit.start_fit();
        assert_eq!(fit.status, "Fit failed");
        assert_eq!(fit.message_title(), Some("Fit Error"));
        assert_eq!(fit.message(), Some("Error on Fit: Singular matrix"));
    }

    /// silx `leastsq` raises ValueError("No free parameters to fit") before it
    /// reaches the LinAlgError handler, so the status line keeps "Fit in progress".
    #[test]
    fn fit_with_every_row_fixed_or_ignored_has_no_free_parameters() {
        for constraint in [Constraint::Fixed, Constraint::Ignored] {
            let mut fit = gaussian_fit_widget();
            fit.estimate();
            let n = fit.initial_params().expect("estimated").len();
            fit.set_param_constraints(vec![constraint; n]);
            fit.start_fit();
            assert_eq!(fit.status, "Fit in progress", "{constraint:?}");
            assert_eq!(
                fit.message(),
                Some("Error on Fit: No free parameters to fit"),
                "{constraint:?}"
            );
        }
    }

    /// silx `leastsq` raises ValueError("Invalid parameter limits") for a
    /// QUOTED row whose bounds are equal; as for "No free parameters" it is
    /// not the LinAlgError the status handler catches, so the status stays.
    #[test]
    fn fit_with_equal_quoted_limits_reports_invalid_parameter_limits() {
        let mut fit = gaussian_fit_widget();
        fit.estimate();
        let n = fit.initial_params().expect("estimated").len();
        let mut constraints = vec![Constraint::Free; n];
        constraints[0] = Constraint::Quoted { min: 4.0, max: 4.0 };
        fit.set_param_constraints(constraints);
        fit.start_fit();
        assert_eq!(fit.status, "Fit in progress");
        assert_eq!(fit.message_title(), Some("Fit Error"));
        assert_eq!(
            fit.message(),
            Some("Error on Fit: Invalid parameter limits")
        );
    }

    /// silx `estimate_height_position_fwhm` with no peak found and no forced
    /// peak returns no parameters: the estimate succeeds with an empty table
    /// and opens no box.
    #[test]
    fn estimate_with_no_peak_and_no_forced_peak_leaves_an_empty_table() {
        for choice in [FitModelChoice::Gaussians, FitModelChoice::Hypermet] {
            let mut fit = new_fit(1);
            let x: Vec<f64> = (0..100).map(f64::from).collect();
            fit.set_data(&x, &[3.0; 100]);
            fit.set_selected_choice(choice);
            fit.set_constraint_flags(FitConstraintFlags {
                force_peak_presence: false,
                ..Default::default()
            });
            fit.estimate();
            assert_eq!(fit.status, "Ready to Fit", "{choice:?}");
            assert_eq!(fit.message(), None, "{choice:?}");
            assert_eq!(fit.initial_params(), Some(&[][..]), "{choice:?}");
            assert!(fit.parameter_names().is_empty(), "{choice:?}");
        }
    }

    /// silx `estimate_height_position_fwhm` forces a peak on flat data and its
    /// quick `leastsq` refine raises LinAlgError "Singular matrix".
    #[test]
    fn estimate_on_flat_data_reports_the_singular_matrix() {
        let mut fit = new_fit(1);
        let x: Vec<f64> = (0..100).map(f64::from).collect();
        fit.set_data(&x, &[3.0; 100]);
        fit.set_selected_choice(FitModelChoice::Gaussians);
        fit.estimate();
        assert_eq!(fit.status, "Estimate failed");
        assert_eq!(fit.message_title(), Some("Estimate Error"));
        assert_eq!(fit.message(), Some("Error on estimate: Singular matrix"));
    }

    /// silx `leastsq` reports a singular normal matrix as LinAlgError.
    #[test]
    fn fit_from_zero_estimates_reports_the_singular_matrix() {
        let mut fit = gaussian_fit_widget();
        fit.estimate();
        let n = fit.initial_params().expect("estimated").len();
        fit.set_initial_params(Some(vec![0.0; n]));
        fit.start_fit();
        assert_eq!(fit.status, "Fit failed");
        assert_eq!(fit.message(), Some("Error on Fit: Singular matrix"));
    }

    /// silx `addGroup` appends rows and leaves the others alone: the rows
    /// keep their Fit Value and Sigma, the new ones read 0.
    #[test]
    fn add_keeps_the_existing_rows_fit_value_and_sigma() {
        let x: Vec<f64> = (0..100).map(f64::from).collect();
        let y: Vec<f64> = x
            .iter()
            .map(|&x| 10.0 * (-((x - 50.0) / 8.0).powi(2) / 2.0).exp() + 0.01 * (x * 7.0).sin())
            .collect();
        let mut fit = new_fit(1);
        fit.set_data(&x, &y);
        fit.set_selected_choice(FitModelChoice::Gaussians);
        fit.estimate();
        fit.start_fit();
        let values = fit.fitted_parameters().expect("fitted");
        let sigmas = fit.parameter_sigmas().expect("fitted");
        assert_eq!(values.len(), 3);
        assert!(values.iter().chain(&sigmas).all(|&v| v != 0.0));
        fit.add_peak_group();
        let after = fit.fitted_parameters().expect("still shown");
        let after_sigma = fit.parameter_sigmas().expect("still shown");
        assert_eq!(after.len(), 6);
        assert_eq!(&after[..3], &values[..]);
        assert_eq!(&after[3..], &[0.0; 3]);
        assert_eq!(&after_sigma[..3], &sigmas[..]);
        assert_eq!(&after_sigma[3..], &[0.0; 3]);
    }

    /// Before any estimate the table holds one peak of zeros; ADD makes two.
    #[test]
    fn add_before_any_estimate_adds_a_zero_group() {
        let mut fit = new_fit(1);
        let x: Vec<f64> = (0..50).map(f64::from).collect();
        fit.set_data(&x, &x);
        fit.set_selected_choice(FitModelChoice::Gaussians);
        fit.add_peak_group();
        assert_eq!(fit.initial_params().unwrap(), [0.0; 6]);
        assert_eq!(fit.parameter_names().len(), 6);
    }

    /// A model with a single parameter group (polynomials, steps) has no
    /// group to clone: its fit function cannot take more parameters.
    #[test]
    fn add_is_rejected_for_single_group_models() {
        let mut fit = new_fit(1);
        let x: Vec<f64> = (0..50).map(f64::from).collect();
        fit.set_data(&x, &x);
        fit.set_selected_choice(FitModelChoice::Polynomial2);
        let before = fit.parameter_names();
        fit.add_peak_group();
        assert_eq!(fit.parameter_names(), before);
    }

    /// silx `setCodeValue`: IGNORE ignores every parameter of the row's group;
    /// picking another code on an ignored row frees the rest of the group.
    #[test]
    fn ignore_covers_the_group_and_leaving_it_frees_the_group() {
        let mut c = vec![Constraint::Free; 6];
        apply_constraint_kind(ConstraintKind::Ignore, 4, &mut c, 3..6);
        assert_eq!(&c[..3], &[Constraint::Free; 3], "other group untouched");
        assert_eq!(&c[3..], &[Constraint::Ignored; 3]);
        apply_constraint_kind(ConstraintKind::Fixed, 4, &mut c, 3..6);
        assert_eq!(c[3], Constraint::Free);
        assert_eq!(c[4], Constraint::Fixed);
        assert_eq!(c[5], Constraint::Free);
    }

    /// Python `"%8g" % v` and `"%6.3g" % v`, the formats of silx's
    /// `Parameters.configureLine`.
    #[test]
    fn format_g_matches_python_percent_g() {
        let cases: [(f64, &str, &str); 17] = [
            (0.0, "       0", "     0"),
            (1.0, "       1", "     1"),
            (-2.5, "    -2.5", "  -2.5"),
            (123456.0, "  123456", "1.23e+05"),
            (1234567.0, "1.23457e+06", "1.23e+06"),
            (0.0001, "  0.0001", "0.0001"),
            (1.234e-5, "1.234e-05", "1.23e-05"),
            (1e-10, "   1e-10", " 1e-10"),
            (42.123456789, " 42.1235", "  42.1"),
            (100000.0, "  100000", " 1e+05"),
            (999999.5, "   1e+06", " 1e+06"),
            (1e21, "   1e+21", " 1e+21"),
            (f64::INFINITY, "     inf", "   inf"),
            (f64::NAN, "     nan", "   nan"),
            (-0.0, "      -0", "    -0"),
            (0.5, "     0.5", "   0.5"),
            (2.5e-5, " 2.5e-05", "2.5e-05"),
        ];
        for (v, w8, w63) in cases {
            assert_eq!(format_g(v, 8, 6), w8, "%8g of {v}");
            assert_eq!(format_g(v, 6, 3), w63, "%6.3g of {v}");
        }
    }

    fn names3() -> Vec<String> {
        ["Height", "Position", "FWHM"].map(String::from).to_vec()
    }

    /// silx `onCellChanged` + `configureLine`: QUOTED min/max are stored as
    /// `%8g` text, swapped when reversed, and unparsable text is dropped.
    #[test]
    fn quoted_value_cells_take_text_and_keep_the_old_value_on_garbage() {
        let names = names3();
        let mut c = vec![Constraint::Quoted { min: 0.0, max: 1.0 }; 1];
        let mut typed = HashMap::new();
        apply_value_text(
            &mut c,
            0,
            ValueColumn::Val2,
            "2.123456789",
            &names,
            &mut typed,
        );
        assert_eq!(
            c[0],
            Constraint::Quoted {
                min: 0.0,
                max: 2.12346
            }
        );
        apply_value_text(&mut c, 0, ValueColumn::Val1, "x1", &names, &mut typed);
        assert_eq!(
            c[0],
            Constraint::Quoted {
                min: 0.0,
                max: 2.12346
            }
        );
    }

    /// silx keeps the typed `val1`/`val2` text and swaps only `cons1`/`cons2`
    /// when min > max (`configureLine`).
    #[test]
    fn quoted_cells_keep_the_typed_order_while_the_bounds_swap() {
        let names = names3();
        let mut c = vec![Constraint::Quoted { min: 0.0, max: 1.0 }];
        let mut typed = HashMap::new();
        apply_value_text(&mut c, 0, ValueColumn::Val1, " 5 ", &names, &mut typed);
        assert_eq!(c[0], Constraint::Quoted { min: 1.0, max: 5.0 });
        assert_eq!(quoted_cell_values(c[0], typed.get(&0)), (5.0, 1.0));
        // A later edit starts from the shown texts, not from the swapped bounds.
        apply_value_text(&mut c, 0, ValueColumn::Val2, "7", &names, &mut typed);
        assert_eq!(c[0], Constraint::Quoted { min: 5.0, max: 7.0 });
        assert_eq!(quoted_cell_values(c[0], typed.get(&0)), (5.0, 7.0));
        // Bounds changed behind the cells' back: the stored text is stale.
        c[0] = Constraint::Quoted { min: 2.0, max: 3.0 };
        assert_eq!(quoted_cell_values(c[0], typed.get(&0)), (2.0, 3.0));
    }

    /// silx `validate`: a FACTOR/DELTA/SUM reference must be a candidate name;
    /// the value is a number.
    #[test]
    fn tie_value_cells_take_a_candidate_name_and_a_number() {
        let names = names3();
        let mut c = vec![
            Constraint::Free,
            Constraint::Factor {
                reference: 0,
                factor: 1.0,
            },
            Constraint::Ignored,
        ];
        apply_value_text(
            &mut c,
            1,
            ValueColumn::Val1,
            "FWHM",
            &names,
            &mut HashMap::new(),
        );
        assert_eq!(
            c[1],
            Constraint::Factor {
                reference: 0,
                factor: 1.0
            },
            "ignored row is no candidate"
        );
        apply_value_text(
            &mut c,
            1,
            ValueColumn::Val1,
            "Position",
            &names,
            &mut HashMap::new(),
        );
        assert_eq!(
            c[1],
            Constraint::Factor {
                reference: 0,
                factor: 1.0
            },
            "itself is no candidate"
        );
        apply_value_text(
            &mut c,
            1,
            ValueColumn::Val1,
            "Height",
            &names,
            &mut HashMap::new(),
        );
        assert_eq!(
            c[1],
            Constraint::Factor {
                reference: 0,
                factor: 1.0
            }
        );
        apply_value_text(
            &mut c,
            1,
            ValueColumn::Val2,
            "0.5",
            &names,
            &mut HashMap::new(),
        );
        apply_value_text(
            &mut c,
            1,
            ValueColumn::Val2,
            "half",
            &names,
            &mut HashMap::new(),
        );
        assert_eq!(
            c[1],
            Constraint::Factor {
                reference: 0,
                factor: 0.5
            }
        );
    }

    #[test]
    fn a_rejected_tie_leaves_the_constraints_alone() {
        let mut c = vec![Constraint::Free];
        apply_constraint_kind(ConstraintKind::Factor, 0, &mut c, 0..1);
        assert_eq!(c, [Constraint::Free]);
    }

    #[test]
    fn constraint_kind_drops_payload() {
        assert_eq!(
            constraint_kind(Constraint::Quoted { min: 2.0, max: 9.0 }),
            ConstraintKind::Quoted
        );
        assert_eq!(
            constraint_kind(Constraint::Factor {
                reference: 3,
                factor: 0.5
            }),
            ConstraintKind::Factor
        );
        assert_eq!(constraint_kind(Constraint::Ignored), ConstraintKind::Ignore);
    }

    #[test]
    fn make_constraint_seeds_silx_defaults_for_payload_codes() {
        // FREE/POSITIVE/FIXED need no related parameter and no reference.
        let solo = [Constraint::Free];
        assert_eq!(
            make_constraint(ConstraintKind::Positive, 0, &solo),
            Some(Constraint::Positive)
        );
        assert_eq!(
            make_constraint(ConstraintKind::Fixed, 0, &solo),
            Some(Constraint::Fixed)
        );
        // QUOTED seeds the [0, 1] placeholder interval.
        assert_eq!(
            make_constraint(ConstraintKind::Quoted, 0, &solo),
            Some(Constraint::Quoted { min: 0.0, max: 1.0 })
        );
        // FACTOR/DELTA/SUM tie to the first other free parameter, seeded 1/0/0.
        let three = [Constraint::Free, Constraint::Free, Constraint::Free];
        assert_eq!(
            make_constraint(ConstraintKind::Factor, 1, &three),
            Some(Constraint::Factor {
                reference: 0,
                factor: 1.0
            })
        );
        assert_eq!(
            make_constraint(ConstraintKind::Delta, 0, &three),
            Some(Constraint::Delta {
                reference: 1,
                delta: 0.0
            })
        );
        assert_eq!(
            make_constraint(ConstraintKind::Sum, 0, &three),
            Some(Constraint::Sum {
                reference: 1,
                sum: 0.0
            })
        );
    }

    #[test]
    fn make_constraint_rejects_tie_with_no_candidate() {
        // A single parameter has no other to tie to (silx returns False).
        let solo = [Constraint::Free];
        assert_eq!(make_constraint(ConstraintKind::Factor, 0, &solo), None);
        assert_eq!(make_constraint(ConstraintKind::Delta, 0, &solo), None);
        assert_eq!(make_constraint(ConstraintKind::Sum, 0, &solo), None);
    }

    #[test]
    fn related_reference_skips_self_and_tied_parameters() {
        // param 0: only candidate is param 2 (param 1 is itself a tie, excluded).
        let constraints = [
            Constraint::Free,
            Constraint::Factor {
                reference: 2,
                factor: 1.0,
            },
            Constraint::Positive,
        ];
        assert_eq!(default_related_reference(0, &constraints), Some(2));
        // No untied other parameter -> None (matches make_constraint rejection).
        let all_tied = [
            Constraint::Free,
            Constraint::Ignored,
            Constraint::Sum {
                reference: 0,
                sum: 1.0,
            },
        ];
        assert_eq!(default_related_reference(1, &all_tied), Some(0));
        assert_eq!(default_related_reference(0, &[Constraint::Free]), None);
    }

    #[test]
    fn iterative_fit_result_table_has_one_error_per_param() {
        // A clean gaussian; the per-parameter error vector must line up with
        // the parameter vector so the results table renders one error per row.
        let xs: Vec<f64> = (0..201).map(|i| i as f64 * 0.1).collect();
        let ys = crate::core::fitting::gaussian_model(&xs, &[5.0, 10.0, 2.0, 0.5]);
        let ir = IterativeFit::new(PeakModel::Gaussian)
            .fit_full(&xs, &ys)
            .unwrap();
        assert_eq!(ir.fit.parameters.len(), ir.std_errors().len());
        assert_eq!(ir.fit.param_names.len(), ir.fit.parameters.len());
    }

    #[test]
    fn peak_search_config_defaults_and_floors_follow_fittheories() {
        // silx DEFAULT_CONFIG: AutoFwhm, FwhmPoints 8, Sensitivity 2.5.
        let c = PeakSearchConfig::default();
        assert!(c.auto_fwhm);
        assert_eq!(c.fwhm_points, 8);
        assert_eq!(c.sensitivity, 2.5);
        let y: Vec<f64> = (0..100)
            .map(|i| (-((i as f64 - 50.0) / 5.0).powi(2)).exp())
            .collect();
        // auto: guess_fwhm(y); manual: FwhmPoints.
        assert_eq!(c.search_fwhm(&y), crate::core::peaks::guess_fwhm(&y));
        let manual = PeakSearchConfig {
            auto_fwhm: false,
            fwhm_points: 12,
            ..c
        };
        assert_eq!(manual.search_fwhm(&y), 12.0);
        // `estimate_height_position_fwhm`: fwhm < 3 -> 3, sensitivity < 1 -> 1.
        let low = PeakSearchConfig {
            auto_fwhm: false,
            fwhm_points: 1,
            sensitivity: 0.2,
        };
        assert_eq!(low.search_fwhm(&y), 3.0);
        assert_eq!(low.search_sensitivity(), 1.0);
    }

    /// A `QMessageBox`'s text cannot be selected.
    #[test]
    fn the_message_box_text_is_not_selectable() {
        use egui_kittest::kittest::Queryable;
        let mut widget = new_fit(1);
        widget.set_open(true);
        widget.message = Some(MessageBox::open("Estimate Error", "boom".to_owned()));
        let mut h = egui_kittest::Harness::builder()
            .with_size(egui::vec2(700.0, 600.0))
            .build_ui_state(|ui, w: &mut FitWidget| w.show(ui.ctx()), widget);
        h.run();
        h.get_by_label("boom").hover();
        h.run();
        assert_eq!(
            h.output().platform_output.cursor_icon,
            egui::CursorIcon::Default
        );
    }
}
