//! silx `ColorBarWidget._activeImageChanged`: the colorbar shows the colormap
//! of the active image, not of whichever image is drawn on top. Needs a GPU.

use std::cell::RefCell;
use std::rc::Rc;

use egui_kittest::Harness;
use egui_kittest::wgpu::{WgpuTestRenderer, create_render_state, default_wgpu_setup};
use rsplot::egui;
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{Colormap, ColormapName, PlotWidget};

fn shown() -> (Harness<'static>, Rc<RefCell<PlotWidget>>) {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let plot = Rc::new(RefCell::new(PlotWidget::new(&rs, 0)));
    let app = plot.clone();
    let harness = Harness::builder()
        .with_size(egui::vec2(400.0, 300.0))
        .with_pixels_per_point(1.0)
        .renderer(WgpuTestRenderer::from_render_state(rs))
        .build_ui(move |ui| {
            app.borrow_mut().show(ui);
        });
    (harness, plot)
}

#[test]
fn colorbar_follows_the_active_image_not_the_top_one() {
    let (mut h, plot) = shown();
    let (a, b) = {
        let mut p = plot.borrow_mut();
        let px = [0.0_f32, 1.0, 2.0, 3.0];
        let a = p.add_image(2, 2, &px, Colormap::new(ColormapName::Viridis, 0.0, 3.0));
        let b = p.add_image(2, 2, &px, Colormap::new(ColormapName::Gray, 0.0, 3.0));
        (a, b)
    };
    h.run();
    assert_eq!(
        plot.borrow().colorbar_colormap().unwrap().name(),
        Some("viridis".to_owned())
    );
    plot.borrow_mut().set_active_image(Some(b));
    h.run();
    assert_eq!(
        plot.borrow().colorbar_colormap().unwrap().name(),
        Some("gray".to_owned())
    );
    let _ = a;
}

#[test]
fn rgba_active_image_leaves_an_empty_colorbar() {
    // silx `_activeImageChanged`: an RGB(A) image gives `setColormap(None)`,
    // the bar stays but shows no colormap.
    let (mut h, plot) = shown();
    plot.borrow_mut()
        .add_image_spec(rsplot::ImageSpec::rgba(1, 1, &[[255, 0, 0, 255]]));
    h.run();
    let p = plot.borrow();
    assert!(p.colorbar_colormap().is_none());
    assert!(p.colorbar_is_empty(), "the bar is shown, without colormap");
}

#[test]
fn removing_the_active_image_empties_the_colorbar() {
    // `_activeImageChanged(legend=None)` with no scatter: `setColormap(None)`.
    let (mut h, plot) = shown();
    let img =
        plot.borrow_mut()
            .add_image(1, 1, &[1.0], Colormap::new(ColormapName::Viridis, 0.0, 3.0));
    h.run();
    assert!(!plot.borrow().colorbar_is_empty());
    plot.borrow_mut().remove(img);
    h.run();
    assert!(plot.borrow().colorbar_is_empty());
}

#[test]
fn a_plain_plot_widget_has_no_colorbar_until_it_is_asked_for() {
    // silx `PlotWidget` has no `ColorBarWidget`; only widgets that carry one
    // (Plot2D, ImageView, ScatterView, StackView) follow the plot.
    let (mut h, plot) = shown();
    h.run();
    assert!(!plot.borrow().colorbar_is_empty());
    assert!(plot.borrow().colorbar_colormap().is_none());
}

#[test]
fn plot2d_colorbar_shows_the_default_colormap_with_nothing_active() {
    // silx `ColorBarWidget._connectPlot`: no active image or scatter shows the
    // plot's default colormap.
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let plot = Rc::new(RefCell::new(rsplot::Plot2D::new(&rs, 0)));
    let app = plot.clone();
    let mut h = Harness::builder()
        .with_size(egui::vec2(400.0, 300.0))
        .with_pixels_per_point(1.0)
        .renderer(WgpuTestRenderer::from_render_state(rs))
        .build_ui(move |ui| {
            app.borrow_mut().show(ui);
        });
    h.run();
    assert_eq!(
        plot.borrow().colorbar_colormap().unwrap().name(),
        Some("gray".to_owned())
    );
}

#[test]
fn default_colormap_change_drives_the_bar_only_without_active_items() {
    // silx `_defaultColormapChanged`: synced only when there is no active
    // image and no active scatter.
    let (mut h, plot) = shown();
    plot.borrow_mut()
        .set_default_colormap(Colormap::new(ColormapName::Magma, 0.0, 1.0));
    h.run();
    assert_eq!(
        plot.borrow().colorbar_colormap().unwrap().name(),
        Some("magma".to_owned())
    );
    let img =
        plot.borrow_mut()
            .add_image(1, 1, &[1.0], Colormap::new(ColormapName::Viridis, 0.0, 3.0));
    h.run();
    plot.borrow_mut()
        .set_default_colormap(Colormap::new(ColormapName::Gray, 0.0, 1.0));
    h.run();
    assert_eq!(
        plot.borrow().colorbar_colormap().unwrap().name(),
        Some("viridis".to_owned()),
        "an active image keeps the bar"
    );
    // Image gone: the bar is empty, the default is not re-applied.
    plot.borrow_mut().remove(img);
    h.run();
    assert!(plot.borrow().colorbar_colormap().is_none());
}

#[test]
fn active_scatter_drives_the_bar_when_no_image_is_active() {
    // silx `_activeScatterChanged`: an active image wins; with none the
    // active scatter's colormap shows; with neither the bar is empty.
    let (mut h, plot) = shown();
    let s = plot.borrow_mut().add_scatter(
        &[0.0, 1.0],
        &[0.0, 1.0],
        &[0.0, 5.0],
        Some(&Colormap::new(ColormapName::Viridis, 0.0, 5.0)),
    );
    h.run();
    assert_eq!(
        plot.borrow().colorbar_colormap().unwrap().name(),
        Some("viridis".to_owned())
    );
    let img = plot.borrow_mut().add_image(
        2,
        2,
        &[0.0_f32, 1.0, 2.0, 3.0],
        Colormap::new(ColormapName::Gray, 0.0, 3.0),
    );
    h.run();
    assert_eq!(
        plot.borrow().colorbar_colormap().unwrap().name(),
        Some("gray".to_owned()),
        "an active image beats the scatter"
    );
    plot.borrow_mut().remove(img);
    h.run();
    assert_eq!(
        plot.borrow().colorbar_colormap().unwrap().name(),
        Some("viridis".to_owned()),
        "image gone: the scatter returns"
    );
    plot.borrow_mut().remove(s);
    h.run();
    assert!(plot.borrow().colorbar_colormap().is_none());
    assert!(plot.borrow().colorbar_is_empty());
}

#[test]
fn changing_the_active_image_colormap_updates_the_bar() {
    // silx `ColorBarWidget._colormapHasChanged`: the bar re-syncs on sigChanged.
    let (mut h, plot) = shown();
    let px = [0.0_f32, 1.0, 2.0, 3.0];
    let img =
        plot.borrow_mut()
            .add_image(2, 2, &px, Colormap::new(ColormapName::Viridis, 0.0, 3.0));
    h.run();
    plot.borrow_mut().update_image_spec(
        img,
        rsplot::ImageSpec::scalar(2, 2, &px, Colormap::new(ColormapName::Magma, 1.0, 2.0)),
    );
    h.run();
    let p = plot.borrow();
    let cm = p.colorbar_colormap().unwrap();
    assert_eq!(cm.name(), Some("magma".to_owned()));
    assert_eq!((cm.vmin, cm.vmax), (1.0, 2.0));
}

#[test]
fn an_rgba_active_image_does_not_fall_back_to_the_scatter() {
    // silx `_activeImageChanged`: RGB(A) gives `setColormap(None)` even when a
    // scatter is active; only a missing image defers to the scatter.
    let (mut h, plot) = shown();
    plot.borrow_mut().add_scatter(
        &[0.0, 1.0],
        &[0.0, 1.0],
        &[0.0, 5.0],
        Some(&Colormap::new(ColormapName::Viridis, 0.0, 5.0)),
    );
    plot.borrow_mut()
        .add_image_spec(rsplot::ImageSpec::rgba(1, 1, &[[255, 0, 0, 255]]));
    h.run();
    let p = plot.borrow();
    assert!(p.colorbar_colormap().is_none());
    assert!(p.colorbar_is_empty());
}

#[test]
fn a_colorbar_without_an_item_spans_the_normalization_default_range() {
    // silx `ColorBarWidget.setColormap(default, data=None)`: autoscale bounds
    // resolve to the normalization's `DEFAULT_RANGE` (colors.py:725-749).
    let (_h, plot) = shown();
    let log =
        Colormap::autoscale(ColormapName::Gray).with_normalization(rsplot::Normalization::Log);
    plot.borrow_mut().set_default_colormap(log);
    let p = plot.borrow();
    let bar = p.colorbar_colormap().unwrap();
    assert_eq!((bar.vmin, bar.vmax), (1.0, 10.0));
    assert!(bar.vmin_auto && bar.vmax_auto);
}

#[test]
fn showing_the_colorbar_again_syncs_it_with_the_plot_default() {
    // silx `_connectPlot` (ColorBar.py:123-137): no active item shows the
    // default colormap, whatever the bar held when it was hidden.
    let (mut h, plot) = shown();
    let img =
        plot.borrow_mut()
            .add_image(1, 1, &[0.0], Colormap::new(ColormapName::Viridis, 0.0, 1.0));
    plot.borrow_mut().remove(img);
    h.run();
    assert!(plot.borrow().colorbar_colormap().is_none());
    plot.borrow_mut().set_show_colorbar(false);
    plot.borrow_mut().set_show_colorbar(true);
    h.run();
    let p = plot.borrow();
    assert_eq!(
        p.colorbar_colormap().unwrap().name(),
        Some("gray".to_owned())
    );
    assert!(!p.colorbar_is_empty());
}
