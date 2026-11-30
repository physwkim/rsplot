//! silx puts these entries in a `QMenu`, which shows no action tool tips
//! (`QMenu.toolTipsVisible` is off by default and silx never sets it).

use std::cell::RefCell;
use std::rc::Rc;

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use egui_kittest::wgpu::{WgpuTestRenderer, create_render_state, default_wgpu_setup};
use rsplot::egui;
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{CompareImages, Plot1D, Plot2D, ScatterView};

fn harness<T: 'static>(
    make: impl FnOnce(&rsplot::egui_wgpu::RenderState) -> T,
    show: fn(&mut T, &mut egui::Ui),
) -> Harness<'static> {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let app = Rc::new(RefCell::new(make(&rs)));
    let mut h = Harness::builder()
        .with_size(egui::vec2(1400.0, 600.0))
        .renderer(WgpuTestRenderer::from_render_state(rs))
        .build_ui(move |ui| show(&mut app.borrow_mut(), ui));
    h.run();
    h
}

/// Rest the pointer on `entry` past egui's tooltip delay.
fn assert_no_tooltip(h: &mut Harness<'static>, entry: &str, tooltip: &str) {
    let at = h.get_by_label(entry).rect().center();
    h.hover_at(at);
    for _ in 0..12 {
        h.step();
    }
    assert!(h.query_by_label(tooltip).is_none(), "{entry}: {tooltip}");
}

fn open(h: &mut Harness<'static>, button: &str) {
    h.get_by_label(button).click();
    h.run();
}

#[test]
fn the_plot_options_menu_shows_no_tooltip() {
    let mut h = harness(
        |rs| Plot1D::new(rs, 0),
        |p, ui| {
            p.show_toolbar(ui);
        },
    );
    open(&mut h, "Plot options");
    assert_no_tooltip(
        &mut h,
        "Pan with arrow keys",
        "Enable pan with arrow keys when checked",
    );
    assert_no_tooltip(&mut h, "Zoom axes", "Choose which axes a box zoom affects");
}

#[test]
fn the_profile_menu_names_its_entries_and_shows_no_tooltip() {
    let mut h = harness(
        |rs| {
            let mut p = Plot2D::new(rs, 0);
            p.try_add_default_image(4, 3, &[0.0; 12]).unwrap();
            p
        },
        |p, ui| {
            p.show_with_toolbar(ui);
        },
    );
    open(&mut h, "Profile modes");
    assert_no_tooltip(
        &mut h,
        "Define a line profile",
        "Enables line profile selection mode",
    );
}

#[test]
fn the_scatter_profile_menu_names_its_entries_and_shows_no_tooltip() {
    let mut h = harness(
        |rs| ScatterView::new(rs, 0),
        |p, ui| {
            p.show_toolbar(ui);
        },
    );
    open(&mut h, "Profile modes");
    assert_no_tooltip(
        &mut h,
        "Define a cross data slice profile",
        "Enables cross data slice profile selection mode",
    );
}

#[test]
fn the_compare_mode_menu_shows_no_tooltip() {
    let mut h = harness(
        |rs| CompareImages::new(rs, 0),
        |p, ui| {
            p.show_toolbar(ui);
        },
    );
    open(&mut h, "Vertical compare mode");
    assert_no_tooltip(&mut h, "Display the second image only", "B");
}
