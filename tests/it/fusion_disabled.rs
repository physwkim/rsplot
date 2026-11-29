//! Fusion draws a disabled widget with the disabled `QPalette` group (text
//! 190, Base = Window, outline unchanged), not egui's fade.

use egui_kittest::Harness;
use egui_kittest::wgpu::{WgpuTestRenderer, create_render_state, default_wgpu_setup};
use rsplot::egui;
use rsplot::egui_wgpu::RendererOptions;
use rsplot::widget::palette::{FusionEnabled, fusion_visuals};

fn render(enabled: bool) -> (egui::ColorImage, egui::Color32, egui::Color32) {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    let seen = std::rc::Rc::new(std::cell::Cell::new((
        egui::Color32::TRANSPARENT,
        egui::Color32::TRANSPARENT,
    )));
    let out = seen.clone();
    let mut value = 2.5_f64;
    let mut h = Harness::builder()
        .with_size(egui::vec2(120.0, 40.0))
        .with_pixels_per_point(1.0)
        .renderer(WgpuTestRenderer::from_render_state(rs))
        .build_ui(move |ui| {
            ui.ctx().set_visuals(fusion_visuals());
            ui.fusion_enabled_ui(enabled, |ui| {
                // A custom painter reading the visuals, as the rsplot widgets do.
                out.set((ui.visuals().text_color(), ui.visuals().extreme_bg_color));
                ui.add(egui::DragValue::new(&mut value));
            });
        });
    h.step();
    h.step();
    let img = h.render().expect("headless wgpu render");
    let image = egui::ColorImage::from_rgba_unmultiplied(
        [img.width() as usize, img.height() as usize],
        img.as_raw(),
    );
    let (text, base) = seen.get();
    (image, text, base)
}

fn darkest(img: &egui::ColorImage) -> u8 {
    let w = img.width();
    (8..26)
        .flat_map(|y| (8..47).map(move |x| (x, y)))
        .map(|(x, y)| img.pixels[y * w + x].r())
        .min()
        .unwrap()
}

#[test]
fn a_disabled_widget_has_text_190_and_base_239() {
    let (on, on_text, on_base) = render(true);
    let (off, off_text, off_base) = render(false);
    assert_eq!(on_text, egui::Color32::BLACK);
    assert_eq!(on_base, egui::Color32::WHITE);
    assert_eq!(off_text, egui::Color32::from_gray(190));
    assert_eq!(off_base, egui::Color32::from_gray(239));
    // Qt text is unhinted, so its stems are anti-aliased: silx's capture
    // (w5/colormap_dialog.silx.png) has only 36 pure-black pixels.
    assert!(darkest(&on) < 40, "enabled ink {}", darkest(&on));
    // The outline (171) is the darkest thing left once the text is 190.
    assert_eq!(darkest(&off), 171);
    // The field interior is the window grey, not the fade of white.
    let c = off.pixels[off.width() * 20 + 12];
    assert_eq!(c, egui::Color32::from_gray(239), "{c:?}");
}

/// Qt 5 `qfusionstyle.cpp` `standardPalette`: the disabled Highlight is
/// (145,145,145), against the enabled group's own Highlight.
#[test]
fn a_disabled_selection_is_highlight_145() {
    let enabled = fusion_visuals();
    let disabled = rsplot::widget::palette::fusion_disabled_visuals(&enabled);
    assert_eq!(disabled.selection.bg_fill, egui::Color32::from_gray(145));
    assert_ne!(enabled.selection.bg_fill, disabled.selection.bg_fill);
}
