//! Median-filter original capture (R2-7): silx `MedianFilterDialog` keeps
//! `_originalImage` and refilters IT on every kernel change
//! (medfilt.py:83-102), so repeated Apply never compounds. rsplot mirrors
//! that with a per-handle capture that survives the filter's own replace and
//! colormap-only re-uploads, and is dropped when the pixels really change.
//!
//! Needs a GPU (real or software) for the image upload only; no frame is
//! rendered — mirrors `tests/it/alpha_slider_binding.rs`.

use egui_kittest::wgpu::{create_render_state, default_wgpu_setup};
use rsplot::actions::analysis::median_filter_2d;
use rsplot::egui::{self};
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{Colormap, ImageSpec, ItemHandle, PlotWidget};

const W: usize = 5;
const H: usize = 5;

/// A 5×5 image with two hot pixels — medfilt3 and medfilt5 of it differ, and
/// medfilt5(medfilt3(x)) differs from medfilt5(x), which is what
/// distinguishes refilter-the-original from compounding.
fn hot_pixel_data() -> Vec<f64> {
    let mut data: Vec<f64> = (0..W * H).map(|i| (i % 7) as f64).collect();
    data[2 * W + 2] = 100.0;
    data[W + 3] = 50.0;
    data
}

fn plot_with_image(data: &[f64]) -> (PlotWidget, ItemHandle) {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut plot = PlotWidget::new(&rs, 0);
    let pixels: Vec<f32> = data.iter().map(|&v| v as f32).collect();
    let spec = ImageSpec::scalar(W as u32, H as u32, &pixels, Colormap::viridis(0.0, 100.0));
    let handle = plot.add_image_spec(spec);
    plot.set_active_image(Some(handle));
    (plot, handle)
}

/// The active image's retained pixels.
fn retained_pixels(plot: &PlotWidget) -> Vec<f64> {
    plot.get_image_pixels_raw().expect("retained image data")
}

/// The reference: one direct filter pass over the pristine data.
fn direct_filter(data: &[f64], k: usize) -> Vec<f64> {
    median_filter_2d(data, W, H, k, k, false)
}

#[test]
fn repeated_apply_refilters_the_original_not_the_result() {
    let original = hot_pixel_data();
    let (mut plot, _handle) = plot_with_image(&original);

    // Sanity: the compounded and direct width-5 results actually differ,
    // otherwise this test cannot discriminate.
    let compounded = direct_filter(&direct_filter(&original, 3), 5);
    assert_ne!(compounded, direct_filter(&original, 5));

    // Apply width 3 then width 5: silx shows medfilt5(orig).
    assert!(plot.apply_median_filter(3, false));
    assert_eq!(retained_pixels(&plot), direct_filter(&original, 3));
    assert!(plot.apply_median_filter(5, false));
    assert_eq!(
        retained_pixels(&plot),
        direct_filter(&original, 5),
        "second Apply must refilter the ORIGINAL, not compound on width 3"
    );
    // And back down to 3 — still from the original.
    assert!(plot.apply_median_filter(3, false));
    assert_eq!(retained_pixels(&plot), direct_filter(&original, 3));
}

#[test]
fn colormap_only_reupload_keeps_the_capture() {
    // silx colormap edits don't re-add the image, so `_originalImage`
    // survives an autoscale between two kernel changes.
    let original = hot_pixel_data();
    let (mut plot, _handle) = plot_with_image(&original);

    assert!(plot.apply_median_filter(3, false));
    plot.autoscale_active_image()
        .expect("autoscale re-uploads with the same pixels");
    assert!(plot.apply_median_filter(5, false));
    assert_eq!(
        retained_pixels(&plot),
        direct_filter(&original, 5),
        "an autoscale between Applies must not clear the original"
    );
}

#[test]
fn replacing_the_pixels_recaptures() {
    // A real data replacement is silx's `sigActiveImageChanged`: the next
    // Apply captures (and filters) the NEW image.
    let original = hot_pixel_data();
    let (mut plot, handle) = plot_with_image(&original);
    assert!(plot.apply_median_filter(3, false));

    let mut replacement: Vec<f64> = (0..W * H).map(|i| (i % 5) as f64).collect();
    replacement[7] = 40.0;
    let pixels: Vec<f32> = replacement.iter().map(|&v| v as f32).collect();
    let spec = ImageSpec::scalar(W as u32, H as u32, &pixels, Colormap::viridis(0.0, 40.0));
    assert!(plot.update_image_spec(handle, spec));

    assert!(plot.apply_median_filter(3, false));
    assert_eq!(
        retained_pixels(&plot),
        direct_filter(&replacement, 3),
        "after a pixel replacement the filter must work from the new data"
    );
}

#[test]
fn filtered_image_is_none_until_a_filter_is_applied() {
    // silx `MedianFilterAction.getFilteredImage` (medfilt.py:110).
    let original = hot_pixel_data();
    let (mut plot, _handle) = plot_with_image(&original);
    assert!(plot.median_filtered_image().is_none());

    assert!(plot.apply_median_filter(3, false));
    let expected: Vec<f64> = direct_filter(&original, 3);
    assert_eq!(plot.median_filtered_image(), Some(expected.as_slice()));

    assert!(plot.apply_median_filter(5, false));
    let expected: Vec<f64> = direct_filter(&original, 5);
    assert_eq!(plot.median_filtered_image(), Some(expected.as_slice()));
}

/// silx `MedianFilterDialog` has a "filter width:" spinbox and a
/// "conditional" checkbox and no Apply button: every option change refilters
/// the original (medfilt.py `_updateFilter`).
#[test]
fn dialog_applies_on_every_option_change_without_an_apply_button() {
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable;
    use rsplot::{MedianFilterParams, Plot2D};

    let original = hot_pixel_data();
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut plot = Plot2D::new(&rs, 0);
    let pixels: Vec<f32> = original.iter().map(|&v| v as f32).collect();
    let spec = ImageSpec::scalar(W as u32, H as u32, &pixels, Colormap::viridis(0.0, 100.0));
    let handle = plot.add_image_spec(spec);
    plot.set_active_image(Some(handle));
    let mut harness = Harness::new_ui_state(
        |ui, state: &mut (Plot2D, MedianFilterParams)| {
            let (plot, params) = state;
            plot.show_median_filter(ui, params);
        },
        (plot, MedianFilterParams::default()),
    );
    harness.run();
    assert!(harness.query_by_label("filter width:").is_some());
    assert!(harness.query_by_label("Apply").is_none());

    harness.get_by_label("conditional").click();
    harness.run();
    assert_eq!(
        retained_pixels(&harness.state().0),
        median_filter_2d(&original, W, H, 1, 1, true),
        "ticking conditional refilters the original at once"
    );
}

/// silx `MedianFilterDialog` under Fusion, in Noto Sans 9 pt (12 px), is a
/// 227×48 row: an 11 px margin and 6 px spacing round the "filter width:"
/// label (11,11, 65×26), the spin box (82,11, 41×26) and the "conditional"
/// check box (129,13). Skipped where Noto Sans is not installed.
#[test]
fn the_median_filter_row_sits_where_silx_puts_it() {
    use egui_kittest::kittest::Queryable;
    let Ok(bytes) = std::fs::read("/usr/share/fonts/truetype/noto/NotoSans-Regular.ttf") else {
        return;
    };
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let plot = rsplot::Plot2D::new(&rs, 0);
    let mut h =
        egui_kittest::Harness::builder()
            .with_size(egui::vec2(227.0, 48.0))
            .with_pixels_per_point(1.0)
            .renderer(egui_kittest::wgpu::WgpuTestRenderer::from_render_state(rs))
            .build_ui_state(
                |ui,
                 (p, params, origin): &mut (
                    rsplot::Plot2D,
                    rsplot::MedianFilterParams,
                    egui::Pos2,
                )| {
                    *origin = ui.max_rect().min;
                    p.show_median_filter(ui, params);
                },
                (
                    plot,
                    rsplot::MedianFilterParams::default(),
                    egui::Pos2::ZERO,
                ),
            );
    let mut fonts = egui::FontDefinitions::default();
    fonts
        .font_data
        .insert("noto".into(), egui::FontData::from_owned(bytes).into());
    fonts
        .families
        .entry(egui::FontFamily::Proportional)
        .or_default()
        .insert(0, "noto".into());
    h.ctx.set_fonts(fonts);
    h.ctx.all_styles_mut(|s| {
        for (ts, f) in s.text_styles.iter_mut() {
            if matches!(ts, egui::TextStyle::Body | egui::TextStyle::Button) {
                f.size = 12.0;
            }
        }
    });
    h.run();
    h.run();
    let origin = h.state().2.to_vec2();
    let rect = |n: egui_kittest::Node<'_>| n.rect().translate(-origin);
    let cap = rect(h.get_by_role_and_label(egui::accesskit::Role::Label, "filter width:"));
    let check = rect(h.get_by_label("conditional"));
    eprintln!(
        "cap {cap:?} spin {:?} check {check:?}",
        rect(h.get_by_role(egui::accesskit::Role::SpinButton))
    );
    assert_eq!(
        (cap.min.x, cap.width(), cap.center().y),
        (11.0, 65.0, 24.0),
        "label"
    );
    assert_eq!((check.min.x, check.center().y), (129.0, 24.0), "check box");
}
