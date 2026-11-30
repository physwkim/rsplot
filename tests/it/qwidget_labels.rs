//! The captions of these widgets are `QLabel`s: no text selection, so the arrow
//! cursor over them. Needs a GPU (real or software).

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use egui_kittest::wgpu::{WgpuTestRenderer, create_render_state, default_wgpu_setup};
use rsplot::egui::{self, CursorIcon};
use rsplot::egui_wgpu::{RenderState, RendererOptions};
use rsplot::{
    Colormap, ColormapDialog, ColormapSource, CompareImages, HistogramWidget, MedianFilterParams,
    Plot1D, Plot2D, ProfileWindow, ScatterProfileMode, ScatterView,
};

fn harness(
    size: egui::Vec2,
    ui: impl FnOnce(RenderState) -> Box<dyn FnMut(&mut egui::Ui)>,
) -> Harness<'static> {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let ui = ui(rs.clone());
    let mut h = Harness::builder()
        .with_size(size)
        .with_pixels_per_point(1.0)
        .renderer(WgpuTestRenderer::from_render_state(rs))
        .build_ui(ui);
    h.run();
    h
}

#[track_caller]
fn cursor_over(h: &mut Harness<'static>, label: &str) -> CursorIcon {
    h.get_by_role_and_label(egui::accesskit::Role::Label, label)
        .hover();
    h.run();
    h.output().platform_output.cursor_icon
}

#[track_caller]
fn assert_arrow(h: &mut Harness<'static>, labels: &[&str]) {
    for label in labels {
        assert_eq!(cursor_over(h, label), CursorIcon::Default, "{label}");
    }
}

#[test]
fn colormap_dialog_captions() {
    let mut dialog = ColormapDialog::default();
    let mut colormap = Colormap::viridis(0.0, 1.0);
    let mut h = harness(egui::vec2(500.0, 700.0), |_| {
        Box::new(move |ui| {
            dialog.ui(ui, &mut colormap, &ColormapSource::default());
        })
    });
    assert_arrow(&mut h, &["Min", "Max"]);
}

#[test]
fn limits_toolbar_captions_leave_the_host_labels_selectable() {
    let mut h = harness(egui::vec2(700.0, 100.0), |rs| {
        let mut plot = Plot1D::new(&rs, 0);
        Box::new(move |ui| {
            plot.show_limits_toolbar(ui);
            ui.label("host");
        })
    });
    assert_arrow(&mut h, &["Limits:", "X:"]);
    assert_eq!(cursor_over(&mut h, "host"), CursorIcon::Text);
}

#[test]
fn item_statistics() {
    let mut h = harness(egui::vec2(700.0, 200.0), |rs| {
        let mut plot = Plot1D::new(&rs, 0);
        let handle = plot.add_curve(&[0.0, 1.0], &[0.0, 1.0], egui::Color32::BLUE);
        Box::new(move |ui| {
            plot.show_stats(ui, handle);
            ui.label("host");
        })
    });
    assert_arrow(&mut h, &["axis: Left"]);
    assert_eq!(cursor_over(&mut h, "host"), CursorIcon::Text);
}

/// silx `_StatWidget`: the name is plain, the value is `TextSelectableByMouse`.
#[test]
fn histogram_names_are_plain_and_values_selectable() {
    let mut h = harness(egui::vec2(700.0, 500.0), |rs| {
        let mut widget = HistogramWidget::new(&rs, 1);
        Box::new(move |ui| {
            widget.show(ui);
        })
    });
    assert_arrow(&mut h, &["Histogram:", "N. bins:", "Range:", "Min:"]);
    let value = h
        .get_all_by_role(egui::accesskit::Role::Label)
        .find(|n| format!("{n:?}").contains("\"-\""))
        .expect("an empty indicator")
        .rect()
        .center();
    h.hover_at(value);
    h.run();
    assert_eq!(h.output().platform_output.cursor_icon, CursorIcon::Text);
}

#[test]
fn median_filter_caption() {
    let mut params = MedianFilterParams::default();
    let mut h = harness(egui::vec2(500.0, 100.0), |rs| {
        let mut plot = Plot2D::new(&rs, 0);
        Box::new(move |ui| {
            plot.show_median_filter(ui, &mut params);
        })
    });
    assert_arrow(&mut h, &["filter width:"]);
}

#[test]
fn compare_images_status_bar() {
    let mut h = harness(egui::vec2(700.0, 300.0), |rs| {
        let mut compare = CompareImages::new(&rs, 0);
        Box::new(move |ui| {
            compare.show(ui);
        })
    });
    let at = h
        .get_all_by_role(egui::accesskit::Role::Label)
        .find(|n| format!("{n:?}").contains("ImageA: NA"))
        .expect("a status field")
        .rect()
        .center();
    h.hover_at(at);
    h.run();
    assert_eq!(h.output().platform_output.cursor_icon, CursorIcon::Default);
}

#[test]
fn zoom_axes_menu_section() {
    let mut h = harness(egui::vec2(900.0, 500.0), |rs| {
        let mut plot = Plot1D::new(&rs, 0);
        Box::new(move |ui| {
            plot.show_toolbar(ui);
        })
    });
    h.get_by_label("Zoom axes").click();
    h.run();
    assert_arrow(&mut h, &["Enabled axes"]);
}

#[test]
fn profile_window_options() {
    let mut h = harness(egui::vec2(700.0, 600.0), |rs| {
        let mut window = ProfileWindow::new(&rs, 7);
        Box::new(move |ui| window.ui(ui))
    });
    h.get_by_label("Plot options").click();
    h.run();
    assert_arrow(&mut h, &["Width:", "Method:"]);
}

#[test]
fn scatter_profile_samples_caption() {
    let mut h = harness(egui::vec2(1900.0, 600.0), |rs| {
        let mut view = ScatterView::new(&rs, 0);
        view.set_data(
            &[0.0, 4.0, 0.0, 4.0],
            &[0.0, 0.0, 4.0, 4.0],
            &[0.0, 4.0, 8.0, 12.0],
            Colormap::viridis(0.0, 12.0),
        )
        .expect("equal-length scatter data");
        view.set_profile_scatter_mode(ScatterProfileMode::Line);
        Box::new(move |ui| {
            ui.horizontal(|ui| {
                ui.add_space(1000.0);
                ui.allocate_ui(egui::vec2(880.0, 500.0), |ui| {
                    ui.vertical(|ui| {
                        view.show_toolbar(ui);
                        view.show(ui);
                    });
                });
            });
        })
    });
    let at = |x: f32| egui::pos2(x, 250.0);
    h.drag_at(at(1180.0));
    h.step();
    for x in [1210.0, 1250.0, 1280.0] {
        h.hover_at(at(x));
        h.step();
    }
    h.drop_at(at(1280.0));
    h.step();
    h.step();
    assert_arrow(&mut h, &["Samples:"]);
}
