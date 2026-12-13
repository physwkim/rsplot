// AUTO-GENERATED from sample.adl by adl2rsdm -- do not edit by hand.

use rsdm::Engine;
use rsdm::Channel;
use rsdm::widgets::*;
use rsplot::egui::{self, Color32};

/// RsDM screen generated from `sample.adl`.
pub struct Screen {
    _engine: Engine,
    alarm2: Channel,
    w3: RsdmLabel,
    w4: RsdmLineEdit,
    w5: RsdmPushButton,
    w6: RsdmEnumComboBox,
    w7: RsdmSlider,
    w8: RsdmByteIndicator,
    w9: RsdmScaleIndicator,
    w10: RsdmDrawing,
    gate11: Channel,
    w12: RsdmDrawing,
    w13: RsdmDrawing,
    w14: RsdmImage,
    w15: RsdmTimePlot,
    w16: RsdmWaveformPlot,
    w17: RsdmFrame,
    w18: RsdmLabel,
}

impl Screen {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let rs = cc.wgpu_render_state.as_ref().expect("adl2rsdm: a wgpu render state is required");
        rsplot::install(rs);
        Self::new_in(&cc.egui_ctx, Some(rs), Vec::new())
    }

    /// Build the screen on an existing egui context (the related-display child
    /// path). `macros` is this display instance's macro table (MEDM
    /// `performMacroSubstitutions`).
    pub fn new_in(
        ctx: &egui::Context,
        render_state: Option<&rsplot::egui_wgpu::RenderState>,
        _macros: Vec<(String, String)>,
    ) -> Self {
        let rs = render_state.expect("adl2rsdm: this screen needs a wgpu render state for its plots");
        // This instance's block of rsplot PlotIds (unique per instance, so
        // related-display children never collide on GPU plot resources).
        let __plot_base = next_plot_ids(2);
        let engine = Engine::new();
        engine.attach_repaint(ctx.clone());
        let alarm2 = engine
            .connect("ca://DMM1:status")
            .expect("adl2rsdm: connect alarm-colour source ca://DMM1:status");
        let w3 = RsdmLabel::new(&engine, "ca://DMM1:readback")
            .expect("adl2rsdm: connect ca://DMM1:readback (text update)")
            .with_border_mode(BorderMode::DisconnectedOnly)
            .with_precision(3);
        let w4 = RsdmLineEdit::new(&engine, "ca://DMM1:setpoint")
            .expect("adl2rsdm: connect ca://DMM1:setpoint")
            .with_border_mode(BorderMode::DisconnectedOnly)
            .with_alignment(TextAlign::Center);
        let w5 = RsdmPushButton::new(&engine, "ca://DMM1:go", "Start", "1")
            .expect("adl2rsdm: connect ca://DMM1:go (message button)")
            .with_border_mode(BorderMode::DisconnectedOnly)
            .with_release_value("0");
        let w6 = RsdmEnumComboBox::new(&engine, "ca://DMM1:mode")
            .expect("adl2rsdm: connect ca://DMM1:mode (menu)")
            .with_border_mode(BorderMode::DisconnectedOnly)
            .with_alignment(TextAlign::Center);
        let w7 = RsdmSlider::new(&engine, "ca://DMM1:level")
            .expect("adl2rsdm: connect ca://DMM1:level (valuator)")
            .with_border_mode(BorderMode::DisconnectedOnly)
            .with_alarm_sensitive_content(false)
            .with_limits(0.0, 100.0)
            .with_precision(2);
        let w8 = RsdmByteIndicator::new(&engine, "ca://DMM1:bits")
            .expect("adl2rsdm: connect ca://DMM1:bits (byte)")
            .with_border_mode(BorderMode::DisconnectedOnly)
            .with_num_bits(8)
            .with_show_labels(false)
            .with_orientation(Orientation::Horizontal);
        let w9 = RsdmScaleIndicator::new(&engine, "ca://DMM1:fill")
            .expect("adl2rsdm: connect ca://DMM1:fill (scale indicator)")
            .with_border_mode(BorderMode::DisconnectedOnly)
            .with_bar_indicator(true);
        let w10 = RsdmDrawing::new(&engine, "ca://DMM1:show_box", DrawingShape::Rectangle)
            .expect("adl2rsdm: connect ca://DMM1:show_box (drawing)")
            .with_fill(Color32::TRANSPARENT)
            .with_border(Color32::from_rgb(192, 192, 192), 2.0)
            .with_alarm_sensitive_border(true)
            .with_alarm_palette(AlarmPalette::Medm)
            .with_size(egui::Vec2::new(180.0, 120.0));
        let gate11 = engine
            .connect("calc://adl2rsdm_vis_149?dialect=medm&expr=A#0&A=ca://DMM1:show_box&update=A")
            .expect("adl2rsdm: connect visibility gate calc://adl2rsdm_vis_149?dialect=medm&expr=A#0&A=ca://DMM1:show_box&update=A");
        let w12 = RsdmDrawing::new(&engine, "loc://adl2rsdm_shape_0", DrawingShape::Ellipse)
            .expect("adl2rsdm: connect loc://adl2rsdm_shape_0 (drawing)")
            .with_fill(Color32::from_rgb(255, 0, 0))
            .with_size(egui::Vec2::new(60.0, 60.0))
            .with_placeholder_channel();
        let w13 = RsdmDrawing::new(&engine, "loc://adl2rsdm_shape_1", DrawingShape::Arc { begin_deg: 0.0, span_deg: 90.0 })
            .expect("adl2rsdm: connect loc://adl2rsdm_shape_1 (arc)")
            .with_fill(Color32::from_rgb(0, 255, 0))
            .with_size(egui::Vec2::new(60.0, 60.0))
            .with_placeholder_channel();
        let w14 = RsdmImage::new("logo.gif")
            .with_size(egui::Vec2::new(80.0, 24.0));
        let mut w15 = RsdmTimePlot::new(rs, __plot_base).with_time_span(60.0).with_title("Readback Trend").with_x_label("Time (s)").with_y_label("Volts").with_axis_color(Color32::from_rgb(0, 0, 0)).with_background_color(Color32::from_rgb(255, 255, 255));
        w15.add_channel(&engine, "ca://DMM1:readback", Color32::from_rgb(0, 0, 255), "DMM1:readback").expect("adl2rsdm: add strip-chart curve DMM1:readback");
        let mut w16 = RsdmWaveformPlot::new(rs, __plot_base + 1).with_title("Waveform").with_x_label("Index").with_y_label("Counts").with_x_range(0.0, 100.0).with_y_range(-5.0, 5.0).with_axis_color(Color32::from_rgb(0, 0, 0)).with_background_color(Color32::from_rgb(255, 255, 255));
        w16.add_xy_channel(&engine, "ca://DMM1:ywave", Some("ca://DMM1:xwave"), Color32::from_rgb(255, 0, 0), "curve 1").expect("adl2rsdm: add waveform curve 1");
        let w17 = RsdmFrame::new(&engine, "loc://adl2rsdm_frame_2")
            .expect("adl2rsdm: connect loc://adl2rsdm_frame_2 (composite)")
            .with_placeholder_channel();
        let w18 = RsdmLabel::new(&engine, "ca://DMM1:status")
            .expect("adl2rsdm: connect ca://DMM1:status (text update)")
            .with_border_mode(BorderMode::DisconnectedOnly);
        Self { _engine: engine, alarm2, w3, w4, w5, w6, w7, w8, w9, w10, gate11, w12, w13, w14, w15, w16, w17, w18 }
    }

    pub fn ui(&mut self, ui: &mut egui::Ui) {
        // Back-to-front: decoration (Background) -> monitor (Middle) -> control
        // (Foreground), so controls are never occluded or click-stolen.
        let Self { _engine: _, alarm2, w3, w4, w5, w6, w7, w8, w9, w10, gate11, w12, w13, w14, w15, w16, w17, w18 } = self;
        let __origin = ui.max_rect().min;
        place(ui, __origin, egui::Order::Background, egui::Id::unique(18446744073709551615u64), 0.0, 0.0, 400.0, 500.0, |ui| {
            let __sbg = ui.max_rect();
            ui.painter().rect_filled(__sbg, egui::CornerRadius::ZERO, Color32::from_rgb(192, 192, 192));
        });
        place(ui, __origin, egui::Order::Background, egui::Id::unique(0u64), 10.0, 10.0, 200.0, 20.0, |ui| {
            {
                ui.style_mut().override_font_id = Some(egui::FontId::proportional(12.0));
                let __font = ui.style().override_font_id.clone().unwrap_or_else(|| egui::TextStyle::Body.resolve(ui.style()));
                let __row = ui.fonts_mut(|f| f.row_height(&__font));
                ui.add_space(((ui.available_height() - __row) / 2.0).max(0.0));
                ui.label(egui::RichText::new("Sample Panel DMM1:").color(Color32::from_rgb(0, 0, 0)));
            }
        });
        place(ui, __origin, egui::Order::Background, egui::Id::unique(1u64), 10.0, 475.0, 180.0, 18.0, |ui| {
            {
                ui.style_mut().override_font_id = Some(egui::FontId::proportional(11.0));
                let __c = alarm2.read(|s| severity_color_medm(s.effective_severity()));
                let __font = ui.style().override_font_id.clone().unwrap_or_else(|| egui::TextStyle::Body.resolve(ui.style()));
                let __row = ui.fonts_mut(|f| f.row_height(&__font));
                ui.add_space(((ui.available_height() - __row) / 2.0).max(0.0));
                ui.label(egui::RichText::new("STATUS").color(__c));
            }
        });
        if gate11.read(|s| s.value.as_ref().and_then(|v| v.as_f64())).is_some_and(|v| v != 0.0) {
            place(ui, __origin, egui::Order::Background, egui::Id::unique(10u64), 210.0, 10.0, 180.0, 120.0, |ui| {
                ui.with_layout(egui::Layout::centered_and_justified(egui::Direction::LeftToRight), |ui| {
                    let spacing = ui.spacing_mut();
                    spacing.interact_size = egui::Vec2::ZERO;
                    spacing.button_padding = egui::Vec2::ZERO;
                    let _ = w10.show(ui);
                });
            });
        }
        place(ui, __origin, egui::Order::Background, egui::Id::unique(12u64), 210.0, 140.0, 60.0, 60.0, |ui| {
            ui.with_layout(egui::Layout::centered_and_justified(egui::Direction::LeftToRight), |ui| {
                let spacing = ui.spacing_mut();
                spacing.interact_size = egui::Vec2::ZERO;
                spacing.button_padding = egui::Vec2::ZERO;
                let _ = w12.show(ui);
            });
        });
        place(ui, __origin, egui::Order::Background, egui::Id::unique(13u64), 290.0, 140.0, 60.0, 60.0, |ui| {
            ui.with_layout(egui::Layout::centered_and_justified(egui::Direction::LeftToRight), |ui| {
                let spacing = ui.spacing_mut();
                spacing.interact_size = egui::Vec2::ZERO;
                spacing.button_padding = egui::Vec2::ZERO;
                let _ = w13.show(ui);
            });
        });
        place(ui, __origin, egui::Order::Background, egui::Id::unique(14u64), 210.0, 210.0, 80.0, 24.0, |ui| {
            ui.with_layout(egui::Layout::centered_and_justified(egui::Direction::LeftToRight), |ui| {
                let spacing = ui.spacing_mut();
                spacing.interact_size = egui::Vec2::ZERO;
                spacing.button_padding = egui::Vec2::ZERO;
                let _ = w14.show(ui);
            });
        });
        place(ui, __origin, egui::Order::Middle, egui::Id::unique(3u64), 10.0, 40.0, 120.0, 20.0, |ui| {
            {
                ui.style_mut().override_font_id = Some(egui::FontId::proportional(12.0));
                ui.style_mut().visuals.override_text_color = Some(Color32::from_rgb(255, 255, 255));
                ui.with_layout(egui::Layout::centered_and_justified(egui::Direction::LeftToRight), |ui| {
                    let spacing = ui.spacing_mut();
                    spacing.interact_size = egui::Vec2::ZERO;
                    spacing.button_padding = egui::Vec2::ZERO;
                    let _ = w3.show(ui);
                });
            }
        });
        place(ui, __origin, egui::Order::Middle, egui::Id::unique(8u64), 10.0, 170.0, 120.0, 20.0, |ui| {
            ui.with_layout(egui::Layout::centered_and_justified(egui::Direction::LeftToRight), |ui| {
                let spacing = ui.spacing_mut();
                spacing.interact_size = egui::Vec2::ZERO;
                spacing.button_padding = egui::Vec2::ZERO;
                let _ = w8.show(ui);
            });
        });
        place(ui, __origin, egui::Order::Middle, egui::Id::unique(9u64), 10.0, 200.0, 180.0, 24.0, |ui| {
            ui.with_layout(egui::Layout::centered_and_justified(egui::Direction::LeftToRight), |ui| {
                let spacing = ui.spacing_mut();
                spacing.interact_size = egui::Vec2::ZERO;
                spacing.button_padding = egui::Vec2::ZERO;
                let _ = w9.show(ui);
            });
        });
        place(ui, __origin, egui::Order::Middle, egui::Id::unique(15u64), 10.0, 240.0, 380.0, 110.0, |ui| {
            ui.with_layout(egui::Layout::centered_and_justified(egui::Direction::LeftToRight), |ui| {
                let spacing = ui.spacing_mut();
                spacing.interact_size = egui::Vec2::ZERO;
                spacing.button_padding = egui::Vec2::ZERO;
                let _ = w15.show(ui);
            });
        });
        place(ui, __origin, egui::Order::Middle, egui::Id::unique(16u64), 10.0, 360.0, 380.0, 110.0, |ui| {
            ui.with_layout(egui::Layout::centered_and_justified(egui::Direction::LeftToRight), |ui| {
                let spacing = ui.spacing_mut();
                spacing.interact_size = egui::Vec2::ZERO;
                spacing.button_padding = egui::Vec2::ZERO;
                let _ = w16.show(ui);
            });
        });
        place(ui, __origin, egui::Order::Middle, egui::Id::unique(17u64), 210.0, 210.0, 180.0, 24.0, |ui| {
            let __frame_origin_17 = ui.max_rect().min;
            let _ = w17.show(ui, |ui| {
                place(ui, __frame_origin_17, egui::Order::Middle, egui::Id::unique(18u64), 0.0, 0.0, 180.0, 24.0, |ui| {
                    {
                        ui.style_mut().override_font_id = Some(egui::FontId::proportional(14.0));
                        ui.style_mut().visuals.override_text_color = Some(Color32::from_rgb(255, 255, 255));
                        ui.with_layout(egui::Layout::centered_and_justified(egui::Direction::LeftToRight), |ui| {
                            let spacing = ui.spacing_mut();
                            spacing.interact_size = egui::Vec2::ZERO;
                            spacing.button_padding = egui::Vec2::ZERO;
                            let _ = w18.show(ui);
                        });
                    }
                });
            });
        });
        place(ui, __origin, egui::Order::Foreground, egui::Id::unique(4u64), 10.0, 70.0, 120.0, 20.0, |ui| {
            {
                ui.style_mut().override_font_id = Some(egui::FontId::proportional(12.0));
                ui.with_layout(egui::Layout::centered_and_justified(egui::Direction::LeftToRight), |ui| {
                    let spacing = ui.spacing_mut();
                    spacing.interact_size = egui::Vec2::ZERO;
                    spacing.button_padding = egui::Vec2::ZERO;
                    let _ = w4.show(ui);
                });
            }
        });
        place(ui, __origin, egui::Order::Foreground, egui::Id::unique(5u64), 10.0, 100.0, 80.0, 24.0, |ui| {
            {
                ui.style_mut().override_font_id = Some(egui::FontId::proportional(14.0));
                let __bg = ui.max_rect();
                ui.painter().rect_filled(__bg, egui::CornerRadius::ZERO, Color32::from_rgb(192, 192, 192));
                let __v = &mut ui.style_mut().visuals;
                __v.widgets.inactive.weak_bg_fill = Color32::from_rgb(192, 192, 192);
                __v.widgets.hovered.weak_bg_fill = Color32::from_rgb(192, 192, 192);
                __v.widgets.active.weak_bg_fill = Color32::from_rgb(192, 192, 192);
                __v.widgets.open.weak_bg_fill = Color32::from_rgb(192, 192, 192);
                __v.text_edit_bg_color = Some(Color32::from_rgb(192, 192, 192));
                __v.override_text_color = Some(Color32::from_rgb(0, 0, 0));
                ui.with_layout(egui::Layout::centered_and_justified(egui::Direction::LeftToRight), |ui| {
                    let spacing = ui.spacing_mut();
                    spacing.interact_size = egui::Vec2::ZERO;
                    spacing.button_padding = egui::Vec2::ZERO;
                    let _ = w5.show(ui);
                });
            }
        });
        place(ui, __origin, egui::Order::Foreground, egui::Id::unique(6u64), 100.0, 100.0, 100.0, 24.0, |ui| {
            {
                ui.style_mut().override_font_id = Some(egui::FontId::proportional(14.0));
                ui.with_layout(egui::Layout::centered_and_justified(egui::Direction::LeftToRight), |ui| {
                    let spacing = ui.spacing_mut();
                    spacing.interact_size = egui::Vec2::ZERO;
                    spacing.button_padding = egui::Vec2::ZERO;
                    let _ = w6.show(ui);
                });
            }
        });
        place(ui, __origin, egui::Order::Foreground, egui::Id::unique(7u64), 10.0, 140.0, 180.0, 24.0, |ui| {
            ui.with_layout(egui::Layout::centered_and_justified(egui::Direction::LeftToRight), |ui| {
                let spacing = ui.spacing_mut();
                spacing.interact_size = egui::Vec2::ZERO;
                spacing.button_padding = egui::Vec2::ZERO;
                let _ = w7.show(ui);
            });
        });
    }
}

/// Place `add` at an absolute MEDM position inside its own `egui::Area`.
/// `origin` is the container's outer top-left (the screen origin, or a frame's
/// pre-inset origin), so a frame's `BORDER_INSET` never shifts its children. The
/// Area's `order` is the z-layer, so decoration (`Background`) renders and takes
/// input below controls (`Foreground`) regardless of call order. The Area id is
/// salted with the host `ui.scope_id()` so two screen instances sharing one viewport
/// (related-display children on an embedded fallback backend) keep distinct
/// Area state.
#[allow(clippy::too_many_arguments)]
fn place(
    ui: &mut egui::Ui,
    origin: egui::Pos2,
    order: egui::Order,
    id: egui::Id,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    add: impl FnOnce(&mut egui::Ui),
) {
    let rect = egui::Rect::from_min_size(origin + egui::vec2(x, y), egui::vec2(w, h));
    egui::Area::new(ui.scope_id().with(id))
        .order(order)
        .fixed_pos(rect.min)
        .constrain(false)
        .show(ui.ctx(), |ui| {
            ui.set_clip_rect(rect);
            ui.set_max_size(rect.size());
            add(ui);
        });
}

/// Allocate a contiguous block of `count` rsplot `PlotId`s, unique across every
/// screen instance built from this generated file (related-display children
/// included) -- rsplot keys per-plot GPU resources by `PlotId`, so two
/// instances must never share one. (Two *separately generated* files compiled
/// into one app each start at 0 and can still collide; convert such screens
/// together through one root instead.)
fn next_plot_ids(count: u64) -> u64 {
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    SEQ.fetch_add(count, std::sync::atomic::Ordering::Relaxed)
}
