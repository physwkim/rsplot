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

/// Button labels left to right, split where the gap is a group handle.
fn groups(kind: Kind) -> Vec<Vec<String>> {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    enum P {
        W(PlotWidget),
        D1(Plot1D),
        D2(Plot2D),
    }
    let p = Rc::new(RefCell::new(match kind {
        Kind::Window => P::W(PlotWidget::new(&rs, 0)),
        Kind::Curves => P::D1(Plot1D::new(&rs, 0)),
        Kind::Image => P::D2(Plot2D::new(&rs, 0)),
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
                "Toggle X log scale",
                "Toggle Y log scale",
                "Toggle grid",
                "Cycle active curve line style",
                "Invert X axis",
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
                "Keep data aspect ratio",
                "Invert X axis",
                "Invert Y axis",
                "Show/hide axes",
                "Show/hide colorbar",
            ]),
            labels(&OUTPUT),
            labels(&[
                "Zoom in",
                "Zoom out",
                "Zoom back",
                "Select items and edit handles",
                "Zoom axes",
                "Toggle X log scale",
                "Toggle Y log scale",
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
