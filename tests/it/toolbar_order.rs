//! Button order and groups of the control toolbar for each widget kind, after
//! silx's `PlotWindow` / `Plot1D` / `Plot2D` toolbars (`PlotWindow.py`): the
//! interaction, plot and output toolbars, then one group of rsplot-only buttons.

use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use egui_kittest::wgpu::{WgpuTestRenderer, create_render_state, default_wgpu_setup};
use rsplot::egui;
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{Plot1D, Plot2D, PlotWidget};
use std::cell::RefCell;
use std::rc::Rc;

enum Kind {
    Window,
    Curves,
    Image,
}

/// Button labels and rects (logical pt) left to right.
fn buttons(kind: Kind) -> Vec<(String, egui::Rect)> {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    enum P {
        W(Box<PlotWidget>),
        D1(Box<Plot1D>),
        D2(Box<Plot2D>),
    }
    let p = Rc::new(RefCell::new(match kind {
        Kind::Window => P::W(Box::new(PlotWidget::new(&rs, 0))),
        Kind::Curves => P::D1(Box::new(Plot1D::new(&rs, 0))),
        Kind::Image => P::D2(Box::new(Plot2D::new(&rs, 0))),
    }));
    let renderer = WgpuTestRenderer::from_render_state(rs);
    let pc = p.clone();
    let mut h = Harness::builder()
        .with_size(egui::vec2(1400.0, 100.0))
        .renderer(renderer)
        .build_ui(move |ui| match &mut *pc.borrow_mut() {
            P::W(p) => {
                p.set_toolbar_compact(false);
                p.show_toolbar(ui);
            }
            P::D1(p) => {
                p.set_toolbar_compact(false);
                p.show_toolbar(ui);
            }
            P::D2(p) => {
                p.set_toolbar_compact(false);
                p.show_toolbar(ui);
            }
        });
    h.run();
    let mut buttons: Vec<(String, egui::Rect)> = h
        .get_all_by_role(egui::accesskit::Role::Button)
        .map(|n| (n.accesskit_node().label().unwrap_or_default(), n.rect()))
        .collect();
    buttons.sort_by(|a, b| a.1.min.x.total_cmp(&b.1.min.x));
    buttons
}

/// Button labels left to right, split where the gap is a group handle.
fn groups(kind: Kind) -> Vec<Vec<String>> {
    let buttons = buttons(kind);
    let mut out: Vec<Vec<String>> = vec![vec![]];
    let mut prev_max = None;
    for (label, rect) in buttons {
        if prev_max.is_some_and(|m| rect.min.x - m > 10.0) {
            out.push(vec![]);
        }
        prev_max = Some(rect.max.x);
        out.last_mut().unwrap().push(label);
    }
    out
}

fn labels(l: &[&str]) -> Vec<String> {
    l.iter().map(|s| s.to_string()).collect()
}

const INTERACTION: [&str; 2] = ["Box zoom", "Pan"];
// Plot1D's zoom button carries silx's axes dropdown.
const INTERACTION_1D: [&str; 3] = ["Box zoom", "Zoom axes", "Pan"];
const OUTPUT: [&str; 3] = [
    "Copy figure to clipboard",
    "Save figure or curve data",
    "Print figure",
];

#[test]
fn plot1d_toolbar_follows_silx_plot1d() {
    assert_eq!(
        groups(Kind::Curves),
        vec![
            labels(&INTERACTION_1D),
            labels(&[
                "Auto-scale the graph",
                "Auto-scale X axis on reset zoom",
                "Auto-scale Y axis on reset zoom",
                "X-axis scale is linear",
                "Y-axis scale is linear",
                "Toggle grid",
                "Cycle active curve line style",
                "Invert X axis",
                "Regions Of Interest",
                "Open a fit dialog",
            ]),
            labels(&OUTPUT),
            labels(&[
                "Zoom in",
                "Zoom out",
                "Zoom back",
                "Select items and edit handles",
                "Keep data aspect ratio",
                "Invert Y axis",
                "Toggle minor grid",
                "Show cursor coordinates",
                "Show/hide axes",
                "Show/hide colorbar",
            ]),
        ]
    );
}

#[test]
fn plot2d_toolbar_follows_silx_plot2d() {
    assert_eq!(
        groups(Kind::Image),
        vec![
            labels(&INTERACTION),
            labels(&[
                "Auto-scale the graph",
                "Change colormap",
                "Keep data aspect ratio",
                "Invert X axis",
                "Invert Y axis",
                "Show/hide axes",
                "Show/hide colorbar",
                "Display/hide mask tools",
            ]),
            labels(&OUTPUT),
            labels(&["Profile tool", "Profile modes", "Clear the profiles"]),
            // The "W:" width box sits between the modes and the method button.
            labels(&["Compute profile mean"]),
            labels(&[
                "Zoom in",
                "Zoom out",
                "Zoom back",
                "Select items and edit handles",
                "Zoom axes",
                "X-axis scale is linear",
                "Y-axis scale is linear",
                "Auto-scale X axis on reset zoom",
                "Auto-scale Y axis on reset zoom",
                "Toggle grid",
                "Cycle active curve line style",
                "Toggle minor grid",
                "Show cursor coordinates",
            ]),
        ]
    );
}

#[test]
fn plot_widget_toolbar_follows_silx_plot_window() {
    assert_eq!(
        groups(Kind::Window),
        vec![
            labels(&INTERACTION),
            labels(&[
                "Auto-scale the graph",
                "Auto-scale X axis on reset zoom",
                "Auto-scale Y axis on reset zoom",
                "Toggle X log scale",
                "Toggle Y log scale",
                "Toggle grid",
                "Cycle active curve line style",
                "Keep data aspect ratio",
                "Invert X axis",
                "Invert Y axis",
            ]),
            labels(&OUTPUT),
            labels(&[
                "Zoom in",
                "Zoom out",
                "Zoom back",
                "Select items and edit handles",
                "Zoom axes",
                "Toggle minor grid",
                "Show cursor coordinates",
                "Show/hide axes",
                "Show/hide colorbar",
            ]),
        ]
    );
}

#[test]
fn plot1d_zoom_axes_is_the_zoom_buttons_dropdown() {
    // silx `ZoomModeAction` (MenuButtonPopup): a 32px face and a 12px arrow
    // part side by side, then the next toolbar button 1px later.
    let b = buttons(Kind::Curves);
    let rect = |label: &str| b.iter().find(|(l, _)| l == label).unwrap().1;
    let (zoom, arrow, pan) = (rect("Box zoom"), rect("Zoom axes"), rect("Pan"));
    assert_eq!(zoom.size(), egui::vec2(32.0, 31.0));
    assert_eq!(arrow.size(), egui::vec2(12.0, 31.0));
    assert_eq!(arrow.min.x - zoom.max.x, 0.0);
    assert_eq!(arrow.min.y, zoom.min.y);
    assert_eq!(pan.min.x - arrow.max.x, 1.0);
}

#[test]
fn plot2d_zoom_axes_stays_a_button_in_the_extras_group() {
    let b = buttons(Kind::Image);
    let (zoom, zoom_axes) = (
        b.iter().find(|(l, _)| l == "Box zoom").unwrap().1,
        b.iter().find(|(l, _)| l == "Zoom axes").unwrap().1,
    );
    assert!(zoom_axes.min.x > zoom.max.x + 100.0);
    assert!(zoom_axes.width() > 32.0);
}
