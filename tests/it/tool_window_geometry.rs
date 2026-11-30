//! A tool window reopens with the geometry it was left with, as silx
//! `PlotToolAction` (actions/PlotToolAction.py:82-97,142-148). Needs a GPU
//! (real or software).

use std::cell::RefCell;
use std::rc::Rc;

use egui_kittest::wgpu::{create_render_state, default_wgpu_setup};
use rsplot::egui::{self, Color32};
use rsplot::egui_wgpu::{RenderState, RendererOptions};
use rsplot::widget::items_selection_dialog::ItemsSelectionDialog;
use rsplot::{ImageView, Plot1D, Plot2D};

const LEFT: egui::Rect = egui::Rect {
    min: egui::pos2(50.0, 60.0),
    max: egui::pos2(850.0, 760.0),
};

/// One egui pass with nothing painted, so the font textures are dropped.
fn pass(ctx: &egui::Context, input: egui::RawInput, ui: impl FnMut(&mut egui::Ui)) {
    ctx.run_ui(input, ui).textures_delta.clear();
}

/// The title, position and size a viewport was asked to show with.
type Asked = (String, Option<egui::Pos2>, Option<egui::Vec2>);

/// A context with native windows, each reporting that the user left it at
/// `LEFT`, and the log of what the windows were asked for.
fn native_windows() -> (egui::Context, Rc<RefCell<Vec<Asked>>>) {
    let asked = Rc::new(RefCell::new(Vec::new()));
    let log = asked.clone();
    egui::Context::set_immediate_viewport_renderer(move |ctx, mut viewport| {
        let builder = &viewport.builder;
        log.borrow_mut().push((
            builder.title.clone().unwrap_or_default(),
            builder.position,
            builder.inner_size,
        ));
        let info = egui::ViewportInfo {
            outer_rect: Some(LEFT),
            inner_rect: Some(LEFT),
            ..Default::default()
        };
        let input = egui::RawInput {
            viewport_id: viewport.ids.this,
            viewports: std::iter::once((viewport.ids.this, info)).collect(),
            ..Default::default()
        };
        pass(ctx, input, |ui| (viewport.viewport_ui_cb)(ui));
    });
    let ctx = egui::Context::default();
    ctx.set_embed_viewports(false);
    (ctx, asked)
}

fn render_state() -> RenderState {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    rs
}

/// Open the window `title`, close it, let a pass go by and open it again: the
/// second opening asks for the geometry the first was left with.
fn reopens<W>(
    ctx: &egui::Context,
    asked: &RefCell<Vec<Asked>>,
    title: &str,
    widget: &mut W,
    set_open: impl Fn(&egui::Context, &mut W, bool),
    show: impl Fn(&mut W, &mut egui::Ui),
) {
    for open in [true, false, true] {
        set_open(ctx, widget, open);
        asked.borrow_mut().clear();
        pass(ctx, Default::default(), |ui| show(widget, ui));
        let shown = asked.borrow().iter().any(|(t, ..)| t == title);
        assert_eq!(shown, open, "{title}");
    }
    let asked = asked.borrow();
    let (_, position, size) = asked.iter().find(|(t, ..)| t == title).expect("shown");
    assert_eq!(
        (*position, *size),
        (Some(LEFT.min), Some(LEFT.size())),
        "{title}"
    );
}

#[test]
fn the_curve_tool_windows_reopen_where_they_were_left() {
    let rs = render_state();
    let (ctx, asked) = native_windows();
    let mut plot = Plot1D::new(&rs, 1);
    let show = |p: &mut Plot1D, ui: &mut egui::Ui| {
        p.show_with_toolbar(ui);
    };
    reopens(
        &ctx,
        &asked,
        "Curves stats",
        &mut plot,
        |_, p, open| p.set_stats_open(open),
        show,
    );
    reopens(
        &ctx,
        &asked,
        "Legends",
        &mut plot,
        |_, p, open| p.set_legends_open(open),
        show,
    );
    reopens(
        &ctx,
        &asked,
        "Regions Of Interest",
        &mut plot,
        |_, p, open| p.set_curves_roi_open(open),
        show,
    );
}

/// silx `FitAction._initFit` makes a new picker each time
/// (actions/fit.py:237).
#[test]
fn a_reopened_fit_picker_does_not_keep_its_geometry() {
    let rs = render_state();
    let (ctx, asked) = native_windows();
    let mut plot = Plot1D::new(&rs, 2);
    // Two curves and none active: the fit asks which one.
    plot.add_curve(&[0.0, 1.0], &[0.0, 1.0], Color32::RED);
    plot.add_curve(&[0.0, 1.0], &[1.0, 0.0], Color32::BLUE);
    plot.set_active_curve(None);
    // Only a fit that does not follow the plot shows the picker.
    plot.set_fitted_item_updated_from_active_curve(false);
    for _ in 0..2 {
        plot.set_fit_open(true);
        assert!(plot.fit_picker_open());
        asked.borrow_mut().clear();
        pass(&ctx, Default::default(), |ui| {
            plot.show_with_toolbar(ui);
        });
        let picker = asked
            .borrow()
            .iter()
            .find(|(t, ..)| t == "Select item to be fitted")
            .map(|&(_, position, size)| (position, size));
        assert_eq!(picker, Some((None, Some(ItemsSelectionDialog::SIZE_HINT))));
        plot.cancel_fit_picker();
        plot.set_fit_open(false);
        pass(&ctx, Default::default(), |ui| {
            plot.show_with_toolbar(ui);
        });
    }
}

/// Set a window's open flag, which its toolbar button keeps in egui memory.
fn flag(ctx: &egui::Context, plot: u64, name: &str, open: bool) {
    ctx.data_mut(|d| d.insert_temp(egui::Id::new(plot).with(name), open));
}

#[test]
fn the_image_view_settings_windows_reopen_where_they_were_left() {
    let rs = render_state();
    let (ctx, asked) = native_windows();
    let mut view = ImageView::new(&rs, 10);
    for (title, name) in [("Interpolation", "interp_open"), ("Alpha", "alpha_open")] {
        reopens(
            &ctx,
            &asked,
            title,
            &mut view,
            |ctx, _, open| flag(ctx, 10, name, open),
            |v, ui| v.show_toolbar(ui),
        );
    }
}

#[test]
fn the_median_filter_window_reopens_where_it_was_left() {
    let rs = render_state();
    let (ctx, asked) = native_windows();
    let mut plot = Plot2D::new(&rs, 20);
    reopens(
        &ctx,
        &asked,
        "Median filter options",
        &mut plot,
        |ctx, _, open| flag(ctx, 20, "median_filter_open", open),
        |p, ui| {
            p.show_median_filter_toolbar(ui);
        },
    );
}

/// silx `MedianFilterDialog` is first shown at its size hint, 227×48.
#[test]
fn the_median_filter_window_opens_at_silx_size() {
    let rs = render_state();
    let (ctx, asked) = native_windows();
    let mut plot = Plot2D::new(&rs, 21);
    flag(&ctx, 21, "median_filter_open", true);
    pass(&ctx, Default::default(), |ui| {
        plot.show_median_filter_toolbar(ui);
    });
    let asked = asked.borrow();
    let (_, _, size) = asked
        .iter()
        .find(|(t, ..)| t == "Median filter options")
        .expect("shown");
    assert_eq!(*size, Some(egui::vec2(227.0, 48.0)));
}
