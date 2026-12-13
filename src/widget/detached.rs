//! Shared helper for showing widget panels as detachable native OS windows.
//!
//! egui's [`egui::Window`] is an *area* clamped to the host window's screen
//! rect, so it can never be dragged outside the application window. To let a
//! tool panel live anywhere on the desktop — like silx's separate
//! `QWidget`/dock tool windows — it must be its own egui *viewport* (a real OS
//! window on native multi-viewport backends). This module centralises that
//! machinery so every detachable tool window (ROI manager, colormap dialog,
//! limits, fit, rename, analysis-result dialogs) behaves identically, reusing
//! the placement maths the original [`super::profile_window::ProfileWindow`]
//! pioneered.
//!
//! On backends without multi-viewport support (Wayland, Android, web) egui
//! transparently falls back to an embedded in-app window (see
//! [`egui::Context::embed_viewports`]); the placement maths is then skipped
//! because the window position is not exposed.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Weak};

use egui::{Pos2, Vec2};

/// Signals read back from a viewport after its frame, so the caller can react
/// to the user closing or moving the window.
#[derive(Default)]
pub struct ViewportSignals {
    /// The OS window's close button (or a platform close request) was hit.
    pub close_requested: bool,
    /// Current outer top-left of the window, in monitor points. `None` on
    /// backends that do not report it (e.g. the embedded fallback).
    pub live_pos: Option<Pos2>,
    /// Current inner size of the window, in points. `None` like
    /// [`Self::live_pos`].
    pub live_size: Option<Vec2>,
}

impl ViewportSignals {
    fn read(ctx: &egui::Context, class: egui::ViewportClass) -> Self {
        // An embedded window runs in the host's viewport: its rects are the
        // host window's.
        let own = class != egui::ViewportClass::EmbeddedWindow;
        ctx.input(|i| {
            let vp = i.viewport();
            Self {
                close_requested: vp.close_requested(),
                live_pos: vp.outer_rect.filter(|_| own).map(|r| r.min),
                live_size: vp.inner_rect.filter(|_| own).map(|r| r.size()),
            }
        })
    }
}

/// Show `add_contents` in its own native OS window (a separate egui viewport)
/// titled `title`, sized `size`, optionally placed at `position`. Returns the
/// [`ViewportSignals`] observed this frame.
///
/// The viewport callback hands `add_contents` a ready `&mut Ui` (egui has
/// already opened the window's root area), so callers render straight into it —
/// no [`egui::CentralPanel`] wrapper is needed. Use this directly for transient
/// dialogs that keep no persistent placement state; persistent tool windows
/// should drive it through [`DetachedWindow`] to also remember their position.
pub fn show_detached(
    ctx: &egui::Context,
    id: egui::Id,
    title: &str,
    size: Vec2,
    position: Option<Pos2>,
    add_contents: impl FnMut(&mut egui::Ui),
) -> ViewportSignals {
    show_window(ctx, id, (title, size, position), None, add_contents)
}

/// [`show_detached`] for a dialog run as `QDialog::exec`: from the next frame,
/// while `modal` is the top of the stack, no other window takes input.
pub(crate) fn show_modal_detached(
    ctx: &egui::Context,
    modal: ModalId,
    id: egui::Id,
    title: &str,
    size: Vec2,
    position: Option<Pos2>,
    add_contents: impl FnMut(&mut egui::Ui),
) -> ViewportSignals {
    show_window(ctx, id, (title, size, position), Some(modal), add_contents)
}

fn show_window(
    ctx: &egui::Context,
    id: egui::Id,
    (title, size, position): (&str, Vec2, Option<Pos2>),
    modal: Option<ModalId>,
    mut add_contents: impl FnMut(&mut egui::Ui),
) -> ViewportSignals {
    let viewport_id = egui::ViewportId::from_hash_of(id);
    let mut builder = egui::ViewportBuilder::default()
        .with_title(title)
        .with_inner_size(size);
    if let Some(pos) = position {
        builder = builder.with_position(pos);
    }

    let mut signals = ViewportSignals::default();
    ctx.show_viewport_immediate(viewport_id, builder, |ui, class| {
        crate::widget::palette::qwidget_defaults(ui);
        let embedded = class == egui::ViewportClass::EmbeddedWindow;
        if let Some(modal) = &modal {
            // An embedded dialog shares its viewport: its layer sets it apart.
            let layer = embedded.then(|| ui.layer_id());
            modal.show(ui.ctx(), layer);
        }
        add_contents(ui);
        signals = ViewportSignals::read(ui.ctx(), class);
    });
    block_under_modal(ctx);
    signals
}

/// A dialog's place in Qt's application modal stack: above every dialog opened
/// before it, on the stack of each context that draws it, until the handle drops.
#[derive(Debug)]
pub(crate) struct Modal(Arc<u64>);

/// Names an open [`Modal`] to the pass drawing it, which borrows the dialog
/// holding the handle. Naming one that has dropped does nothing.
#[derive(Clone, Debug)]
pub(crate) struct ModalId(Weak<u64>);

/// Where a pass drew a dialog.
#[derive(Clone, Copy)]
struct Shown {
    /// The dialog's place in opening order.
    order: u64,
    viewport: egui::ViewportId,
    /// The dialog's layer, when its viewport holds other widgets too.
    layer: Option<egui::LayerId>,
}

/// The dialogs drawn in one frame, in opening order.
type Drawn = BTreeMap<u64, (ModalId, Shown)>;

/// The newest of `drawn` still open.
fn top<'a>(drawn: impl DoubleEndedIterator<Item = &'a (ModalId, Shown)>) -> Option<Shown> {
    let mut open = drawn.rev().filter(|(id, _)| id.0.strong_count() > 0);
    open.next().map(|&(_, shown)| shown)
}

/// A context's modal stack. Input is routed once a frame, as the root viewport's
/// frame starts, by the dialogs drawn since the one before started.
#[derive(Clone, Default)]
struct ContextModals {
    /// The dialogs drawn in the frame before this one.
    last: Drawn,
    /// The dialogs drawn since this frame started.
    drawn: Drawn,
    /// The dialog this frame's input is for.
    routed: Option<Shown>,
    /// Whether the frame before this one was routed to another.
    new_owner: bool,
}

impl ContextModals {
    fn start_frame(&mut self) {
        self.last = std::mem::take(&mut self.drawn);
        let routed = top(self.last.values());
        self.new_owner = routed.map(|d| d.order) != self.routed.map(|d| d.order);
        self.routed = routed;
    }

    /// The dialog the next frame's input is for, as far as this one has drawn:
    /// the shields laid now are the ones its clicks meet.
    fn coming(&self) -> Option<Shown> {
        let tops = [top(self.last.values()), top(self.drawn.values())];
        tops.into_iter().flatten().max_by_key(|d| d.order)
    }
}

impl Modal {
    /// Open a dialog. It takes input from the frame after the one first drawing
    /// it.
    pub(crate) fn open() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        Self(Arc::new(NEXT.fetch_add(1, Ordering::Relaxed)))
    }

    pub(crate) fn id(&self) -> ModalId {
        ModalId(Arc::downgrade(&self.0))
    }
}

impl ModalId {
    /// Put the dialog, drawn by this pass, on the context's stack.
    fn show(&self, ctx: &egui::Context, layer: Option<egui::LayerId>) {
        let Some(order) = self.0.upgrade() else {
            return;
        };
        ctx.add_plugin(ModalGate);
        let shown = Shown {
            order: *order,
            viewport: ctx.viewport_id(),
            layer,
        };
        context_modals(ctx, |own| {
            own.drawn.insert(shown.order, (self.clone(), shown));
        });
    }
}

fn context_modals<R>(ctx: &egui::Context, with: impl FnOnce(&mut ContextModals) -> R) -> R {
    ctx.data_mut(|d| with(d.get_temp_mut_or_default(egui::Id::NULL)))
}

/// The dialog this frame's input is for.
fn routed(ctx: &egui::Context) -> Option<Shown> {
    context_modals(ctx, |own| own.routed)
}

/// Qt's application modality between viewports: while a dialog is modal, no
/// viewport but its own is handed user input, whoever shows it and however it
/// reads its input.
struct ModalGate;

impl egui::Plugin for ModalGate {
    fn debug_name(&self) -> &'static str {
        "rsplot::ModalGate"
    }

    // An immediate viewport's focus can be reached only inside its pass, which
    // egui's contract has `run_ui` drive.
    fn on_begin_pass(&mut self, ui: &mut egui::Ui) {
        release_focus_under_modal(ui.ctx());
    }

    fn input_hook(&mut self, ctx: &egui::Context, input: &mut egui::RawInput) {
        let viewport = input.viewport_id;
        // A frame's further passes keep the routing of its first.
        if viewport == egui::ViewportId::ROOT && ctx.output(|o| o.num_completed_passes) == 0 {
            context_modals(ctx, ContextModals::start_frame);
        }
        let (routed, new_owner) = context_modals(ctx, |own| (own.routed, own.new_owner));
        // egui's focus here is the outermost viewport's of the last pass, which
        // is the root's for a host that cannot run `on_begin_pass`.
        if viewport == egui::ViewportId::ROOT {
            release_focus_under_modal(ctx);
        }
        let Some(dialog) = routed else {
            return;
        };
        if dialog.viewport == viewport {
            // egui moves focus by Tab among the widgets of its modal layer and
            // above, and a new owner's is not that layer yet.
            if new_owner && dialog.layer.is_some() {
                let tab = |e: &egui::Event| {
                    matches!(
                        e,
                        egui::Event::Key {
                            key: egui::Key::Tab,
                            pressed: true,
                            ..
                        }
                    )
                };
                input.events.retain(|event| !tab(event));
            }
            return;
        }
        // What ends a press made before the dialog still arrives.
        input.events.retain(|event| !starts_input(event));
        // Once: an event in every pass would repaint for ever.
        let released = input
            .events
            .iter()
            .any(|e| matches!(e, egui::Event::PointerButton { .. }));
        if released || ctx.input_for(viewport, |i| i.pointer.latest_pos().is_some()) {
            input.events.push(egui::Event::PointerGone);
        }
        input.hovered_files.clear();
        input.dropped_files.clear();
        if let Some(info) = input.viewports.get_mut(&viewport)
            && info.close_requested()
        {
            info.events.retain(|e| *e != egui::ViewportEvent::Close);
            // The backend has read the request already.
            ctx.send_viewport_cmd_to(viewport, egui::ViewportCommand::CancelClose);
        }
    }
}

/// Whether `event` is the user acting on a window, other than letting go of a
/// key or button.
fn starts_input(event: &egui::Event) -> bool {
    use egui::Event;
    match event {
        Event::Key { pressed, .. } | Event::PointerButton { pressed, .. } => *pressed,
        Event::Copy
        | Event::Cut
        | Event::Paste(_)
        | Event::Text(_)
        | Event::Ime(_)
        | Event::PointerMoved(_)
        | Event::MouseMoved(_)
        | Event::Zoom(_)
        | Event::Rotate(_)
        | Event::Touch { .. }
        | Event::MouseWheel { .. }
        | Event::AccessKitActionRequest(_) => true,
        _ => false,
    }
}

/// Whether a modal dialog keeps this frame's input from `ui`. Another viewport
/// is handed none ([`ModalGate`]); widgets sharing the dialog's are behind a
/// shield, which whatever reads input without a widget's response or focus has to
/// ask about here.
pub(crate) fn blocked_by_modal(ui: &egui::Ui) -> bool {
    routed(ui.ctx()).is_some_and(|dialog| {
        dialog.viewport != ui.ctx().viewport_id()
            || dialog.layer.is_some_and(|l| l != ui.layer_id())
    })
}

/// `QDialog::exec` for a dialog drawn as the [`egui::Window`] `window`: to be
/// called on each pass showing it.
pub(crate) fn exec_message_box(ctx: &egui::Context, modal: ModalId, window: &egui::Response) {
    modal.show(ctx, Some(window.layer_id));
    block_under_modal(ctx);
}

/// Lay a shield over the current viewport's widgets, below the modal dialog
/// among them. egui applies it from the next pass.
fn block_under_modal(ctx: &egui::Context) {
    let here = ctx.viewport_id();
    let coming = context_modals(ctx, |own| own.coming()).filter(|d| d.viewport == here);
    let Some((order, Some(dialog))) = coming.map(|d| (d.order, d.layer)) else {
        return;
    };
    // A shield of the dialog's own: egui keeps the order of two shields raised in
    // one pass, which would leave an older dialog's above a reopened one.
    let id = egui::Id::unique(("rsplot_modal_shield", order));
    let shield = egui::LayerId::new(egui::Order::Middle, id);
    // One area a pass, however many windows ask.
    let pass = ctx.cumulative_pass_nr();
    if ctx.data_mut(|d| d.get_temp::<u64>(id)) != Some(pass) {
        ctx.data_mut(|d| d.insert_temp(id, pass));
        let screen = ctx.content_rect();
        // egui's modal layer only holds keyboard focus back; clicks need a
        // widget over what is underneath.
        egui::Area::new(id).fixed_pos(screen.min).show(ctx, |ui| {
            ui.allocate_exact_size(screen.size(), egui::Sense::click_and_drag());
        });
    }
    ctx.set_sublayer(shield, dialog);
    ctx.move_to_top(shield);
    ctx.memory_mut(|m| m.set_modal_layer(shield));
}

/// Take keyboard focus from a widget under the dialog this frame's input is for.
/// The shields cannot: egui refuses a new one the modal layer while an older
/// dialog's, laid earlier in the same pass, holds it.
fn release_focus_under_modal(ctx: &egui::Context) {
    let here = ctx.viewport_id();
    let routed = routed(ctx).filter(|d| d.viewport == here);
    let focused = ctx.memory(|m| m.focused());
    let (Some(dialog), Some(id)) = (routed.and_then(|d| d.layer), focused) else {
        return;
    };
    let Some(layer) = ctx.read_response(id).map(|r| r.layer_id) else {
        return;
    };
    // The dialog's layer and those above it, its popups among them.
    let kept = ctx.memory(|m| {
        let mut upward = m.layer_ids().skip_while(|&l| l != dialog);
        upward.any(|l| l == layer)
    });
    if !kept {
        ctx.memory_mut(|m| m.surrender_focus(id));
    }
}

/// A detachable native OS window with remembered geometry, for persistent
/// tool panels (ROI manager, colormap, limits, fit). Owns only the windowing
/// state; the panel widget keeps its own `open` flag and renders its own
/// content via [`show_detached`].
pub struct DetachedWindow {
    id: egui::Id,
    initial_size: Vec2,
    /// The size the current open session started at.
    size: Vec2,
    /// The current open session; stale once a pass goes by without the window.
    session: Option<Session>,
    /// Last observed geometry, restored by the next open, as silx
    /// `PlotToolAction._previousGeometry` (actions/PlotToolAction.py:82-97).
    remembered_pos: Option<Pos2>,
    remembered_size: Option<Vec2>,
}

/// One stretch of consecutive host passes showing the window, which is how long
/// egui keeps its OS window alive.
struct Session {
    /// Computed once when the window opens and then left untouched so the user
    /// can freely drag it (an unchanged position or size is never re-issued).
    placement: Option<Pos2>,
    last_pass: u64,
    /// Whether the geometry the window reports is the one to remember: not once
    /// another has been set for the next open.
    records: bool,
}

impl DetachedWindow {
    /// Create a detachable window with a stable viewport id and initial size.
    pub fn new(id: egui::Id, size: Vec2) -> Self {
        Self {
            id,
            initial_size: size,
            size,
            session: None,
            remembered_pos: None,
            remembered_size: None,
        }
    }

    /// The stable viewport-seed id.
    pub fn id(&self) -> egui::Id {
        self.id
    }

    /// The size to open the window at, in points: the initial one, or the one
    /// the user left it at. Settled for the open session by
    /// [`Self::position`].
    pub fn size(&self) -> Vec2 {
        self.size
    }

    /// The geometry the next open takes, as the outer top-left position and the
    /// inner size, in points: the one set, else the one the window was last seen
    /// with. `None` while no position is known.
    pub fn remembered_geometry(&self) -> Option<egui::Rect> {
        Some(egui::Rect::from_min_size(
            self.remembered_pos?,
            self.remembered_size?,
        ))
    }

    /// Set the geometry the next open takes, as silx `ProfileManager` hands a
    /// closed profile window's to the next one (tools/profile/manager.py:773-780,
    /// :1036-1039). `None` opens it at the initial size beside the main window.
    /// A window that is open stays where it is.
    pub fn set_remembered_geometry(&mut self, geometry: Option<egui::Rect>) {
        self.remembered_pos = geometry.map(|g| g.min);
        self.remembered_size = geometry.map(|g| g.size());
        if let Some(session) = &mut self.session {
            session.records = false;
        }
    }

    /// Position for this open session, to be asked on every pass the window is
    /// shown. A session starts by restoring the geometry the user left the
    /// window with, else placing it beside the main window. Returns `None` when
    /// the host cannot report geometry (no explicit position is then set, and
    /// the OS/egui chooses the placement).
    pub fn position(&mut self, ctx: &egui::Context) -> Option<Pos2> {
        let pass = ctx.cumulative_pass_nr();
        let open = self.session.take().filter(|s| pass <= s.last_pass + 1);
        let (placement, records) = match open {
            Some(s) => {
                let placement = s.placement.or_else(|| beside_main_window(ctx, self.size));
                (placement, s.records)
            }
            None => {
                self.size = self.remembered_size.unwrap_or(self.initial_size);
                let placement = self
                    .remembered_pos
                    .or_else(|| beside_main_window(ctx, self.size));
                (placement, true)
            }
        };
        self.session = Some(Session {
            placement,
            last_pass: pass,
            records,
        });
        placement
    }

    /// Fold the per-frame viewport signals back into this window's state and
    /// the owning panel's `open` flag: remember the moved or resized geometry;
    /// on close, clear `open` and end the session.
    pub fn apply_signals(&mut self, signals: &ViewportSignals, open: &mut bool) {
        if self.session.as_ref().is_none_or(|s| s.records) {
            self.remembered_pos = signals.live_pos.or(self.remembered_pos);
            self.remembered_size = signals.live_size.or(self.remembered_size);
        }
        if signals.close_requested {
            *open = false;
            self.session = None;
        }
    }
}

/// Compute where to first place a detached window so it sits beside the main
/// window instead of covering it, mirroring silx
/// `ProfileManager.initProfileWindow` (tools/profile/manager.py:1030-1055):
/// prefer the right of the main window, else the left, else whichever side of
/// the screen has more room; vertically centre on the main window.
///
/// Returns `None` when the host cannot report the window/monitor geometry
/// (e.g. Wayland/Android), in which case no explicit position is set.
pub(crate) fn beside_main_window(ctx: &egui::Context, size: Vec2) -> Option<Pos2> {
    let (win, monitor) = ctx.input(|i| {
        let vp = i.viewport();
        (vp.outer_rect, vp.monitor_size)
    });
    // Both are in egui points, in monitor space (monitor origin at 0,0).
    Some(placement_beside(win?, monitor?, size, 5.0))
}

/// Pure placement maths behind [`beside_main_window`], split out so the
/// silx-parity boundaries can be unit-tested without an egui context.
///
/// `win` is the main window's outer rect and `monitor_size` the monitor size,
/// both in egui points / monitor space (origin at 0,0). Returns the top-left
/// the detached window should take so it sits beside `win` without covering it.
pub(crate) fn placement_beside(
    win: egui::Rect,
    monitor_size: Vec2,
    size: Vec2,
    margin: f32,
) -> Pos2 {
    let profile_w = size.x;

    let space_left = win.left(); // screen-left .. window-left
    let space_right = monitor_size.x - win.right(); // window-right .. screen-right

    // Vertically centre the detached window on the main window.
    let top = win.top() + (win.height() - size.y) / 2.0;

    let left = if profile_w < space_right {
        // Place it to the right of the main window.
        win.right() + margin
    } else if profile_w < space_left {
        // Place it to the left of the main window.
        (win.left() - profile_w - margin).max(0.0)
    } else if space_left > space_right {
        // Not enough room either side: push it to whichever has more.
        0.0
    } else {
        monitor_size.x - profile_w
    };

    egui::pos2(left, top)
}

#[cfg(test)]
mod tests {
    use super::placement_beside;
    use crate::widget::print_dialog::escape_rejects;
    use egui::{Rect, pos2, vec2};

    fn escape(pressed: bool) -> egui::Event {
        egui::Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }
    }

    fn press(pos: egui::Pos2, pressed: bool) -> egui::Event {
        egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        }
    }

    const MARGIN: f32 = 5.0;
    const SIZE: egui::Vec2 = vec2(200.0, 100.0);

    fn approx(a: f32, b: f32) {
        assert!((a - b).abs() < 1e-4, "expected {b}, got {a}");
    }

    /// `QDialog::exec` is application modal: no key, wheel or close request
    /// reaches the root window or one this module does not show, while a modal
    /// native dialog is up.
    #[test]
    fn a_modal_window_keeps_raw_input_from_every_other_viewport() {
        let events = Other::default();
        let ctx = native_viewports(events.clone());
        let dialog = super::Modal::open();
        let input = || vec![escape(true), egui::Event::Text("a".into()), escape(false)];
        let pass = |modal: bool| {
            *events.0.borrow_mut() = input();
            let root = egui::ViewportInfo {
                events: vec![egui::ViewportEvent::Close],
                ..Default::default()
            };
            let raw = egui::RawInput {
                viewports: std::iter::once((egui::ViewportId::ROOT, root)).collect(),
                events: input(),
                ..Default::default()
            };
            // What a reader of the root and of the other window sees: the
            // presses, and a close request.
            let seen = |ctx: &egui::Context| {
                ctx.input(|i| {
                    let text = i.events.iter().any(|e| matches!(e, egui::Event::Text(_)));
                    let escape = i.key_pressed(egui::Key::Escape);
                    (escape, text, i.viewport().close_requested())
                })
            };
            let (mut root, mut other) = (None, None);
            let mut run = ctx.run_ui(raw, |ui| {
                root = Some(seen(ui.ctx()));
                if modal {
                    let id = egui::Id::unique("dialog");
                    let modal = dialog.id();
                    super::show_modal_detached(ui.ctx(), modal, id, "Dialog", SIZE, None, |_| {});
                }
                let builder = egui::ViewportBuilder::default().with_title("Other");
                let id = egui::ViewportId::from_hash_of("other");
                ui.ctx().show_viewport_immediate(id, builder, |ui, _| {
                    other = Some(seen(ui.ctx()));
                });
            });
            run.textures_delta.clear();
            let commands = &run.viewport_output[&egui::ViewportId::ROOT].commands;
            let cancelled = commands.contains(&egui::ViewportCommand::CancelClose);
            (root.unwrap(), other.unwrap(), cancelled)
        };
        let all = (true, true, true);
        let none = (false, false, false);
        pass(true);
        assert_eq!(pass(true), (none, none, true));
        // The frame no longer drawing the dialog is still routed to it.
        pass(false);
        assert_eq!(pass(false), (all, all, false));
    }

    /// Events for the next frame of a native viewport; the one titled `Other` is
    /// also asked to close.
    #[derive(Clone, Default)]
    struct Other(std::rc::Rc<std::cell::RefCell<Vec<egui::Event>>>);

    /// A context running immediate viewports as eframe does, feeding `other` its
    /// queued events and a close request.
    fn native_viewports(other: Other) -> egui::Context {
        let ctx = egui::Context::default();
        ctx.set_embed_viewports(false);
        egui::Context::set_immediate_viewport_renderer(move |ctx, mut viewport| {
            let id = viewport.ids.this;
            let is_other = viewport.builder.title.as_deref() == Some("Other");
            let close = vec![egui::ViewportEvent::Close];
            let info = egui::ViewportInfo {
                events: if is_other { close } else { Vec::new() },
                ..Default::default()
            };
            let input = egui::RawInput {
                viewport_id: id,
                viewports: std::iter::once((id, info)).collect(),
                events: other.0.take(),
                ..Default::default()
            };
            let mut run = ctx.run_ui(input, |ui| (viewport.viewport_ui_cb)(ui));
            run.textures_delta.clear();
        });
        ctx
    }

    /// `QDialog::exec` is application modal: a modal native window keeps another
    /// window's widgets, and its close button, from input until it is gone.
    #[test]
    fn a_modal_window_blocks_the_other_viewports() {
        let events = Other::default();
        let ctx = native_viewports(events.clone());
        let mut button = Rect::NOTHING;
        let dialog = super::Modal::open();
        let mut pass = |modal: bool, input: Vec<egui::Event>| {
            *events.0.borrow_mut() = input;
            let (mut clicked, mut close) = (false, false);
            let mut run = ctx.run_ui(Default::default(), |ui| {
                if modal {
                    let id = egui::Id::unique("dialog");
                    let modal = dialog.id();
                    super::show_modal_detached(ui.ctx(), modal, id, "Dialog", SIZE, None, |_| {});
                }
                let id = egui::Id::unique("other");
                let signals = super::show_detached(ui.ctx(), id, "Other", SIZE, None, |ui| {
                    let response = ui.button("press");
                    button = response.rect;
                    clicked |= response.clicked();
                });
                close = signals.close_requested;
            });
            run.textures_delta.clear();
            (clicked, close, button.center())
        };
        for modal in [true, false] {
            // The shield, and its end, take a pass each to show.
            let at = (0..3).map(|_| pass(modal, Vec::new()).2).last().unwrap();
            pass(modal, vec![egui::Event::PointerMoved(at)]);
            pass(modal, vec![press(at, true)]);
            let (clicked, close, _) = pass(modal, vec![press(at, false)]);
            assert_eq!((clicked, close), (!modal, !modal), "modal {modal}");
        }
    }

    /// What two open dialogs, each asking for Escape and holding a button, saw
    /// in a pass.
    #[derive(Clone, Copy, Default, PartialEq, Debug)]
    struct Seen {
        escape: [bool; 2],
        clicked: [bool; 2],
    }

    /// Qt stacks application modal dialogs: the one opened last takes Escape and
    /// the clicks, whichever is drawn first, and the one beneath takes neither
    /// until it is on its own again.
    #[test]
    fn only_the_dialog_opened_last_takes_input() {
        for upper_first in [false, true] {
            let ctx = egui::Context::default();
            let mut rects = [Rect::NOTHING; 2];
            let mut dialogs: [Option<super::Modal>; 2] = [None, None];
            let mut pass = |open: [bool; 2], events: Vec<egui::Event>| {
                let mut seen = Seen::default();
                for (k, dialog) in dialogs.iter_mut().enumerate() {
                    if open[k] {
                        dialog.get_or_insert_with(super::Modal::open);
                    } else {
                        *dialog = None;
                    }
                }
                let raw = egui::RawInput {
                    events,
                    ..Default::default()
                };
                ctx.run_ui(raw, |ui| {
                    let order = if upper_first { [1, 0] } else { [0, 1] };
                    for k in order.into_iter().filter(|&k| open[k]) {
                        let window = egui::Window::new(["Lower", "Upper"][k])
                            .fixed_pos(pos2(20.0 + 200.0 * k as f32, 20.0))
                            .show(ui.ctx(), |ui| {
                                seen.escape[k] = escape_rejects(ui);
                                let button = ui.button("press");
                                rects[k] = button.rect;
                                seen.clicked[k] = button.clicked();
                            })
                            .expect("an open window");
                        let modal = dialogs[k].as_ref().expect("an open dialog").id();
                        super::exec_message_box(ui.ctx(), modal, &window.response);
                    }
                })
                .textures_delta
                .clear();
                (seen, rects.map(|r| r.center()))
            };
            let settle = |pass: &mut dyn FnMut([bool; 2], Vec<egui::Event>) -> _, open| {
                (0..3).map(|_| pass(open, Vec::new())).last().unwrap()
            };
            settle(&mut pass, [true, false]);
            let (_, at): (Seen, [egui::Pos2; 2]) = settle(&mut pass, [true, true]);
            for (open, top) in [([true, true], 1), ([true, false], 0)] {
                settle(&mut pass, open);
                let expected = [top == 0, top == 1];
                let (seen, _) = pass(open, vec![escape(true)]);
                assert_eq!(seen.escape, expected, "upper first {upper_first}");
                pass(open, vec![escape(false)]);
                for k in (0..2).filter(|&k| open[k]) {
                    pass(open, vec![egui::Event::PointerMoved(at[k])]);
                    pass(open, vec![press(at[k], true)]);
                    let (seen, _) = pass(open, vec![press(at[k], false)]);
                    let mut clicked = [false; 2];
                    clicked[k] = k == top;
                    assert_eq!(seen.clicked, clicked, "{k}, upper first {upper_first}");
                }
            }
        }
    }

    /// The same between two native windows: the modal one takes its own Escape,
    /// and of two the one opened last does.
    #[test]
    fn only_the_native_dialog_opened_last_takes_escape() {
        let events = Other::default();
        let ctx = native_viewports(events.clone());
        let mut dialogs: [Option<super::Modal>; 2] = [None, None];
        for (open, expected) in [
            ([false, true], [false, true]),
            ([true, false], [true, false]),
            ([true, true], [false, true]),
            ([true, false], [true, false]),
        ] {
            for (k, dialog) in dialogs.iter_mut().enumerate() {
                if open[k] {
                    dialog.get_or_insert_with(super::Modal::open);
                } else {
                    *dialog = None;
                }
            }
            let pass = |key: bool| {
                let mut seen = [false; 2];
                ctx.run_ui(Default::default(), |ui| {
                    for k in (0..2).filter(|&k| open[k]) {
                        // Whichever window is asked for Escape is handed it.
                        events
                            .0
                            .replace(key.then(|| escape(true)).into_iter().collect());
                        let (id, title) = [("lower", "Lower"), ("upper", "Other")][k];
                        let id = egui::Id::unique(id);
                        let modal = dialogs[k].as_ref().expect("an open dialog").id();
                        super::show_modal_detached(ui.ctx(), modal, id, title, SIZE, None, |ui| {
                            seen[k] = escape_rejects(ui);
                        });
                    }
                })
                .textures_delta
                .clear();
                seen
            };
            for _ in 0..3 {
                pass(false);
            }
            assert_eq!(pass(true), expected, "{open:?}");
        }
    }

    /// One pass drawing `lower`, with a focused text field, and then `upper`:
    /// whether `lower` saw Escape.
    fn pass_over(
        ctx: &egui::Context,
        text: &mut String,
        lower: &super::Modal,
        upper: Option<&super::Modal>,
        events: Vec<egui::Event>,
    ) -> bool {
        pass_over_hosted(Host::RunUi, ctx, text, lower, upper, events)
    }

    /// How a host drives egui's passes.
    #[derive(Clone, Copy, Debug)]
    enum Host {
        RunUi,
        BeginEndPass,
    }

    fn pass_over_hosted(
        host: Host,
        ctx: &egui::Context,
        text: &mut String,
        lower: &super::Modal,
        upper: Option<&super::Modal>,
        events: Vec<egui::Event>,
    ) -> bool {
        let raw = egui::RawInput {
            events,
            ..Default::default()
        };
        let mut seen = false;
        let mut windows = |ctx: &egui::Context| {
            let window = egui::Window::new("Lower")
                .show(ctx, |ui| {
                    seen = escape_rejects(ui);
                    let field = ui.text_edit_singleline(text);
                    if upper.is_none() {
                        field.request_focus();
                    }
                })
                .expect("an open window");
            super::exec_message_box(ctx, lower.id(), &window.response);
            if let Some(upper) = upper {
                let window = egui::Window::new("Upper")
                    .show(ctx, |ui| ui.label("upper"))
                    .expect("an open window");
                super::exec_message_box(ctx, upper.id(), &window.response);
            }
        };
        let mut output = match host {
            Host::RunUi => ctx.run_ui(raw, |ui| windows(ui.ctx())),
            Host::BeginEndPass => {
                ctx.begin_pass(raw);
                windows(ctx);
                ctx.end_pass()
            }
        };
        output.textures_delta.clear();
        seen
    }

    /// A context in which `lower` has been up for some passes.
    fn settled(text: &mut String, lower: &super::Modal) -> egui::Context {
        settled_hosted(Host::RunUi, text, lower)
    }

    fn settled_hosted(host: Host, text: &mut String, lower: &super::Modal) -> egui::Context {
        let ctx = egui::Context::default();
        let pass =
            |text: &mut String, events| pass_over_hosted(host, &ctx, text, lower, None, events);
        for _ in 0..3 {
            pass(text, Vec::new());
        }
        assert!(pass(text, vec![escape(true)]));
        pass(text, vec![escape(false)]);
        ctx
    }

    /// Escape pressed in one pass, and its release in the next: whether `lower`
    /// saw it.
    fn lower_takes_escape(
        ctx: &egui::Context,
        text: &mut String,
        lower: &super::Modal,
        upper: Option<&super::Modal>,
    ) -> bool {
        let seen = pass_over(ctx, text, lower, upper, vec![escape(true)]);
        pass_over(ctx, text, lower, upper, vec![escape(false)]);
        seen
    }

    /// The opening frame's input is the frame-start owner's: a new dialog takes
    /// over from the frame after the one first drawing it.
    #[test]
    fn a_dialog_takes_input_from_the_frame_after_it_is_drawn() {
        for (host, typed) in HOSTED {
            let mut text = String::new();
            let lower = super::Modal::open();
            let ctx = settled_hosted(host, &mut text, &lower);
            let upper = super::Modal::open();
            let event = || match typed {
                true => egui::Event::Text("a".into()),
                false => escape(true),
            };
            for (frame, takes) in [true, false].into_iter().enumerate() {
                let before = text.clone();
                let events = vec![event()];
                let seen = pass_over_hosted(host, &ctx, &mut text, &lower, Some(&upper), events);
                let got = if typed { text != before } else { seen };
                assert_eq!(got, takes, "{host:?}, typed {typed}, frame {frame}");
            }
        }
    }

    const HOSTED: [(Host, bool); 4] = [
        (Host::RunUi, false),
        (Host::RunUi, true),
        (Host::BeginEndPass, false),
        (Host::BeginEndPass, true),
    ];

    /// Tab cannot move keyboard focus under a dialog, in the first frame it takes
    /// input either: egui still gives that frame's modal layer to the one below.
    #[test]
    fn tab_does_not_reach_under_a_new_dialog() {
        let tab = egui::Event::Key {
            key: egui::Key::Tab,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        for host in [Host::RunUi, Host::BeginEndPass] {
            let mut text = String::new();
            let lower = super::Modal::open();
            let ctx = settled_hosted(host, &mut text, &lower);
            let upper = super::Modal::open();
            let mut pass = |events| {
                pass_over_hosted(host, &ctx, &mut text, &lower, Some(&upper), events);
                ctx.memory(|m| m.focused())
            };
            pass(Vec::new());
            for frame in 1..4 {
                let focused = pass(vec![tab.clone()]);
                let layer = focused.and_then(|id| ctx.read_response(id));
                let under = layer.is_some_and(|r| r.layer_id.id == egui::Id::unique("Lower"));
                assert!(!under, "{host:?}, frame {frame}");
            }
        }
    }

    /// A frame's further passes are routed as its first.
    #[test]
    fn a_discarded_pass_keeps_the_frame_routing() {
        let mut text = String::new();
        let lower = super::Modal::open();
        let ctx = settled(&mut text, &lower);
        let upper = super::Modal::open();
        let raw = egui::RawInput::default();
        let mut seen = Vec::new();
        ctx.run_ui(raw, |ui| {
            for (title, modal) in [("Lower", &lower), ("Upper", &upper)] {
                let window = egui::Window::new(title)
                    .show(ui.ctx(), |ui| {
                        if title == "Lower" {
                            seen.push(super::blocked_by_modal(ui));
                        }
                    })
                    .expect("an open window");
                super::exec_message_box(ui.ctx(), modal.id(), &window.response);
            }
            if ui.ctx().current_pass_index() == 0 {
                ui.ctx().request_discard("test");
            }
        })
        .textures_delta
        .clear();
        assert_eq!(seen, [false, false]);
    }

    /// The closing frame's input is still the closing dialog's, though it is gone
    /// before the one below is drawn.
    #[test]
    fn a_dialog_keeps_input_to_the_end_of_the_frame_closing_it() {
        let mut text = String::new();
        let lower = super::Modal::open();
        let ctx = settled(&mut text, &lower);
        let mut upper = Some(super::Modal::open());
        for _ in 0..2 {
            pass_over(&ctx, &mut text, &lower, upper.as_ref(), Vec::new());
        }
        let raw = egui::RawInput {
            events: vec![escape(true)],
            ..Default::default()
        };
        let mut seen = None;
        ctx.run_ui(raw, |ui| {
            let window = egui::Window::new("Upper")
                .show(ui.ctx(), |ui| escape_rejects(ui))
                .expect("an open window");
            let dialog = upper.take().expect("an open dialog");
            super::exec_message_box(ui.ctx(), dialog.id(), &window.response);
            let closed = window.inner == Some(true);
            drop(dialog);
            egui::Window::new("Lower").show(ui.ctx(), |ui| {
                seen = Some((closed, super::blocked_by_modal(ui)));
            });
        })
        .textures_delta
        .clear();
        assert_eq!(seen, Some((true, true)));
        pass_over(&ctx, &mut text, &lower, None, vec![escape(false)]);
        assert!(lower_takes_escape(&ctx, &mut text, &lower, None));
    }

    /// Of two dialogs first drawn in one frame the one opened last is on top,
    /// whichever is drawn first.
    #[test]
    fn dialogs_first_drawn_together_stack_in_opening_order() {
        for upper_first in [false, true] {
            let ctx = egui::Context::default();
            let dialogs = [super::Modal::open(), super::Modal::open()];
            let pass = |events: Vec<egui::Event>| {
                let raw = egui::RawInput {
                    events,
                    ..Default::default()
                };
                let mut seen = [false; 2];
                ctx.run_ui(raw, |ui| {
                    for k in if upper_first { [1, 0] } else { [0, 1] } {
                        let window = egui::Window::new(["Lower", "Upper"][k])
                            .show(ui.ctx(), |ui| seen[k] = escape_rejects(ui))
                            .expect("an open window");
                        super::exec_message_box(ui.ctx(), dialogs[k].id(), &window.response);
                    }
                })
                .textures_delta
                .clear();
                seen
            };
            pass(Vec::new());
            assert_eq!(pass(vec![escape(true)]), [false, true], "{upper_first}");
        }
    }

    /// A dialog leaves the stack as its handle drops, drawn or not.
    #[test]
    fn a_dialog_dropped_without_closing_leaves_the_stack() {
        for drawn in [false, true] {
            let mut text = String::new();
            let lower = super::Modal::open();
            let ctx = settled(&mut text, &lower);
            let upper = super::Modal::open();
            if drawn {
                for _ in 0..2 {
                    pass_over(&ctx, &mut text, &lower, Some(&upper), Vec::new());
                }
                assert!(!lower_takes_escape(&ctx, &mut text, &lower, Some(&upper)));
            }
            drop(upper);
            assert!(
                lower_takes_escape(&ctx, &mut text, &lower, None),
                "drawn {drawn}"
            );
        }
    }

    /// A dialog no frame draws blocks nothing, whether it never was drawn or its
    /// owner has left the screen.
    #[test]
    fn a_dialog_that_is_not_drawn_blocks_nothing() {
        let mut text = String::new();
        let lower = super::Modal::open();
        let ctx = settled(&mut text, &lower);
        let hidden = super::Modal::open();
        assert!(lower_takes_escape(&ctx, &mut text, &lower, None));
        pass_over(&ctx, &mut text, &lower, Some(&hidden), Vec::new());
        // The frame no longer drawing it is routed by the one that did.
        assert!(!lower_takes_escape(&ctx, &mut text, &lower, None));
        assert!(lower_takes_escape(&ctx, &mut text, &lower, None));
    }

    /// A dialog drawn in one context is not on another's stack.
    #[test]
    fn each_context_stacks_the_dialogs_it_draws() {
        let (mut text, mut other_text) = (String::new(), String::new());
        let lower = super::Modal::open();
        let ctx = settled(&mut text, &lower);
        let other = super::Modal::open();
        let other_ctx = settled(&mut other_text, &other);
        assert!(lower_takes_escape(&ctx, &mut text, &lower, None));
        assert!(lower_takes_escape(
            &other_ctx,
            &mut other_text,
            &other,
            None
        ));
    }

    #[test]
    fn a_detached_window_label_is_not_selectable() {
        let ctx = egui::Context::default();
        let mut sense = None;
        ctx.run_ui(Default::default(), |ui| {
            let id = egui::Id::unique("detached");
            super::show_detached(ui.ctx(), id, "t", vec2(200.0, 100.0), None, |ui| {
                sense = Some(ui.label("text").sense);
            });
            assert!(ui.style().interaction.selectable_labels, "the host's style");
        })
        .textures_delta
        .clear();
        let sense = sense.expect("the window's contents ran");
        assert!(!sense.senses_click() && !sense.senses_drag(), "{sense:?}");
    }

    /// One host pass showing `win`, its OS window reporting `live`.
    fn show(
        ctx: &egui::Context,
        win: &mut super::DetachedWindow,
        live: (egui::Pos2, egui::Vec2),
        close_requested: bool,
    ) -> (Option<egui::Pos2>, egui::Vec2) {
        let mut shown = None;
        ctx.run_ui(Default::default(), |ui| {
            shown = Some((win.position(ui.ctx()), win.size()));
            let signals = super::ViewportSignals {
                close_requested,
                live_pos: Some(live.0),
                live_size: Some(live.1),
            };
            win.apply_signals(&signals, &mut true);
        })
        .textures_delta
        .clear();
        shown.expect("the pass ran")
    }

    #[test]
    fn a_reopened_window_takes_the_geometry_it_was_left_with() {
        let initial = (None, vec2(200.0, 100.0));
        let left = (pos2(40.0, 50.0), vec2(640.0, 480.0));
        let restored = (Some(left.0), left.1);
        for close_requested in [true, false] {
            let ctx = egui::Context::default();
            let mut win = super::DetachedWindow::new(egui::Id::unique("w"), initial.1);
            assert_eq!(show(&ctx, &mut win, left, false), initial);
            assert_eq!(show(&ctx, &mut win, left, close_requested), initial);
            if !close_requested {
                // The owner closed it: a pass goes by without the window.
                ctx.run_ui(Default::default(), |_| {})
                    .textures_delta
                    .clear();
            }
            assert_eq!(show(&ctx, &mut win, left, false), restored);
        }
    }

    /// silx `ProfileManager` hands a closed profile window's geometry to the next
    /// one (tools/profile/manager.py:773-780, :1036-1039).
    #[test]
    fn a_seeded_geometry_is_taken_by_the_next_open() {
        let initial = (None, vec2(200.0, 100.0));
        let left = (pos2(40.0, 50.0), vec2(640.0, 480.0));
        let seed = Rect::from_min_size(pos2(70.0, 80.0), vec2(320.0, 240.0));
        let seeded = (Some(seed.min), seed.size());
        let ctx = egui::Context::default();

        let mut win = super::DetachedWindow::new(egui::Id::unique("w"), initial.1);
        assert_eq!(win.remembered_geometry(), None);
        win.set_remembered_geometry(Some(seed));
        assert_eq!(win.remembered_geometry(), Some(seed));
        assert_eq!(show(&ctx, &mut win, left, false), seeded);
        assert_eq!(
            win.remembered_geometry(),
            Some(Rect::from_min_size(left.0, left.1))
        );

        // Seeded while open: what the open window goes on reporting is not the
        // next open's geometry.
        win.set_remembered_geometry(Some(seed));
        show(&ctx, &mut win, left, true);
        assert_eq!(win.remembered_geometry(), Some(seed));
        assert_eq!(show(&ctx, &mut win, left, true), seeded);

        win.set_remembered_geometry(None);
        assert_eq!(win.remembered_geometry(), None);
        assert_eq!(show(&ctx, &mut win, left, false), initial);
    }

    #[test]
    fn places_to_the_right_when_it_fits() {
        // Main window 100..600 on a 1200-wide monitor: 600 pt free on the right.
        let win = Rect::from_min_max(pos2(100.0, 0.0), pos2(600.0, 400.0));
        let p = placement_beside(win, vec2(1200.0, 800.0), vec2(420.0, 320.0), MARGIN);
        approx(p.x, 605.0); // win.right() + margin
        approx(p.y, 40.0); // (400 - 320) / 2
    }

    #[test]
    fn places_to_the_left_when_right_is_too_tight() {
        // Right edge near the monitor edge (20 pt free); 600 pt free on the left.
        let win = Rect::from_min_max(pos2(600.0, 0.0), pos2(1180.0, 400.0));
        let p = placement_beside(win, vec2(1200.0, 800.0), vec2(420.0, 320.0), MARGIN);
        approx(p.x, 175.0); // win.left() - profile_w - margin
    }

    #[test]
    fn left_placement_clamps_to_screen_edge() {
        // Just enough left space to choose the left branch but it would go < 0.
        let win = Rect::from_min_max(pos2(422.0, 0.0), pos2(900.0, 400.0));
        let p = placement_beside(win, vec2(1000.0, 500.0), vec2(420.0, 320.0), MARGIN);
        approx(p.x, 0.0); // max(0, 422 - 420 - 5)
    }

    #[test]
    fn overflow_both_sides_picks_the_roomier_edge() {
        // Detached window wider than either gap. More room on the left -> hug left edge.
        let win = Rect::from_min_max(pos2(300.0, 0.0), pos2(900.0, 400.0));
        let p = placement_beside(win, vec2(1000.0, 500.0), vec2(420.0, 320.0), MARGIN);
        approx(p.x, 0.0);

        // More room on the right -> hug the right edge (monitor.x - profile_w).
        let win = Rect::from_min_max(pos2(80.0, 0.0), pos2(400.0, 400.0));
        let p = placement_beside(win, vec2(1000.0, 500.0), vec2(700.0, 320.0), MARGIN);
        approx(p.x, 300.0); // 1000 - 700
    }
}
