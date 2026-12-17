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
    // Qt draws no grip: `QDialog::sizeGripEnabled` is off by default and only
    // setSizeGripEnabled() creates the `QSizeGrip` (qdialog.cpp:1042-1056).
    // Edge resizing stays, through `resize_grab_radius_*`.
    v.resize_corner_size = 0.0;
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

/// egui's dark colours with the non-colour settings of [`fusion_visuals`]:
/// the palette of a plot whose background is dark, on a light host.
pub fn fusion_dark_visuals() -> Visuals {
    fusion_dark_of(Visuals::dark())
}

fn fusion_dark_of(mut v: Visuals) -> Visuals {
    v.text_options.font_hinting = false;
    v.resize_corner_size = 0.0;
    v
}

/// The background a plot with no colours set takes from the theme of
/// `visuals`: silx's white on a light theme, the panel's own grey on a dark
/// one. A row with no plot to ask (a dock, a standalone readout or tool bar)
/// takes the palette of this too, so inside a plot's row it keeps that row's
/// palette and on its own it follows the host theme.
pub fn theme_background(visuals: &Visuals) -> Color32 {
    if visuals.dark_mode {
        visuals.panel_fill
    } else {
        Color32::WHITE
    }
}

/// The palette a plot's own rows are drawn in, chosen by the plot's
/// background: [`fusion_visuals`] on a light one; on a dark one (luma below
/// half, ITU-R BT.601 weights) the colours of a dark `host`, so the rows read
/// as one with the window, or [`fusion_dark_visuals`] on a light host.
pub fn plot_visuals(background: Color32, host: &Visuals) -> Visuals {
    let [r, g, b, _] = background.to_array();
    let luma = 299 * u32::from(r) + 587 * u32::from(g) + 114 * u32::from(b);
    if luma >= 128 * 1000 {
        fusion_visuals()
    } else if host.dark_mode {
        fusion_dark_of(host.clone())
    } else {
        fusion_dark_visuals()
    }
}

/// Run `add` on the palette the plot's own rows are drawn in (toolbars, the
/// readout bar, control and status rows, docked panels): [`plot_visuals`] of
/// the plot's `background` on the host's palette. Windows opened from `add`
/// keep the host's.
pub(crate) fn with_plot_palette<R>(
    ui: &mut egui::Ui,
    background: Color32,
    add: impl FnOnce(&mut egui::Ui) -> R,
) -> R {
    let base = plot_visuals(background, ui.visuals());
    let plot = if ui.is_enabled() {
        base
    } else {
        fusion_disabled_visuals(&base)
    };
    let host = std::mem::replace(ui.visuals_mut(), plot);
    let out = add(ui);
    *ui.visuals_mut() = host;
    out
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

/// Fusion's disabled `QPalette` group applied to `v`: text 190 and Highlight
/// 145, Base the window grey, outlines unchanged (w5/colormap_dialog.silx.png,
/// the disabled Gamma spin box). On a dark `v` (egui's dark colours, see
/// [`fusion_dark_visuals`]) the text and Highlight are egui's own disabled fade
/// of them, made opaque over the window. Applying it twice changes nothing.
pub fn fusion_disabled_visuals(v: &Visuals) -> Visuals {
    let (text, highlight) = if v.dark_mode {
        let fade = |c: Color32| v.window_fill.lerp_to_gamma(c, v.disabled_alpha);
        (fade(v.text_color()), fade(v.selection.bg_fill))
    } else {
        (Color32::from_gray(190), Color32::from_gray(145))
    };
    let mut d = v.clone();
    d.override_text_color = Some(text);
    d.weak_text_color = Some(text);
    d.extreme_bg_color = v.window_fill;
    d.faint_bg_color = v.window_fill;
    d.disabled_alpha = 1.0;
    d.selection.bg_fill = highlight;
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

    /// A resizable `Window` on `visuals`, run through `frames` of input; its
    /// rect and the line segments painted in its bottom-right 12 px.
    fn window_frames(visuals: Visuals, frames: &[Vec<egui::Event>]) -> (egui::Rect, usize) {
        use crate::test_util::HeadlessRun;
        let ctx = egui::Context::default();
        ctx.set_visuals(visuals);
        let (mut rect, mut lines) = (egui::Rect::NOTHING, 0);
        for events in frames {
            let raw = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(300.0, 200.0),
                )),
                events: events.clone(),
                ..Default::default()
            };
            let out = ctx.run_headless(raw, |ui| {
                let shown = egui::Window::new("w")
                    .fixed_pos(egui::pos2(20.0, 20.0))
                    .default_size(egui::vec2(120.0, 80.0))
                    .resizable(true)
                    .show(ui.ctx(), |ui| {
                        ui.label("contents");
                    });
                rect = shown.unwrap().response.rect;
            });
            let corner = egui::Rect::from_min_max(rect.max - egui::vec2(12.0, 12.0), rect.max);
            fn count(shape: &egui::Shape, corner: egui::Rect) -> usize {
                match shape {
                    egui::Shape::Vec(v) => v.iter().map(|s| count(s, corner)).sum(),
                    egui::Shape::LineSegment { points, .. } => {
                        points.iter().all(|p| corner.expand(1.0).contains(*p)) as usize
                    }
                    _ => 0,
                }
            }
            lines = out.shapes.iter().map(|s| count(&s.shape, corner)).sum();
        }
        (rect, lines)
    }

    /// The resize corner is egui's, not Qt's: Fusion paints none, and the
    /// window still resizes by its right edge.
    #[test]
    fn a_resizable_window_paints_no_corner_and_resizes_by_its_edge() {
        let (_, egui_lines) = window_frames(Visuals::light(), &[vec![], vec![]]);
        assert!(egui_lines > 0, "egui draws its grip: {egui_lines}");
        let (rect, lines) = window_frames(fusion_visuals(), &[vec![], vec![]]);
        assert_eq!(lines, 0, "no grip lines in the corner");
        let grab = egui::pos2(rect.right(), rect.center().y);
        let to = grab + egui::vec2(30.0, 0.0);
        let button = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        let (resized, _) = window_frames(
            fusion_visuals(),
            &[
                vec![],
                vec![],
                vec![egui::Event::PointerMoved(grab)],
                vec![button(grab, true)],
                vec![egui::Event::PointerMoved(to)],
                vec![egui::Event::PointerMoved(to)],
                vec![button(to, false)],
            ],
        );
        assert!(
            resized.width() >= rect.width() + 25.0,
            "{} -> {}",
            rect.width(),
            resized.width()
        );
    }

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

    /// A plot's rows take the palette of its background: dark on a dark one.
    #[test]
    fn a_plot_palette_follows_its_background() {
        let (light, dark) = (Visuals::light(), Visuals::dark());
        assert_eq!(plot_visuals(Color32::WHITE, &dark), fusion_visuals());
        assert_eq!(
            plot_visuals(Color32::from_gray(27), &light),
            fusion_dark_visuals()
        );
        assert_eq!(
            plot_visuals(Color32::from_gray(27), &dark),
            fusion_dark_visuals()
        );
        assert!(fusion_dark_visuals().dark_mode);
    }

    /// A dark plot's disabled rows dim its own text, not the light palette's
    /// 190, which would be brighter than the enabled text.
    #[test]
    fn the_dark_disabled_text_sits_between_the_window_and_the_text() {
        let v = fusion_dark_visuals();
        let d = fusion_disabled_visuals(&v);
        let (window, text, off) = (v.window_fill.r(), v.text_color().r(), d.text_color().r());
        assert!(window < off && off < text, "{window} < {off} < {text}");
        assert_eq!(d.widgets.inactive.fg_stroke.color, d.text_color());
        assert_eq!(d.extreme_bg_color, v.window_fill);
        assert_ne!(d.selection.bg_fill, v.selection.bg_fill);
    }

    #[test]
    fn disabling_twice_is_disabling_once() {
        for v in [fusion_visuals(), fusion_dark_visuals()] {
            let once = fusion_disabled_visuals(&v);
            assert_eq!(fusion_disabled_visuals(&once), once);
        }
    }
}
