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
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::thread::ThreadId;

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

/// [`show_detached`] for a dialog run as `QDialog::exec`: while `modal` is the
/// top of the stack no other window takes input.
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
        if let Some(modal) = modal {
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

/// A dialog's place in Qt's application modal stack: taken when the dialog is
/// opened, above every dialog opened before, and held until the handle drops.
#[derive(Debug)]
pub(crate) struct Modal(ModalId);

/// Names an open [`Modal`] to the pass drawing it, which borrows the dialog
/// holding the handle. Naming one that has dropped does nothing.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub(crate) struct ModalId(u64);

/// The open [`Modal`]s, in opening order. Process-wide, as a dialog opens
/// without a context.
static MODALS: Mutex<BTreeMap<ModalId, Place>> = Mutex::new(BTreeMap::new());

/// Names [`Modal`]s and contexts, from 1.
static NEXT_ID: AtomicU64 = AtomicU64::new(1);

/// Where an open dialog is.
#[derive(Clone, Copy)]
enum Place {
    /// Opened on this thread, drawn nowhere yet.
    Opening(ThreadId),
    Shown(Shown),
}

/// The last pass that drew a dialog.
#[derive(Clone, Copy)]
struct Shown {
    context: u64,
    viewport: egui::ViewportId,
    /// The dialog's layer, when its viewport holds other widgets too.
    layer: Option<egui::LayerId>,
    /// The root viewport's pass.
    pass: u64,
}

/// What a context keeps about the stack.
#[derive(Clone, Default)]
struct ContextModals {
    /// This context's name in [`Shown`]; 0 until it has one.
    context: u64,
    /// The root viewport's pass in which each dialog not drawn yet was first
    /// met.
    opening: BTreeMap<ModalId, u64>,
}

fn modals() -> MutexGuard<'static, BTreeMap<ModalId, Place>> {
    MODALS.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Modal {
    /// Open a dialog: it is on top of the stack from now on.
    pub(crate) fn open() -> Self {
        // Named under the lock, so the names are in opening order.
        let mut modals = modals();
        let id = ModalId(NEXT_ID.fetch_add(1, Ordering::Relaxed));
        modals.insert(id, Place::Opening(std::thread::current().id()));
        Self(id)
    }

    pub(crate) fn id(&self) -> ModalId {
        self.0
    }
}

impl ModalId {
    /// Record the pass drawing the dialog.
    fn show(self, ctx: &egui::Context, layer: Option<egui::LayerId>) {
        ctx.add_plugin(ModalGate);
        let shown = Shown {
            context: context_modals(ctx, |own| own.context),
            viewport: ctx.viewport_id(),
            layer,
            pass: ctx.cumulative_pass_nr_for(egui::ViewportId::ROOT),
        };
        if let Some(place) = modals().get_mut(&self) {
            *place = Place::Shown(shown);
        }
    }
}

impl Drop for Modal {
    fn drop(&mut self) {
        modals().remove(&self.0);
    }
}

fn context_modals<R>(ctx: &egui::Context, with: impl FnOnce(&mut ContextModals) -> R) -> R {
    ctx.data_mut(|d| {
        let own = d.get_temp_mut_or_default::<ContextModals>(egui::Id::NULL);
        if own.context == 0 {
            own.context = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        }
        with(own)
    })
}

/// The top of a context's modal stack.
#[derive(Clone, Copy)]
enum Top {
    /// A dialog opened but not drawn yet: no window takes input.
    Opening,
    /// The dialog that takes input.
    Shown(Shown),
}

/// The newest open dialog that is `ctx`'s: one it drew in this or the last
/// root pass, or one opening on this thread, for this and the next root pass
/// at most.
fn app_modal(ctx: &egui::Context) -> Option<Top> {
    let pass = ctx.cumulative_pass_nr_for(egui::ViewportId::ROOT);
    let thread = std::thread::current().id();
    let open = modals().clone();
    if open.is_empty() {
        return None;
    }
    context_modals(ctx, |own| {
        own.opening.retain(|id, _| open.contains_key(id));
        let mut top = None;
        for (&id, &place) in &open {
            match place {
                Place::Opening(by) if by == thread => {
                    if pass <= *own.opening.entry(id).or_insert(pass) + 1 {
                        top = Some(Top::Opening);
                    }
                }
                Place::Shown(shown) if shown.context == own.context && pass <= shown.pass + 1 => {
                    top = Some(Top::Shown(shown));
                }
                Place::Opening(_) | Place::Shown(_) => {}
            }
        }
        top
    })
}

/// Qt's application modality between viewports: while a dialog is modal, no
/// viewport but the top one's is handed user input, whoever shows it and however
/// it reads its input; while the top one is still opening, none is.
struct ModalGate;

impl egui::Plugin for ModalGate {
    fn debug_name(&self) -> &'static str {
        "rsplot::ModalGate"
    }

    fn input_hook(&mut self, ctx: &egui::Context, input: &mut egui::RawInput) {
        let viewport = input.viewport_id;
        let top = app_modal(ctx);
        let elsewhere = match top {
            None => return,
            Some(Top::Shown(m)) if m.viewport == viewport => return,
            Some(Top::Shown(_)) => true,
            Some(Top::Opening) => false,
        };
        // What ends a press made before the dialog still arrives.
        input.events.retain(|event| !starts_input(event));
        // Once: an event in every pass would repaint for ever.
        let released = input
            .events
            .iter()
            .any(|e| matches!(e, egui::Event::PointerButton { .. }));
        // The pointer stays over a window whose dialog has yet to be placed.
        if elsewhere && (released || ctx.input_for(viewport, |i| i.pointer.latest_pos().is_some()))
        {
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

/// The modal dialog sharing the current viewport with other widgets.
fn dialog_here(ctx: &egui::Context) -> Option<egui::LayerId> {
    match app_modal(ctx)? {
        Top::Shown(m) if m.viewport == ctx.viewport_id() => m.layer,
        Top::Shown(_) | Top::Opening => None,
    }
}

/// Whether a modal dialog keeps input from `ui`. Another viewport is handed
/// none ([`ModalGate`]); widgets sharing the dialog's are behind a shield, which
/// whatever reads input without a widget's response or focus has to ask about
/// here.
pub(crate) fn blocked_by_modal(ui: &egui::Ui) -> bool {
    app_modal(ui.ctx()).is_some_and(|top| match top {
        Top::Opening => true,
        Top::Shown(m) => {
            m.viewport != ui.ctx().viewport_id() || m.layer.is_some_and(|l| l != ui.layer_id())
        }
    })
}

/// `QDialog::exec` for a dialog drawn as the [`egui::Window`] `window`: to be
/// called on each pass showing it.
pub(crate) fn exec_message_box(ctx: &egui::Context, modal: ModalId, window: &egui::Response) {
    modal.show(ctx, Some(window.layer_id));
    block_under_modal(ctx);
}

/// Lay a shield over the current viewport's widgets, below the modal dialog
/// among them.
fn block_under_modal(ctx: &egui::Context) {
    let Some(dialog) = dialog_here(ctx) else {
        return;
    };
    // A shield of the dialog's own: the one under the top dialog is above every
    // other dialog and its shield.
    let id = egui::Id::new(("rsplot_modal_shield", ctx.viewport_id(), dialog.id));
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
                    let id = egui::Id::new("dialog");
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
        // The dialog's end takes a pass to show.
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
                    let id = egui::Id::new("dialog");
                    let modal = dialog.id();
                    super::show_modal_detached(ui.ctx(), modal, id, "Dialog", SIZE, None, |_| {});
                }
                let id = egui::Id::new("other");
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
                        let id = egui::Id::new(id);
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
        let raw = egui::RawInput {
            events,
            ..Default::default()
        };
        let mut seen = false;
        ctx.run_ui(raw, |ui| {
            let window = egui::Window::new("Lower")
                .show(ui.ctx(), |ui| {
                    seen = escape_rejects(ui);
                    ui.text_edit_singleline(text).request_focus();
                })
                .expect("an open window");
            super::exec_message_box(ui.ctx(), lower.id(), &window.response);
            if let Some(upper) = upper {
                let window = egui::Window::new("Upper")
                    .show(ui.ctx(), |ui| ui.label("upper"))
                    .expect("an open window");
                super::exec_message_box(ui.ctx(), upper.id(), &window.response);
            }
        })
        .textures_delta
        .clear();
        seen
    }

    /// A context in which `lower` has been up for some passes.
    fn settled(text: &mut String, lower: &super::Modal) -> egui::Context {
        let ctx = egui::Context::default();
        for _ in 0..3 {
            pass_over(&ctx, text, lower, None, Vec::new());
        }
        assert!(pass_over(&ctx, text, lower, None, vec![escape(true)]));
        pass_over(&ctx, text, lower, None, vec![escape(false)]);
        ctx
    }

    /// A new dialog has the keys from its opening: the one under it gets none
    /// in the pass first drawing both, whether it reads raw input or holds the
    /// keyboard focus.
    #[test]
    fn an_opening_dialog_keeps_the_keys_from_the_one_below() {
        let mut text = String::new();
        let lower = super::Modal::open();
        let ctx = settled(&mut text, &lower);
        let upper = super::Modal::open();
        let events = vec![egui::Event::Text("a".into()), escape(true)];
        assert!(!pass_over(&ctx, &mut text, &lower, Some(&upper), events));
        assert_eq!(text, "");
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
                let key = vec![escape(true)];
                assert!(!pass_over(&ctx, &mut text, &lower, Some(&upper), key));
                pass_over(&ctx, &mut text, &lower, Some(&upper), vec![escape(false)]);
            }
            drop(upper);
            let key = vec![escape(true)];
            assert!(
                pass_over(&ctx, &mut text, &lower, None, key),
                "drawn {drawn}"
            );
        }
    }

    /// A dialog opened by a widget that is not on screen holds the others back
    /// for the pass it could have been drawn in and no longer.
    #[test]
    fn a_dialog_that_is_never_drawn_does_not_hold_the_stack() {
        let mut text = String::new();
        let lower = super::Modal::open();
        let ctx = settled(&mut text, &lower);
        let _hidden = super::Modal::open();
        let seen: Vec<bool> = (0..4)
            .map(|_| {
                let seen = pass_over(&ctx, &mut text, &lower, None, vec![escape(true)]);
                pass_over(&ctx, &mut text, &lower, None, vec![escape(false)]);
                seen
            })
            .collect();
        assert_eq!(seen, [false, true, true, true]);
    }

    /// A dialog drawn in one context is not on another's stack.
    #[test]
    fn each_context_stacks_the_dialogs_it_draws() {
        let (mut text, mut other_text) = (String::new(), String::new());
        let lower = super::Modal::open();
        let ctx = settled(&mut text, &lower);
        let other = super::Modal::open();
        let _other_ctx = settled(&mut other_text, &other);
        assert!(pass_over(&ctx, &mut text, &lower, None, vec![escape(true)]));
    }

    #[test]
    fn a_detached_window_label_is_not_selectable() {
        let ctx = egui::Context::default();
        let mut sense = None;
        ctx.run_ui(Default::default(), |ui| {
            let id = egui::Id::new("detached");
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
            let mut win = super::DetachedWindow::new(egui::Id::new("w"), initial.1);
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

        let mut win = super::DetachedWindow::new(egui::Id::new("w"), initial.1);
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
