//! Qt Fusion light palette as egui [`Visuals`], the look of silx widgets.

use egui::{Color32, Visuals};

/// The Fusion light palette: Window/Button 239, Base 255, text 0,
/// Highlight (48, 140, 198).
pub fn fusion_visuals() -> Visuals {
    let window = Color32::from_gray(239);
    let text = Color32::BLACK;
    let outline = Color32::from_gray(171);
    let mut v = Visuals::light();
    v.panel_fill = window;
    v.window_fill = window;
    v.faint_bg_color = Color32::from_gray(247);
    v.extreme_bg_color = Color32::WHITE;
    v.override_text_color = None;
    // Qt draws text unhinted: glyph outlines keep their fractional heights.
    v.text_options.font_hinting = false;
    v.weak_text_color = Some(Color32::from_gray(190));
    v.hyperlink_color = Color32::from_rgb(0, 0, 255);
    v.selection.bg_fill = Color32::from_rgb(48, 140, 198);
    v.selection.stroke = egui::Stroke::new(1.0, Color32::WHITE);
    let w = &mut v.widgets;
    w.noninteractive.bg_fill = window;
    w.noninteractive.weak_bg_fill = window;
    w.noninteractive.bg_stroke = egui::Stroke::new(1.0, outline);
    w.noninteractive.fg_stroke = egui::Stroke::new(1.0, text);
    for s in [&mut w.inactive, &mut w.hovered, &mut w.active, &mut w.open] {
        s.weak_bg_fill = window;
        s.bg_fill = window;
        s.bg_stroke = egui::Stroke::new(1.0, outline);
        s.fg_stroke = egui::Stroke::new(1.0, text);
    }
    v
}

/// The `QPalette` roles a Fusion drawing routine reads, taken from `visuals`
/// the one way everywhere: Window is `panel_fill`, Button the inactive
/// widget's `weak_bg_fill` (what [`fusion_visuals`] sets for the push-button
/// face) and Highlight `selection.bg_fill`. A disabled `Ui`
/// ([`fusion_disable`]) carries the disabled group in the same fields.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct QtPalette {
    pub window: Color32,
    pub button: Color32,
    pub highlight: Color32,
}

impl QtPalette {
    /// The roles of `visuals`.
    pub fn of(visuals: &Visuals) -> Self {
        Self {
            window: visuals.panel_fill,
            button: visuals.widgets.inactive.weak_bg_fill,
            highlight: visuals.selection.bg_fill,
        }
    }
}

/// Fusion's disabled `QPalette` group applied to `v`: text 190, Base the
/// window grey, outlines unchanged (w5/colormap_dialog.silx.png, the disabled
/// Gamma spin box).
pub fn fusion_disabled_visuals(v: &Visuals) -> Visuals {
    let text = Color32::from_gray(190);
    let mut d = v.clone();
    d.override_text_color = Some(text);
    d.weak_text_color = Some(text);
    d.extreme_bg_color = v.window_fill;
    d.faint_bg_color = v.window_fill;
    d.disabled_alpha = 1.0;
    d.selection.bg_fill = Color32::from_gray(145);
    let w = &mut d.widgets;
    for s in [
        &mut w.noninteractive,
        &mut w.inactive,
        &mut w.hovered,
        &mut w.active,
        &mut w.open,
    ] {
        s.fg_stroke.color = text;
    }
    d
}

/// Give a widget's `ui` the defaults every `QWidget` starts from, where
/// egui's differ: a `QLabel`'s text cannot be selected, its
/// `textInteractionFlags` being `LinksAccessibleByMouse` (qlabel_p.h:109).
pub(crate) fn qwidget_defaults(ui: &mut egui::Ui) {
    ui.style_mut().interaction.selectable_labels = false;
}

/// Disable `ui` as Fusion does: no interaction, and the disabled palette
/// group instead of egui's fade (`Ui::disable` halves the opacity, which no
/// Qt widget does). Anything drawn in `ui` reads the disabled colours from
/// `ui.visuals()`.
pub fn fusion_disable(ui: &mut egui::Ui) {
    let opacity = ui.opacity();
    ui.disable();
    ui.set_opacity(opacity);
    let disabled = fusion_disabled_visuals(ui.visuals());
    *ui.visuals_mut() = disabled;
}

/// Fusion replacements for `Ui::add_enabled` and `Ui::add_enabled_ui`.
pub trait FusionEnabled {
    /// `Ui::add_enabled_ui` drawing the disabled state as [`fusion_disable`].
    fn fusion_enabled_ui<R>(
        &mut self,
        enabled: bool,
        add_contents: impl FnOnce(&mut egui::Ui) -> R,
    ) -> egui::InnerResponse<R>;

    /// `Ui::add_enabled` drawing the disabled state as [`fusion_disable`].
    fn fusion_enabled(&mut self, enabled: bool, widget: impl egui::Widget) -> egui::Response;
}

impl FusionEnabled for egui::Ui {
    fn fusion_enabled_ui<R>(
        &mut self,
        enabled: bool,
        add_contents: impl FnOnce(&mut egui::Ui) -> R,
    ) -> egui::InnerResponse<R> {
        self.scope(|ui| {
            if !enabled {
                fusion_disable(ui);
            }
            add_contents(ui)
        })
    }

    fn fusion_enabled(&mut self, enabled: bool, widget: impl egui::Widget) -> egui::Response {
        self.fusion_enabled_ui(enabled, |ui| ui.add(widget)).inner
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_qwidget_label_is_not_selectable() {
        let ctx = egui::Context::default();
        ctx.run_ui(Default::default(), |ui| {
            qwidget_defaults(ui);
            let sense = ui.label("text").sense;
            assert!(!sense.senses_click() && !sense.senses_drag(), "{sense:?}");
        })
        .textures_delta
        .clear();
    }

    #[test]
    fn fusion_roles_match_qt_palette() {
        let v = fusion_visuals();
        assert_eq!(v.panel_fill, Color32::from_gray(239));
        assert_eq!(v.window_fill, Color32::from_gray(239));
        assert_eq!(v.extreme_bg_color, Color32::from_gray(255));
        assert_eq!(v.text_color(), Color32::BLACK);
        assert_eq!(v.widgets.noninteractive.fg_stroke.color, Color32::BLACK);
        assert_eq!(v.widgets.inactive.weak_bg_fill, Color32::from_gray(239));
        assert_eq!(v.selection.bg_fill, Color32::from_rgb(48, 140, 198));
        assert_eq!(v.selection.stroke.color, Color32::WHITE);
        // Measured on the silx captures: group-box and button outline 171,
        // disabled text 190.
        assert_eq!(
            v.widgets.noninteractive.bg_stroke.color,
            Color32::from_gray(171)
        );
        assert_eq!(v.widgets.inactive.bg_stroke.color, Color32::from_gray(171));
        assert_eq!(v.weak_text_color(), Color32::from_gray(190));
        assert_eq!(v.hyperlink_color, Color32::from_rgb(0, 0, 255));
    }

    #[test]
    fn qt_palette_reads_window_button_and_highlight_from_the_visuals() {
        let v = fusion_visuals();
        assert_eq!(
            QtPalette::of(&v),
            QtPalette {
                window: Color32::from_gray(239),
                button: Color32::from_gray(239),
                highlight: Color32::from_rgb(48, 140, 198),
            }
        );
        // A caller's styling of the roles shows; styling of other fields does not.
        let mut styled = v.clone();
        styled.panel_fill = Color32::from_gray(100);
        styled.widgets.inactive.weak_bg_fill = Color32::from_gray(60);
        styled.selection.bg_fill = Color32::from_rgb(200, 30, 60);
        styled.widgets.inactive.bg_fill = Color32::RED;
        styled.window_fill = Color32::RED;
        assert_eq!(
            QtPalette::of(&styled),
            QtPalette {
                window: Color32::from_gray(100),
                button: Color32::from_gray(60),
                highlight: Color32::from_rgb(200, 30, 60),
            }
        );
        // The disabled group: the Highlight turns grey 145.
        assert_eq!(
            QtPalette::of(&fusion_disabled_visuals(&v)).highlight,
            Color32::from_gray(145)
        );
    }
}
