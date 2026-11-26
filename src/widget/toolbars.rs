//! Composable toolbars, mirroring silx `plot/tools/toolbars.py`.
//!
//! Each toolbar draws exactly the silx buttons in silx order against the
//! plot it is given; the silx `get*Action` / `get*Button` accessors are the
//! `*_button` getters (the actions are plain toolbar items here, see
//! [`crate::widget::actions`]).

use crate::widget::high_level::{
    PlotWidget, ScatterView, ToolbarItem, ToolbarResponse, toolbar_row,
};
use crate::widget::tool_buttons::{
    AspectToolButton, AxisOriginToolButton, ScatterVisualizationToolButton,
};

/// silx `AspectToolButton` against `plot`: show the plot's state, apply a pick.
fn aspect_button(
    ui: &mut egui::Ui,
    button: &mut AspectToolButton,
    plot: &mut PlotWidget,
    out: &mut ToolbarResponse,
) {
    button.set_keep(plot.is_keep_data_aspect_ratio());
    if let Some(keep) = button.ui(ui) {
        plot.set_keep_data_aspect_ratio(keep);
        out.aspect_changed = true;
    }
}

/// silx `X/YAxisOriginToolButton` against `plot`.
fn origin_button(
    ui: &mut egui::Ui,
    button: &mut AxisOriginToolButton,
    plot: &mut PlotWidget,
    x_axis: bool,
    out: &mut ToolbarResponse,
) {
    button.set_inverted(if x_axis {
        plot.is_x_inverted()
    } else {
        plot.is_y_inverted()
    });
    if let Some(inverted) = button.ui(ui) {
        if x_axis {
            plot.set_x_inverted(inverted);
            out.x_inverted_changed = true;
        } else {
            plot.set_y_inverted(inverted);
            out.y_inverted_changed = true;
        }
    }
}

/// Draw `items` in one row against `plot`.
fn items_row(ui: &mut egui::Ui, plot: &mut PlotWidget, items: &[ToolbarItem]) -> ToolbarResponse {
    let mut out = ToolbarResponse::default();
    toolbar_row(ui, |ui| {
        for &item in items {
            plot.show_toolbar_item(ui, item, &mut out);
        }
    });
    plot.pump_print_dialog(ui);
    out
}

/// silx `InteractiveModeToolBar`: zoom mode and pan mode.
#[derive(Clone, Copy, Debug, Default)]
pub struct InteractiveModeToolBar;

impl InteractiveModeToolBar {
    /// The silx items, in order.
    const ITEMS: [ToolbarItem; 2] = [ToolbarItem::Zoom, ToolbarItem::Pan];

    pub fn new() -> Self {
        Self
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, plot: &mut PlotWidget) -> ToolbarResponse {
        items_row(ui, plot, &Self::ITEMS)
    }
}

/// silx `OutputToolBar`: copy, save and print.
#[derive(Clone, Copy, Debug, Default)]
pub struct OutputToolBar;

impl OutputToolBar {
    /// The silx items, in order.
    const ITEMS: [ToolbarItem; 3] = [ToolbarItem::Copy, ToolbarItem::Save, ToolbarItem::Print];

    pub fn new() -> Self {
        Self
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, plot: &mut PlotWidget) -> ToolbarResponse {
        items_row(ui, plot, &Self::ITEMS)
    }
}

/// silx `ImageToolBar`: reset zoom, colormap, aspect ratio, X and Y origin.
#[derive(Clone, Copy, Debug)]
pub struct ImageToolBar {
    keep_data_aspect_ratio: AspectToolButton,
    x_axis_inverted: AxisOriginToolButton,
    y_axis_inverted: AxisOriginToolButton,
}

impl Default for ImageToolBar {
    fn default() -> Self {
        Self::new()
    }
}

impl ImageToolBar {
    pub fn new() -> Self {
        Self {
            keep_data_aspect_ratio: AspectToolButton::new(),
            x_axis_inverted: AxisOriginToolButton::x_axis(),
            y_axis_inverted: AxisOriginToolButton::y_axis(),
        }
    }

    /// silx `getKeepDataAspectRatioButton`.
    pub fn keep_data_aspect_ratio_button(&self) -> &AspectToolButton {
        &self.keep_data_aspect_ratio
    }

    /// silx `getXAxisInvertedButton`.
    pub fn x_axis_inverted_button(&self) -> &AxisOriginToolButton {
        &self.x_axis_inverted
    }

    /// silx `getYAxisInvertedButton`.
    pub fn y_axis_inverted_button(&self) -> &AxisOriginToolButton {
        &self.y_axis_inverted
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, plot: &mut PlotWidget) -> ToolbarResponse {
        let mut out = ToolbarResponse::default();
        toolbar_row(ui, |ui| {
            plot.show_toolbar_item(ui, ToolbarItem::Reset, &mut out);
            plot.show_toolbar_item(ui, ToolbarItem::Colormap, &mut out);
            aspect_button(ui, &mut self.keep_data_aspect_ratio, plot, &mut out);
            origin_button(ui, &mut self.x_axis_inverted, plot, true, &mut out);
            origin_button(ui, &mut self.y_axis_inverted, plot, false, &mut out);
        });
        out
    }
}

/// silx `CurveToolBar`: reset zoom, X/Y autoscale, X/Y log, grid, curve style.
#[derive(Clone, Copy, Debug, Default)]
pub struct CurveToolBar;

impl CurveToolBar {
    /// The silx items, in order.
    const ITEMS: [ToolbarItem; 7] = [
        ToolbarItem::Reset,
        ToolbarItem::AutoscaleX,
        ToolbarItem::AutoscaleY,
        ToolbarItem::LogX,
        ToolbarItem::LogY,
        ToolbarItem::Grid,
        ToolbarItem::CurveStyle,
    ];

    pub fn new() -> Self {
        Self
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, plot: &mut PlotWidget) -> ToolbarResponse {
        items_row(ui, plot, &Self::ITEMS)
    }
}

/// silx `ScatterToolBar`: reset zoom, X/Y log, aspect ratio, grid, colormap
/// and the scatter visualization button.
#[derive(Clone, Copy, Debug, Default)]
pub struct ScatterToolBar {
    keep_data_aspect_ratio: AspectToolButton,
    visualization: ScatterVisualizationToolButton,
}

impl ScatterToolBar {
    pub fn new() -> Self {
        Self::default()
    }

    /// silx `getKeepDataAspectRatioButton`.
    pub fn keep_data_aspect_ratio_button(&self) -> &AspectToolButton {
        &self.keep_data_aspect_ratio
    }

    /// silx `getScatterVisualizationToolButton`.
    pub fn scatter_visualization_button(&self) -> &ScatterVisualizationToolButton {
        &self.visualization
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, view: &mut ScatterView) -> ToolbarResponse {
        let mut out = ToolbarResponse::default();
        let mut change = None;
        toolbar_row(ui, |ui| {
            let plot: &mut PlotWidget = view;
            plot.show_toolbar_item(ui, ToolbarItem::Reset, &mut out);
            plot.show_toolbar_item(ui, ToolbarItem::LogX, &mut out);
            plot.show_toolbar_item(ui, ToolbarItem::LogY, &mut out);
            aspect_button(ui, &mut self.keep_data_aspect_ratio, plot, &mut out);
            plot.show_toolbar_item(ui, ToolbarItem::Grid, &mut out);
            plot.show_toolbar_item(ui, ToolbarItem::Colormap, &mut out);
            change = self.visualization.ui(ui);
        });
        if let Some(change) = change {
            view.apply_tool_change(change);
        }
        out
    }
}
