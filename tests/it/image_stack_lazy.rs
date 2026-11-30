//! `ImageStack` lazy/threaded loading (silx `ImageStack` `setUrls` →
//! `UrlLoader` background thread → `_urlLoaded`).
//!
//! The pure dispatch/dedup bookkeeping (`LoadSchedule`) is unit-tested inside
//! the module; this drives the widget end-to-end the way a host would: install
//! a [`FrameLoader`], `set_sources`, render frames, and assert that the current
//! slot — empty (waiting overlay) at first — is filled by a background load and
//! becomes displayable, without the host ever handing over pixel data. Building
//! an `ImageStack` needs a wgpu render state and a real frame, so this runs
//! through egui_kittest.

use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use egui_kittest::wgpu::{WgpuTestRenderer, create_render_state, default_wgpu_setup};
use rsplot::egui;
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{Frame, FrameLoader, ImageStack, StackEvent, YAxis};

/// Synthesise a `width×height` ramp frame from a `"WxH"` source string, or
/// `None` if the source does not parse (the loader's failure path).
fn synth_frame(source: &str) -> Option<Frame> {
    let (w, h) = source.split_once('x')?;
    let w: u32 = w.parse().ok()?;
    let h: u32 = h.parse().ok()?;
    let data = (0..(w * h)).map(|i| i as f32).collect();
    Some(Frame::new(w, h, data, Some(source.to_string())))
}

/// A loader that counts its invocations, so a test can assert which slots were
/// actually loaded (and that a failed slot is not retried).
struct CountingLoader {
    calls: AtomicUsize,
}

impl CountingLoader {
    fn new() -> Self {
        Self {
            calls: AtomicUsize::new(0),
        }
    }

    fn call_count(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }
}

impl FrameLoader for CountingLoader {
    fn load(&self, source: &str) -> Option<Frame> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        synth_frame(source)
    }
}

/// A loader that blocks inside `load` until the test releases it, so the
/// in-flight (waiting-overlay) state can be observed deterministically rather
/// than racing a fast background load.
struct GatedLoader {
    gate: Arc<(Mutex<bool>, Condvar)>,
}

impl GatedLoader {
    fn new() -> (Self, Arc<(Mutex<bool>, Condvar)>) {
        let gate = Arc::new((Mutex::new(false), Condvar::new()));
        (Self { gate: gate.clone() }, gate)
    }
}

impl FrameLoader for GatedLoader {
    fn load(&self, source: &str) -> Option<Frame> {
        let (lock, cv) = &*self.gate;
        let mut released = lock.lock().unwrap();
        while !*released {
            released = cv.wait(released).unwrap();
        }
        synth_frame(source)
    }
}

/// Release a [`GatedLoader`]'s gate so its blocked `load` can finish.
fn release(gate: &Arc<(Mutex<bool>, Condvar)>) {
    let (lock, cv) = &**gate;
    *lock.lock().unwrap() = true;
    cv.notify_all();
}

/// A loader that blocks each source until the test releases that source.
#[derive(Clone, Default)]
struct PerSourceLoader {
    released: Arc<(Mutex<HashSet<String>>, Condvar)>,
}

impl PerSourceLoader {
    fn release(&self, source: &str) {
        let (lock, cv) = &*self.released;
        lock.lock().unwrap().insert(source.to_string());
        cv.notify_all();
    }
}

impl FrameLoader for PerSourceLoader {
    fn load(&self, source: &str) -> Option<Frame> {
        let (lock, cv) = &*self.released;
        let mut released = lock.lock().unwrap();
        while !released.contains(source) {
            released = cv.wait(released).unwrap();
        }
        synth_frame(source)
    }
}

/// Build a harness over an `ImageStack` with `loader` installed and `sources`
/// set.
fn harness_lazy(
    loader: Arc<dyn FrameLoader>,
    sources: Vec<String>,
) -> (Rc<RefCell<ImageStack>>, Harness<'static>) {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);

    let mut stack = ImageStack::new(&rs, 0);
    stack.set_loader(loader);
    stack.set_sources(sources);

    let app = Rc::new(RefCell::new(stack));
    let app_ui = app.clone();
    let renderer = WgpuTestRenderer::from_render_state(rs.clone());
    let harness = Harness::builder()
        .with_size(egui::vec2(400.0, 400.0))
        .with_pixels_per_point(1.0)
        .renderer(renderer)
        .build_ui(move |ui| {
            app_ui.borrow_mut().ui(ui);
        });
    (app, harness)
}

/// Step the harness until `pred` holds or a deadline passes, sleeping briefly
/// between frames so the background load thread can finish and its result be
/// drained on the next `ui` pass.
fn step_until(
    harness: &mut Harness<'static>,
    app: &RefCell<ImageStack>,
    pred: impl Fn(&ImageStack) -> bool,
) -> bool {
    step_until_within(harness, app, Duration::from_secs(5), pred)
}

fn step_until_within(
    harness: &mut Harness<'static>,
    app: &RefCell<ImageStack>,
    timeout: Duration,
    pred: impl Fn(&ImageStack) -> bool,
) -> bool {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        harness.step();
        if pred(&app.borrow()) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    false
}

#[test]
fn lazy_load_fills_the_current_slot_in_the_background() {
    let (loader, gate) = GatedLoader::new();
    let (app, mut harness) = harness_lazy(
        Arc::new(loader),
        vec!["4x4".to_string(), "4x4".to_string(), "4x4".to_string()],
    );

    // The load is dispatched but blocked: the current slot stays empty (waiting
    // overlay), proving the host handed over no pixels.
    harness.step();
    assert!(
        !app.borrow().current_is_displayable(),
        "an in-flight slot must stay empty (waiting overlay)"
    );

    // Release the load: the background result fills the slot and it becomes
    // displayable.
    release(&gate);
    assert!(
        step_until(&mut harness, &app, |s| s.current_is_displayable()),
        "current slot was never filled by the background loader"
    );
}

#[test]
fn lazy_load_failure_is_terminal_and_not_retried() {
    let loader = Arc::new(CountingLoader::new());
    // "bad" is unparsable -> the loader returns None -> the slot fails.
    let (app, mut harness) = harness_lazy(loader.clone(), vec!["bad".to_string()]);

    // Step until the failing load has run (and been drained on the next pass).
    let counting = loader.clone();
    assert!(
        step_until(&mut harness, &app, move |_| counting.call_count() >= 1),
        "the failing load never ran"
    );
    harness.step(); // drain the None result -> slot marked failed.

    // A failed slot stays non-displayable (overlay), and is not re-dispatched:
    // further frames do not invoke the loader again.
    assert!(!app.borrow().current_is_displayable());
    let after_first = loader.call_count();
    assert!(after_first >= 1, "the failing load should have run once");
    for _ in 0..5 {
        harness.step();
    }
    assert_eq!(
        loader.call_count(),
        after_first,
        "a failed slot must not be retried"
    );
}

#[test]
fn prefetch_loads_neighbours_without_navigating() {
    let loader = Arc::new(CountingLoader::new());
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);

    let mut stack = ImageStack::new(&rs, 0);
    stack.set_loader(loader.clone());
    stack.set_n_prefetch(1); // one neighbour each side.
    stack.set_sources((0..5).map(|_| "2x2".to_string()).collect());
    stack.set_current(2).unwrap(); // middle slot.

    let app = Rc::new(RefCell::new(stack));
    let app_ui = app.clone();
    let renderer = WgpuTestRenderer::from_render_state(rs.clone());
    let mut harness = Harness::builder()
        .with_size(egui::vec2(400.0, 400.0))
        .with_pixels_per_point(1.0)
        .renderer(renderer)
        .build_ui(move |ui| {
            app_ui.borrow_mut().ui(ui);
        });

    // `set_sources` loads slot 0 and its neighbour 1; going to 2 then loads 2
    // and 3, without the user browsing to 3.
    let counting = loader.clone();
    assert!(
        step_until(&mut harness, &app, move |_| counting.call_count() >= 4),
        "prefetch did not load the current slot and its neighbours"
    );

    // Settle: slot 4 is outside the radius and never loads.
    for _ in 0..5 {
        harness.step();
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(
        loader.call_count(),
        4,
        "only the slots within the radius of a current slot should load"
    );
    assert_eq!(app.borrow().n_prefetch(), 1);
}

#[test]
fn lazy_table_shows_urls_and_remove_realigns() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);

    let mut stack = ImageStack::new(&rs, 0);
    // No loader installed: slots stay empty and the table rows show their URLs.
    stack.set_sources(vec![
        "alpha::0".to_string(),
        "beta::1".to_string(),
        "gamma::2".to_string(),
    ]);

    let app = Rc::new(RefCell::new(stack));
    let app_ui = app.clone();
    let renderer = WgpuTestRenderer::from_render_state(rs.clone());
    let mut harness = Harness::builder()
        .with_size(egui::vec2(500.0, 500.0))
        .with_pixels_per_point(1.0)
        .renderer(renderer)
        .build_ui(move |ui| {
            app_ui.borrow_mut().ui(ui);
        });
    harness.step();

    // The URL text appears in the table rows (silx UrlList).
    let _ = harness.get_by_label("alpha::0");
    let _ = harness.get_by_label("beta::1");
    let _ = harness.get_by_label("gamma::2");

    // Remove the middle source (silx removeUrl): the lanes realign.
    app.borrow_mut().remove_source(1);
    harness.step();

    assert_eq!(
        app.borrow().sources(),
        &["alpha::0".to_string(), "gamma::2".to_string()]
    );
    assert_eq!(app.borrow().len(), 2);
    let _ = harness.get_by_label("alpha::0");
    let _ = harness.get_by_label("gamma::2");
    assert!(
        harness.query_by_label("beta::1").is_none(),
        "the removed URL must disappear from the table"
    );
}

#[test]
fn navigating_to_a_new_slot_loads_it() {
    let loader = Arc::new(CountingLoader::new());
    let (app, mut harness) =
        harness_lazy(loader.clone(), vec!["4x4".to_string(), "6x6".to_string()]);
    assert!(step_until(&mut harness, &app, |s| s.current_is_displayable()));

    // Browse to slot 1: it starts empty, then its own background load fills it.
    app.borrow_mut().next_frame();
    harness.step();
    assert_eq!(app.borrow().current(), 1);
    assert!(
        step_until(&mut harness, &app, |s| s.current() == 1
            && s.current_is_displayable()),
        "the newly-browsed slot was never loaded"
    );
}

#[test]
fn enabling_auto_reset_zoom_resets_the_view_at_once() {
    // silx `setAutoResetZoom(True)` calls `plot.resetZoom()` immediately.
    let (app, mut harness) = harness_lazy(Arc::new(CountingLoader::new()), vec!["8x8".to_string()]);
    assert!(step_until(&mut harness, &app, |s| s.current_is_displayable()));
    app.borrow_mut().set_auto_reset_zoom(false);
    app.borrow_mut()
        .plot_mut()
        .set_limits(2.0, 3.0, 2.0, 3.0, None);
    harness.step();
    // Keep-aspect widens the tighter axis about its centre (silx `setLimits`);
    // which axis that is follows the plot area's shape.
    let assert_square_view = |lo: f64, hi: f64| {
        let x = app.borrow().plot().x_limits();
        let y = app.borrow().plot().y_limits(YAxis::Left).unwrap();
        for (a, b) in [x, y] {
            assert!(
                (0.5 * (a + b) - 0.5 * (lo + hi)).abs() < 1e-9,
                "{x:?} {y:?}"
            );
        }
        assert!(x == (lo, hi) || y == (lo, hi), "{x:?} {y:?}");
    };
    assert_square_view(2.0, 3.0);

    app.borrow_mut().set_auto_reset_zoom(true);
    assert_square_view(0.0, 8.0);
}

/// silx `reset` blocks the signals of the running loaders (`_freeLoadingThreads`).
#[test]
fn a_load_of_replaced_sources_is_dropped() {
    let loader = PerSourceLoader::default();
    let (app, mut harness) = harness_lazy(Arc::new(loader.clone()), vec!["4x4".to_string()]);
    harness.step();
    app.borrow_mut().set_sources(vec!["6x6".to_string()]);
    harness.step();
    app.borrow_mut().drain_events();

    loader.release("4x4");
    assert!(
        !step_until_within(&mut harness, &app, Duration::from_millis(300), |s| s
            .current_is_displayable()),
        "the old source's frame landed in the new stack"
    );
    assert_eq!(app.borrow_mut().drain_events(), []);
    loader.release("6x6");
    assert!(step_until(&mut harness, &app, |s| s.current_is_displayable()));
    assert_eq!(app.borrow().frame_label(0), "6x6");
}

/// silx `_urlLoaded` files a result under its url, not under a position.
#[test]
fn a_load_follows_its_source_across_a_removal() {
    let loader = PerSourceLoader::default();
    let (app, mut harness) = harness_lazy(
        Arc::new(loader.clone()),
        vec!["4x4".to_string(), "6x6".to_string()],
    );
    harness.step();
    app.borrow_mut().remove_source(0);
    harness.step();

    loader.release("6x6");
    assert!(
        step_until(&mut harness, &app, |s| s.current_is_displayable()),
        "the remaining source's load was lost"
    );
    assert_eq!(app.borrow().frame_label(0), "6x6");
    loader.release("4x4");
}

/// silx `setCurrentUrl` announces a url only when it differs from the current
/// one, wherever that url now sits.
#[test]
fn current_url_changed_follows_the_url_not_the_slot() {
    let sources = ["a", "b", "c"].map(str::to_string).to_vec();
    let (app, _harness) = harness_lazy(Arc::new(PerSourceLoader::default()), sources);
    app.borrow_mut().set_current(1).unwrap();
    app.borrow_mut().drain_events();

    app.borrow_mut().remove_source(0);
    assert_eq!(app.borrow_mut().drain_events(), []);
    app.borrow_mut().remove_source(0);
    assert_eq!(
        app.borrow_mut().drain_events(),
        [StackEvent::CurrentUrlChanged("c".to_string())]
    );
}

/// silx's `UrlList` fills its dock.
#[test]
fn the_url_table_fills_the_height_of_its_dock() {
    let sources = (0..30).map(|i| format!("url::{i}")).collect();
    let (_app, mut harness) = harness_lazy(Arc::new(PerSourceLoader::default()), sources);
    harness.step();
    harness.step();
    // Only rows painted inside their clip rect are on screen.
    let lowest = harness
        .output()
        .shapes
        .iter()
        .filter_map(|c| match &c.shape {
            egui::Shape::Text(t) if t.galley.text().starts_with("url::") && t.pos.x > 110.0 => {
                c.clip_rect.contains(t.pos).then_some(t.pos.y)
            }
            _ => None,
        })
        .fold(0.0, f32::max);
    assert!(lowest > 300.0, "the rows stop at y={lowest}");
}

/// silx `UrlList`: an editable list removes a row from its right-click menu or
/// with the Delete key; a read-only one has neither.
#[test]
fn an_editable_url_row_is_removed_from_its_menu_or_the_delete_key() {
    let sources = ["alpha", "beta", "gamma"].map(str::to_string).to_vec();
    let (app, mut harness) = harness_lazy(Arc::new(PerSourceLoader::default()), sources);
    harness.step();
    harness.get_by_label("beta").click_secondary();
    harness.run_steps(2);
    assert_eq!(app.borrow().current(), 1, "a right click selects the row");
    assert!(harness.query_by_label_contains("Remove").is_none());
    harness.key_press(egui::Key::Delete);
    harness.run_steps(2);
    assert_eq!(app.borrow().len(), 3);

    app.borrow_mut().set_urls_editable(true);
    harness.run_steps(2);
    harness.get_by_label("beta").click_secondary();
    harness.run_steps(2);
    harness
        .get_by(|n| n.label().is_some_and(|l| l.starts_with("Remove")))
        .click();
    harness.run_steps(2);
    assert_eq!(app.borrow().sources(), ["alpha", "gamma"]);

    harness.get_by_label("gamma").click();
    harness.run_steps(2);
    harness.key_press(egui::Key::Delete);
    harness.run_steps(2);
    assert_eq!(app.borrow().sources(), ["alpha"]);
}

fn thirty_urls(editable: bool) -> (Rc<RefCell<ImageStack>>, Harness<'static>) {
    let sources = (0..30).map(|i| format!("u{i}")).collect();
    let (app, mut harness) = harness_lazy(Arc::new(PerSourceLoader::default()), sources);
    app.borrow_mut().set_urls_editable(editable);
    harness.run_steps(2);
    harness.get_by_label("u5").click();
    harness.run_steps(2);
    (app, harness)
}

fn press(harness: &mut Harness<'static>, modifiers: egui::Modifiers, key: egui::Key) {
    harness.key_press_modifiers(modifiers, key);
    harness.run_steps(3);
}

/// silx `UrlList` is a `QListWidget`: the arrow keys move its current item, and
/// the current item is the url on display.
#[test]
fn the_url_table_moves_its_current_row_with_the_keys() {
    use egui::{Key, Modifiers};
    let (app, mut harness) = thirty_urls(false);
    let mut seen = Vec::new();
    for key in [
        Key::ArrowDown,
        Key::ArrowDown,
        Key::ArrowUp,
        Key::ArrowLeft,
        Key::ArrowRight,
        Key::End,
        Key::ArrowDown,
        Key::Home,
        Key::ArrowUp,
    ] {
        press(&mut harness, Modifiers::NONE, key);
        seen.push(app.borrow().current());
    }
    assert_eq!(seen, [6, 7, 6, 6, 6, 29, 29, 0, 0]);

    // A page is the viewport's rows less one; the row it lands on is shown.
    press(&mut harness, Modifiers::NONE, Key::PageDown);
    let page = app.borrow().current();
    assert!(page > 5, "page of {page} rows");
    press(&mut harness, Modifiers::NONE, Key::PageDown);
    let end = (2 * page).min(29);
    assert_eq!(app.borrow().current(), end);
    let row = harness.get_by_label(&format!("u{end}")).rect();
    assert!(row.min.y >= 0.0 && row.max.y <= 400.0, "{row:?}");
    press(&mut harness, Modifiers::NONE, Key::PageUp);
    assert_eq!(app.borrow().current(), end - page);
}

/// silx `setUrlsEditable(True)` sets `ExtendedSelection`; Delete removes every
/// selected url.
#[test]
fn an_editable_url_table_selects_several_rows() {
    use egui::{Key, Modifiers};
    let (app, mut harness) = thirty_urls(true);
    harness.get_by_label("u7").click_modifiers(Modifiers::SHIFT);
    harness.run_steps(3);
    assert_eq!(app.borrow().current(), 7);
    harness
        .get_by_label("u9")
        .click_modifiers(Modifiers::COMMAND);
    harness.run_steps(3);
    press(&mut harness, Modifiers::SHIFT, Key::ArrowDown);
    assert_eq!(app.borrow().current(), 10);
    press(&mut harness, Modifiers::NONE, Key::Delete);
    let left = app.borrow().sources().to_vec();
    assert_eq!(left.len(), 25, "{left:?}");
    for gone in ["u5", "u6", "u7", "u9", "u10"] {
        assert!(!left.iter().any(|s| s == gone), "{gone} in {left:?}");
    }
}

#[test]
fn a_read_only_url_table_selects_one_row() {
    use egui::{Key, Modifiers};
    let (app, mut harness) = thirty_urls(false);
    harness.get_by_label("u7").click_modifiers(Modifiers::SHIFT);
    harness.run_steps(3);
    app.borrow_mut().set_urls_editable(true);
    press(&mut harness, Modifiers::NONE, Key::Delete);
    assert_eq!(app.borrow().len(), 29);
    assert_eq!(app.borrow().sources()[5], "u5");
}

/// The 34x24 icon-only push button, and the textures painted inside it.
fn table_toggle(harness: &Harness<'static>) -> (egui::Rect, Vec<egui::TextureId>) {
    let buttons: Vec<_> = harness
        .query_all_by_role(egui::accesskit::Role::Button)
        .map(|node| node.rect())
        .filter(|rect| rect.size() == egui::vec2(34.0, 24.0))
        .collect();
    assert_eq!(buttons.len(), 1, "{buttons:?}");
    let button = buttons[0];
    let icons = harness
        .output()
        .shapes
        .iter()
        .filter(|s| button.contains_rect(s.shape.visual_bounding_rect()))
        .filter_map(|s| match &s.shape {
            egui::Shape::Mesh(mesh) => Some(mesh.texture_id),
            egui::Shape::Rect(rect) => rect.brush.as_ref().map(|b| b.fill_texture_id),
            _ => None,
        })
        .filter(|&id| id != egui::TextureId::default())
        .collect();
    (button, icons)
}

/// silx `_ToggleableUrlSelectionTable`: a button above the list, at its right,
/// hides the list; the dock keeps its width and centres the button in its height.
#[test]
fn the_toggle_button_hides_and_shows_the_url_table() {
    let (app, mut harness) = thirty_urls(false);
    let (shown, shown_icon) = table_toggle(&harness);
    let first = harness.get_by_label("u0").rect();
    assert!(shown.max.y + 6.0 <= first.min.y, "{shown:?} {first:?}");
    // 9 px inside the dock, which the harness insets by 8.
    assert_eq!(shown.max.x, 400.0 - 8.0 - 9.0);
    assert_eq!(shown_icon.len(), 1);

    harness
        .input_mut()
        .events
        .push(egui::Event::PointerMoved(shown.center()));
    harness.drag_at(shown.center());
    harness.drop_at(shown.center());
    harness.run_steps(3);
    assert!(harness.query_by_label("u0").is_none());
    let (hidden, hidden_icon) = table_toggle(&harness);
    assert_eq!(hidden.x_range(), shown.x_range());
    assert!(hidden.min.y > 100.0 && hidden.max.y < 300.0, "{hidden:?}");
    assert_eq!(hidden_icon.len(), 1);
    assert_ne!(hidden_icon, shown_icon);

    harness.drag_at(hidden.center());
    harness.drop_at(hidden.center());
    harness.run_steps(3);
    assert!(harness.query_by_label("u0").is_some());
    assert_eq!(table_toggle(&harness), (shown, shown_icon));

    app.borrow_mut().set_table_visible(false);
    harness.run_steps(3);
    assert!(harness.query_by_label("u0").is_none());
    assert_eq!(table_toggle(&harness).0, hidden);
}

/// silx's docks each carry a title bar without buttons (ImageStack.py:185,192).
/// The bottom dock spans the window, under the right one, and the plot's
/// toolbar belongs to the central widget between them.
#[test]
fn the_docks_have_title_bars_and_frame_the_plot() {
    let (_app, harness) = thirty_urls(false);
    let (toggle, _) = table_toggle(&harness);
    // The harness insets by 8; the table's 9 px margin sits under a title bar
    // 16 to 22 px high.
    assert!(
        (8.0 + 16.0 + 9.0..=8.0 + 22.0 + 9.0).contains(&toggle.min.y),
        "{toggle:?}"
    );
    let table_left = harness.get_by_label("u0").rect().min.x;
    let last = harness.get_by_label("last").rect();
    assert!(last.min.x > table_left, "{last:?} {table_left}");
    assert!(harness.query_by_label("Close").is_none());
    assert!(harness.query_by_label("Float").is_none());
}

/// silx `ImageStack` docks the URL table on the right and the slider at the
/// bottom of the plot (central widget).
#[test]
fn table_is_docked_right_and_slider_bottom() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut stack = ImageStack::new(&rs, 0);
    stack.set_sources(vec!["alpha::0".to_string(), "beta::1".to_string()]);
    let app = Rc::new(RefCell::new(stack));
    let app_ui = app.clone();
    let renderer = WgpuTestRenderer::from_render_state(rs.clone());
    let mut harness = Harness::builder()
        .with_size(egui::vec2(600.0, 500.0))
        .with_pixels_per_point(1.0)
        .renderer(renderer)
        .build_ui(move |ui| {
            app_ui.borrow_mut().ui(ui);
        });
    harness.step();
    harness.step();

    let row = harness.get_by_label("alpha::0").rect();
    let slider_top = harness
        .get_all_by_role(egui::accesskit::Role::TextInput)
        .map(|n| n.rect().min.y)
        .fold(f32::NEG_INFINITY, f32::max);
    assert!(
        row.min.x > 300.0,
        "table is docked on the right half: {row:?}"
    );
    assert!(
        slider_top > 400.0,
        "slider is docked at the bottom: {slider_top}"
    );
}

/// Whether `loader` reaches `n` calls with no frame rendered meanwhile.
fn loads_unrendered(loader: &CountingLoader, n: usize) -> bool {
    let deadline = Instant::now() + Duration::from_secs(5);
    while loader.call_count() < n && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    loader.call_count() == n
}

/// silx `setUrls`, `setCurrentUrlIndex` and `setNPrefetch` all load through
/// `setCurrentUrl`, at the call (ImageStack.py:309-311, :521-554).
#[test]
fn a_stack_loads_when_the_call_asks_not_at_the_next_frame() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let loader = Arc::new(CountingLoader::new());
    let mut stack = ImageStack::new(&rs, 0);
    stack.set_n_prefetch(0);
    stack.set_loader(loader.clone());
    stack.set_sources((0..9).map(|i| format!("2x{}", i + 1)).collect());
    assert!(loads_unrendered(&loader, 1), "set_sources");
    stack.set_current(4).unwrap();
    assert!(loads_unrendered(&loader, 2), "set_current");
    stack.next_frame();
    assert!(loads_unrendered(&loader, 3), "next_frame");
    // Slots 4 and 5 are loading already; 6 and 4's other side are new.
    stack.set_n_prefetch(1);
    assert!(loads_unrendered(&loader, 4), "set_n_prefetch");
}

/// silx loads on `setCurrentUrl` alone, so a prefetched url the cache drops
/// stays dropped until the current url changes.
#[test]
fn a_cache_under_the_prefetch_window_does_not_reload_for_ever() {
    let loader = Arc::new(CountingLoader::new());
    let (app, mut harness) =
        harness_lazy(loader.clone(), (0..9).map(|_| "2x2".to_string()).collect());
    {
        let mut stack = app.borrow_mut();
        // Reset so no load of the default radius is counted.
        stack.set_n_prefetch(2);
        stack.set_data_cache_size(Some(2)).unwrap();
    }
    for _ in 0..20 {
        harness.step();
        std::thread::sleep(Duration::from_millis(5));
    }
    let settled = loader.call_count();
    for _ in 0..20 {
        harness.step();
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(loader.call_count(), settled, "loads with nothing changed");
}

/// silx `setNPrefetch` drops a cache bound only under the radius it is
/// replacing, then shows the current url again (ImageStack.py:300-311).
#[test]
fn set_n_prefetch_weighs_the_old_radius_and_shows_the_current_slot_again() {
    let (app, mut harness) = harness_lazy(Arc::new(CountingLoader::new()), vec!["8x8".to_string()]);
    assert!(step_until(&mut harness, &app, |s| s.current_is_displayable()));
    {
        let mut stack = app.borrow_mut();
        stack.set_n_prefetch(0);
        stack.set_data_cache_size(Some(1)).unwrap();
        stack.set_n_prefetch(3);
        assert_eq!(stack.data_cache_size(), Some(1));
        stack.plot_mut().set_limits(2.0, 3.0, 2.0, 3.0, None);
    }
    harness.step();
    let zoomed = app.borrow().plot().x_limits();

    app.borrow_mut().set_n_prefetch(4);
    assert_eq!(app.borrow().data_cache_size(), None);
    harness.step();
    let (lo, hi) = app.borrow().plot().x_limits();
    assert!(hi - lo >= 8.0, "{zoomed:?} stayed {:?}", (lo, hi));
}
