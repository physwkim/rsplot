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
    AspectToolButton, AxisOriginToolButton, ScatterToolChange, ScatterVisualizationToolButton,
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

/// Draw `items` against `plot`.
fn draw_items(
    ui: &mut egui::Ui,
    plot: &mut PlotWidget,
    items: &[ToolbarItem],
    out: &mut ToolbarResponse,
) {
    for &item in items {
        plot.show_toolbar_item(ui, item, out);
    }
}

/// Draw one toolbar on its own row, and the print dialog its buttons open.
fn standalone(
    ui: &mut egui::Ui,
    plot: &mut PlotWidget,
    mut draw: impl FnMut(&mut egui::Ui, &mut PlotWidget, &mut ToolbarResponse),
) -> ToolbarResponse {
    let mut out = ToolbarResponse::default();
    let background = plot.themed_background(ui.visuals());
    toolbar_row(ui, background, |ui| draw(ui, plot, &mut out));
    #[cfg(not(target_arch = "wasm32"))]
    plot.pump_print_dialog(ui);
    out
}

/// silx `InteractiveModeToolBar`: zoom mode and pan mode.
#[derive(Clone, Copy, Debug, Default)]
pub struct InteractiveModeToolBar {
    axes_menu: bool,
}

impl InteractiveModeToolBar {
    pub fn new() -> Self {
        Self::default()
    }

    /// silx `ZoomModeAction.setAxesMenuEnabled` (`Plot1D`): the zoom button
    /// gets the zoom-axes dropdown.
    pub fn with_axes_menu(mut self, enabled: bool) -> Self {
        self.axes_menu = enabled;
        self
    }

    pub(crate) fn draw(
        &mut self,
        ui: &mut egui::Ui,
        plot: &mut PlotWidget,
        out: &mut ToolbarResponse,
    ) {
        plot.show_toolbar_item(ui, ToolbarItem::Zoom, out);
        if self.axes_menu {
            plot.show_zoom_axes(ui, out, true);
        }
        plot.show_toolbar_item(ui, ToolbarItem::Pan, out);
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, plot: &mut PlotWidget) -> ToolbarResponse {
        standalone(ui, plot, |ui, plot, out| self.draw(ui, plot, out))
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

    pub(crate) fn draw(
        &mut self,
        ui: &mut egui::Ui,
        plot: &mut PlotWidget,
        out: &mut ToolbarResponse,
    ) {
        draw_items(ui, plot, &Self::ITEMS, out);
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, plot: &mut PlotWidget) -> ToolbarResponse {
        standalone(ui, plot, |ui, plot, out| self.draw(ui, plot, out))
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

    pub(crate) fn draw_x_origin(
        &mut self,
        ui: &mut egui::Ui,
        plot: &mut PlotWidget,
        out: &mut ToolbarResponse,
    ) {
        origin_button(ui, &mut self.x_axis_inverted, plot, true, out);
    }

    /// The aspect-ratio and X/Y origin buttons.
    pub(crate) fn draw_axes(
        &mut self,
        ui: &mut egui::Ui,
        plot: &mut PlotWidget,
        out: &mut ToolbarResponse,
    ) {
        aspect_button(ui, &mut self.keep_data_aspect_ratio, plot, out);
        self.draw_x_origin(ui, plot, out);
        origin_button(ui, &mut self.y_axis_inverted, plot, false, out);
    }

    pub(crate) fn draw(
        &mut self,
        ui: &mut egui::Ui,
        plot: &mut PlotWidget,
        out: &mut ToolbarResponse,
    ) {
        plot.show_toolbar_item(ui, ToolbarItem::Reset, out);
        plot.show_toolbar_item(ui, ToolbarItem::Colormap, out);
        self.draw_axes(ui, plot, out);
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, plot: &mut PlotWidget) -> ToolbarResponse {
        standalone(ui, plot, |ui, plot, out| self.draw(ui, plot, out))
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

    pub(crate) fn draw(
        &mut self,
        ui: &mut egui::Ui,
        plot: &mut PlotWidget,
        out: &mut ToolbarResponse,
    ) {
        draw_items(ui, plot, &Self::ITEMS, out);
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, plot: &mut PlotWidget) -> ToolbarResponse {
        standalone(ui, plot, |ui, plot, out| self.draw(ui, plot, out))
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

    /// Draw the buttons; the visualization pick is returned for the caller
    /// to apply once the plot borrow is released.
    pub(crate) fn draw(
        &mut self,
        ui: &mut egui::Ui,
        plot: &mut PlotWidget,
        out: &mut ToolbarResponse,
    ) -> Option<ScatterToolChange> {
        plot.show_toolbar_item(ui, ToolbarItem::Reset, out);
        plot.show_toolbar_item(ui, ToolbarItem::LogX, out);
        plot.show_toolbar_item(ui, ToolbarItem::LogY, out);
        aspect_button(ui, &mut self.keep_data_aspect_ratio, plot, out);
        plot.show_toolbar_item(ui, ToolbarItem::Grid, out);
        plot.show_toolbar_item(ui, ToolbarItem::Colormap, out);
        self.visualization.ui(ui)
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, view: &mut ScatterView) -> ToolbarResponse {
        let mut out = ToolbarResponse::default();
        let mut change = None;
        view.sync_colormap_action();
        let background = view.themed_background(ui.visuals());
        toolbar_row(ui, background, |ui| change = self.draw(ui, view, &mut out));
        if let Some(change) = change {
            view.apply_tool_change(change);
        }
        if out.colormap_clicked {
            view.set_colormap_dialog_open(!view.colormap_dialog_open());
        }
        view.show_colormap_dialog(ui);
        out
    }
}
