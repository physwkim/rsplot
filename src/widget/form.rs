//! Qt-style form-layout helpers, used by the dialog widgets and exported for
//! applications building silx-style forms on top of rsplot. silx's dialogs
//! are `QFormLayout`s — labels in one aligned column, fields stretching to
//! the dialog edge, action buttons hugging the right — which plain
//! left-to-right rows don't reproduce: every row's field starts where its
//! own label ends, and a field can't know how much width trailing buttons
//! will need.
//!
//! Layout model (one pass, no retained state): inside a `ui.horizontal` row,
//! [`label`] occupies a fixed-width cell so stacked rows align; [`fill`]
//! lays its trailing widgets from the row's right edge inward, then hands
//! the space left in the middle to the field closure as a left-to-right
//! `Ui` — size a widget to `ui.available_width()` there to stretch it up to
//! the trailing widgets (Qt's field stretch).

use egui::util::undoer::Undoer;
use egui::{Align, Layout, Rect, Ui};

/// A form row: a caption column `width` px wide (wider if the caption is),
/// then the field laid out by `add_field`, which receives the caption's id
/// (for `labelled_by`). As in a `QFormLayout` the row is as tall as its tallest
/// field and the caption is stretched to that height, its text centred
/// vertically (`QLabel`'s `AlignVCenter`): the caption's cell is reserved, the
/// field is laid out, and the caption is painted last, once the height is known.
pub fn row<R>(
    ui: &mut Ui,
    width: f32,
    caption: &str,
    add_field: impl FnOnce(&mut Ui, egui::Id) -> R,
) -> R {
    caption_row(ui, width, caption, Align::Center, add_field)
}

/// [`row`] with the caption at the top of the row (`QLabel.setAlignment(Qt.AlignTop)`):
/// its baseline is the font's ascent below the row's top.
pub fn row_top<R>(
    ui: &mut Ui,
    width: f32,
    caption: &str,
    add_field: impl FnOnce(&mut Ui, egui::Id) -> R,
) -> R {
    caption_row(ui, width, caption, Align::Min, add_field)
}

fn caption_row<R>(
    ui: &mut Ui,
    width: f32,
    caption: &str,
    valign: Align,
    add_field: impl FnOnce(&mut Ui, egui::Id) -> R,
) -> R {
    let id = ui.scope_id().with(("form_caption", caption));
    ui.horizontal(|ui| {
        let font = body_text_font(ui);
        let galley = ui.painter().layout_no_wrap(
            caption.to_owned(),
            font.clone(),
            ui.visuals().text_color(),
        );
        let cell_width = width.max(galley.size().x);
        let origin = ui.cursor().min;
        ui.add_space(cell_width + ui.spacing().item_spacing.x);
        let inner = add_field(ui, id);
        let height = ui.min_rect().bottom() - origin.y;
        let cell = Rect::from_min_size(origin, egui::vec2(cell_width, height));
        let response = ui.interact(cell, id, egui::Sense::hover());
        let enabled = ui.is_enabled();
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, enabled, caption));
        let top = match valign {
            Align::Min => cell.top() + crate::widget::qt_font_metrics::galley_shift(ui, &font),
            _ => cell.center().y - galley.size().y / 2.0,
        };
        let at = egui::pos2(cell.left(), top);
        ui.painter().galley(at, galley, ui.visuals().text_color());
        inner
    })
    .inner
}

/// `QLineEdit::sizeHint` height for a font of `font_height` (`QFontMetrics::height`):
/// the text line, at least 14 px, plus the 2 px frame and 2 px margin a side.
pub fn line_edit_height(font_height: f32) -> f32 {
    font_height.max(14.0) + 8.0
}

/// Where `QLineEdit::paintEvent` puts the text line in a line edit `height`
/// px high: `(height - fm.height() + 1) / 2` below its top.
pub fn line_edit_text_top(height: f32, font_height: f32) -> f32 {
    ((height - font_height + 1.0) / 2.0).floor()
}

/// `QSpinBox::sizeHint` width: the wider advance of the range's minimum and
/// maximum text, each followed by a space, plus 2 cursor px
/// (qabstractspinbox.cpp:871-885), 2 x 3 `PM_SpinBoxFrameWidth` and the
/// buttons, which `QCommonStyle` widens past 16 px with the box
/// (qcommonstyle.cpp:5013-5018).
pub fn spin_box_width(ctx: &egui::Context, font: &egui::FontId, min: &str, max: &str) -> f32 {
    let advance = |text: &str| {
        crate::widget::qt_font_metrics::horizontal_advance(ctx, font, &format!("{text} "))
    };
    let framed = advance(min).max(advance(max)) + 2.0 + 6.0;
    // The framed height, before Fusion's CT_SpinBox takes 3 px off it.
    let framed_height = spin_box_height(font_height(ctx, font)) + 3.0;
    let button_height = ((framed_height / 2.0).floor() - 3.0).max(8.0);
    let buttons = (button_height * 8.0 / 5.0)
        .floor()
        .min((framed / 3.0).floor())
        .max(16.0);
    framed + buttons
}

/// `QSpinBox::sizeHint` height: one px more than a line edit's.
pub fn spin_box_height(font_height: f32) -> f32 {
    line_edit_height(font_height) + 1.0
}

/// `QFontMetrics::height` of `font`, the text line the fields here size from.
pub fn font_height(ctx: &egui::Context, font: &egui::FontId) -> f32 {
    crate::widget::qt_font_metrics::height(ctx, font)
}

/// `ui`'s Body font at the whole ppem `qt_font_metrics` measures it at: the
/// font Qt draws a widget's text in, and so the one text laid out by those
/// metrics must be drawn with.
pub(crate) fn body_text_font(ui: &Ui) -> egui::FontId {
    crate::widget::qt_font_metrics::text_font(ui.ctx(), &egui::TextStyle::Body.resolve(ui.style()))
}

/// [`font_height`] of `ui`'s Body font.
fn body_font_height(ui: &Ui) -> f32 {
    font_height(ui.ctx(), &egui::TextStyle::Body.resolve(ui.style()))
}

/// [`spin_box_height`] in `ui`'s Body font: the height [`spin_box_by`] takes.
pub(crate) fn body_spin_box_height(ui: &Ui) -> f32 {
    spin_box_height(body_font_height(ui))
}

/// [`line_edit_height`] in `ui`'s Body font: the height [`line_edit_with`]
/// takes at [`LineEditSpec::FLOAT_EDIT`].
pub(crate) fn body_line_edit_height(ui: &Ui) -> f32 {
    line_edit_height(body_font_height(ui))
}

/// The text origin's inset from a framed [`line_edit_with`]'s left edge: Fusion's
/// 1 px frame and the 2 px `QLineEditPrivate::horizontalMargin`.
pub(crate) const LINE_EDIT_TEXT_INSET: i8 = 3;

/// The text origin's inset from a frameless line edit's left edge:
/// `QLineEditPrivate::horizontalMargin` alone.
pub(crate) const FRAMELESS_LINE_EDIT_TEXT_INSET: i8 = 2;

/// How much further in from the right edge right-aligned text ends than
/// left-aligned text starts: `QLineEdit::paintEvent` takes the text as its
/// whole-pixel advance plus 1 wide and scrolls it 1 px further, putting its
/// origin at `width - 5 - round(advance)` in a framed field.
const RIGHT_ALIGNED_TEXT_SLACK: i8 = 2;

/// How [`line_edit_with`] draws its `QLineEdit`.
#[derive(Clone, Copy)]
pub(crate) struct LineEditSpec {
    /// The field's size; `None` is as wide as `ui` and
    /// [`body_line_edit_height`] high.
    pub size: Option<egui::Vec2>,
    /// The text's horizontal alignment.
    pub align: egui::Align,
    /// `QLineEdit::hasFrame`: Fusion's frame with a `darker(140)` outline, or
    /// none, with only the Base fill.
    pub frame: bool,
    /// The text origin's inset from the left edge, outline included (room
    /// for a side widget the caller paints).
    pub left_inset: i8,
    /// Off for a read-only field.
    pub editable: bool,
}

impl LineEditSpec {
    /// silx's `FloatEdit`: framed and right-aligned.
    pub(crate) const FLOAT_EDIT: Self = Self {
        size: None,
        align: egui::Align::RIGHT,
        frame: true,
        left_inset: LINE_EDIT_TEXT_INSET,
        editable: true,
    };
}

impl LineEditSpec {
    /// `self` at `QLineEdit::sizeHint` in `ui`'s Body font
    /// (qlineedit.cpp:664-669, qcommonstyle.cpp:4968-4971,
    /// qfusionstyle.cpp:2691-2692): 17 `x` advances, the 2 px
    /// `horizontalMargin` a side and the 1 px frame a side when framed;
    /// [`body_line_edit_height`] high, 2 px less when frameless.
    pub(crate) fn at_size_hint(self, ui: &Ui) -> Self {
        let x =
            crate::widget::qt_font_metrics::horizontal_advance(ui.ctx(), &body_text_font(ui), "x");
        let frameless = if self.frame { 0.0 } else { 2.0 };
        Self {
            size: Some(egui::vec2(
                17.0 * x + 6.0 - frameless,
                body_line_edit_height(ui) - frameless,
            )),
            ..self
        }
    }
}

/// A Fusion `QLineEdit` as `spec` sets it up, its text line
/// [`line_edit_text_top`] below its top as `QLineEdit::paintEvent` centres it.
/// Enter ends the edit, the field giving up focus.
pub(crate) fn line_edit_with(
    ui: &mut Ui,
    id: egui::Id,
    text: &mut String,
    spec: LineEditSpec,
) -> egui::Response {
    let enter = egui::KeyboardShortcut::new(egui::Modifiers::NONE, egui::Key::Enter);
    text_edit(ui, id, text, spec, Some(enter), |_, _| true)
}

/// The undo and redo stacks of a Qt text field. They hold the text alone, so
/// that only a new edit drops the redos (`QWidgetLineControl::addCommand`,
/// qwidgetlinecontrol.cpp:782-792; `QTextDocumentPrivate::appendUndoItem`,
/// qtextdocument_p.cpp:1044), which a caret move is not, while `TextEdit`'s
/// own history holds the caret too.
#[derive(Clone, Default)]
pub(crate) struct TextHistory(Undoer<String>);

impl TextHistory {
    /// Record `text` at `time`; call it before and after each `TextEdit`.
    pub(crate) fn feed(&mut self, time: f64, text: &String) {
        self.0.feed_state(time, text);
    }

    /// Whether Undo has a change to take back from `text`.
    pub(crate) fn has_undo(&self, text: &String) -> bool {
        self.0.has_undo(text)
    }

    /// Whether Redo has a change to restore on `text`.
    pub(crate) fn has_redo(&self, text: &String) -> bool {
        self.0.has_redo(text)
    }

    /// Undo, or `redo`, on `text`. Returns the caret after the change, where
    /// Qt leaves it after undoing a typed or Backspaced run and after
    /// redoing a typed one (qwidgetlinecontrol.cpp:1326, 1357).
    pub(crate) fn step(&mut self, text: &mut String, redo: bool) -> Option<egui::text::CCursor> {
        let to = if redo {
            self.0.redo(text)
        } else {
            self.0.undo(text)
        };
        let to = to?.clone();
        let caret = egui::text::CCursor::new(change_end(text, &to));
        *text = to;
        Some(caret)
    }

    /// Take the keys of Undo and Redo from `TextEdit`, stepping `text` for
    /// each. Returns the caret after the last step that changed it.
    pub(crate) fn take_keys(
        &mut self,
        ctx: &egui::Context,
        text: &mut String,
    ) -> Option<egui::text::CCursor> {
        use egui::{Key, Modifiers};
        let mut caret = None;
        // The shortcut with Shift first: the one without matches it too.
        for (modifiers, key, redo) in [
            (Modifiers::COMMAND | Modifiers::SHIFT, Key::Z, true),
            (Modifiers::COMMAND, Key::Y, true),
            (Modifiers::COMMAND, Key::Z, false),
        ] {
            for _ in 0..ctx.input_mut(|i| i.count_and_consume_key(modifiers, key)) {
                caret = self.step(text, redo).or(caret);
            }
        }
        caret
    }
}

/// Where in `to`, in characters, its difference from `from` ends.
fn change_end(from: &str, to: &str) -> usize {
    let (from_len, to_len) = (from.chars().count(), to.chars().count());
    let head = from.chars().zip(to.chars());
    let head = head.take_while(|(a, b)| a == b).count();
    let tail = from.chars().rev().zip(to.chars().rev());
    let tail = tail
        .take(from_len.min(to_len) - head)
        .take_while(|(a, b)| a == b)
        .count();
    to_len - tail
}

/// What `QWidgetLineControl` keeps of the field `id` between draws: its
/// history and the text it showed. Its absence, or other text than
/// `shown`, means the text came by `setText`.
#[derive(Clone, Default)]
struct LineControl {
    history: TextHistory,
    shown: String,
}

/// [`line_edit_with`], Enter ending the edit only when it is `return_key`,
/// and an edit from `before` to `after` undone unless `accept(before,
/// after)` (`QWidgetLineControl::finishChange`, qwidgetlinecontrol.cpp:675-700).
fn text_edit(
    ui: &mut Ui,
    id: egui::Id,
    text: &mut String,
    spec: LineEditSpec,
    return_key: Option<egui::KeyboardShortcut>,
    accept: impl Fn(&str, &str) -> bool,
) -> egui::Response {
    let ctx = ui.ctx().clone();
    let mut state = egui::TextEdit::load_state(&ctx, id);
    let mut control = match ctx.data(|d| d.get_temp::<LineControl>(id)) {
        Some(control) if control.shown == *text => control,
        _ => {
            // `internalSetText`: the history cleared, the caret at the end
            // (qwidgetlinecontrol.cpp:748-750).
            if let Some(state) = &mut state {
                let end = egui::text::CCursor::new(text.chars().count());
                state
                    .cursor
                    .set_char_range(Some(egui::text::CCursorRange::one(end)));
            }
            LineControl::default()
        }
    };
    let time = ui.input(|i| i.time);
    control.history.feed(time, text);
    let mut stepped = false;
    if ctx.memory(|m| m.has_focus(id))
        && let Some(caret) = control.history.take_keys(&ctx, text)
    {
        // An undo is an edit (`QWidgetLineControl::undo`'s `finishChange`).
        stepped = true;
        let state = state.get_or_insert_default();
        let caret = egui::text::CCursorRange::one(caret);
        state.cursor.set_char_range(Some(caret));
    }
    if let Some(state) = &state {
        egui::TextEdit::store_state(&ctx, id, state.clone());
    }
    let before = text.clone();
    let font = body_text_font(ui);
    let font_height = crate::widget::qt_font_metrics::height(ui.ctx(), &font);
    let size = spec
        .size
        .unwrap_or_else(|| egui::vec2(ui.available_width(), line_edit_height(font_height)));
    let text_top = line_edit_text_top(size.y, font_height)
        + crate::widget::qt_font_metrics::galley_shift(ui.ctx(), &font);
    // Every inset counts from the outer edge. A framed field's panel and
    // frame are Fusion's pixels, painted under the text as Qt paints them
    // first (qlineedit.cpp:1890-1892).
    let (frame, right_inset) = if spec.frame {
        (
            egui::Frame::new(),
            LINE_EDIT_TEXT_INSET + RIGHT_ALIGNED_TEXT_SLACK,
        )
    } else {
        (
            egui::Frame::new().fill(ui.visuals().extreme_bg_color),
            FRAMELESS_LINE_EDIT_TEXT_INSET + RIGHT_ALIGNED_TEXT_SLACK,
        )
    };
    let frame = frame.inner_margin(egui::Margin {
        left: spec.left_inset,
        right: right_inset,
        top: text_top as i8,
        bottom: 0,
    });
    let panel = spec.frame.then(|| ui.painter().add(egui::Shape::Noop));
    let mut response = ui.add_sized(
        size,
        egui::TextEdit::singleline(text)
            .id(id)
            .font(font)
            .interactive(spec.editable)
            .frame(frame)
            .align(egui::Align2([spec.align, egui::Align::TOP]))
            .return_key(return_key)
            .desired_width(f32::INFINITY)
            .min_size(egui::vec2(0.0, size.y)),
    );
    if let Some(panel) = panel {
        let visuals = ui.visuals();
        ui.painter().set(
            panel,
            crate::widget::icons::fusion_paint::focusable_line_edit_frame(
                response.rect,
                visuals.panel_fill,
                visuals.extreme_bg_color,
                response.has_focus(),
            ),
        );
    }
    // A rejected edit still dropped the redos (its `addCommand`).
    control.history.feed(time, text);
    if *text != before && !accept(&before, text) {
        *text = before;
        if let Some(state) = state {
            egui::TextEdit::store_state(&ctx, id, state);
        }
        ctx.request_discard("an Invalid edit is undone");
    }
    if stepped {
        response.mark_changed();
    }
    control.shown = text.clone();
    ctx.data_mut(|d| d.insert_temp(id, control));
    response
}

/// `QValidator::State`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ValidatorState {
    Invalid,
    Intermediate,
    Acceptable,
}

/// The `QValidator` of a [`committed_line_edit`]. Numbers read as in Qt's
/// en_US locale: `,` groups digits, `.` is the decimal point, `E` the
/// exponent.
pub(crate) trait LineEditValidator {
    /// What a commit yields.
    type Value;
    /// `QValidator::validate`.
    fn validate(&self, text: &str) -> ValidatorState;
    /// `QValidator::fixup`: `text` rewritten as the locale writes the number
    /// it reads as, or unchanged when it reads as none.
    fn fixup(&self, text: &str) -> String;
    /// The value of Acceptable `text`.
    fn value(&self, text: &str) -> Option<Self::Value>;
}

/// `QDoubleValidator` in its default `ScientificNotation`, any number of
/// decimals, `top` +inf: silx `FloatEdit` (FloatEdit.py:55), with a `bottom`
/// where silx sets one (ComplexImageView.py:75-89).
#[derive(Clone, Copy, Debug)]
pub(crate) struct DoubleValidator {
    pub bottom: f64,
}

impl DoubleValidator {
    /// Without `setBottom`.
    pub(crate) const UNBOUNDED: Self = Self {
        bottom: f64::NEG_INFINITY,
    };
}

impl LineEditValidator for DoubleValidator {
    type Value = f64;

    /// `QDoubleValidatorPrivate::validateWithLocale` (qvalidator.cpp:657-690).
    fn validate(&self, text: &str) -> ValidatorState {
        let parsed =
            match initial_result_check(text, NumberMode::Scientific, self.bottom >= 0.0, false) {
                Ok(parsed) => parsed,
                Err(state) => return state,
            };
        match locale_double(text, &parsed.buff) {
            ToDouble { value, ok: true } if value >= self.bottom => ValidatorState::Acceptable,
            _ => ValidatorState::Intermediate,
        }
    }

    /// `QDoubleValidatorPrivate::fixupWithLocale` (qvalidator.cpp:724-765):
    /// `QLocale::toString(v, 'E', FloatingPointShortest)`, in `e` when `text`
    /// has one.
    fn fixup(&self, text: &str) -> String {
        let Some(v) = validate_chars(text, NumberMode::Scientific)
            .map(|p| c_to_double(&p.buff))
            .and_then(ToDouble::checked)
        else {
            return text.to_owned();
        };
        // `{:E}` prints the shortest digits that read back as `v`.
        let printed = format!("{:E}", if v == 0.0 { 0.0 } else { v });
        let (mantissa, exponent) = printed.split_once('E').expect("`{:E}` prints an exponent");
        let exponent: i32 = exponent.parse().expect("`{:E}` prints an integer exponent");
        let e = if text.contains('e') { 'e' } else { 'E' };
        format!("{mantissa}{e}{exponent:+03}")
    }

    fn value(&self, text: &str) -> Option<f64> {
        locale_to_double(text).checked()
    }
}

/// `QLocale::toDouble`'s value and `ok`: no number reads as 0, an overflow
/// as signed infinity and an underflow as signed zero, none of them ok
/// (`qt_asciiToDouble`, qlocale_tools.cpp:256-368).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ToDouble {
    pub value: f64,
    pub ok: bool,
}

impl ToDouble {
    const NONE: Self = Self {
        value: 0.0,
        ok: false,
    };

    /// The value when it is ok.
    fn checked(self) -> Option<f64> {
        self.ok.then_some(self.value)
    }
}

/// en_US `QLocale::toDouble`, what silx `FloatEdit.value` reads
/// (`numberToCLocale`, qlocale.cpp:4860-5014, and `qt_asciiToDouble`,
/// qlocale_tools.cpp:256-295): `text` trimmed, then a number as
/// [`DoubleValidator`] reads one, or `inf` or `nan` in any case, `inf` signed.
pub(crate) fn locale_to_double(text: &str) -> ToDouble {
    let text = text.trim();
    let value = match text.to_ascii_lowercase().as_str() {
        "inf" | "+inf" => f64::INFINITY,
        "-inf" => f64::NEG_INFINITY,
        "nan" => f64::NAN,
        _ => {
            return validate_chars(text, NumberMode::Scientific)
                .filter(|p| p.complete && !p.buff.is_empty())
                .map_or(ToDouble::NONE, |p| locale_double(text, &p.buff));
        }
    };
    ToDouble { value, ok: true }
}

/// [`locale_number`] of a double.
fn locale_double(text: &str, buff: &str) -> ToDouble {
    locale_number(text, buff, |buff| Some(c_to_double(buff))).unwrap_or(ToDouble::NONE)
}

/// `QIntValidator(bottom, top)`: silx `FrameBrowser`'s index field
/// (FrameBrowser.py:102, its range set by `setRange`, :172-184).
#[derive(Clone, Copy, Debug)]
pub(crate) struct IntValidator {
    pub bottom: i32,
    pub top: i32,
}

impl LineEditValidator for IntValidator {
    type Value = i32;

    /// `QIntValidator::validate` (qvalidator.cpp:386-424): a value out of
    /// range is Intermediate while more digits or a sign could still bring it
    /// in.
    fn validate(&self, text: &str) -> ValidatorState {
        let (b, t) = (i64::from(self.bottom), i64::from(self.top));
        let parsed = match initial_result_check(text, NumberMode::Integer, b >= 0, t < 0) {
            Ok(parsed) => parsed,
            Err(state) => return state,
        };
        let Ok(entered) = parsed.buff.parse::<i64>() else {
            return ValidatorState::Invalid;
        };
        if (b..=t).contains(&entered) {
            return match locale_number(text, &parsed.buff, |_| Some(())) {
                Some(()) => ValidatorState::Acceptable,
                None => ValidatorState::Intermediate,
            };
        }
        let too_long = || {
            let digits = parsed.buff.trim_start_matches('+').len();
            digits > t.unsigned_abs().max(1).ilog10() as usize + 1
        };
        if (entered >= 0 && entered > t && -entered < b && too_long())
            || (entered < 0 && entered < b)
        {
            ValidatorState::Invalid
        } else {
            ValidatorState::Intermediate
        }
    }

    /// `QIntValidator::fixup` (qvalidator.cpp:426-438): `QLocale::toString`,
    /// thousands grouped.
    fn fixup(&self, text: &str) -> String {
        let Some(v) =
            validate_chars(text, NumberMode::Integer).and_then(|p| p.buff.parse::<i64>().ok())
        else {
            return text.to_owned();
        };
        let sign = if v < 0 { "-" } else { "" };
        format!("{sign}{}", group_thousands(&v.unsigned_abs().to_string()))
    }

    fn value(&self, text: &str) -> Option<i32> {
        let parsed = validate_chars(text, NumberMode::Integer)?;
        locale_number(text, &parsed.buff, |buff| buff.parse().ok())
    }
}

/// The `QLocaleData::NumberMode`s the validators here parse in.
#[derive(Clone, Copy, PartialEq, Eq)]
enum NumberMode {
    Integer,
    Scientific,
}

/// `QLocaleData::ParsingResult`: the number in C-locale characters, group
/// separators dropped, and whether it is complete or still needs a digit.
struct ParsedChars {
    buff: String,
    complete: bool,
}

/// `QLocaleData::validateChars` (qlocale.cpp:5022-5114) over en_US's
/// `NumericTokenizer` (qlocale.cpp:4478-4620); `None` is Invalid.
fn validate_chars(text: &str, mode: NumberMode) -> Option<ParsedChars> {
    #[derive(PartialEq)]
    enum Part {
        Whole,
        Fractional,
        Exponent,
    }
    let mut part = Part::Whole;
    let mut last = '\0';
    let mut buff = String::with_capacity(text.len());
    let scientific = mode == NumberMode::Scientific;
    for ch in text.chars() {
        let c = match ch {
            '0'..='9' | '+' | '-' | ',' => ch,
            '\u{2212}' => '-',
            '.' if scientific => '.',
            'e' | 'E' if scientific => 'e',
            // Invisible marks the tokenizer skips.
            '\u{061C}' | '\u{200E}' | '\u{200F}' => continue,
            _ => return None,
        };
        let valid = match c {
            '.' => part == Part::Whole,
            '+' | '-' => last == '\0' || (scientific && last == 'e'),
            ',' => part == Part::Whole && last.is_ascii_digit(),
            'e' => part != Part::Exponent,
            _ => true,
        };
        if !valid {
            return None;
        }
        match c {
            '.' => part = Part::Fractional,
            'e' => part = Part::Exponent,
            _ => {}
        }
        last = c;
        if c != ',' {
            buff.push(c);
        }
    }
    Some(ParsedChars {
        buff,
        complete: !matches!(last, ',' | '-' | '+' | 'e'),
    })
}

/// `initialResultCheck` (qvalidator.cpp:363-384): the parsed text when the
/// validator must look at its value, or the state it already has. A sign
/// the range has no numbers of is Invalid.
fn initial_result_check(
    text: &str,
    mode: NumberMode,
    no_negatives: bool,
    no_positives: bool,
) -> Result<ParsedChars, ValidatorState> {
    let parsed = validate_chars(text, mode).ok_or(ValidatorState::Invalid)?;
    if parsed.buff.is_empty() {
        return Err(ValidatorState::Intermediate);
    }
    if (no_negatives && parsed.buff.starts_with('-'))
        || (no_positives && parsed.buff.starts_with('+'))
    {
        return Err(ValidatorState::Invalid);
    }
    if !parsed.complete {
        return Err(ValidatorState::Intermediate);
    }
    Ok(parsed)
}

/// en_US's `QLocale::toDouble`/`toInt` over `text`, whose C-locale `buff`
/// `parse` reads: `None` also when its digit groups are not en_US's
/// (`numberToCLocale`, qlocale.cpp:4860-5014), a first group of 1 to 3 digits
/// and then groups of 3, up to the decimal point or exponent.
fn locale_number<T>(text: &str, buff: &str, parse: impl FnOnce(&str) -> Option<T>) -> Option<T> {
    let whole = text.split(['.', 'e', 'E']).next().unwrap_or_default();
    let mut groups = whole
        .split(',')
        .map(|group| group.chars().filter(char::is_ascii_digit).count());
    let first = groups.next().unwrap_or_default();
    let mut rest = groups.peekable();
    let grouped = rest.peek().is_some();
    if grouped && !((1..=3).contains(&first) && rest.all(|digits| digits == 3)) {
        return None;
    }
    parse(buff)
}

/// `qt_asciiToDouble` (qlocale_tools.cpp:256-368) over a C-locale number:
/// not ok on garbage, on overflow, and on underflow to zero of a number with
/// a non-zero digit before its exponent.
fn c_to_double(buff: &str) -> ToDouble {
    let Ok(value) = buff.parse::<f64>() else {
        return ToDouble::NONE;
    };
    let mantissa = buff.split(['e', 'E']).next().unwrap_or_default();
    let underflow = value == 0.0 && mantissa.bytes().any(|b| matches!(b, b'1'..=b'9'));
    ToDouble {
        value,
        ok: value.is_finite() && !underflow,
    }
}

/// The text and value `editingFinished` commits: `text` when Acceptable,
/// otherwise its fixup when that is (`QWidgetLineControl::fixup`,
/// qwidgetlinecontrol.cpp:421-436).
fn finished<V: LineEditValidator>(validator: &V, text: &str) -> Option<(String, V::Value)> {
    let text = if validator.validate(text) == ValidatorState::Acceptable {
        text.to_owned()
    } else {
        Some(validator.fixup(text))
            .filter(|f| validator.validate(f) == ValidatorState::Acceptable)?
    };
    let value = validator.value(&text)?;
    Some((text, value))
}

/// The text a [`committed_line_edit`] holds, and whether `setText` or an edit
/// changed it since the last commit (`QLineEditPrivate::edited`).
#[derive(Clone)]
struct Editing {
    text: String,
    edited: bool,
}

/// A [`committed_line_edit`] or an [`item_text`] holding its own text
/// instead of its model's.
#[derive(Clone)]
enum Held {
    /// Focused: the text being edited.
    Editing(Editing),
    /// A focused [`Field::ItemEditor`]: the text being edited, and the editor
    /// data its last `setEditorData` put in it.
    ItemEditing {
        editing: Editing,
        editor_data: String,
    },
    /// Unfocused over text its focus-out did not commit, or committed, which
    /// Qt's field keeps until `setText`: until its model shows other text
    /// than `model`.
    Kept { editing: Editing, model: String },
    /// Unfocused over the text its focus-out committed: the model's text at
    /// the next draw is the caller's take on that commit, not a `setText`,
    /// and becomes the `model` it is [`Held::Kept`] over.
    Committed(Editing),
}

/// What a field's last draw left it editing.
enum WasEditing {
    No,
    LineEdit,
    Item { editor_data: String },
}

/// What silx's `setText` on the field `id` does: from its next draw it shows
/// its model's text, focused or not, and its history is cleared.
pub(crate) fn reset_field(ctx: &egui::Context, id: egui::Id) {
    ctx.data_mut(|d| {
        d.remove::<Held>(id);
        d.remove::<LineControl>(id);
    });
}

/// What the field `id` over the model's text `value` holds this draw, and
/// what it was editing.
fn held_editing(ctx: &egui::Context, id: egui::Id, value: &str) -> (Editing, WasEditing) {
    match ctx.data(|d| d.get_temp::<Held>(id)) {
        Some(Held::Editing(editing)) => (editing, WasEditing::LineEdit),
        Some(Held::ItemEditing {
            editing,
            editor_data,
        }) => (editing, WasEditing::Item { editor_data }),
        Some(Held::Kept { editing, model }) if model == value => (editing, WasEditing::No),
        Some(Held::Committed(editing)) => {
            let model = value.to_owned();
            let kept = Held::Kept {
                editing: editing.clone(),
                model,
            };
            ctx.data_mut(|d| d.insert_temp(id, kept));
            (editing, WasEditing::No)
        }
        kept => {
            if kept.is_some() {
                // `setText` replaces a kept text.
                reset_field(ctx, id);
            }
            // The model's text came by `setText`, which marks the field
            // edited (qlineedit_p.cpp:262-266).
            let editing = Editing {
                text: value.to_owned(),
                edited: true,
            };
            (editing, WasEditing::No)
        }
    }
}

/// The text of the `QTableWidgetItem` `id` over its model's text `model`:
/// what [`set_item_text`] gave it, kept as a [`committed_line_edit`] keeps
/// a committed text, or else `model`.
pub(crate) fn item_text(ctx: &egui::Context, id: egui::Id, model: &str) -> String {
    held_editing(ctx, id, model).0.text
}

/// The delegate's commit of `text` into the item `id` (`setModelData`): the
/// item shows it until its model shows other text than at its next draw.
pub(crate) fn set_item_text(ctx: &egui::Context, id: egui::Id, text: String) {
    let committed = Held::Committed(Editing {
        text,
        edited: false,
    });
    ctx.data_mut(|d| d.insert_temp(id, committed));
}

/// The text the field `id` holds instead of its model's, if it holds one.
fn held_text(ctx: &egui::Context, id: egui::Id) -> Option<String> {
    ctx.data(|d| d.get_temp::<Held>(id)).map(|held| match held {
        Held::Editing(editing)
        | Held::ItemEditing { editing, .. }
        | Held::Kept { editing, .. }
        | Held::Committed(editing) => editing.text,
    })
}

/// silx `FloatEdit.value()` over a field's `text`: the value en_US
/// `toDouble` reads, which the field then shows when it is not ok
/// (FloatEdit.py:62-68): 0 for no number, infinity for an overflow.
pub(crate) fn float_edit_value(text: &mut String) -> f64 {
    let ToDouble { value, ok } = locale_to_double(text);
    if !ok {
        *text = float_edit_text(value);
    }
    value
}

/// [`float_edit_value`] of the [`float_edit`] `id` whose model is `value`,
/// which the caller sets to what this returns.
pub(crate) fn float_field_value(ctx: &egui::Context, id: egui::Id, value: f64) -> f64 {
    let mut text = held_text(ctx, id).unwrap_or_else(|| float_edit_text(value));
    let held = text.clone();
    let v = float_edit_value(&mut text);
    if text != held {
        reset_field(ctx, id);
    }
    v
}

/// The text a [`committed_line_edit`]'s edit ended on, and its value when it
/// committed.
pub(crate) type EditEnd<T> = (String, Option<T>);

/// What a committed field is in Qt, which decides how its edit ends.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Field<'a> {
    /// A `QLineEdit`: see [`committed_line_edit`].
    LineEdit,
    /// An item view's delegate editor, which opens holding `editor_data`
    /// (`setEditorData`): Enter and losing focus commit whenever the text or
    /// its fixup is Acceptable, edited or not, and close the editor, so the
    /// cell shows its model again; Escape closes it without a commit
    /// (qabstractitemdelegate.cpp:488-529).
    ItemEditor { editor_data: &'a str },
}

/// silx's `FloatEdit` and `FrameBrowser` index field: a [`line_edit_with`]
/// whose `QValidator` vets every edit and which commits on
/// `editingFinished`. `value` is the model's text,
/// shown while the field holds no text of its own; once it has focus the
/// field keeps its own text, starting from `value`.
///
/// An edit that turns the text Invalid is undone (`QWidgetLineControl::
/// finishChange`, qwidgetlinecontrol.cpp:675-700). Enter commits when the
/// text, or its fixup, is Acceptable, and keeps focus and that text
/// (qwidgetlinecontrol.cpp:1634-1644). Losing focus commits the same when
/// `setText` or an edit changed the text since the last commit
/// (qlineedit.cpp:1870, qlineedit_p.cpp:262-266); the field keeps its text,
/// committed or not, until the model's text changes other than by taking
/// the commit.
/// The text comes back once when the edit ends, with its value when it
/// committed, and the response is then marked changed: a model that keeps
/// the text holds what Qt's field holds.
pub(crate) fn committed_line_edit<V: LineEditValidator>(
    ui: &mut Ui,
    id: egui::Id,
    value: &str,
    validator: &V,
    spec: LineEditSpec,
) -> (egui::Response, Option<EditEnd<V::Value>>) {
    committed_field(ui, id, value, validator, spec, Field::LineEdit)
}

/// A line edit without a `QValidator`: every text is Acceptable.
struct AnyText;

impl LineEditValidator for AnyText {
    type Value = ();

    fn validate(&self, _: &str) -> ValidatorState {
        ValidatorState::Acceptable
    }

    fn fixup(&self, text: &str) -> String {
        text.to_owned()
    }

    fn value(&self, _: &str) -> Option<()> {
        Some(())
    }
}

/// `QStyledItemDelegate`'s default editor of a string item, opening on
/// `editor_data`: a [`Field::ItemEditor`] without a validator. Returns the
/// text Enter or losing focus committed, equal to `editor_data` or not.
pub(crate) fn item_text_editor(
    ui: &mut Ui,
    id: egui::Id,
    editor_data: &str,
    spec: LineEditSpec,
) -> (egui::Response, Option<String>) {
    let field = Field::ItemEditor { editor_data };
    let (response, end) = committed_field(ui, id, editor_data, &AnyText, spec, field);
    (response, end.map(|(text, _)| text))
}

/// [`committed_line_edit`] as a `field`.
fn committed_field<V: LineEditValidator>(
    ui: &mut Ui,
    id: egui::Id,
    value: &str,
    validator: &V,
    spec: LineEditSpec,
    field: Field<'_>,
) -> (egui::Response, Option<EditEnd<V::Value>>) {
    let ctx = ui.ctx().clone();
    let (mut editing, was) = held_editing(&ctx, id, value);
    let was_editing = !matches!(was, WasEditing::No);
    let before = editing.text.clone();
    let invalid = |text: &str| validator.validate(text) == ValidatorState::Invalid;
    let accept = |before: &str, after: &str| !invalid(after) || invalid(before);
    let mut response = text_edit(ui, id, &mut editing.text, spec, None, accept);
    response.flags.remove(egui::response::Flags::CHANGED);
    if editing.text != before {
        editing.edited = true;
    }
    let mut committed = None;
    let mut ended = None;
    if response.has_focus() {
        let took = match field {
            Field::LineEdit => None,
            Field::ItemEditor { editor_data } => {
                let took =
                    matches!(&was, WasEditing::Item { editor_data: took } if took == editor_data);
                if !took {
                    // On open, and on `dataChanged` of the open editor's
                    // index (qabstractitemview.cpp:3417-3431), its
                    // `setEditorData` is a `setText`.
                    reset_field(&ctx, id);
                    if editing.text != editor_data {
                        editing.text = editor_data.to_owned();
                        ctx.request_discard("the editor takes its editor data");
                    }
                }
                Some(editor_data)
            }
        };
        if ui.input(|i| i.key_pressed(egui::Key::Enter)) {
            committed = finished(validator, &editing.text);
        }
        if committed.is_some() && matches!(field, Field::ItemEditor { .. }) {
            // `_q_commitDataAndCloseEditor`.
            ui.memory_mut(|m| m.surrender_focus(id));
            reset_field(&ctx, id);
        } else {
            if let Some((text, _)) = &committed {
                editing = Editing {
                    text: text.clone(),
                    edited: false,
                };
            }
            let held = match took {
                None => Held::Editing(editing),
                Some(editor_data) => Held::ItemEditing {
                    editing,
                    editor_data: editor_data.to_owned(),
                },
            };
            ui.data_mut(|d| d.insert_temp(id, held));
        }
    } else if was_editing {
        if field != Field::LineEdit {
            // The delegate destroys the editor.
            reset_field(&ctx, id);
        }
        let commits = match field {
            Field::LineEdit => editing.edited,
            Field::ItemEditor { .. } => !ui.input(|i| i.key_pressed(egui::Key::Escape)),
        };
        if commits {
            committed = finished(validator, &editing.text);
        }
        if field == Field::LineEdit {
            let held = match &committed {
                Some((text, _)) => Held::Committed(Editing {
                    text: text.clone(),
                    edited: false,
                }),
                None => {
                    ended = Some((editing.text.clone(), None));
                    let model = value.to_owned();
                    Held::Kept { editing, model }
                }
            };
            ui.data_mut(|d| d.insert_temp(id, held));
        }
    }
    if committed.is_some() {
        response.mark_changed();
    }
    (
        response,
        committed.map(|(text, v)| (text, Some(v))).or(ended),
    )
}

/// The text silx `FloatEdit.setValue` gives `v`, `QLocale::toString(v, 'g')`
/// in en_US (FloatEdit.py:70-82): `%g`, the whole part's thousands grouped
/// and zero unsigned.
pub(crate) fn float_edit_text(v: f64) -> String {
    let g = crate::widget::profile_window::format_g(if v == 0.0 { 0.0 } else { v });
    if g.contains(|c: char| !matches!(c, '0'..='9' | '-' | '.')) {
        return g;
    }
    let (sign, unsigned) = g.strip_prefix('-').map_or(("", g.as_str()), |u| ("-", u));
    let (whole, fraction) = unsigned.split_at(unsigned.find('.').unwrap_or(unsigned.len()));
    format!("{sign}{}{fraction}", group_thousands(whole))
}

/// `digits` with a `,` before each group of three from the right, as en_US
/// groups a number's whole part.
fn group_thousands(digits: &str) -> String {
    let mut grouped = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, digit) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(digit);
    }
    grouped
}

/// silx `FloatEdit` over `value`: a committed `field` `id` showing `value` as
/// [`float_edit_text`], and the value a commit reads.
pub(crate) fn float_edit(
    ui: &mut Ui,
    id: egui::Id,
    value: f64,
    spec: LineEditSpec,
    field: Field<'_>,
) -> (egui::Response, Option<f64>) {
    let shown = float_edit_text(value);
    let validator = DoubleValidator::UNBOUNDED;
    let (response, committed) = committed_field(ui, id, &shown, &validator, spec, field);
    (response, committed.and_then(|(_, v)| v))
}

/// silx `QSpinBox`: a white rounded field holding the value, with a pair of
/// step arrows at its right edge. Returns the response of the whole box, marked
/// changed when the value moved.
pub(crate) fn spin_box(
    ui: &mut Ui,
    value: &mut u8,
    range: std::ops::RangeInclusive<u8>,
    caption: egui::Id,
    tooltip: &str,
    up_label: &str,
    down_label: &str,
) -> egui::Response {
    let spec = SpinSpec {
        range,
        decimals: None,
        step: |v: u8, up| {
            if up {
                v.saturating_add(1)
            } else {
                v.saturating_sub(1)
            }
        },
        caption,
        tooltip,
        up_label,
        down_label,
    };
    spin_box_by(ui, value, &spec)
}

/// The `QValidator` of a spin box's line edit over `min..=max`: `QSpinBox`'s,
/// or with `decimals` `QDoubleSpinBox`'s (`validateAndInterpret`,
/// qspinbox.cpp:1079-1150, 1230-1386), in en_US, its text trimmed.
#[derive(Clone, Copy)]
struct SpinValidator {
    min: f64,
    max: f64,
    decimals: Option<usize>,
}

impl SpinValidator {
    /// `QDoubleSpinBoxPrivate::round` (qspinbox.cpp:1218-1221): `v` at
    /// `decimals`, as `setValue` and `setRange` take it (665, 866).
    fn round(&self, v: f64) -> f64 {
        match self.decimals {
            Some(d) => format!("{v:.d$}").parse().unwrap_or(v),
            None => v,
        }
    }

    /// `QAbstractSpinBoxPrivate::setValue` (qabstractspinbox.cpp:1714):
    /// `v` rounded, then bounded to the range.
    fn set_value(&self, v: f64) -> f64 {
        self.round(v).clamp(self.min, self.max)
    }

    /// `textFromValue` (qspinbox.cpp:479-497, 962-971): no group separators,
    /// and `decimals` fixed.
    fn text(&self, v: f64) -> String {
        match self.decimals {
            Some(d) => format!("{v:.d$}"),
            None => format!("{v}"),
        }
    }

    /// The value of `text` when Acceptable, else its state.
    fn read(&self, text: &str) -> Result<f64, ValidatorState> {
        let copy = text.trim();
        match self.decimals {
            None => self.read_int(copy),
            Some(decimals) => self.read_double(copy, decimals),
        }
    }

    /// A read number `num` against the range.
    fn in_range(&self, num: f64) -> Result<f64, ValidatorState> {
        let (min, max) = (self.min, self.max);
        if (min..=max).contains(&num) {
            Ok(num)
        } else if max == min || (num >= 0.0 && num > max) || (num < 0.0 && num < min) {
            Err(ValidatorState::Invalid)
        } else {
            Err(ValidatorState::Intermediate)
        }
    }

    /// `QSpinBoxPrivate::validateAndInterpret` over trimmed `copy`.
    fn read_int(&self, copy: &str) -> Result<f64, ValidatorState> {
        let (min, max) = (self.min, self.max);
        if max != min
            && (copy.is_empty() || (min < 0.0 && copy == "-") || (max >= 0.0 && copy == "+"))
        {
            return Err(ValidatorState::Intermediate);
        }
        // Even `-0`, without negatives in the range.
        if copy.starts_with('-') && min >= 0.0 {
            return Err(ValidatorState::Invalid);
        }
        // en_US `QLocale::toInt`.
        let to_int = |text: &str| {
            let parsed = validate_chars(text, NumberMode::Integer)
                .filter(|p| p.complete && !p.buff.is_empty())?;
            locale_number(text, &parsed.buff, |buff| buff.parse::<i32>().ok())
        };
        let mut num = to_int(copy);
        if num.is_none() && (max >= 1000.0 || min <= -1000.0) && !copy.contains(",,") {
            num = to_int(&copy.replace(',', ""));
        }
        self.in_range(num.ok_or(ValidatorState::Invalid)?.into())
    }

    /// `QDoubleSpinBoxPrivate::validateAndInterpret` over trimmed `copy`,
    /// but for its `.` typed on the `.` moving the caret over it.
    fn read_double(&self, copy: &str, decimals: usize) -> Result<f64, ValidatorState> {
        use ValidatorState::{Intermediate, Invalid};
        let (min, max) = (self.min, self.max);
        let sign = |c: char| (max >= 0.0 && c == '+') || (min <= 0.0 && c == '-');
        let chars: Vec<char> = copy.chars().collect();
        match chars[..] {
            [] if max == min => return Err(Invalid),
            [] => return Err(Intermediate),
            [c] if c == '.' || sign(c) => return Err(Intermediate),
            [s, '.'] if sign(s) => return Err(Intermediate),
            _ => {}
        }
        if copy.starts_with(',') {
            return Err(Invalid);
        }
        match chars.iter().position(|&c| c == '.') {
            Some(dec) => {
                let fraction = &chars[dec + 1..];
                if fraction.len() > decimals
                    || fraction.iter().any(|&c| c.is_whitespace() || c == ',')
                {
                    return Err(Invalid);
                }
            }
            // A group separator after another or after a space.
            None => {
                if matches!(chars[..], [.., c, ','] if c == ',' || c.is_whitespace()) {
                    return Err(Invalid);
                }
            }
        }
        let mut read = locale_to_double(copy);
        if !read.ok {
            if (max < 1000.0 && min > -1000.0 && copy.contains(',')) || copy.contains(",,") {
                return Err(Invalid);
            }
            read = locale_to_double(&copy.replace(',', ""));
        }
        self.in_range(read.checked().ok_or(Invalid)?)
    }
}

impl LineEditValidator for SpinValidator {
    type Value = f64;

    fn validate(&self, text: &str) -> ValidatorState {
        self.read(text).err().unwrap_or(ValidatorState::Acceptable)
    }

    /// `QSpinBox::fixup` and `QDoubleSpinBox::fixup` (qspinbox.cpp:540-544,
    /// 1011-1014): the group separators dropped.
    fn fixup(&self, text: &str) -> String {
        text.replace(',', "")
    }

    fn value(&self, text: &str) -> Option<f64> {
        self.read(text).ok()
    }
}

/// What a spin box keeps between draws: its `QLineEdit`'s text, and
/// `QAbstractSpinBoxPrivate`'s `value` and `pendingEmit`.
#[derive(Clone)]
struct SpinLine {
    text: String,
    /// The value the box last took, a double as in Qt; the caller's value
    /// other than it as its type holds it came by `setValue`.
    value: f64,
    /// An edit left the text other than Acceptable, so not the value's.
    pending: bool,
}

impl SpinLine {
    /// The line of the spin box `id` over the caller's `value`: what it
    /// kept while `held` (its value as the caller's type holds it) is
    /// `value`, else `setValue(value)` and the value's text (`updateEdit`).
    fn load(
        ctx: &egui::Context,
        id: egui::Id,
        value: f64,
        validator: &SpinValidator,
        held: impl Fn(f64) -> f64,
    ) -> Self {
        ctx.data(|d| d.get_temp::<Self>(id))
            .filter(|line| held(line.value).to_bits() == value.to_bits())
            .unwrap_or_else(|| {
                let value = validator.set_value(value);
                Self {
                    text: validator.text(value),
                    value,
                    pending: false,
                }
            })
    }
}

/// One draw of the spin box whose line edit is `id`: its [`SpinLine`], and
/// how its value steps.
struct SpinField<'s> {
    ctx: egui::Context,
    id: egui::Id,
    validator: SpinValidator,
    /// One step from a value, up or down, clamped to the range.
    step: &'s dyn Fn(f64, bool) -> f64,
    line: SpinLine,
}

impl SpinField<'_> {
    /// `QAbstractSpinBox::stepEnabled` (qabstractspinbox.cpp:544-559), on
    /// the value rather than on pending text.
    fn step_enabled(&self, up: bool) -> bool {
        if up {
            self.line.value < self.validator.max
        } else {
            self.line.value > self.validator.min
        }
    }

    /// A key, an arrow or the wheel asking for `steps`: nothing unless
    /// `stepEnabled` allows their direction (qabstractspinbox.cpp:993,
    /// 1117, 1607), else `stepBy` (618-651). Pending text is
    /// interpreted first and, unless it was Acceptable, the value does not
    /// step; the value's text is then all selected
    /// (`SH_SpinBox_SelectOnStep`, qcommonstyle.cpp:5396).
    fn step_by(&mut self, steps: i32) {
        let up = steps > 0;
        if steps == 0 || !self.step_enabled(up) {
            return;
        }
        let mut dontstep = false;
        if self.line.pending {
            dontstep = self.validator.validate(&self.line.text) != ValidatorState::Acceptable;
            self.interpret();
        }
        if !dontstep {
            for _ in 0..steps.unsigned_abs() {
                if !self.step_enabled(up) {
                    break;
                }
                self.line.value = (self.step)(self.line.value, up);
            }
        }
        self.update_edit(true);
    }

    /// `QAbstractSpinBoxPrivate::interpret` (qabstractspinbox.cpp:1846-1880):
    /// the value the text or its fixup reads as when Acceptable, else the
    /// value kept (`CorrectToPreviousValue`).
    fn interpret(&mut self) {
        if let Some((_, v)) = finished(&self.validator, &self.line.text) {
            self.line.value = v;
        }
        self.line.pending = false;
    }

    /// `updateEdit` (qabstractspinbox.cpp:1738-1763): the value's text set
    /// unless shown, the caret at its end; with `select_all`, `selectAll`.
    fn update_edit(&mut self, select_all: bool) {
        let text = self.validator.text(self.line.value);
        let selection = line_selection(&text, select_all);
        if text != self.line.text {
            set_line_text(&self.ctx, self.id, &mut self.line.text, text, selection);
        } else if select_all {
            select_line(&self.ctx, self.id, selection);
        }
    }

    /// The user edited the text, leaving the caret at `caret`. The spin
    /// box's validator trims it, moving the caret back by what it removed
    /// (`stripped`, qabstractspinbox.cpp:1414-1440, qspinbox.cpp:1137,
    /// 1379), and `finishChange` sets the trimmed text
    /// (qwidgetlinecontrol.cpp:686-690). With `keyboardTracking`,
    /// Acceptable text is the value at once, other is pending
    /// (`editorTextChanged`, qabstractspinbox.cpp:1477-1495).
    fn edited(&mut self, caret: usize) {
        let trimmed = self.line.text.trim();
        if trimmed != self.line.text {
            let removed = self.line.text.chars().count() - trimmed.chars().count();
            let text = trimmed.to_owned();
            let len = text.chars().count();
            let caret = caret
                .checked_sub(removed)
                .filter(|&c| c <= len)
                .unwrap_or(len);
            let selection = egui::text::CCursorRange::one(egui::text::CCursor::new(caret));
            set_line_text(&self.ctx, self.id, &mut self.line.text, text, selection);
        }
        match self.validator.read(&self.line.text) {
            Ok(v) => {
                self.line.value = v;
                self.line.pending = false;
            }
            Err(_) => self.line.pending = true,
        }
    }

    /// Enter (`keyPressEvent`, qabstractspinbox.cpp:1015-1024): the history
    /// cleared, the text interpreted and all selected, the focus kept.
    fn enter(&mut self) {
        self.interpret();
        let text = self.validator.text(self.line.value);
        let selection = line_selection(&text, true);
        set_line_text(&self.ctx, self.id, &mut self.line.text, text, selection);
    }

    /// `focusOutEvent` (qabstractspinbox.cpp:1142-1155): pending text
    /// interpreted, then the value's text.
    fn focus_out(&mut self) {
        if self.line.pending {
            self.interpret();
        }
        self.update_edit(false);
    }
}

/// All of `text` selected, or the caret at its end.
fn line_selection(text: &str, all: bool) -> egui::text::CCursorRange {
    let end = egui::text::CCursor::new(text.chars().count());
    if all {
        egui::text::CCursorRange::two(egui::text::CCursor::new(0), end)
    } else {
        egui::text::CCursorRange::one(end)
    }
}

/// `selection` in the field `id`, shown at the next pass.
fn select_line(ctx: &egui::Context, id: egui::Id, selection: egui::text::CCursorRange) {
    let mut state = egui::TextEdit::load_state(ctx, id).unwrap_or_default();
    state.cursor.set_char_range(Some(selection));
    egui::TextEdit::store_state(ctx, id, state);
    ctx.request_repaint();
}

/// `QLineEdit::setText(text)` on the field `id` shown as `shown`, clearing
/// its history (qwidgetlinecontrol.cpp:748-750), then `selection`. The pass
/// is drawn again to show it.
fn set_line_text(
    ctx: &egui::Context,
    id: egui::Id,
    shown: &mut String,
    text: String,
    selection: egui::text::CCursorRange,
) {
    select_line(ctx, id, selection);
    let control = LineControl {
        history: TextHistory::default(),
        shown: text.clone(),
    };
    ctx.data_mut(|d| d.insert_temp(id, control));
    *shown = text;
    ctx.request_discard("the spin box sets its text");
}

/// `Qt::WA_KeyboardFocusChange` of each window (viewport): whether its last
/// focus change came from the keyboard. Tab and Backtab set it and every other
/// focus change clears it (qapplication.cpp:1527-1533).
// egui has no shortcut that focuses a widget (`ShortcutFocusReason`).
#[derive(Default)]
struct KeyboardFocusChange {
    windows: std::collections::HashMap<egui::ViewportId, WindowFocus>,
}

#[derive(Default)]
struct WindowFocus {
    focused: Option<egui::Id>,
    tab_pass: Option<u64>,
    from_keyboard: bool,
}

impl KeyboardFocusChange {
    /// Bring the current window up to date and return its flag. Safe to call any
    /// number of times in a pass.
    fn observe(&mut self, ctx: &egui::Context) -> bool {
        let pass = ctx.cumulative_pass_nr();
        let tab = ctx.input(|i| i.key_pressed(egui::Key::Tab));
        let focused = ctx.memory(|m| m.focused());
        let window = self.windows.entry(ctx.viewport_id()).or_default();
        if tab {
            window.tab_pass = Some(pass);
        }
        // egui hands Shift+Tab's focus over one pass after the key.
        let tabbed = window.tab_pass.is_some_and(|at| pass <= at + 1);
        if focused.is_some() {
            if tabbed {
                window.from_keyboard = true;
            } else if focused != window.focused {
                window.from_keyboard = false;
            }
        }
        window.focused = focused;
        window.from_keyboard
    }
}

impl egui::Plugin for KeyboardFocusChange {
    fn debug_name(&self) -> &'static str {
        "fusion keyboard focus"
    }

    fn on_end_pass(&mut self, ui: &mut Ui) {
        self.observe(ui.ctx());
    }
}

/// Whether Fusion outlines `response`: `State_HasFocus` with
/// `State_KeyboardFocusChange` (qfusionstyle.cpp:2349-2350).
pub(crate) fn keyboard_focus(ui: &Ui, response: &egui::Response) -> bool {
    let windows = ui.ctx().plugin_or_default::<KeyboardFocusChange>();
    let from_keyboard = windows.lock().observe(ui.ctx());
    from_keyboard && response.has_focus()
}

/// Whether the focus `response` gained came by Tab or Backtab
/// (`Qt::TabFocusReason`, `Qt::BacktabFocusReason`): egui moves it on the
/// pass of a Tab, and on the next for a Backtab (memory/mod.rs:660-670).
fn tab_focused(ui: &Ui, response: &egui::Response) -> bool {
    let id = egui::Id::unique("form::tab_pass");
    let pass = ui.ctx().cumulative_pass_nr();
    if ui.input(|i| i.key_pressed(egui::Key::Tab)) {
        ui.data_mut(|d| d.insert_temp(id, pass));
    }
    response.gained_focus()
        && ui
            .data(|d| d.get_temp::<u64>(id))
            .is_some_and(|tab| pass.saturating_sub(tab) <= 1)
}

/// What [`spin_box_by`] shows: `decimals` makes it a `QDoubleSpinBox` with
/// that many, `None` a `QSpinBox`; `step(value, up)` is the value one arrow
/// press moves to (clamped to `range`).
pub(crate) struct SpinSpec<'a, T> {
    pub range: std::ops::RangeInclusive<T>,
    pub decimals: Option<usize>,
    pub step: fn(T, bool) -> T,
    pub caption: egui::Id,
    pub tooltip: &'a str,
    pub up_label: &'a str,
    pub down_label: &'a str,
}

impl<T: egui::emath::Numeric> SpinSpec<'_, T> {
    /// The validator of the box's line edit, over the range `setRange` takes
    /// (rounded, qspinbox.cpp:866).
    fn validator(&self) -> SpinValidator {
        let raw = SpinValidator {
            min: self.range.start().to_f64(),
            max: self.range.end().to_f64(),
            decimals: self.decimals,
        };
        SpinValidator {
            min: raw.round(raw.min),
            max: raw.round(raw.max),
            ..raw
        }
    }
}

/// [`spin_box`] over any numeric value, as wide as Fusion sizes it to its
/// widest text.
pub(crate) fn spin_box_by<T: egui::emath::Numeric>(
    ui: &mut Ui,
    value: &mut T,
    spec: &SpinSpec<'_, T>,
) -> egui::Response {
    let validator = spec.validator();
    let font = egui::TextStyle::Body.resolve(ui.style());
    let (min, max) = (validator.text(validator.min), validator.text(validator.max));
    let width = spin_box_width(ui.ctx(), &font, &min, &max);
    spin_box_by_width(ui, value, spec, width)
}

/// [`spin_box_by`] with an explicit outer `width` in px (silx's
/// `ColormapDialog` gamma `QDoubleSpinBox` is stretched to 242 px);
/// [`body_spin_box_height`] high.
pub(crate) fn spin_box_by_width<T: egui::emath::Numeric>(
    ui: &mut Ui,
    value: &mut T,
    spec: &SpinSpec<'_, T>,
    width: f32,
) -> egui::Response {
    let SpinSpec {
        step,
        caption,
        tooltip,
        up_label,
        down_label,
        ..
    } = spec;
    let validator = spec.validator();
    let (min, max) = (validator.min, validator.max);
    // `stepBy`'s `bound(value + singleStep * steps)`
    // (qabstractspinbox.cpp:644), the step in the caller's type.
    let step_once = |v: f64, up: bool| step(T::from_f64(v), up).to_f64().clamp(min, max);
    let held = |v: f64| T::from_f64(v).to_f64();
    let ctx = ui.ctx().clone();
    let id = caption.with("spin_field");
    let start = value.to_f64();
    let mut spin = SpinField {
        line: SpinLine::load(&ctx, id, start, &validator, held),
        ctx: ctx.clone(),
        id,
        validator,
        step: &step_once,
    };
    // An exact `QSpinBox::sizeHint` slot, whatever the parent layout's
    // available height. Every part sits at Fusion's fixed rects in it, so no
    // content can move or resize another.
    let height = body_spin_box_height(ui);
    let slot = egui::vec2(width, height);
    let outer = ui.allocate_ui_with_layout(
        slot,
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            ui.set_min_size(slot);
            let bounds = egui::Rect::from_min_size(ui.max_rect().min, slot);
            // The frame and the button column, under the value and the
            // arrows.
            let visuals = ui.visuals();
            ui.painter()
                .add(crate::widget::icons::fusion_paint::spin_box_frame(
                    bounds,
                    visuals.panel_fill,
                    visuals.extreme_bg_color,
                ));
            // The focused box's keys, before the line edit takes them
            // (`keyPressEvent`, qabstractspinbox.cpp:982-1013): Up and
            // Down a step, ten with Ctrl (`SH_SpinBox_StepModifier`),
            // Page Up and Page Down ten.
            if ui.is_enabled() && ctx.memory(|m| m.has_focus(id)) {
                use egui::{Key, Modifiers};
                // Ctrl first: the patterns without it match Shift and Alt.
                for (modifiers, key, steps) in [
                    (Modifiers::COMMAND, Key::ArrowUp, 10),
                    (Modifiers::COMMAND, Key::ArrowDown, -10),
                    (Modifiers::COMMAND, Key::PageUp, 10),
                    (Modifiers::COMMAND, Key::PageDown, -10),
                    (Modifiers::NONE, Key::ArrowUp, 1),
                    (Modifiers::NONE, Key::ArrowDown, -1),
                    (Modifiers::NONE, Key::PageUp, 10),
                    (Modifiers::NONE, Key::PageDown, -10),
                ] {
                    for _ in 0..ui.input_mut(|i| i.count_and_consume_key(modifiers, key)) {
                        spin.step_by(steps);
                    }
                }
            }
            // Fusion's `SC_SpinBoxEditField`, 3 px inside the box and clear
            // of the buttons (qfusionstyle.cpp:2931-2936), holds a
            // frameless `QLineEdit` drawing the value in the box's font,
            // 2 px in and left-aligned, with the I-beam over it
            // (qlineedit_p.cpp:218).
            let edit = egui::Rect::from_min_size(
                bounds.min + egui::vec2(3.0, 3.0),
                egui::vec2(width - 20.0, height - 6.0),
            );
            let layout =
                egui::Layout::left_to_right(egui::Align::Min).with_main_align(egui::Align::Min);
            let before = spin.line.text.clone();
            let field = ui
                .scope_builder(egui::UiBuilder::new().max_rect(edit).layout(layout), |ui| {
                    let spec = LineEditSpec {
                        size: Some(edit.size()),
                        align: egui::Align::LEFT,
                        frame: false,
                        left_inset: FRAMELESS_LINE_EDIT_TEXT_INSET,
                        editable: true,
                    };
                    // `finishChange` undoes an edit to Invalid text
                    // (qwidgetlinecontrol.cpp:693-700).
                    let invalid = |text: &str| validator.validate(text) == ValidatorState::Invalid;
                    let field =
                        text_edit(ui, id, &mut spin.line.text, spec, None, |before, after| {
                            !invalid(after) || invalid(before)
                        });
                    crate::widget::icons::qt_tool_tip(field.labelled_by(*caption), tooltip)
                })
                .inner;
            if spin.line.text != before {
                let caret = egui::TextEdit::load_state(&ctx, id)
                    .and_then(|state| state.cursor.char_range())
                    .map_or(usize::MAX, |range| range.primary.index.into());
                spin.edited(caret);
            }
            if field.has_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                spin.enter();
            }
            // `focusInEvent` (qabstractspinbox.cpp:1127-1135).
            if tab_focused(ui, &field) {
                spin.update_edit(true);
            }
            if field.lost_focus() {
                spin.focus_out();
            }
            let buttons = spin_box_buttons(bounds);
            let arrows = caption.with("spin_arrows");
            for (i, ((up, label), rect)) in [(true, *up_label), (false, *down_label)]
                .into_iter()
                .zip(buttons)
                .enumerate()
            {
                // Placed on the column rather than laid out, so the
                // digits never widen the box.
                let r = ui.interact(rect, arrows.with(i), egui::Sense::click());
                r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, label));
                // A press on the button focuses the box
                // (`Qt::WheelFocus` holds `ClickFocus`,
                // qabstractspinbox.cpp:1568), which egui's line edit
                // gives up on the click.
                if r.is_pointer_button_down_on() || r.clicked() {
                    ctx.memory_mut(|m| m.request_focus(id));
                }
                let enabled = spin.step_enabled(up);
                // Fusion paints the arrow in the window text colour at
                // alpha 160, or 80 when the step is unavailable.
                let [red, green, blue, _] = ui.visuals().text_color().to_array();
                let alpha = if enabled { 160 } else { 80 };
                let color = egui::Color32::from_rgba_unmultiplied(red, green, blue, alpha);
                // The up arrow is centred 1 px lower
                // (qfusionstyle.cpp:1888-1891).
                let arrow_rect = if up {
                    rect.with_max_y(rect.max.y + 1.0)
                } else {
                    rect
                };
                crate::widget::icons::qt_fusion_draw_arrow(ui.painter(), arrow_rect, up, color);
                if r.clicked() {
                    spin.step_by(if up { 1 } else { -1 });
                }
            }
            field
        },
    );
    let (field, mut response) = (outer.inner, outer.response);
    // A disabled box takes no wheel event, which then scrolls its parent.
    if ui.is_enabled() && response.contains_pointer() {
        spin.step_by(take_wheel_steps(ui, *caption));
    }
    if held(spin.line.value).to_bits() != start.to_bits() {
        *value = T::from_f64(spin.line.value);
        response.mark_changed();
    }
    // `QAccessibleAbstractSpinBox`: a spin box with its value and range.
    let now = spin.line.value;
    ctx.accesskit_node_builder(field.id, |node| {
        node.set_role(egui::accesskit::Role::SpinButton);
        node.set_numeric_value(now);
        node.set_min_numeric_value(min);
        node.set_max_numeric_value(max);
    });
    ctx.data_mut(|d| d.insert_temp(id, spin.line));
    response
}

/// The steps this pass's wheel events ask of the spin box `caption` names
/// (`QAbstractSpinBox::wheelEvent`, qabstractspinbox.cpp:1098-1120): one per
/// notch, ten with Ctrl, what is left of a notch kept for the next event. The
/// scroll is spent on the box.
fn take_wheel_steps(ui: &mut Ui, caption: egui::Id) -> i32 {
    /// `QWheelEvent::angleDelta` of one notch.
    const NOTCH: f32 = 120.0;
    let points_per_line = ui.ctx().options(|o| o.input_options.line_scroll_speed);
    let id = caption.with("wheel_remainder");
    let mut rest: f32 = ui.data(|d| d.get_temp(id)).unwrap_or(0.0);
    let steps = ui.input_mut(|i| {
        i.smooth_scroll_delta = egui::Vec2::ZERO;
        let mut steps = 0;
        // Raw events: egui spreads its own scroll over later passes.
        for event in &i.events {
            let egui::Event::MouseWheel {
                unit,
                delta,
                modifiers,
                ..
            } = event
            else {
                continue;
            };
            rest += delta.y
                * match unit {
                    egui::MouseWheelUnit::Point => NOTCH / points_per_line,
                    egui::MouseWheelUnit::Line | egui::MouseWheelUnit::Page => NOTCH,
                };
            let notches = (rest / NOTCH) as i32;
            rest -= notches as f32 * NOTCH;
            steps += notches * if modifiers.command { 10 } else { 1 };
        }
        steps
    });
    ui.data_mut(|d| d.insert_temp(id, rest));
    steps
}

/// Fusion's `SC_SpinBoxUp` and `SC_SpinBoxDown` in a spin box at `rect`: a
/// 14 px column 15 px in from the right, inside the 3 px frame and split at
/// the integer half height (qfusionstyle.cpp:2909-2928).
fn spin_box_buttons(rect: egui::Rect) -> [egui::Rect; 2] {
    const FRAME: f32 = 3.0;
    const WIDTH: f32 = 14.0;
    let center = (rect.height() / 2.0).floor();
    let x = rect.width() - FRAME - WIDTH + 2.0;
    let at = |y: f32, h: f32| {
        egui::Rect::from_min_size(rect.min + egui::vec2(x, y), egui::vec2(WIDTH, h))
    };
    [
        at(FRAME, center - FRAME),
        at(center, rect.height() - FRAME - center),
    ]
}

/// silx's `QSpacerItem(1, 1, Fixed, Fixed)` between form rows
/// (`ColormapDialog.py:1082`): a 1 px row on top of the grid spacing, so the
/// gap around it is the spacing plus 1.
pub fn spacer_row(ui: &mut Ui) {
    ui.add_space(1.0);
}

/// A fixed-width, left-aligned, vertically centered cell: the generic column
/// building block ([`label`] is `cell` holding a `ui.label`). Content wider
/// than `width` widens the cell rather than truncating.
pub fn cell<R>(ui: &mut Ui, width: f32, add_contents: impl FnOnce(&mut Ui) -> R) -> R {
    let h = ui.spacing().interact_size.y;
    ui.allocate_ui_with_layout(
        egui::vec2(width, h),
        Layout::left_to_right(Align::Center),
        |ui| {
            ui.set_min_size(egui::vec2(width, h));
            add_contents(ui)
        },
    )
    .inner
}

/// The fixed label column of a form row: a `width`-wide [`cell`] holding a
/// label, so stacked rows align their fields like a `QFormLayout` label
/// column. Returns the label's response (for hover text).
pub fn label(ui: &mut Ui, width: f32, text: impl Into<egui::WidgetText>) -> egui::Response {
    cell(ui, width, |ui| ui.label(text))
}

/// Fill the rest of a form row: `trailing` is laid out from the row's right
/// edge inward (right-aligned buttons, delete boxes), then `field` receives
/// what is left in the middle as a left-to-right `Ui`. A field sized to
/// `ui.available_width()` stretches exactly up to the trailing widgets; a
/// fixed-size field simply sits left in the gap. Pass an empty `trailing`
/// closure when the row has no trailing widgets.
pub fn fill<R>(ui: &mut Ui, trailing: impl FnOnce(&mut Ui), field: impl FnOnce(&mut Ui) -> R) -> R {
    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
        trailing(ui);
        ui.with_layout(Layout::left_to_right(Align::Center), field)
            .inner
    })
    .inner
}

/// A `ui.group` spanning the available width, like a `QGroupBox` stacked in
/// a dialog (egui groups shrink-wrap to their content, which leaves ragged
/// right edges when boxes stack).
pub fn group<R>(ui: &mut Ui, add_contents: impl FnOnce(&mut Ui) -> R) -> egui::InnerResponse<R> {
    ui.group(|ui| {
        ui.set_width(ui.available_width());
        add_contents(ui)
    })
}

/// Gap Qt's box layouts leave between widgets on the Fusion style (the Draw
/// tools and Threshold button rows; the action row's container uses 1 px).
pub(crate) const QT_LAYOUT_SPACING: f32 = 6.0;

/// silx's group-box layout margin, inside Fusion's `SC_GroupBoxContents`.
const GROUP_BOX_MARGIN: f32 = 9.0;
/// How far `SC_GroupBoxContents` sits inside `SC_GroupBoxFrame`: 4 px below
/// its top and 3 px in from its sides and bottom.
const GROUP_BOX_CONTENTS_TOP: f32 = 4.0;
const GROUP_BOX_CONTENTS_SIDE: f32 = 3.0;
/// Fusion's `PM_IndicatorWidth` and `PM_IndicatorHeight`.
const CHECK_INDICATOR: f32 = 14.0;

/// Where Fusion's `SC_GroupBoxFrame` starts below its box's top: the title's
/// height, the font's `QFontMetrics::height` or a checkable box's indicator if
/// taller, and 2 (qcommonstyle.cpp:4346-4352; 15, 19, 22 and 28 px for Noto
/// Sans at 7, 9, 11 and 14 pt).
pub(crate) fn group_box_frame_top(ui: &Ui, checkable: bool) -> f32 {
    let font = egui::TextStyle::Body.resolve(ui.style());
    let text = crate::widget::qt_font_metrics::height(ui.ctx(), &font);
    let indicator = if checkable { CHECK_INDICATOR } else { 0.0 };
    text.max(indicator) + 2.0
}

/// A Fusion `QGroupBox`'s `sizeHint` height: its rows with the layout's 6 px
/// between them, below a frame starting `frame_top` down, inside its contents
/// and the layout's margin.
pub(crate) fn group_box_hint_height(frame_top: f32, rows: &[f32]) -> f32 {
    let gaps = rows.len().saturating_sub(1) as f32 * QT_LAYOUT_SPACING;
    frame_top
        + GROUP_BOX_CONTENTS_TOP
        + rows.iter().sum::<f32>()
        + gaps
        + GROUP_BOX_CONTENTS_SIDE
        + 2.0 * GROUP_BOX_MARGIN
}

/// A titled Fusion `QGroupBox` (silx's, measured on the mask dock): the
/// title's baseline one Qt ascent below `SC_GroupBoxLabel`, 1 px below the
/// box's top; its rows 12 px in from the box on both sides, 13 below
/// [`group_box_frame_top`] and the layout's 6 px apart; and Fusion's frame
/// ([`group_box_frame`]) from the frame top to 12 px below the last row, as
/// [`group_box_hint_height`] counts them.
pub(crate) fn group_box<R>(ui: &mut Ui, title: &str, add: impl FnOnce(&mut Ui) -> R) -> R {
    framed_group_box(ui, title, None, add).1
}

/// A checkable [`group_box`] (`QGroupBox.setCheckable(True)`): Fusion's check
/// indicator before the title, which a click on either, or Space, toggles
/// (qgroupbox.cpp:706-728, 336-346), and the contents disabled while
/// unchecked, the box itself staying enabled (`QGroupBox::setChecked`,
/// qgroupbox.cpp:607-645). The response is the title's, changed on a toggle.
pub(crate) fn checkable_group_box<R>(
    ui: &mut Ui,
    title: &str,
    checked: &mut bool,
    add: impl FnOnce(&mut Ui) -> R,
) -> egui::InnerResponse<R> {
    let (response, inner) = framed_group_box(ui, title, Some(checked), add);
    egui::InnerResponse::new(inner, response.expect("a checkable title"))
}

/// [`group_box`], with a check indicator and its title's response when
/// `checked` is given.
fn framed_group_box<R>(
    ui: &mut Ui,
    title: &str,
    checked: Option<&mut bool>,
    add: impl FnOnce(&mut Ui) -> R,
) -> (Option<egui::Response>, R) {
    use crate::widget::palette::FusionEnabled;
    const LABEL_TOP: f32 = 1.0;
    const ROW_INSET: i8 = (GROUP_BOX_CONTENTS_SIDE + GROUP_BOX_MARGIN) as i8;
    let spacing = ui.spacing().item_spacing;
    let frame_top = group_box_frame_top(ui, checked.is_some());
    let font = egui::TextStyle::Body.resolve(ui.style());
    let (ascent, descent) = crate::widget::qt_font_metrics::font_metrics(ui.ctx(), &font);
    let galley = egui::WidgetText::from(title).into_galley(
        ui,
        Some(egui::TextWrapMode::Extend),
        f32::INFINITY,
        font.clone(),
    );
    // Where this galley puts its baseline, not a fresh layout's: egui rounds
    // it differently under each vertical alignment.
    let baseline = galley
        .rows
        .first()
        .and_then(|row| row.glyphs.first())
        .map_or(ascent, |g| g.pos.y);
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        let top = ui.cursor().min.y;
        // Fusion's order: the frame, the title's text, its focus rect and the
        // indicator (qfusionstyle.cpp:1703-1758).
        let background = ui.painter().add(egui::Shape::Noop);
        // The title's response and whether the contents are enabled, for a
        // checkable box.
        let (title_response, enabled) = match checked {
            None => {
                ui.add_space(LABEL_TOP + ascent - baseline);
                ui.add(egui::Label::new(galley));
                (None, None)
            }
            Some(checked) => {
                // Fusion's `SC_GroupBoxCheckBox` and `SC_GroupBoxLabel`
                // (qfusionstyle.cpp:2966-3002): the label's text size is its
                // bounding rect (the line height for these faces) plus 2.
                let (strip, _) = ui.allocate_exact_size(
                    egui::vec2(ui.available_width(), frame_top),
                    egui::Sense::hover(),
                );
                let text_height = ascent + descent + 2.0;
                let indicator = Rect::from_min_size(
                    strip.min
                        + egui::vec2(
                            1.0,
                            ((text_height - CHECK_INDICATOR) / 2.0).floor().max(0.0),
                        ),
                    egui::Vec2::splat(CHECK_INDICATOR),
                );
                let text_width =
                    crate::widget::qt_font_metrics::text_width(ui.ctx(), &font, title) + 2.0;
                let label = Rect::from_min_size(
                    strip.min + egui::vec2(CHECK_INDICATOR + 5.0, LABEL_TOP),
                    egui::vec2(text_width, text_height),
                );
                ui.painter().galley(
                    egui::pos2(label.min.x, label.min.y + ascent - baseline),
                    galley,
                    ui.visuals().text_color(),
                );
                let response = group_box_check_title(ui, indicator, label, title, checked);
                (Some(response), Some(*checked))
            }
        };
        ui.add_space((top + frame_top - ui.cursor().min.y).max(0.0));
        let frame = egui::Frame::new()
            .inner_margin(egui::Margin {
                left: ROW_INSET,
                right: ROW_INSET,
                top: (GROUP_BOX_CONTENTS_TOP + GROUP_BOX_MARGIN) as i8,
                bottom: ROW_INSET,
            })
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing = spacing;
                ui.spacing_mut().item_spacing.y = QT_LAYOUT_SPACING;
                ui.set_width(ui.available_width());
                match enabled {
                    None => add(ui),
                    Some(enabled) => ui.fusion_enabled_ui(enabled, add).inner,
                }
            });
        ui.painter()
            .set(background, group_box_frame(frame.response.rect));
        (title_response, frame.inner)
    })
    .inner
}

/// The title of a checkable [`group_box`]: a press on its `indicator` or
/// `label` released on either toggles `checked`, the indicator sunken while
/// the press is held over them (qgroupbox.cpp:668-728); with focus, Space
/// presses it and its release toggles (qgroupbox.cpp:330-346). Focus from the
/// keyboard outlines the indicator and puts a focus rect over the label,
/// 2 px wider and 1 px taller on each side (qfusionstyle.cpp:1750-1755).
fn group_box_check_title(
    ui: &mut Ui,
    indicator: Rect,
    label: Rect,
    title: &str,
    checked: &mut bool,
) -> egui::Response {
    let id = ui.auto_id_with("group_box_check");
    let mut response = ui.interact(indicator.union(label), id, egui::Sense::click());
    let hit = |p: egui::Pos2| indicator.contains(p) || label.contains(p);
    let pointer = ui.input(|i| i.pointer.interact_pos());
    // `hitTestComplexControl` at the press: the gap between the indicator and
    // the label is the frame's.
    if ui.input(|i| i.pointer.primary_pressed()) && response.contains_pointer() {
        let on_title = pointer.is_some_and(hit);
        ui.data_mut(|d| d.insert_temp(id, on_title));
    }
    let pressed_on_title = ui.data(|d| d.get_temp::<bool>(id)).unwrap_or(false);
    // `shouldHandleKeyEvent`: Space without auto-repeat, only while focused.
    let space_id = id.with("space");
    let focused = response.has_focus();
    let (space_pressed, space_released, enter) = ui.input(|i| {
        let space = |down: bool| {
            i.events.iter().any(|e| {
                matches!(e, egui::Event::Key { key: egui::Key::Space, pressed, repeat: false, .. }
                    if *pressed == down)
            })
        };
        (space(true), space(false), i.key_pressed(egui::Key::Enter))
    });
    let space_held =
        focused && (space_pressed || ui.data(|d| d.get_temp::<bool>(space_id)).unwrap_or(false));
    let toggle = if response.clicked_by(egui::PointerButton::Primary) {
        pressed_on_title && pointer.is_some_and(hit)
    } else if focused && (space_released || enter || ui.input(|i| i.key_pressed(egui::Key::Space)))
    {
        space_held && space_released
    } else {
        // An accessibility click.
        response.clicked()
    };
    ui.data_mut(|d| d.insert_temp(space_id, space_held && !space_released));
    if toggle {
        *checked = !*checked;
        response.mark_changed();
    }
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::Role::CheckBox, ui.is_enabled(), *checked, title)
    });
    // `d->hover || d->overCheckBox`: a held Space sinks it only under the pointer.
    let sunken = (response.is_pointer_button_down_on() && pressed_on_title
        || space_held && !space_released)
        && pointer.is_some_and(hit);
    let focus = keyboard_focus(ui, &response);
    if focus {
        fusion_focus_rect(ui, label.expand2(egui::vec2(2.0, 1.0)));
    }
    fusion_check_indicator(ui, indicator, *checked, sunken, focus);
    response
}

/// Fusion's `PE_FrameFocusRect` over `rect`'s pixels (qfusionstyle.cpp:685-705):
/// `highlightedOutline` at alpha 80 `darker(120)` traced through the edge
/// pixels' centres with a 1 px rounding, filling a vertical gradient from its
/// alpha 30 `lighter(160)` at the top row's centre to alpha 30 at the bottom
/// row's.
fn fusion_focus_rect(ui: &Ui, rect: Rect) {
    use crate::widget::qt_color::Hsv;
    let [r, g, b] = crate::widget::qt_color::highlighted_outline(
        crate::widget::palette::QtPalette::of(ui.visuals()).highlight,
    );
    let outline = egui::Color32::from_rgb(r, g, b);
    let rgba = |[r, g, b]: [u8; 3], alpha| egui::Color32::from_rgba_unmultiplied(r, g, b, alpha);
    let (top, bottom) = (Hsv::of(outline).lighter(160).rgb8(), [r, g, b]);
    let at = |y: f32, alpha| {
        let t = (y - rect.top() - 0.5) / (rect.height() - 1.0);
        let mix = |i: usize| {
            let (a, b) = (f32::from(top[i]), f32::from(bottom[i]));
            (a + (b - a) * t).round().clamp(0.0, 255.0) as u8
        };
        rgba([mix(0), mix(1), mix(2)], alpha)
    };
    let mut mesh = egui::Mesh::default();
    let mut band = |part: Rect, alpha| {
        let i = mesh.vertices.len() as u32;
        for corner in [
            part.left_top(),
            part.right_top(),
            part.left_bottom(),
            part.right_bottom(),
        ] {
            mesh.colored_vertex(corner, at(corner.y, alpha));
        }
        mesh.add_triangle(i, i + 1, i + 2);
        mesh.add_triangle(i + 1, i + 2, i + 3);
    };
    let inner = rect.shrink(1.0);
    let (left, right) = (rect.left()..=inner.left(), inner.right()..=rect.right());
    let (above, below) = (rect.top()..=inner.top(), inner.bottom()..=rect.bottom());
    let edges = [
        Rect::from_x_y_ranges(left.clone(), inner.y_range()),
        Rect::from_x_y_ranges(right.clone(), inner.y_range()),
        Rect::from_x_y_ranges(inner.x_range(), above.clone()),
        Rect::from_x_y_ranges(inner.x_range(), below.clone()),
    ];
    band(inner, 30);
    // The path runs through the edge pixels' centres: half of each is filled.
    for edge in edges {
        band(edge, 15);
    }
    let pen = Hsv::of(outline).darker(120).rgb8();
    for edge in edges {
        mesh.add_colored_rect(edge, rgba(pen, 80));
    }
    // Qt's cosmetic stroker covers about a quarter of each corner pixel
    // (221 of 239 there, 167 on the edges).
    for x in [left, right] {
        for y in [above.clone(), below.clone()] {
            mesh.add_colored_rect(Rect::from_x_y_ranges(x.clone(), y), rgba(pen, 20));
        }
    }
    ui.painter().add(mesh);
}

/// The tick's pen width: `max(dpiScaled(1.5), 0.13 h)` capped at `0.20 h`, for
/// the 96 dpi Qt runs at (qfusionstyle.cpp:610-613).
fn check_pen_width(side: f32) -> f32 {
    (0.13 * side).max(1.5).min(0.20 * side)
}

/// `mergedColors(a, b, factor)` (qfusionstyle.cpp:101-109), integer maths.
fn merged_colors(a: egui::Color32, b: egui::Color32, factor: u32) -> egui::Color32 {
    let m = |x: u8, y: u8| {
        ((u32::from(x) * factor) / 100 + (u32::from(y) * (100 - factor)) / 100) as u8
    };
    egui::Color32::from_rgb(m(a.r(), b.r()), m(a.g(), b.g()), m(a.b(), b.b()))
}

/// `PE_IndicatorCheckBox` (qfusionstyle.cpp:568-629) on the 14 px `rect`
/// (Qt's 13 px `option->rect.adjusted(0, 0, -1, -1)`, pen on pixel centres).
/// The box is filled `pressed` while `sunken`, else with the gradient of
/// :581-586; the tick is drawn when `checked`. `focus` is `State_HasFocus`
/// with `State_KeyboardFocusChange`, which outlines the box in
/// `highlightedOutline` (:587-588).
pub(crate) fn fusion_check_indicator(
    ui: &Ui,
    rect: Rect,
    checked: bool,
    sunken: bool,
    focus: bool,
) {
    use crate::widget::qt_color::{Hsv, gradient, rgb16};
    let visuals = ui.visuals();
    let window = visuals.panel_fill;
    let base = visuals.extreme_bg_color;
    let text = crate::widget::icons::fusion_text_color(ui, ui.is_enabled());
    let rgb = |c: [u8; 3]| egui::Color32::from_rgb(c[0], c[1], c[2]);
    let painter = ui.painter();
    if sunken {
        // :576, :582-584.
        painter.rect_filled(rect, 0.0, merged_colors(base, text, 85));
    } else {
        // :581-585: base.darker(115) at 0, base from 0.15 on, over the
        // 12 px from `rect.topLeft()` to `rect.bottomLeft()`; a pixel row k
        // is sampled at k.
        painter.rect_filled(rect, 0.0, base);
        let top = Hsv::of(base).darker(115).rgb16();
        for k in 1..(rect.height() as u32 - 1) {
            let t = k as f64 / (f64::from(rect.height()) - 2.0) / 0.15;
            if t < 1.0 {
                painter.rect_filled(
                    Rect::from_min_size(
                        rect.min + egui::vec2(1.0, k as f32),
                        egui::vec2(rect.width() - 2.0, 1.0),
                    ),
                    0.0,
                    rgb(gradient(top, rgb16(base), t)),
                );
            }
        }
    }
    // :587-592, with `outline` = window.darker(140) (qfusionstyle_p_p.h:77).
    let outline = Hsv::of(window).darker(140);
    let outline = if focus {
        crate::widget::qt_color::highlighted_outline(
            crate::widget::palette::QtPalette::of(visuals).highlight,
        )
    } else if visuals.dark_mode {
        outline.lighter(240).rgb8()
    } else {
        outline.lighter(110).rgb8()
    };
    painter.rect_stroke(
        rect,
        0.0,
        egui::Stroke::new(1.0, rgb(outline)),
        egui::StrokeKind::Inside,
    );
    if checked {
        // :595-626. The pen takes `text.darker(120)` at full alpha:
        // `setAlpha(210)` (:615) comes after the `QPen` copied the colour.
        let side = rect.width() - 1.0;
        let pad = 1.0 + side * 0.13;
        let at = |x: f32, y: f32| rect.min + egui::vec2(x - 0.3, y + 1.0);
        let color = rgb(Hsv::of(text).darker(120).rgb8());
        painter.add(egui::Shape::line(
            vec![
                at(pad + side * 0.11, side * 0.47),
                at(side * 0.5, side - pad),
                at(side - pad, pad),
            ],
            egui::Stroke::new(check_pen_width(side), color),
        ));
    }
}

/// Fusion's `QGroupBox` frame on `SC_GroupBoxFrame` `rect`, in silx's capture
/// on a 239 window: its 8 px corners pixel for pixel, its edges' outline (215)
/// and inner line (232 top and left, 233 right and bottom), and a 236 fill.
/// Pixels the window shows through are left unpainted. Fusion draws the frame
/// as `qDrawBorderPixmap` of the translucent `fusion_groupbox.png`
/// (qfusionstyle.cpp:327-336), so each level `v` is painted as black at the
/// alpha `a` of `v = 239·(1 − a)`, which darkens any backdrop alike.
fn group_box_frame(rect: egui::Rect) -> egui::Shape {
    const WINDOW: u8 = 239;
    const OUTLINE: u8 = 215;
    const FILL: u8 = 236;
    const TOP_LEFT: [[u8; 8]; 8] = [
        [239, 239, 239, 239, 239, 239, 239, 239],
        [239, 229, 209, 212, 215, 215, 215, 215],
        [239, 208, 221, 230, 231, 232, 232, 232],
        [239, 212, 231, 236, 236, 236, 236, 236],
        [239, 215, 231, 236, 236, 236, 236, 236],
        [239, 215, 232, 236, 236, 236, 236, 236],
        [239, 215, 232, 236, 236, 236, 236, 236],
        [239, 215, 232, 236, 236, 236, 236, 236],
    ];
    const TOP_RIGHT: [[u8; 8]; 8] = [
        [239, 239, 239, 239, 239, 239, 239, 239],
        [215, 215, 215, 215, 215, 212, 209, 229],
        [232, 232, 232, 232, 231, 230, 222, 208],
        [236, 236, 236, 236, 236, 236, 231, 212],
        [236, 236, 236, 236, 236, 236, 231, 215],
        [236, 236, 236, 236, 236, 236, 232, 215],
        [236, 236, 236, 236, 236, 236, 233, 215],
        [236, 236, 236, 236, 236, 236, 233, 215],
    ];
    const BOTTOM_LEFT: [[u8; 8]; 8] = [
        [239, 215, 232, 236, 236, 236, 236, 236],
        [239, 215, 232, 236, 236, 236, 236, 236],
        [239, 215, 232, 236, 236, 236, 236, 236],
        [239, 215, 232, 236, 236, 236, 236, 236],
        [239, 215, 231, 236, 236, 236, 236, 236],
        [239, 212, 231, 236, 236, 236, 236, 236],
        [239, 208, 222, 230, 231, 232, 233, 233],
        [239, 229, 209, 212, 215, 215, 215, 215],
    ];
    const BOTTOM_RIGHT: [[u8; 8]; 8] = [
        [236, 236, 236, 236, 236, 236, 233, 215],
        [236, 236, 236, 236, 236, 236, 233, 215],
        [236, 236, 236, 236, 236, 236, 232, 215],
        [236, 236, 236, 236, 236, 236, 232, 215],
        [236, 236, 236, 236, 236, 236, 231, 215],
        [236, 236, 236, 236, 236, 236, 231, 212],
        [233, 233, 232, 232, 231, 230, 221, 208],
        [215, 215, 215, 215, 215, 212, 209, 229],
    ];
    let color = |v: u8| {
        let a = 255.0 * (1.0 - f32::from(v) / f32::from(WINDOW));
        egui::Color32::from_black_alpha(a.round() as u8)
    };
    let span = |x0: f32, y0: f32, x1: f32, y1: f32| {
        egui::Rect::from_min_max(egui::pos2(x0, y0), egui::pos2(x1, y1))
    };
    let mut mesh = egui::Mesh::default();
    let (x0, y0, x1, y1) = (rect.min.x, rect.min.y, rect.max.x, rect.max.y);
    // Every pixel is painted once, as a translucent level stacks: the fill
    // leaves out the corners, which carry their own.
    for (line, v) in [
        (span(x0 + 3.0, y0 + 8.0, x1 - 2.0, y1 - 8.0), FILL),
        (span(x0 + 8.0, y0 + 3.0, x1 - 8.0, y0 + 8.0), FILL),
        (span(x0 + 8.0, y1 - 8.0, x1 - 8.0, y1 - 2.0), FILL),
        (span(x0 + 8.0, y0 + 1.0, x1 - 8.0, y0 + 2.0), OUTLINE),
        (span(x0 + 8.0, y0 + 2.0, x1 - 8.0, y0 + 3.0), 232),
        (span(x0 + 1.0, y0 + 8.0, x0 + 2.0, y1 - 8.0), OUTLINE),
        (span(x0 + 2.0, y0 + 8.0, x0 + 3.0, y1 - 8.0), 232),
        (span(x1 - 1.0, y0 + 8.0, x1, y1 - 8.0), OUTLINE),
        (span(x1 - 2.0, y0 + 8.0, x1 - 1.0, y1 - 8.0), 233),
        (span(x0 + 8.0, y1 - 1.0, x1 - 8.0, y1), OUTLINE),
        (span(x0 + 8.0, y1 - 2.0, x1 - 8.0, y1 - 1.0), 233),
    ] {
        mesh.add_colored_rect(line, color(v));
    }
    for (corner, cx, cy) in [
        (&TOP_LEFT, x0, y0),
        (&TOP_RIGHT, x1 - 8.0, y0),
        (&BOTTOM_LEFT, x0, y1 - 8.0),
        (&BOTTOM_RIGHT, x1 - 8.0, y1 - 8.0),
    ] {
        for (dy, row) in corner.iter().enumerate() {
            for (dx, &v) in row.iter().enumerate().filter(|&(_, &v)| v != WINDOW) {
                let (x, y) = (cx + dx as f32, cy + dy as f32);
                mesh.add_colored_rect(span(x, y, x + 1.0, y + 1.0), color(v));
            }
        }
    }
    egui::Shape::mesh(mesh)
}

/// A Fusion `QTabWidget` with its tab bar on top: the tabs `titles` side by
/// side from the pane's left, the `current` one selected by a press, and
/// `add`'s contents in the pane under them, given the selected tab's index.
///
/// A tab is as wide as its title plus `PM_TabBarTabHSpace` 24 and as high as
/// the font plus `PM_TabBarTabVSpace` 12 (`QTabBar::tabSizeHint`,
/// qtabbar.cpp:1598-1641; qcommonstyle.cpp:4655, qfusionstyle.cpp:2618).
/// The last of those rows lies under the pane, whose outline is also the
/// selected tab's base (`PM_TabBarBaseOverlap`, qfusionstyle.cpp:2624).
/// `CE_TabBarTabShape` (qfusionstyle.cpp:1580-1667) draws the selected tab as
/// a box over `lighter(104)` to `tabFrameColor`, and every other tab two rows
/// lower, `darker(108)` fading to `darker(116)` at 0.85, in an outline
/// `lighter(110)`. A tab but the last reaches `PM_TabBarTabOverlap` 1 px into
/// the next. `CE_TabBarTabLabel` sets the text `PM_TabBarTabShiftVertical` 2
/// px lower in the other tabs (qcommonstyle.cpp:1195-1212, 4663).
pub(crate) fn tab_widget<R>(
    ui: &mut Ui,
    id: egui::Id,
    titles: &[&str],
    current: &mut usize,
    add: impl FnOnce(&mut Ui, usize) -> R,
) -> R {
    use crate::widget::{icons, qt_font_metrics};
    let bg = ui.visuals().panel_fill;
    let outline = egui::Stroke::new(1.0, icons::scaled(bg, 100, 140));
    let font = egui::TextStyle::Button.resolve(ui.style());
    let widths: Vec<f32> = titles
        .iter()
        .map(|title| qt_font_metrics::text_width(ui.ctx(), &font, title) + 24.0)
        .collect();
    // `QTabBar::tabSizeHint` is 12 rows over the font; the last lies under
    // the pane.
    let height = qt_font_metrics::height(ui.ctx(), &font) + 11.0;
    let spacing = ui.spacing().item_spacing.y;
    ui.spacing_mut().item_spacing.y = 0.0;
    let (bar, _) = ui.allocate_exact_size(
        egui::vec2(widths.iter().sum(), height),
        egui::Sense::hover(),
    );
    // The pane's outline starts on the tab's base row.
    ui.add_space(-1.0);
    ui.spacing_mut().item_spacing.y = spacing;
    let mut rects = Vec::with_capacity(titles.len());
    let mut left = bar.left();
    for (i, (title, width)) in titles.iter().zip(&widths).enumerate() {
        let rect = Rect::from_min_size(egui::pos2(left, bar.top()), egui::vec2(*width, height));
        left += width;
        let response = ui.interact(rect, id.with(i), egui::Sense::click());
        // `QTabBar::mousePressEvent` selects on the press.
        if response.is_pointer_button_down_on() {
            *current = i;
        }
        rects.push(rect);
        let selected = *current == i;
        ui.ctx().accesskit_node_builder(response.id, |node| {
            node.set_role(egui::accesskit::Role::Tab);
            node.set_label(*title);
            node.set_selected(selected);
        });
    }
    let current = (*current).min(titles.len().saturating_sub(1));
    let tab_frame = icons::scaled(bg, 251, 239);
    let painter = ui.painter().clone();
    let last = titles.len().saturating_sub(1);
    // The selected tab is drawn last, over its neighbours' overlap.
    let order = (0..titles.len())
        .filter(|&i| i != current)
        .chain((!titles.is_empty()).then_some(current));
    // At a whole pixel per point the corners are Qt's measured pixels;
    // elsewhere egui's rounded rect stands in.
    let exact = ui.ctx().pixels_per_point() == 1.0;
    let round = if exact {
        egui::CornerRadius::ZERO
    } else {
        egui::CornerRadius {
            nw: 3,
            ne: 3,
            sw: 0,
            se: 0,
        }
    };
    for i in order {
        let rect = rects[i];
        let overlap = if i == last { 0.0 } else { 1.0 };
        if i == current {
            painter.add(tab_fill(qt_rect(rect), rect.shrink(1.0), bg, true));
            let full = Rect::from_min_max(rect.min, rect.max + egui::vec2(overlap, 0.0));
            painter.rect_stroke(full, round, outline, egui::StrokeKind::Inside);
            if exact {
                painter.add(tab_corners(
                    bg,
                    [full.left_top(), egui::pos2(full.right() - 1.0, full.top())],
                    &SELECTED_CORNERS,
                ));
            }
        } else {
            let wide = rect.max.x + overlap;
            let (top, shown) = (rect.top() + 2.0, qt_rect(rect).bottom() - 2.0);
            let fill = Rect::from_x_y_ranges(rect.left() + 1.0..=wide - 1.0, top + 1.0..=shown);
            painter.add(tab_fill(qt_rect(rect), fill, bg, false));
            // The outline and the line inside it stop where the tab is cut.
            let cut = painter.with_clip_rect(Rect::from_x_y_ranges(
                rect.left() - 1.0..=wide + 1.0,
                rect.top() - 1.0..=shown,
            ));
            let tall = |rect: Rect| Rect::from_min_max(rect.min, rect.max + egui::vec2(0.0, 8.0));
            let tab = Rect::from_x_y_ranges(rect.left()..=wide, top..=rect.bottom());
            cut.rect_stroke(
                tall(tab),
                round,
                egui::Stroke::new(1.0, icons::scaled(outline.color, 110, 100)),
                egui::StrokeKind::Inside,
            );
            let white = egui::Color32::from_rgba_unmultiplied(255, 255, 255, 30);
            cut.rect_stroke(
                tall(tab.shrink2(egui::vec2(1.0, 0.0)).with_min_y(top + 1.0)),
                round,
                egui::Stroke::new(1.0, white),
                egui::StrokeKind::Inside,
            );
            if exact {
                painter.add(tab_corners(
                    bg,
                    [tab.left_top(), egui::pos2(tab.right() - 1.0, top)],
                    &OTHER_CORNERS,
                ));
            }
        }
    }
    // `SE_TabBarTabText` (qcommonstyle.cpp:1206-1211): the tab less 6 px
    // above and below, an unselected one 2 px lower and so 2 shorter; the line
    // is centred in it as `drawItemText` does.
    let color = ui.visuals().text_color();
    let line = qt_font_metrics::height(ui.ctx(), &font);
    for (i, (title, rect)) in titles.iter().zip(&rects).enumerate() {
        let lower = if i == current { 0.0 } else { 2.0 };
        let cell = qt_rect(*rect).height() - 12.0 - lower;
        let (x, galley) = icons::centred_line(ui.ctx(), rect.x_range(), title, &font, color);
        let y = rect.top()
            + 6.0
            + lower
            + qt_font_metrics::drawn_text_offset(cell, line)
            + qt_font_metrics::galley_shift(ui.ctx(), &font);
        painter.galley(egui::pos2(x, y), galley, color);
    }
    let pane = egui::Frame::new()
        .stroke(outline)
        .inner_margin(egui::Margin {
            left: 1,
            right: 1,
            top: 1,
            bottom: 0,
        })
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui, current)
        });
    let (pane_rect, out) = (pane.response.rect, pane.inner);
    let painter = ui.painter();
    // The line inside the outline runs along the left, top and right only.
    let (l, t, r, b) = (
        pane_rect.left() + 1.5,
        pane_rect.top() + 1.5,
        pane_rect.right() - 1.5,
        pane_rect.bottom() - 1.0,
    );
    painter.line(
        vec![
            egui::pos2(l, b),
            egui::pos2(l, t),
            egui::pos2(r, t),
            egui::pos2(r, b),
        ],
        egui::Stroke::new(1.0, tab_frame),
    );
    let shadow = pane_rect.bottom() + 0.5;
    painter.line_segment(
        [
            egui::pos2(pane_rect.left() + 1.0, shadow),
            egui::pos2(pane_rect.right() - 1.0, shadow),
        ],
        egui::Stroke::new(1.0, icons::scaled(bg, 225, 239)),
    );
    // The selected tab is open towards the pane: wipe the pane's outline
    // under it.
    if let Some(rect) = rects.get(current) {
        let y = pane_rect.top() + 0.5;
        painter.line_segment(
            [
                egui::pos2(rect.left() + 1.0, y),
                egui::pos2(rect.right() - 1.0, y),
            ],
            egui::Stroke::new(1.0, tab_frame),
        );
    }
    // `CE_TabBarTabShape` fills three 1 px highlights at the selected tab's
    // base (qfusionstyle.cpp:1663-1665) at half a pixel, which spreads
    // white at alpha 30 as a quarter over four pixels: over the outline's
    // left column it shows as `ad`, and at the right column's pane row the
    // outline there is `c1`.
    if let Some(rect) = rects.get(current) {
        let base = pane_rect.top();
        let right = rect.right() - if current == last { 1.0 } else { 0.0 };
        let white = egui::Color32::from_rgba_unmultiplied(255, 255, 255, 7);
        painter.add(pixels(&[
            (egui::pos2(rect.left(), base), white),
            (egui::pos2(rect.left(), base + 1.0), white),
            (egui::pos2(right, base), icons::scaled(bg, 193, 239)),
        ]));
    }
    ui.add_space(1.0);
    out
}

/// The pixels of a tab's rounded corner, measured in a Fusion `QTabWidget`
/// grabbed offscreen at dpr 1: `drawRoundedRect(.., 2.0, 2.0)` antialiased
/// (qfusionstyle.cpp:1650). Gray levels over the 239 window as `(column,
/// row, level)`, counted in from the outer edge and down from the corner
/// `[left, right]`; the right corner is not the left one mirrored.
type Corner = &'static [(u8, u8, u8)];
const SELECTED_CORNERS: [Corner; 2] = [
    &[
        (0, 0, 239),
        (1, 0, 203),
        (2, 0, 190),
        (0, 1, 203),
        (1, 1, 205),
        (0, 2, 190),
    ],
    &[
        (0, 0, 239),
        (1, 0, 205),
        (2, 0, 190),
        (0, 1, 204),
        (1, 1, 204),
        (0, 2, 190),
    ],
];
const OTHER_CORNERS: [Corner; 2] = [
    &[
        (0, 0, 239),
        (1, 0, 210),
        (2, 0, 200),
        (0, 1, 210),
        (1, 1, 206),
        (2, 1, 233),
        (0, 2, 200),
        (1, 2, 233),
    ],
    &[
        (0, 0, 239),
        (1, 0, 212),
        (2, 0, 200),
        (0, 1, 211),
        (1, 1, 206),
        (2, 1, 233),
        (3, 1, 234),
        (0, 2, 200),
        (1, 2, 233),
        (2, 2, 234),
    ],
];

/// `corners` painted at the two corner pixels `at`, the right one growing
/// leftwards.
fn tab_corners(bg: egui::Color32, at: [egui::Pos2; 2], corners: &[Corner; 2]) -> egui::Shape {
    let mut list = Vec::new();
    for (side, (origin, corner)) in at.iter().zip(corners).enumerate() {
        for &(dx, dy, level) in *corner {
            let dx = if side == 0 {
                f32::from(dx)
            } else {
                -f32::from(dx)
            };
            list.push((
                *origin + egui::vec2(dx, f32::from(dy)),
                crate::widget::icons::scaled(bg, u32::from(level), 239),
            ));
        }
    }
    pixels(&list)
}

/// Single pixels at whole points, as meshes: egui feathers a 1 px rect away.
fn pixels(list: &[(egui::Pos2, egui::Color32)]) -> egui::Shape {
    let mut mesh = egui::Mesh::default();
    for &(at, color) in list {
        mesh.add_colored_rect(Rect::from_min_size(at, egui::vec2(1.0, 1.0)), color);
    }
    egui::Shape::mesh(mesh)
}

/// The tab rect Qt shades: `tab_widget` lays out one row less, as the last
/// lies under the pane.
fn qt_rect(tab: Rect) -> Rect {
    tab.with_max_y(tab.bottom() + 1.0)
}

/// The part `fill` of the Fusion tab `tab`, shaded as `CE_TabBarTabShape`
/// shades it (`qt_color::tab_fill_rows`).
fn tab_fill(tab: Rect, fill: Rect, window: egui::Color32, selected: bool) -> egui::Shape {
    let rows = crate::widget::qt_color::tab_fill_rows(window, selected, tab.height() as u32);
    let first = (fill.top() - tab.top()) as usize;
    crate::widget::icons::row_gradient(fill, |row| rows(first + row))
}

/// Typing into the line edits of a kittest harness.
#[cfg(test)]
pub(crate) mod line_edit_keys {
    use egui_kittest::kittest::{NodeT, Queryable};

    /// Clicks the `field`th line edit, which gives it focus.
    pub(crate) fn focus<S>(h: &mut egui_kittest::Harness<'_, S>, field: usize) {
        h.get_all_by_role(egui::accesskit::Role::TextInput)
            .nth(field)
            .expect("line edit")
            .click();
        h.run();
    }

    /// Selects all text of the `field`th line edit and types `text` into it.
    pub(crate) fn type_into<S>(h: &mut egui_kittest::Harness<'_, S>, field: usize, text: &str) {
        focus(h, field);
        h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
        h.run();
        for ch in text.chars() {
            h.get_all_by_role(egui::accesskit::Role::TextInput)
                .nth(field)
                .expect("line edit")
                .type_text(&ch.to_string());
            h.run();
        }
    }

    /// The text the `field`th line edit shows.
    pub(crate) fn shown<S>(h: &egui_kittest::Harness<'_, S>, field: usize) -> String {
        let node = h
            .get_all_by_role(egui::accesskit::Role::TextInput)
            .nth(field)
            .expect("line edit");
        node.accesskit_node()
            .value()
            .unwrap_or_default()
            .to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::HeadlessRun;

    /// Undo is available once the text differs from the recorded one, and
    /// Redo once an undo has left the later text behind.
    #[test]
    fn text_history_reports_undo_and_redo() {
        let mut history = TextHistory::default();
        let mut text = String::from("a");
        history.feed(0.0, &text);
        assert!(!history.has_undo(&text) && !history.has_redo(&text));
        text.push('b');
        history.feed(10.0, &text);
        assert!(history.has_undo(&text) && !history.has_redo(&text));
        history.step(&mut text, false);
        assert_eq!(text, "a");
        assert!(!history.has_undo(&text) && history.has_redo(&text));
    }

    /// A tab harness: two tabs over a pane, and the `Rect` of each tab.
    fn tabs_harness(
        current: usize,
    ) -> (
        egui_kittest::Harness<'static, usize>,
        std::rc::Rc<std::cell::RefCell<Vec<Rect>>>,
    ) {
        use egui_kittest::wgpu::WgpuTestRenderer;
        let rs = crate::test_util::render_state();
        let rects = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let seen = rects.clone();
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .with_size(egui::vec2(200.0, 90.0))
            .with_pixels_per_point(1.0)
            .renderer(WgpuTestRenderer::from_render_state(rs))
            .build_ui_state(
                move |ui, current: &mut usize| {
                    let id = ui.scope_id().with("tabs");
                    tab_widget(ui, id, &["Copies", "Options"], current, |ui, _| {
                        ui.label("page");
                    });
                    *seen.borrow_mut() = (0..2)
                        .map(|i| ui.ctx().read_response(id.with(i)).unwrap().rect)
                        .collect();
                },
                current,
            );
        h.ctx.set_visuals(crate::widget::palette::fusion_visuals());
        h.run();
        (h, rects)
    }

    /// `CE_TabBarTabShape` (qfusionstyle.cpp:1580-1667): the selected tab
    /// starts at its top row with the outline and `lighter(104)`, the other
    /// tab two rows lower, in the `lighter(110)` outline over `darker(108)`.
    #[test]
    fn the_selected_tab_is_raised_over_the_others() {
        use crate::widget::icons::scaled;
        let (mut h, rects) = tabs_harness(0);
        let img = h.render().expect("headless wgpu render");
        let bg = h.ctx.global_style().visuals.panel_fill;
        let (sel, other) = (rects.borrow()[0], rects.borrow()[1]);
        // Each tab starts where the previous one's title width ends; the
        // painted overlap is the next tab's first column.
        assert_eq!(other.left(), sel.right());
        let at = |x: f32| img.get_pixel(x as u32, (other.top() + 8.0) as u32).0;
        assert_eq!(at(sel.right()), at(other.left()));
        assert_ne!(at(sel.right() - 1.0), at(sel.right()));
        let px = |x: f32, y: f32| {
            let c = img.get_pixel(x as u32, y as u32).0;
            [c[0], c[1], c[2]]
        };
        let rgb = |c: egui::Color32| [c.r(), c.g(), c.b()];
        let outline = scaled(bg, 100, 140);
        let mid = |r: Rect| r.center().x.floor() - 7.0;
        assert_eq!(px(mid(sel), sel.top()), rgb(outline), "selected top row");
        assert_eq!(px(mid(other), other.top()), rgb(bg), "other: nothing above");
        assert_eq!(px(mid(other), other.top() + 1.0), rgb(bg));
        assert_eq!(
            px(mid(other), other.top() + 2.0),
            rgb(scaled(outline, 110, 100)),
            "other's outline two rows lower"
        );
        let frame = scaled(bg, 251, 239);
        let want = rgb(scaled(frame, 100, 108));
        let got = px(other.left() + 3.0, other.top() + 6.0);
        for (g, w) in got.iter().zip(want) {
            assert!(g.abs_diff(w) <= 1, "other's fill {got:?} vs {want:?}");
        }
        let got = px(sel.left() + 3.0, sel.top() + 3.0);
        assert!(got[0] > want[0], "the selected tab is lighter: {got:?}");
    }

    /// The 4 x 4 pixels of a tab's rounded corner in a Fusion `QTabWidget`
    /// grabbed offscreen at dpr 1 (`drawRoundedRect(.., 2.0, 2.0)` antialiased,
    /// qfusionstyle.cpp:1650), in gray over the 0xef window; 0 is not
    /// checked. Rows run down from the tab's top (two rows lower for the
    /// others), columns in from its outer edge.
    #[test]
    fn the_tab_corners_are_antialiased_as_qt_draws_them() {
        const SELECTED_LEFT: [[u8; 4]; 4] = [
            [0xef, 0xcb, 0xbe, 0xab],
            [0xcb, 0xcd, 0, 0],
            [0xbe, 0, 0, 0],
            [0xab, 0, 0, 0],
        ];
        const SELECTED_RIGHT: [[u8; 4]; 4] = [
            [0xef, 0xcd, 0xbe, 0xab],
            [0xcc, 0xcc, 0, 0],
            [0xbe, 0, 0, 0],
            [0xab, 0, 0, 0],
        ];
        const OTHER_LEFT: [[u8; 4]; 4] = [
            [0xef, 0xd2, 0xc8, 0xbc],
            [0xd2, 0xce, 0xe9, 0],
            [0xc8, 0xe9, 0, 0],
            [0xbc, 0, 0, 0],
        ];
        const OTHER_RIGHT: [[u8; 4]; 4] = [
            [0xef, 0xd4, 0xc8, 0xbc],
            [0xd3, 0xce, 0xe9, 0xea],
            [0xc8, 0xe9, 0xea, 0],
            [0xbc, 0, 0, 0],
        ];
        let check = |current: usize, tab: usize, left: bool| {
            let (mut h, rects) = tabs_harness(current);
            let img = h.render().expect("headless wgpu render");
            let rect = rects.borrow()[tab];
            let selected = tab == current;
            let (grid, down) = match (selected, left) {
                (true, true) => (SELECTED_LEFT, 0.0),
                (true, false) => (SELECTED_RIGHT, 0.0),
                (false, true) => (OTHER_LEFT, 2.0),
                (false, false) => (OTHER_RIGHT, 2.0),
            };
            // A tab but the last reaches one column into the next.
            let edge = if left {
                rect.left()
            } else if tab == 1 {
                rect.right() - 1.0
            } else {
                rect.right()
            };
            for (dy, row) in grid.iter().enumerate() {
                for (dx, want) in row.iter().enumerate() {
                    if *want == 0 {
                        continue;
                    }
                    let x = if left {
                        edge + dx as f32
                    } else {
                        edge - dx as f32
                    };
                    let got = img
                        .get_pixel(x as u32, (rect.top() + down) as u32 + dy as u32)
                        .0[0];
                    assert_eq!(
                        got, *want,
                        "tab {tab} of {current} selected, left {left}: ({dx}, {dy})"
                    );
                }
            }
        };
        check(0, 0, true);
        check(0, 0, false);
        check(1, 1, true);
        check(1, 1, false);
        check(0, 1, false);
        check(1, 0, true);
    }

    /// The three 1 px highlights `CE_TabBarTabShape` fills at the selected
    /// tab's base (qfusionstyle.cpp:1663-1665), measured in a Fusion
    /// `QTabWidget` offscreen: white at alpha 30 painted at half a pixel
    /// spreads a quarter of it over four pixels, so only those over the
    /// outline show: `ad` for the outline's left column at the pane's top row
    /// and the one under it, and `c1` at the right column's pane row.
    #[test]
    fn the_selected_tab_has_the_base_highlights() {
        for (current, left_under, right_end) in [(0, 0xad, false), (1, 0xfb, true)] {
            let (mut h, rects) = tabs_harness(current);
            let img = h.render().expect("headless wgpu render");
            let rect = rects.borrow()[current];
            let at = |x: f32, y: f32| img.get_pixel(x as u32, y as u32).0[0];
            let base = rect.bottom() - 1.0;
            assert_eq!(at(rect.left(), base), 0xad, "tab {current}: left, pane row");
            assert_eq!(
                at(rect.left(), base + 1.0),
                left_under,
                "tab {current}: under it"
            );
            let right = rect.right() - right_end as u8 as f32;
            assert_eq!(at(right, base), 0xc1, "tab {current}: right");
        }
    }

    /// `SE_TabWidgetTabContents` is the pane inset by 2 on every side
    /// (qcommonstyle.cpp:2785-2786), the outline being one of those rows.
    /// The red channel of each row of a `row_gradient` shape.
    fn mesh_rows(shape: &egui::Shape) -> Vec<u8> {
        let egui::Shape::Mesh(mesh) = shape else {
            panic!("a gradient is a mesh")
        };
        mesh.vertices
            .chunks(4)
            .map(|quad| quad[0].color.r())
            .collect()
    }

    /// Qt 6.12 Fusion `QTabWidget`, `grab()` at dpr 1, the red channel down a
    /// column of a tab `height` px high: the selected tab's rows 1..=height-2
    /// and an unselected tab's rows 4..=height-3 (below its outline and inner
    /// line). A 9 pt font gives 29 px tabs, a 14 pt font 38 px.
    const QT_TABS: [(u32, &str, &str); 2] = [
        (
            29,
            "ff ff ff fe fe fe fe fe fe fd fd fd fd fd fd fd fc fc fc fc fc fc fb fb fb fb fb",
            "e8 e8 e8 e8 e8 e8 e8 e8 e8 e8 e8 e8 e8 e8 e8 e8 e8 e8 e8 e8 e7 e4 e0",
        ),
        (
            38,
            "ff ff ff ff fe fe fe fe fe fe fe fe fd fd fd fd fd fd fd fd fd fc fc fc fc fc fc fc fc fb fb fb fb fb fb fb",
            "e8 e8 e8 e8 e8 e8 e8 e8 e8 e8 e8 e8 e8 e8 e8 e8 e8 e8 e8 e8 e8 e8 e8 e8 e8 e8 e8 e8 e7 e4 e1 de",
        ),
    ];

    #[test]
    fn the_tab_fills_run_through_the_rows_qt_paints() {
        let bg = egui::Color32::from_gray(239);
        let column = |text: &str| -> Vec<u8> {
            text.split(' ')
                .map(|v| u8::from_str_radix(v, 16).unwrap())
                .collect()
        };
        for (height, selected, other) in QT_TABS {
            let tab = Rect::from_min_size(egui::pos2(10.0, 10.0), egui::vec2(62.0, height as f32));
            let (top, bottom) = (tab.top(), tab.bottom());
            let fill = Rect::from_x_y_ranges(11.0..=71.0, top + 1.0..=bottom - 1.0);
            assert_eq!(
                mesh_rows(&tab_fill(tab, fill, bg, true)),
                column(selected),
                "selected tab, {height} px"
            );
            let fill = Rect::from_x_y_ranges(11.0..=71.0, top + 4.0..=bottom - 2.0);
            assert_eq!(
                mesh_rows(&tab_fill(tab, fill, bg, false)),
                column(other),
                "unselected tab, {height} px"
            );
        }
    }

    /// `CE_TabBarTabShape` shades a tab's `rect` (qfusionstyle.cpp:1636-1646),
    /// which is one row taller than the one `tab_widget` lays out: its last row
    /// lies under the pane. The gradient spans that full rect.
    #[test]
    fn the_tab_gradient_spans_qts_full_tab_rect() {
        let (mut h, rects) = tabs_harness(0);
        h.run();
        let tab = rects.borrow()[1];
        let bg = h.ctx.global_style().visuals.panel_fill;
        let qt_rows = crate::widget::qt_color::tab_fill_rows(bg, false, tab.height() as u32 + 1);
        let meshes: Vec<Vec<u8>> = h
            .output()
            .shapes
            .iter()
            .filter_map(|c| match &c.shape {
                egui::Shape::Mesh(m) if m.vertices.len() / 4 > 10 => {
                    Some(mesh_rows(&egui::Shape::Mesh(m.clone())))
                }
                _ => None,
            })
            .collect();
        let other = &meshes[0];
        let expected: Vec<u8> = (3..3 + other.len()).map(|y| qt_rows(y).r()).collect();
        assert_eq!(other, &expected);
    }

    /// `SE_TabBarTabText` of an unselected tab starts `PM_TabBarTabShiftVertical`
    /// (2) lower and is 2 shorter (qcommonstyle.cpp:1206-1208), so the centred
    /// line ends up 1 px, not 2, below the selected tab's.
    #[test]
    fn an_unselected_tabs_text_sits_one_pixel_below_the_selected_ones() {
        let (mut h, _) = tabs_harness(0);
        h.run();
        let y = |title: &str| {
            h.output()
                .shapes
                .iter()
                .find_map(|c| match &c.shape {
                    egui::Shape::Text(t) if t.galley.text() == title => Some(t.pos.y),
                    _ => None,
                })
                .expect("tab text")
        };
        assert_eq!(y("Options") - y("Copies"), 1.0);
    }

    /// An unselected tab's clip is `rect.adjusted(-1, -1, 1, -3)` under the
    /// 0.5 translate (qfusionstyle.cpp:1650-1651): fill rows run 3..=height-3
    /// of Qt's rect, whose height is one more than the laid-out tab's.
    #[test]
    fn an_unselected_tab_is_filled_down_to_qts_third_row_from_the_bottom() {
        let (mut h, rects) = tabs_harness(0);
        h.run();
        let tab = rects.borrow()[1];
        let rows = h
            .output()
            .shapes
            .iter()
            .find_map(|c| match &c.shape {
                egui::Shape::Mesh(m) if m.vertices.len() / 4 > 10 => Some(m.vertices.len() / 4),
                _ => None,
            })
            .expect("tab fill");
        let qt_height = tab.height() as usize + 1;
        assert_eq!(rows, qt_height - 2 - 3);
    }

    #[test]
    fn the_pane_contents_are_inset_by_two() {
        use egui_kittest::wgpu::WgpuTestRenderer;
        let rs = crate::test_util::render_state();
        let seen = std::rc::Rc::new(std::cell::Cell::new([Rect::NOTHING; 2]));
        let out = seen.clone();
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .with_size(egui::vec2(200.0, 90.0))
            .with_pixels_per_point(1.0)
            .renderer(WgpuTestRenderer::from_render_state(rs))
            .build_ui(move |ui| {
                let left = ui.min_rect().left();
                let mut contents = Rect::NOTHING;
                let mut current = 0;
                let id = ui.scope_id().with("tabs");
                tab_widget(ui, id, &["Copies"], &mut current, |ui, _| {
                    ui.set_width(ui.available_width());
                    ui.allocate_space(egui::vec2(10.0, 10.0));
                    contents = ui.min_rect();
                });
                let pane = Rect::from_min_max(
                    egui::pos2(left, 0.0),
                    egui::pos2(
                        ui.min_rect().right(),
                        ui.min_rect().bottom() - ui.spacing().item_spacing.y,
                    ),
                );
                out.set([pane, contents]);
            });
        h.run();
        let [pane, contents] = seen.get();
        assert_eq!(contents.left() - pane.left(), 2.0);
        assert_eq!(pane.right() - contents.right(), 2.0);
        assert_eq!(pane.bottom() - contents.bottom(), 2.0);
    }

    /// `QTabBar::mousePressEvent` selects the tab pressed.
    #[test]
    fn a_pressed_tab_becomes_the_selected_one() {
        use egui::accesskit::Role;
        use egui_kittest::kittest::{NodeT, Queryable};
        let (mut h, _) = tabs_harness(0);
        let selected = |h: &egui_kittest::Harness<'static, usize>, label| {
            h.get_by_role_and_label(Role::Tab, label)
                .accesskit_node()
                .is_selected()
        };
        assert_eq!(selected(&h, "Copies"), Some(true));
        assert_eq!(selected(&h, "Options"), Some(false));
        h.get_by_role_and_label(Role::Tab, "Options").click();
        h.run();
        assert_eq!(*h.state(), 1);
        assert_eq!(selected(&h, "Copies"), Some(false));
        assert_eq!(selected(&h, "Options"), Some(true));
    }

    /// `QSpinBox::sizeHint` for the percentile range 0..100 in Noto Sans under
    /// Fusion, measured offscreen: 7, 9, 11 and 14 pt are 42, 48, 54 and 62 px
    /// wide and one px higher than a line edit.
    #[test]
    fn spin_box_size_follows_qspinbox_size_hint() {
        let bytes = crate::test_util::NOTO_SANS;
        let ctx = egui::Context::default();
        let mut defs = egui::FontDefinitions::default();
        defs.font_data
            .insert("noto".into(), egui::FontData::from_static(bytes).into());
        defs.families
            .insert(egui::FontFamily::Name("noto".into()), vec!["noto".into()]);
        ctx.set_fonts(defs);
        let _ = ctx.run_headless(egui::RawInput::default(), |ui| {
            // Qt's `fm.height()` is 14, 17, 20 and 26 at these sizes, and its
            // Fusion `QSpinBox::sizeHint` width is as listed for the ranges
            // 0..100, 1..1000, 0..1000000 and 0..99999999.
            for (pt, widths, font_height, height) in [
                (7.0, [42.0, 47.0, 62.0, 67.0], 14.0, 23.0),
                (9.0, [48.0, 55.0, 76.0, 83.0], 17.0, 26.0),
                (11.0, [54.0, 62.0, 92.0, 101.0], 20.0, 29.0),
                (14.0, [62.0, 74.0, 114.0, 125.0], 26.0, 35.0),
            ] {
                let font =
                    egui::FontId::new(pt * 96.0 / 72.0, egui::FontFamily::Name("noto".into()));
                let ranges = [
                    ("0", "100"),
                    ("1", "1000"),
                    ("0", "1000000"),
                    ("0", "99999999"),
                ];
                let got = ranges.map(|(min, max)| spin_box_width(ui.ctx(), &font, min, max));
                assert_eq!(got, widths, "{pt} pt");
                assert_eq!(spin_box_height(font_height), height, "{pt} pt");
            }
        });
    }

    /// The spin box sizes itself as `QSpinBox::sizeHint` does in the Body font
    /// (Noto Sans 0..100 under Fusion: 42, 48, 54 and 62 px wide and 23, 26, 29
    /// and 35 px high at 7, 9, 11 and 14 pt).
    #[test]
    fn spin_box_by_takes_qspinbox_size_hint_in_its_font() {
        use crate::widget::mask_tools::panel_hint_tests::{set_body_pt, with_noto};
        let ctx = egui::Context::default();
        with_noto(&ctx);
        for (pt, size) in [
            (7.0, egui::vec2(42.0, 23.0)),
            (9.0, egui::vec2(48.0, 26.0)),
            (11.0, egui::vec2(54.0, 29.0)),
            (14.0, egui::vec2(62.0, 35.0)),
        ] {
            set_body_pt(&ctx, pt);
            let mut rect = egui::Rect::NOTHING;
            for _ in 0..2 {
                let _ = ctx.run_headless(egui::RawInput::default(), |ui| {
                    let spec = SpinSpec {
                        range: 0..=100u8,
                        decimals: None,
                        step: |v: u8, up| if up { v + 1 } else { v - 1 },
                        caption: egui::Id::unique("cap"),
                        tooltip: "t",
                        up_label: "up",
                        down_label: "down",
                    };
                    rect = spin_box_by(ui, &mut 50, &spec).rect;
                });
            }
            assert_eq!(rect.size(), size, "{pt} pt");
        }
    }

    /// What [`spin_box_by`] lays out and draws for silx's profile `W:` spin box.
    struct ProfileSpinBox {
        rect: egui::Rect,
        shapes: Vec<egui::Shape>,
        /// The up and down buttons' rects.
        buttons: [egui::Rect; 2],
        /// The value's `DragValue` rect.
        value: egui::Rect,
        /// The rendered harness's red channel by row, at 1 px per point.
        red: Vec<Vec<u8>>,
    }

    /// silx's profile `W:` spin box (1-1000, at 1) at `pt` in Noto Sans under
    /// Fusion, shown or with its value being typed in.
    fn profile_width_spin_box(pt: f32, typing: bool) -> ProfileSpinBox {
        use crate::widget::mask_tools::panel_hint_tests::{set_body_pt, with_noto};
        let out = std::rc::Rc::new(std::cell::Cell::new(egui::Rect::NOTHING));
        let o = out.clone();
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .with_size(egui::vec2(200.0, 60.0))
            .renderer(egui_kittest::wgpu::WgpuTestRenderer::from_render_state(
                crate::test_util::render_state(),
            ))
            .build_ui(move |ui| {
                ui.ctx()
                    .set_visuals(crate::widget::palette::fusion_visuals());
                let spec = SpinSpec {
                    range: 1..=1000u16,
                    decimals: None,
                    step: |v: u16, up| if up { v + 1 } else { v - 1 },
                    caption: egui::Id::unique("cap"),
                    tooltip: "Line width in pixels",
                    up_label: "up",
                    down_label: "down",
                };
                o.set(spin_box_by(ui, &mut 1, &spec).rect);
            });
        with_noto(&h.ctx);
        set_body_pt(&h.ctx, pt);
        h.run();
        if typing {
            use egui_kittest::kittest::Queryable;
            h.get_by_role(egui::accesskit::Role::SpinButton).click();
            h.run();
            // The rendered pointer would cover the frame's bottom.
            h.remove_cursor();
            h.run();
        }
        use egui_kittest::kittest::Queryable;
        // By role: the value's `labelled_by` names no node here, which a
        // label query trips on.
        let buttons = {
            let mut rects = h
                .query_all_by_role(egui::accesskit::Role::Button)
                .map(|n| n.rect());
            [
                rects.next().expect("up button"),
                rects.next().expect("down button"),
            ]
        };
        let value = h.get_by_role(egui::accesskit::Role::SpinButton).rect();
        let shapes = h.output().shapes.iter().map(|c| c.shape.clone()).collect();
        let image = h.render().expect("headless wgpu render");
        let red = image
            .rows()
            .map(|row| row.map(|p| p[0]).collect())
            .collect();
        ProfileSpinBox {
            rect: out.get(),
            shapes,
            buttons,
            value,
            red,
        }
    }

    /// Fusion's spin box puts its frameless line edit on `SC_SpinBoxEditField`,
    /// 3 px inside the box (qfusionstyle.cpp:2931-2936), and that line edit
    /// draws its text `horizontalMargin` 2 px further in, its line centred
    /// (qlineedit.cpp:1915-1918). Offscreen, the 1-1000 box at Noto 9 and 14
    /// pt (26 and 35 px high, `fm.height()` 17 and 26, ascent 13 and 20) has
    /// its text origin at x 5 and its baseline at 18 and 25, in the box's
    /// font (drawn at the whole ppem, 12 and 19 px), shown or typed in.
    #[test]
    fn the_spin_box_text_sits_in_fusions_edit_field() {
        let mut got = Vec::new();
        for (pt, typing) in [(9.0, false), (14.0, false), (9.0, true), (14.0, true)] {
            let ProfileSpinBox { rect, shapes, .. } = profile_width_spin_box(pt, typing);
            for shape in &shapes {
                if let egui::Shape::Text(t) = shape
                    && t.galley.text() == "1"
                {
                    let row = &t.galley.rows[0];
                    let baseline = t.pos.y + row.pos.y + row.glyphs[0].pos.y;
                    let size = t.galley.job.sections[0].format.font_id.size;
                    got.push((t.pos.x - rect.min.x, baseline - rect.min.y, size));
                }
            }
        }
        // The same while the value is typed in.
        assert_eq!(
            got,
            [
                (5.0, 18.0, 12.0),
                (5.0, 25.0, 19.0),
                (5.0, 18.0, 12.0),
                (5.0, 25.0, 19.0)
            ]
        );
    }

    /// Fusion frames the spin box 1 px inside its rect top and bottom
    /// (qfusionstyle.cpp:1770, 1796), and its line edit is the
    /// `SC_SpinBoxEditField` rect (3, 3, w-20, h-6) (qfusionstyle.cpp:2931-2936),
    /// at 9 and 14 pt as at any height, shown or typed in.
    #[test]
    fn the_spin_box_value_stays_in_its_edit_field() {
        for (pt, typing) in [(9.0, false), (14.0, false), (9.0, true), (14.0, true)] {
            let ProfileSpinBox {
                rect, value, red, ..
            } = profile_width_spin_box(pt, typing);
            // The Window above and below the outline, between the corners.
            let (left, right) = (rect.min.x as usize + 4, rect.max.x as usize - 4);
            let (top, bottom) = (rect.min.y as usize, rect.max.y as usize);
            for (y, gray) in [
                (top, 239),
                (top + 1, 171),
                (bottom - 2, 171),
                (bottom - 1, 239),
            ] {
                assert_eq!(
                    red[y][left..right],
                    vec![gray; right - left],
                    "{pt} pt, typing {typing}, row {y}"
                );
            }
            let edit = egui::Rect::from_min_size(
                rect.min + egui::vec2(3.0, 3.0),
                rect.size() - egui::vec2(20.0, 6.0),
            );
            assert!(
                edit.contains_rect(value),
                "{pt} pt, typing {typing}: {value:?} outside {edit:?}"
            );
        }
    }

    /// Fusion's spin box buttons are `SC_SpinBoxUp` and `SC_SpinBoxDown`: 14 px
    /// wide, 15 px in from the right, split at half the height
    /// (qfusionstyle.cpp:2909-2928). `qt_fusion_draw_arrow` draws an 8 x 4
    /// triangle (14 x 8 scaled to fit) centred in the up rect, 1 px taller,
    /// and in the down rect (qfusionstyle.cpp:148-193, 1888-1891). Offscreen
    /// at Noto 9 and 14 pt the up rects are (w-15, 3, 14, 10) and (w-15, 3,
    /// 14, 14), the down rects (w-15, 13, 14, 10) and (w-15, 17, 14, 15); the
    /// arrows' pixels, 12 to 4 px in from the right, are Qt's grab of such a
    /// `QSpinBox` there.
    #[test]
    fn the_spin_box_arrows_are_fusions_on_its_buttons() {
        // Per pt, each arrow's first row and Qt's red channel from there on.
        type Arrow = (usize, &'static [[u8; 8]]);
        const QT: [(f32, [Arrow; 2]); 2] = [
            (
                9.0,
                [
                    (
                        6,
                        &[
                            [251, 251, 251, 231, 231, 251, 251, 251],
                            [250, 250, 230, 112, 112, 230, 250, 250],
                            [249, 229, 111, 93, 93, 111, 229, 249],
                            [229, 111, 93, 93, 93, 93, 111, 229],
                            [190, 170, 170, 170, 170, 170, 170, 190],
                        ],
                    ),
                    (
                        16,
                        &[
                            [205, 166, 166, 166, 166, 166, 166, 205],
                            [242, 204, 165, 165, 165, 165, 204, 242],
                            [241, 241, 203, 165, 165, 203, 241, 241],
                            [240, 240, 240, 203, 203, 240, 240, 240],
                        ],
                    ),
                ],
            ),
            (
                14.0,
                [
                    (
                        8,
                        &[
                            [251, 251, 251, 231, 231, 251, 251, 251],
                            [250, 250, 230, 112, 112, 230, 250, 250],
                            [250, 230, 112, 93, 93, 112, 230, 250],
                            [229, 111, 93, 93, 93, 93, 111, 229],
                            [190, 171, 171, 171, 171, 171, 171, 190],
                        ],
                    ),
                    (
                        22,
                        &[
                            [214, 205, 205, 205, 205, 205, 205, 214],
                            [232, 174, 165, 165, 165, 165, 174, 232],
                            [242, 232, 174, 165, 165, 174, 232, 242],
                            [241, 241, 231, 174, 174, 231, 241, 241],
                            [240, 240, 240, 230, 230, 240, 240, 240],
                        ],
                    ),
                ],
            ),
        ];
        let mut got = Vec::new();
        for (pt, arrows) in QT {
            let ProfileSpinBox {
                rect, buttons, red, ..
            } = profile_width_spin_box(pt, false);
            got.push(buttons.map(|b| b.translate(-rect.right_top().to_vec2())));
            let (right, top) = (rect.max.x as usize, rect.min.y as usize);
            for (first, rows) in arrows {
                for (dy, want) in rows.iter().enumerate() {
                    let row = first + dy;
                    let px = &red[top + row][right - 12..right - 4];
                    assert!(
                        px.iter().zip(want).all(|(p, w)| p.abs_diff(*w) <= 2),
                        "{pt} pt, row {row}: {px:?}, Qt {want:?}"
                    );
                }
            }
        }
        let r = |x: f32, y: f32, w: f32, h: f32| {
            egui::Rect::from_min_size(egui::pos2(x, y), egui::vec2(w, h))
        };
        assert_eq!(
            got,
            [
                [r(-15.0, 3.0, 14.0, 10.0), r(-15.0, 13.0, 14.0, 10.0)],
                [r(-15.0, 3.0, 14.0, 14.0), r(-15.0, 17.0, 14.0, 15.0)],
            ]
        );
    }

    /// Fusion's inner shadow: `topShadow` over the Base on the row inside the
    /// frame's top, from 2 px in to the button column, under the outline
    /// (qfusionstyle.cpp:1793-1800, 1834-1836). Qt's offscreen grab at Noto 9
    /// and 14 pt reads 237 there and the Base's 255 on the row below.
    #[test]
    fn the_spin_box_has_fusions_inner_top_shadow() {
        for pt in [9.0, 14.0] {
            let ProfileSpinBox { rect, red, .. } = profile_width_spin_box(pt, false);
            let (left, right) = (rect.min.x as usize + 2, rect.max.x as usize - 15);
            let top = rect.min.y as usize;
            assert_eq!(
                red[top + 2][left..right],
                vec![237; right - left],
                "{pt} pt"
            );
            assert_eq!(
                red[top + 3][left..right],
                vec![255; right - left],
                "{pt} pt"
            );
        }
    }

    /// The caption is centred on its row's field whatever the field's height.
    #[test]
    fn the_caption_is_centred_on_the_height_of_its_field() {
        let ctx = egui::Context::default();
        let mut fields = Vec::new();
        let out = ctx.run_headless(egui::RawInput::default(), |ui| {
            for (caption, h) in [("Short:", 25.0), ("Tall:", 40.0)] {
                row(ui, 84.0, caption, |ui, _| {
                    fields.push(
                        ui.allocate_exact_size(egui::vec2(50.0, h), egui::Sense::hover())
                            .0,
                    );
                });
            }
        });
        let mut centres = Vec::new();
        for clipped in &out.shapes {
            if let egui::Shape::Text(t) = &clipped.shape {
                centres.push(Rect::from_min_size(t.pos, t.galley.size()).center().y);
            }
        }
        assert_eq!(centres.len(), 2);
        for (c, f) in centres.iter().zip(&fields) {
            assert!((c - f.center().y).abs() <= 0.5, "caption {c} field {f:?}");
        }
    }

    /// Qt draws a caption and a line edit's text at the whole ppem
    /// `qt_font_metrics` measures them at: an 11 pt (14.67 px) Body draws at
    /// [`qt_font_metrics::text_font`]'s size.
    #[test]
    fn the_caption_and_line_edit_text_draw_at_the_whole_ppem() {
        let ctx = egui::Context::default();
        crate::widget::mask_tools::panel_hint_tests::set_body_pt(&ctx, 11.0);
        let mut text = "10".to_owned();
        let mut out = egui::FullOutput::default();
        for _ in 0..2 {
            out = ctx.run_headless(egui::RawInput::default(), |ui| {
                row(ui, 40.0, "Min:", |ui, id| {
                    line_edit_with(ui, id, &mut text, LineEditSpec::FLOAT_EDIT);
                });
            });
        }
        let body = egui::TextStyle::Body.resolve(&ctx.style_of(ctx.theme()));
        let drawn = crate::widget::qt_font_metrics::text_font(&ctx, &body);
        assert_ne!(drawn.size, body.size, "Body must be a fractional ppem here");
        let sizes: Vec<f32> = out
            .shapes
            .iter()
            .filter_map(|c| match &c.shape {
                egui::Shape::Text(t) => Some(t.galley.job.sections.clone()),
                _ => None,
            })
            .flatten()
            .map(|s| s.format.font_id.size)
            .collect();
        assert_eq!(sizes, [drawn.size; 2]);
    }

    /// silx `FloatEdit` (a right-aligned Fusion `QLineEdit`) in Noto Sans at
    /// 7, 9, 11 and 14 pt (Qt ascent 10, 13, 16, 20, height 13, 17, 20, 26):
    /// [`line_edit_height`] high, the digits' bottom row
    /// [`line_edit_text_top`] plus the ascent less 1 below its top (silx
    /// capture at 9 pt: 16), and the text against its right edge.
    #[test]
    fn line_edit_places_its_text_as_qlineedit_paint_event() {
        use crate::widget::mask_tools::panel_hint_tests::{set_body_pt, with_noto};
        let mut got = Vec::new();
        for pt in [7.0, 9.0, 11.0, 14.0] {
            let out = std::rc::Rc::new(std::cell::Cell::new(egui::Rect::NOTHING));
            let o = out.clone();
            let mut h = egui_kittest::Harness::builder()
                .with_accessibility_check(false)
                .with_size(egui::vec2(140.0, 60.0))
                .renderer(egui_kittest::wgpu::WgpuTestRenderer::from_render_state(
                    crate::test_util::render_state(),
                ))
                .build_ui(move |ui| {
                    ui.ctx()
                        .set_visuals(crate::widget::palette::fusion_visuals());
                    ui.set_width(100.0);
                    let mut text = "10".to_owned();
                    let id = egui::Id::unique("edit");
                    o.set(line_edit_with(ui, id, &mut text, LineEditSpec::FLOAT_EDIT).rect);
                });
            with_noto(&h.ctx);
            set_body_pt(&h.ctx, pt);
            h.run();
            let rect = out.get();
            let img = h.render().expect("headless wgpu render");
            let dark = |x: f32, y: f32| {
                let p = img.get_pixel(x as u32, y as u32).0;
                u32::from(p[0]) + u32::from(p[1]) + u32::from(p[2]) < 360 && p[3] > 200
            };
            let (x0, x1) = (rect.min.x + 2.0, rect.max.x - 2.0);
            let ink: Vec<(f32, f32)> = (rect.min.y as i32 + 2..rect.max.y as i32 - 2)
                .flat_map(|y| (x0 as i32..x1 as i32).map(move |x| (x as f32, y as f32)))
                .filter(|&(x, y)| dark(x, y))
                .collect();
            let low = ink.iter().map(|p| p.1).fold(f32::MIN, f32::max);
            let right = ink.iter().map(|p| p.0).fold(f32::MIN, f32::max);
            // Right-aligned: the digits end within the last 8 px.
            got.push((rect.height(), low - rect.min.y, right >= rect.max.x - 8.0));
        }
        assert_eq!(
            got,
            [
                (22.0, 14.0, true),
                (25.0, 16.0, true),
                (28.0, 19.0, true),
                (34.0, 23.0, true)
            ]
        );
    }

    /// Fusion's inner shadow: `PE_FrameLineEdit` draws `topShadow` over its
    /// outline on the row inside the top, from 2 px in on either side
    /// (qfusionstyle.cpp:553-554, 562-564). Qt's offscreen grab of a
    /// `QLineEdit` and of silx's `FloatEdit` at Noto 9 pt reads 237 there and
    /// the Base's 255 on the row below.
    #[test]
    fn a_framed_line_edit_has_fusions_inner_top_shadow() {
        use crate::widget::mask_tools::panel_hint_tests::{set_body_pt, with_noto};
        let out = std::rc::Rc::new(std::cell::Cell::new(egui::Rect::NOTHING));
        let o = out.clone();
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .with_size(egui::vec2(160.0, 40.0))
            .renderer(egui_kittest::wgpu::WgpuTestRenderer::from_render_state(
                crate::test_util::render_state(),
            ))
            .build_ui(move |ui| {
                ui.ctx()
                    .set_visuals(crate::widget::palette::fusion_visuals());
                let mut text = "12".to_owned();
                let spec = LineEditSpec::FLOAT_EDIT.at_size_hint(ui);
                o.set(line_edit_with(ui, egui::Id::unique("edit"), &mut text, spec).rect);
            });
        with_noto(&h.ctx);
        set_body_pt(&h.ctx, 9.0);
        h.run();
        let rect = out.get();
        let img = h.render().expect("headless wgpu render");
        let (left, right, top) = (rect.min.x as u32, rect.max.x as u32, rect.min.y as u32);
        let row = |y: u32| -> Vec<u8> {
            (left + 2..right - 2)
                .map(|x| img.get_pixel(x, top + y).0[0])
                .collect()
        };
        let n = (right - left - 4) as usize;
        assert_eq!(row(1), vec![237; n]);
        assert_eq!(row(2), vec![255; n]);
    }

    /// A framed field draws Fusion's focus outline while it has focus, and
    /// only then (`PE_FrameLineEdit`, qfusionstyle.cpp:542-566).
    #[test]
    fn a_framed_line_edit_outlines_its_focus() {
        let ctx = egui::Context::default();
        let id = egui::Id::unique("edit");
        for focus in [false, true] {
            if focus {
                ctx.memory_mut(|m| m.request_focus(id));
            }
            let mut drawn = (
                egui::Rect::NOTHING,
                egui::Color32::BLACK,
                egui::Color32::BLACK,
            );
            let out = ctx.run_headless(egui::RawInput::default(), |ui| {
                let mut text = "12".to_owned();
                let rect = line_edit_with(ui, id, &mut text, LineEditSpec::FLOAT_EDIT).rect;
                drawn = (rect, ui.visuals().panel_fill, ui.visuals().extreme_bg_color);
            });
            let (rect, window, base) = drawn;
            let frame = |focus| {
                crate::widget::icons::fusion_paint::focusable_line_edit_frame(
                    rect, window, base, focus,
                )
            };
            let shapes: Vec<&egui::Shape> = out.shapes.iter().map(|c| &c.shape).collect();
            assert!(shapes.contains(&&frame(focus)), "focus {focus}");
            assert!(!shapes.contains(&&frame(!focus)), "focus {focus}");
        }
    }

    /// `QLineEdit` starts left-aligned text 3 px in from a framed field's left
    /// edge and right-aligned text at `width - 5 - round(advance)`, ending it
    /// within half a pixel of 5 px in from the right edge; 1 px less of each
    /// frameless. Offscreen, Fusion draws the cursor at 0 of "1,000" (advance
    /// 30.64 and 40.84) at Noto 9 and 12 pt in a 120 px field in columns 3,
    /// 84, 2, 85 and 3, 74, 2, 75. egui snaps each glyph to a pixel, so its
    /// right-aligned text is held to that end.
    #[test]
    fn line_edit_text_starts_where_qlineedit_draws_it() {
        use crate::widget::mask_tools::panel_hint_tests::{set_body_pt, with_noto};
        let mut got = Vec::new();
        for pt in [9.0, 12.0] {
            let ctx = egui::Context::default();
            with_noto(&ctx);
            set_body_pt(&ctx, pt);
            let mut rects = Vec::new();
            let mut out = egui::FullOutput::default();
            for _ in 0..2 {
                rects.clear();
                out = ctx.run_headless(egui::RawInput::default(), |ui| {
                    for (i, (align, frame, left_inset)) in [
                        (egui::Align::LEFT, true, LINE_EDIT_TEXT_INSET),
                        (egui::Align::RIGHT, true, LINE_EDIT_TEXT_INSET),
                        (egui::Align::LEFT, false, FRAMELESS_LINE_EDIT_TEXT_INSET),
                        (egui::Align::RIGHT, false, FRAMELESS_LINE_EDIT_TEXT_INSET),
                    ]
                    .into_iter()
                    .enumerate()
                    {
                        let spec = LineEditSpec {
                            size: Some(egui::vec2(120.0, 25.0)),
                            align,
                            frame,
                            left_inset,
                            editable: true,
                        };
                        let mut text = "1,000".to_owned();
                        let id = egui::Id::unique(("edit", i));
                        rects.push(line_edit_with(ui, id, &mut text, spec).rect);
                    }
                });
            }
            let spans = out.shapes.iter().filter_map(|c| match &c.shape {
                egui::Shape::Text(t) => {
                    let row = &t.galley.rows[0];
                    let (first, last) = (row.glyphs.first()?, row.glyphs.last()?);
                    let x = t.pos.x + row.pos.x;
                    Some((x + first.pos.x, x + last.pos.x + last.advance_width))
                }
                _ => None,
            });
            // The origin's inset left-aligned, the end's right-aligned.
            got.push(
                spans
                    .zip(&rects)
                    .zip([true, false, true, false])
                    .map(|(((start, end), r), left)| {
                        if left { start - r.min.x } else { r.max.x - end }.round()
                    })
                    .collect::<Vec<_>>(),
            );
        }
        assert_eq!(got, [[3.0, 5.0, 2.0, 4.0]; 2]);
    }

    /// Every spin box steps on the wheel (`QAbstractSpinBox::wheelEvent`,
    /// qabstractspinbox.cpp:1098-1120): a step per notch, ten with Ctrl,
    /// clamped to its range.
    #[test]
    fn the_wheel_steps_every_spin_box() {
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .with_size(egui::vec2(200.0, 60.0))
            .build_ui_state(
                |ui, value: &mut u8| {
                    let spec = SpinSpec {
                        range: 0..=30u8,
                        decimals: None,
                        step: |v: u8, up| if up { v + 2 } else { v - 2 },
                        caption: egui::Id::unique("cap"),
                        tooltip: "",
                        up_label: "up",
                        down_label: "down",
                    };
                    spin_box_by(ui, value, &spec);
                },
                10,
            );
        h.run();
        use egui_kittest::kittest::Queryable;
        let at = h
            .get_by_role(egui::accesskit::Role::SpinButton)
            .rect()
            .center();
        h.hover_at(at);
        let mut wheel = |y, modifiers| {
            h.event(egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Line,
                phase: egui::TouchPhase::Move,
                delta: egui::vec2(0.0, y),
                modifiers,
                source: egui::MouseWheelSource::Wheel,
            });
            h.run();
            *h.state()
        };
        assert_eq!(wheel(1.0, egui::Modifiers::NONE), 12);
        assert_eq!(wheel(-2.0, egui::Modifiers::NONE), 8);
        assert_eq!(wheel(1.0, egui::Modifiers::COMMAND), 28);
        assert_eq!(wheel(-1.0, egui::Modifiers::COMMAND), 8);
        assert_eq!(wheel(-1.0, egui::Modifiers::COMMAND), 0);
    }

    /// A [`spin_box_by`] over 0..=30 stepping by 2 from 10, and an
    /// `Elsewhere` button to take its focus.
    fn spin_harness() -> egui_kittest::Harness<'static, u8> {
        egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .with_size(egui::vec2(200.0, 80.0))
            .build_ui_state(
                |ui, value: &mut u8| {
                    let spec = SpinSpec {
                        range: 0..=30u8,
                        decimals: None,
                        step: |v: u8, up| if up { v + 2 } else { v - 2 },
                        caption: ui.label("Value:").id,
                        tooltip: "",
                        up_label: "up",
                        down_label: "down",
                    };
                    spin_box_by(ui, value, &spec);
                    let _ = ui.button("Elsewhere");
                },
                10,
            )
    }

    fn spin_node<S>(h: &egui_kittest::Harness<'_, S>) -> egui::Rect {
        use egui_kittest::kittest::Queryable;
        h.get_by_role(egui::accesskit::Role::SpinButton).rect()
    }

    /// The text the spin box's line edit shows.
    fn spin_shown<S>(h: &egui_kittest::Harness<'_, S>) -> String {
        use egui_kittest::kittest::Queryable;
        h.get_by_role(egui::accesskit::Role::SpinButton)
            .value()
            .unwrap_or_default()
    }

    /// Clicks the spin box's line edit, selects all and types `text` a
    /// character at a time.
    fn spin_type<S>(h: &mut egui_kittest::Harness<'_, S>, text: &str) {
        use egui_kittest::kittest::Queryable;
        h.get_by_role(egui::accesskit::Role::SpinButton).click();
        h.run();
        h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
        h.run();
        for ch in text.chars() {
            h.get_by_role(egui::accesskit::Role::SpinButton)
                .type_text(&ch.to_string());
            h.run();
        }
    }

    /// `QAbstractSpinBox` holds a `QLineEdit`, with the I-beam over its text
    /// (qlineedit_p.cpp:218) and the arrow over the buttons, and a drag
    /// across it selects text rather than stepping the value.
    #[test]
    fn the_spin_box_edit_shows_an_i_beam_and_does_not_drag_the_value() {
        let mut h = spin_harness();
        h.run();
        let field = spin_node(&h);
        h.hover_at(field.center());
        h.run();
        assert_eq!(
            h.output().platform_output.cursor_icon,
            egui::CursorIcon::Text
        );
        use egui_kittest::kittest::Queryable;
        let up = h.get_by_label("up").rect().center();
        h.hover_at(up);
        h.run();
        assert_eq!(
            h.output().platform_output.cursor_icon,
            egui::CursorIcon::Default
        );
        h.hover_at(field.center());
        h.drag_at(field.center());
        h.run();
        for dx in [20.0, 60.0, 120.0] {
            h.hover_at(field.center() + egui::vec2(dx, 0.0));
            h.run();
        }
        h.drop_at(field.center() + egui::vec2(120.0, 0.0));
        h.run();
        assert_eq!(*h.state(), 10);
    }

    /// Acceptable text is the value as it is typed (`keyboardTracking`,
    /// qabstractspinbox.cpp:1477-1495), an Invalid edit is undone, and
    /// Intermediate text, here an empty field (qspinbox.cpp:1097-1101), is
    /// the value's again on focus-out (1142-1155).
    #[test]
    fn typing_sets_the_spin_value_and_focus_out_restores_its_text() {
        use egui_kittest::kittest::Queryable;
        let mut h = spin_harness();
        h.run();
        spin_type(&mut h, "2");
        assert_eq!(*h.state(), 2);
        spin_type(&mut h, "25");
        assert_eq!((*h.state(), spin_shown(&h).as_str()), (25, "25"));
        spin_type(&mut h, "a");
        assert_eq!((*h.state(), spin_shown(&h).as_str()), (25, "25"));
        h.key_press(egui::Key::Backspace);
        h.run();
        assert_eq!((*h.state(), spin_shown(&h).as_str()), (25, ""));
        h.get_by_label("Elsewhere").click();
        h.run();
        assert_eq!((*h.state(), spin_shown(&h).as_str()), (25, "25"));
    }

    /// A [`spin_box_by`] over `range` stepping by one from `start`, an
    /// `Elsewhere` button, and the passes it reported a change on.
    fn int_spin(
        range: std::ops::RangeInclusive<i32>,
        start: i32,
    ) -> egui_kittest::Harness<'static, (i32, usize)> {
        egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .with_size(egui::vec2(200.0, 80.0))
            .build_ui_state(
                move |ui, (value, changes): &mut (i32, usize)| {
                    let spec = SpinSpec {
                        range: range.clone(),
                        decimals: None,
                        step: |v: i32, up| if up { v + 1 } else { v - 1 },
                        caption: ui.label("Value:").id,
                        tooltip: "",
                        up_label: "up",
                        down_label: "down",
                    };
                    *changes += usize::from(spin_box_by(ui, value, &spec).changed());
                    let _ = ui.button("Elsewhere");
                },
                (start, 0),
            )
    }

    /// `setValue` bounds the caller's value to the range
    /// (qabstractspinbox.cpp:1714), which the box reports as a change.
    #[test]
    fn set_value_bounds_the_value_to_the_range() {
        for (start, bounded) in [(1000, 300), (-5, 10), (50, 50)] {
            let mut h = int_spin(10..=300, start);
            h.run();
            assert_eq!(h.state().0, bounded);
            assert_eq!(spin_shown(&h), bounded.to_string());
            assert_eq!(h.state().1 > 0, start != bounded, "{start}");
        }
    }

    /// Text past the range on the side away from zero is Invalid
    /// (qspinbox.cpp:1134-1136), and so is a `-` without negatives in the
    /// range (1102-1103): the edit is undone (qwidgetlinecontrol.cpp:693-700).
    #[test]
    fn typed_text_past_the_range_away_from_zero_is_undone() {
        let mut h = int_spin(10..=300, 50);
        h.run();
        spin_type(&mut h, "1000");
        assert_eq!((h.state().0, spin_shown(&h).as_str()), (100, "100"));
        spin_type(&mut h, "-");
        assert_eq!((h.state().0, spin_shown(&h).as_str()), (100, "100"));
        let mut h = int_spin(-300..=-10, -50);
        h.run();
        spin_type(&mut h, "-1000");
        assert_eq!((h.state().0, spin_shown(&h).as_str()), (-100, "-100"));
    }

    /// Text short of the range on the side of zero is Intermediate
    /// (qspinbox.cpp:1134-1138): shown but not the value, and focus-out
    /// keeps the value and shows it (`interpret`,
    /// qabstractspinbox.cpp:1142-1155, 1859-1866).
    #[test]
    fn typed_text_short_of_the_range_waits_for_focus_out() {
        use egui_kittest::kittest::Queryable;
        for (range, start, typed) in [(10..=300, 50, "5"), (-300..=-10, -50, "-5")] {
            let mut h = int_spin(range, start);
            h.run();
            spin_type(&mut h, typed);
            assert_eq!((h.state().0, spin_shown(&h).as_str()), (start, typed));
            h.get_by_label("Elsewhere").click();
            h.run();
            assert_eq!((h.state().0, spin_shown(&h)), (start, start.to_string()));
        }
    }

    /// Enter interprets the text as focus-out does and keeps the focus
    /// (qabstractspinbox.cpp:1015-1024): Intermediate text gives way to the
    /// value kept, and Acceptable text with group separators
    /// (qspinbox.cpp:1109-1117) to the value's own text.
    #[test]
    fn enter_interprets_the_text_and_keeps_the_focus() {
        use egui_kittest::kittest::Queryable;
        let mut h = int_spin(10..=3000, 50);
        h.run();
        spin_type(&mut h, "5");
        h.key_press(egui::Key::Enter);
        h.run();
        assert_eq!((h.state().0, spin_shown(&h).as_str()), (50, "50"));
        assert!(
            h.get_by_role(egui::accesskit::Role::SpinButton)
                .is_focused()
        );
        spin_type(&mut h, "1,000");
        assert_eq!((h.state().0, spin_shown(&h).as_str()), (1000, "1,000"));
        h.key_press(egui::Key::Enter);
        h.run();
        assert_eq!((h.state().0, spin_shown(&h).as_str()), (1000, "1000"));
    }

    /// A range of one value takes no other text, not even an empty field
    /// (qspinbox.cpp:1097-1101, 1132-1133).
    #[test]
    fn a_one_value_range_takes_no_other_text() {
        let mut h = int_spin(5..=5, 5);
        h.run();
        spin_type(&mut h, "6");
        assert_eq!((h.state().0, spin_shown(&h).as_str()), (5, "5"));
        h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
        h.run();
        h.key_press(egui::Key::Backspace);
        h.run();
        assert_eq!((h.state().0, spin_shown(&h).as_str()), (5, "5"));
    }

    /// A `QDoubleSpinBox` rounds its range and the value set to its
    /// decimals (qspinbox.cpp:665, 866, 1218-1221): an `f32` box over
    /// 0.1..=20 takes `0.10` and steps no lower, and its caller holds the
    /// value as `f32`.
    #[test]
    fn a_double_spin_box_rounds_its_range_and_value_to_its_decimals() {
        use egui::Key;
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .with_size(egui::vec2(200.0, 80.0))
            .build_ui_state(
                |ui, value: &mut f32| {
                    let spec = SpinSpec {
                        range: 0.1f32..=20.0,
                        decimals: Some(2),
                        step: |v: f32, up| if up { v + 1.0 } else { v - 1.0 },
                        caption: ui.label("Value:").id,
                        tooltip: "",
                        up_label: "up",
                        down_label: "down",
                    };
                    spin_box_by(ui, value, &spec);
                },
                0.123,
            );
        h.run();
        assert_eq!((*h.state(), spin_shown(&h).as_str()), (0.12, "0.12"));
        spin_type(&mut h, "0.10");
        assert_eq!((*h.state(), spin_shown(&h).as_str()), (0.1, "0.10"));
        h.key_press(Key::ArrowDown);
        h.run();
        assert_eq!((*h.state(), spin_shown(&h).as_str()), (0.1, "0.10"));
        h.key_press(Key::ArrowUp);
        h.run();
        assert_eq!((*h.state(), spin_shown(&h).as_str()), (1.1, "1.10"));
    }

    /// The focused box steps on Up, Down, Page Up and Page Down, ten steps
    /// with Ctrl, clamped (`keyPressEvent`, qabstractspinbox.cpp:982-1013);
    /// Enter interprets the text and keeps the focus (1015-1024).
    #[test]
    fn keys_step_the_focused_spin_box_and_enter_keeps_its_focus() {
        use egui::{Key, Modifiers};
        use egui_kittest::kittest::Queryable;
        let mut h = spin_harness();
        h.run();
        spin_type(&mut h, "7");
        let mut key = |modifiers, key| {
            h.key_press_modifiers(modifiers, key);
            h.run();
            *h.state()
        };
        assert_eq!(key(Modifiers::NONE, Key::ArrowUp), 9);
        assert_eq!(key(Modifiers::COMMAND, Key::ArrowUp), 29);
        assert_eq!(key(Modifiers::NONE, Key::ArrowUp), 30);
        assert_eq!(key(Modifiers::NONE, Key::PageDown), 10);
        assert_eq!(key(Modifiers::NONE, Key::ArrowDown), 8);
        assert_eq!(key(Modifiers::COMMAND, Key::PageDown), 0);
        spin_type(&mut h, "12");
        h.key_press(Key::Enter);
        h.run();
        let node = h.get_by_role(egui::accesskit::Role::SpinButton);
        assert!(node.is_focused());
        assert_eq!((*h.state(), node.value().as_deref()), (12, Some("12")));
    }

    /// silx `levelSpinBox` tooltip and `_initTransparencyWidget` captions.
    #[test]
    fn spin_box_by_width_sets_the_outer_width_and_spin_box_by_keeps_its_own() {
        let sizes = std::rc::Rc::new(std::cell::Cell::new((0.0f32, 0.0f32, 0.0f32, 0.0f32)));
        let w = sizes.clone();
        let pitch = std::rc::Rc::new(std::cell::Cell::new(0.0f32));
        let pitch_in = pitch.clone();
        let hint = std::rc::Rc::new(std::cell::Cell::new(egui::Vec2::ZERO));
        let hint_in = hint.clone();
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .with_size(egui::vec2(600.0, 200.0))
            .build_ui(move |ui| {
                let pitch = &pitch_in;
                let spec = SpinSpec {
                    range: 0.01..=100.0f64,
                    decimals: Some(4),
                    step: |v: f64, up| if up { v + 1.0 } else { v - 1.0 },
                    caption: egui::Id::unique("cap"),
                    tooltip: "t",
                    up_label: "up",
                    down_label: "down",
                };
                ui.spacing_mut().item_spacing.y = 0.0;
                let (mut a, mut b) = (1.0f64, 1.0f64);
                let wide = spin_box_by_width(ui, &mut a, &spec, 242.0).rect;
                let own = spin_box_by(ui, &mut b, &spec).rect;
                w.set((wide.width(), wide.height(), own.width(), own.height()));
                pitch.set(own.top() - wide.top());
                let font = egui::TextStyle::Body.resolve(ui.style());
                hint_in.set(egui::vec2(
                    spin_box_width(ui.ctx(), &font, "0.0100", "100.0000"),
                    body_spin_box_height(ui),
                ));
            });
        h.run();
        let (wide, high, own, own_high) = sizes.get();
        let hint = hint.get();
        // In a plain vertical layout, not only inside `ui.horizontal`.
        assert_eq!((wide, high, own_high), (242.0, hint.y, hint.y));
        // Two boxes stacked without spacing sit one slot apart.
        assert_eq!(pitch.get(), hint.y);
        // "100.0000 " plus the cursor and the button column, by Qt's rule.
        assert_eq!(own, hint.x);
    }

    /// `QSpinBox::sizeHint`: the wider of `textFromValue(min)` and
    /// `textFromValue(max)`, so a sign widens a range and a digit widens it more.
    #[test]
    fn spin_box_by_follows_the_widest_of_min_and_max_text() {
        let widths = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let w = widths.clone();
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .with_size(egui::vec2(600.0, 400.0))
            .build_ui(move |ui| {
                let spec = |range| SpinSpec {
                    range,
                    decimals: None,
                    step: |v: i32, up| if up { v + 1 } else { v - 1 },
                    caption: egui::Id::unique("cap"),
                    tooltip: "t",
                    up_label: "up",
                    down_label: "down",
                };
                *w.borrow_mut() = [1..=9, 1..=99, 1..=255, 0..=1000, -100..=100]
                    .into_iter()
                    .map(|r| spin_box_by(ui, &mut 1, &spec(r)).rect.width())
                    .collect();
            });
        h.run();
        let v = widths.borrow();
        let digit = v[1] - v[0];
        assert!(digit > 5.0 && digit < 9.0, "{v:?}");
        // Each width is a whole number of px.
        assert!((v[2] - v[1] - digit).abs() <= 1.0, "{v:?}");
        assert!((v[3] - v[2] - digit).abs() <= 1.0, "{v:?}");
        // "-100" is as wide as "100" plus the minus sign, wider than "255".
        assert!(v[4] > v[2] && v[4] < v[3], "{v:?}");
    }

    fn assert_states<V: LineEditValidator>(validator: &V, state: ValidatorState, texts: &[&str]) {
        for text in texts {
            assert_eq!(validator.validate(text), state, "{text:?}");
        }
    }

    const AT_LEAST_ONE: DoubleValidator = DoubleValidator { bottom: 1.0 };
    const NON_NEGATIVE: DoubleValidator = DoubleValidator { bottom: 0.0 };

    /// Acceptable as `QDoubleValidator` reads it in en_US, measured with
    /// offscreen PySide6 6.12.0: group separators where en_US puts them, a
    /// trailing point, `U+2212` as minus, an invisible direction mark.
    #[test]
    fn double_validator_accepts_what_qt_accepts() {
        let doubles = [
            "1.",
            ".5",
            "1e3",
            "1E3",
            "1,000",
            "12,345,678",
            "1.5e-3",
            "\u{2212}1",
            "0",
            "-0",
            "-1",
            "\u{200e}1",
        ];
        assert_states(
            &DoubleValidator::UNBOUNDED,
            ValidatorState::Acceptable,
            &doubles,
        );
        let at_least_one = ["1.", "1e3", "1,000"];
        assert_states(&AT_LEAST_ONE, ValidatorState::Acceptable, &at_least_one);
    }

    /// Intermediate, measured as above: a lone sign or point, an exponent
    /// without digits, misplaced groups, a number below `bottom`, overflow
    /// and underflow.
    #[test]
    fn double_validator_holds_what_qt_holds_as_intermediate() {
        let doubles = [
            "", "+", "-", ".", "-.", "1e", "1e+", "e5", "1,00", "1,", "1234,567", "1,2345",
            "1e999", "1e-999",
        ];
        assert_states(
            &DoubleValidator::UNBOUNDED,
            ValidatorState::Intermediate,
            &doubles,
        );
        let below = [".5", "1.5e-3", "0"];
        assert_states(&AT_LEAST_ONE, ValidatorState::Intermediate, &below);
    }

    /// Invalid, measured as above: characters no number has, a sign neither
    /// first nor after the exponent, a second point or exponent, and a minus
    /// where `bottom` allows no negatives.
    #[test]
    fn double_validator_rejects_what_qt_rejects() {
        let doubles = [
            ",1", "--1", "+-1", "1-", "nan", "inf", "a", " 1", "1 ", "1.2.3", "1e5e", "1e1.5",
            "0x10", "1_000",
        ];
        assert_states(
            &DoubleValidator::UNBOUNDED,
            ValidatorState::Invalid,
            &doubles,
        );
        let negatives = ["-", "-.", "\u{2212}1", "-0", "-1"];
        assert_states(&NON_NEGATIVE, ValidatorState::Invalid, &negatives);
    }

    /// `QDoubleValidator::fixup` as measured above: the shortest `E` form, in
    /// `e` when the text has one; text that reads as no number unchanged.
    #[test]
    fn double_fixup_writes_the_number_as_qt_does() {
        for (text, fixed) in [
            ("1,00", "1E+02"),
            ("1234,567", "1.234567E+06"),
            ("1,", "1E+00"),
            ("-0", "0E+00"),
            ("\u{2212}1", "-1E+00"),
            ("1e3", "1e+03"),
            (".5", "5E-01"),
            ("1e999", "1e999"),
            ("-.", "-."),
        ] {
            assert_eq!(DoubleValidator::UNBOUNDED.fixup(text), fixed, "{text:?}");
        }
    }

    const INDEX: IntValidator = IntValidator {
        bottom: 10,
        top: 200,
    };
    const DIGIT: IntValidator = IntValidator { bottom: 0, top: 9 };
    const SIGNED: IntValidator = IntValidator { bottom: -5, top: 5 };

    /// Acceptable as `QIntValidator` reads it in en_US, measured with
    /// offscreen PySide6 6.12.0: a number in range, with a leading `+` or
    /// zeros.
    #[test]
    fn int_validator_accepts_what_qt_accepts() {
        assert_states(&INDEX, ValidatorState::Acceptable, &["10", "200"]);
        assert_states(&DIGIT, ValidatorState::Acceptable, &["5", "+5", "005"]);
        assert_states(&SIGNED, ValidatorState::Acceptable, &["-5", "5"]);
    }

    /// Intermediate, measured as above: a lone sign the range has numbers
    /// of, a number below range, misplaced groups, and a number above range
    /// with no more digits than `top`.
    #[test]
    fn int_validator_holds_what_qt_holds_as_intermediate() {
        let index = ["", "+", "5", "+5", "005", "201", "999", "1,00"];
        assert_states(&INDEX, ValidatorState::Intermediate, &index);
        assert_states(&DIGIT, ValidatorState::Intermediate, &["", "+"]);
        assert_states(&SIGNED, ValidatorState::Intermediate, &["", "+", "-"]);
    }

    /// Invalid, measured as above: a point or exponent, a sign the range has
    /// no numbers of, a number below a negative-free range, and a number above
    /// range with more digits than `top`.
    #[test]
    fn int_validator_rejects_what_qt_rejects() {
        let index = ["-", ".", "1000", "0201", "-5", "1,000", "1e2", "a", " 5"];
        assert_states(&INDEX, ValidatorState::Invalid, &index);
        assert_states(&DIGIT, ValidatorState::Invalid, &["10", "200", "1,00", "-"]);
        assert_states(&SIGNED, ValidatorState::Invalid, &["10", "1000", "."]);
    }

    /// `QIntValidator::fixup` as measured above: the number with its thousands
    /// grouped; text that reads as no number unchanged.
    #[test]
    fn int_fixup_writes_the_number_as_qt_does() {
        for (text, fixed) in [
            ("1000", "1,000"),
            ("1,00", "100"),
            ("+5", "5"),
            ("0201", "201"),
            ("", ""),
            ("1e2", "1e2"),
        ] {
            assert_eq!(INDEX.fixup(text), fixed, "{text:?}");
        }
    }

    /// en_US `QLocale::toDouble` measured with offscreen PySide6 6.12.0.
    #[test]
    fn locale_to_double_reads_as_qlocale_to_double() {
        let inf = f64::INFINITY;
        for (text, value, ok) in [
            (" 1 ", 1.0, true),
            ("1,000", 1000.0, true),
            ("\u{2212}1", -1.0, true),
            ("1.", 1.0, true),
            ("1e3", 1000.0, true),
            ("\u{200e}1", 1.0, true),
            ("Inf", inf, true),
            (" +inf", inf, true),
            ("-INF", -inf, true),
            ("1e308", 1e308, true),
            ("1e999", inf, false),
            ("-1e999", -inf, false),
            ("1e-999", 0.0, false),
            ("1,00", 0.0, false),
            (".", 0.0, false),
            ("1e", 0.0, false),
            ("", 0.0, false),
            ("-nan", 0.0, false),
            ("infinity", 0.0, false),
        ] {
            assert_eq!(locale_to_double(text), ToDouble { value, ok }, "{text:?}");
        }
        assert!(locale_to_double("-1e-999").value.is_sign_negative());
        let nan = locale_to_double("NaN");
        assert!(nan.ok && nan.value.is_nan());
    }

    /// `FloatEdit.setValue` measured with offscreen PySide6 6.12.0 in en_US.
    #[test]
    fn float_edit_text_prints_as_float_edit_set_value() {
        for (v, text) in [
            (0.0, "0"),
            (-0.0, "0"),
            (2.0, "2"),
            (999.0, "999"),
            (1000.0, "1,000"),
            (123456.0, "123,456"),
            (999999.0, "999,999"),
            (1234567.0, "1.23457e+06"),
            (1e15, "1e+15"),
            (1e-5, "1e-05"),
            (0.00012345, "0.00012345"),
            (-2500.5, "-2,500.5"),
            (-1234.5678, "-1,234.57"),
            (f64::NAN, "nan"),
            (f64::NEG_INFINITY, "-inf"),
        ] {
            assert_eq!(float_edit_text(v), text, "{v}");
        }
    }

    /// The model behind a [`committed_line_edit`] in tests: its value's text
    /// and the values committed so far.
    struct Field {
        value: String,
        commits: Vec<f64>,
    }

    /// A [`committed_line_edit`] over an unbounded double and an `Elsewhere`
    /// button to take its focus.
    fn field_harness(value: &str) -> egui_kittest::Harness<'static, Field> {
        egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .with_size(egui::vec2(200.0, 80.0))
            .build_ui_state(
                |ui, field: &mut Field| {
                    ui.set_width(120.0);
                    let id = egui::Id::unique("field");
                    let spec = LineEditSpec::FLOAT_EDIT;
                    let validator = DoubleValidator::UNBOUNDED;
                    let (response, ended) =
                        committed_line_edit(ui, id, &field.value, &validator, spec);
                    let committed = ended.as_ref().and_then(|(_, v)| *v);
                    assert_eq!(response.changed(), committed.is_some());
                    if let Some((text, _)) = ended {
                        field.value = text;
                    }
                    field.commits.extend(committed);
                    let _ = ui.button("Elsewhere");
                },
                Field {
                    value: value.to_owned(),
                    commits: Vec::new(),
                },
            )
    }

    fn type_into(h: &mut egui_kittest::Harness<'static, Field>, text: &str) {
        line_edit_keys::type_into(h, 0, text);
    }

    fn shown(h: &egui_kittest::Harness<'static, Field>) -> String {
        line_edit_keys::shown(h, 0)
    }

    fn click_elsewhere(h: &mut egui_kittest::Harness<'static, Field>) {
        use egui_kittest::kittest::Queryable;
        h.get_by_label("Elsewhere").click();
        h.run();
    }

    /// Enter commits Acceptable text, or its fixup when that is Acceptable,
    /// and keeps focus and that text (qwidgetlinecontrol.cpp:1634-1644): `1,00`
    /// commits 100 and shows `1E+02`. Enter commits again unedited, since it
    /// checks no `edited`.
    #[test]
    fn enter_commits_the_text_or_its_fixup() {
        let mut h = field_harness("0");
        type_into(&mut h, "2.5");
        assert!(h.state().commits.is_empty(), "typing commits nothing");
        h.key_press(egui::Key::Enter);
        h.run();
        assert_eq!(h.state().commits, [2.5]);
        type_into(&mut h, "1,00");
        h.key_press(egui::Key::Enter);
        h.run();
        assert_eq!(h.state().commits, [2.5, 100.0]);
        assert_eq!(shown(&h), "1E+02");
        h.key_press(egui::Key::Enter);
        h.run();
        assert_eq!(h.state().commits, [2.5, 100.0, 100.0]);
    }

    /// Losing focus commits text edited since focus came or since the last
    /// commit (qlineedit.cpp:1870), and the field shows the model's value.
    #[test]
    fn focus_out_commits_an_edit() {
        use egui_kittest::kittest::Queryable;
        let mut h = field_harness("0");
        type_into(&mut h, "7");
        click_elsewhere(&mut h);
        assert_eq!(h.state().commits, [7.0]);
        assert_eq!(shown(&h), "7");
        h.get_by_role(egui::accesskit::Role::TextInput).click();
        h.run();
        click_elsewhere(&mut h);
        assert_eq!(h.state().commits, [7.0], "focus in and out, no edit");
        type_into(&mut h, "8");
        h.key_press(egui::Key::Enter);
        h.run();
        click_elsewhere(&mut h);
        assert_eq!(h.state().commits, [7.0, 8.0], "Enter took the edit");
    }

    /// `setText` marks the field edited (qlineedit_p.cpp:262-266): focus
    /// passing through it, untyped, commits the text set, once per `setText`.
    #[test]
    fn focus_passing_through_a_set_text_commits_it() {
        use egui_kittest::kittest::Queryable;
        let pass = |h: &mut egui_kittest::Harness<'static, Field>| {
            h.get_by_role(egui::accesskit::Role::TextInput).click();
            h.run();
            click_elsewhere(h);
        };
        let mut h = field_harness("3");
        pass(&mut h);
        pass(&mut h);
        assert_eq!(h.state().commits, [3.0]);
        h.state_mut().value = "5".into();
        h.run();
        pass(&mut h);
        pass(&mut h);
        assert_eq!(h.state().commits, [3.0, 5.0]);
    }

    /// The commit hands back the text with its value, so a model keeping the
    /// text shows `1,000` and `1e3` as Qt's field keeps them.
    #[test]
    fn a_commit_hands_back_its_text() {
        let mut h = field_harness("0");
        type_into(&mut h, "1,000");
        click_elsewhere(&mut h);
        type_into(&mut h, "1e3");
        click_elsewhere(&mut h);
        assert_eq!(h.state().commits, [1000.0, 1000.0]);
        assert_eq!(shown(&h), "1e3");
    }

    /// Unacceptable text commits nothing, on Enter or focus-out, and the
    /// field keeps it, as `QLineEdit::focusOutEvent` does (qlineedit.cpp:1870),
    /// handing it to the model as the edit ends.
    #[test]
    fn focus_out_keeps_unacceptable_text() {
        let mut h = field_harness("3");
        type_into(&mut h, "1e");
        h.key_press(egui::Key::Enter);
        h.run();
        assert_eq!(shown(&h), "1e");
        click_elsewhere(&mut h);
        assert!(h.state().commits.is_empty());
        assert_eq!((shown(&h), h.state().value.as_str()), ("1e".into(), "1e"));
    }

    /// A model that does not take the text: the field keeps it until the
    /// model's text changes, as `setText` replaces it.
    #[test]
    fn a_kept_text_gives_way_to_a_new_model_text() {
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .with_size(egui::vec2(200.0, 80.0))
            .build_ui_state(
                |ui, value: &mut f64| {
                    let id = egui::Id::unique("field");
                    float_edit(
                        ui,
                        id,
                        *value,
                        LineEditSpec::FLOAT_EDIT,
                        super::Field::LineEdit,
                    );
                    let _ = ui.button("Elsewhere");
                },
                3.0,
            );
        h.run();
        line_edit_keys::type_into(&mut h, 0, "-");
        {
            use egui_kittest::kittest::Queryable;
            h.get_by_label("Elsewhere").click();
        }
        h.run();
        h.run();
        assert_eq!(line_edit_keys::shown(&h, 0), "-");
        *h.state_mut() = 4.0;
        h.run();
        assert_eq!(line_edit_keys::shown(&h, 0), "4");
    }

    /// `FloatEdit.value()` reads what the field shows, 0 for none and
    /// infinity for an overflow, which the field then shows; measured with
    /// offscreen PySide6 6.12.0.
    #[test]
    fn a_float_field_reads_its_text() {
        let ctx = egui::Context::default();
        let id = egui::Id::unique("field");
        assert_eq!(float_field_value(&ctx, id, 1234567.0), 1234570.0);
        let kept = Editing {
            text: "-".into(),
            edited: true,
        };
        let model = float_edit_text(3.0);
        ctx.data_mut(|d| {
            d.insert_temp(
                id,
                Held::Kept {
                    editing: kept,
                    model,
                },
            )
        });
        assert_eq!(held_text(&ctx, id).as_deref(), Some("-"));
        assert_eq!(float_field_value(&ctx, id, 3.0), 0.0);
        assert_eq!(held_text(&ctx, id), None);
        for (typed, value, shown) in [
            ("1e999", f64::INFINITY, "inf"),
            ("-1e999", f64::NEG_INFINITY, "-inf"),
            ("-1e-999", 0.0, "0"),
            ("1e308", 1e308, "1e308"),
        ] {
            let mut text = typed.to_owned();
            assert_eq!(float_edit_value(&mut text), value, "{typed:?}");
            assert_eq!(text, shown, "{typed:?}");
        }
    }

    /// Only a new edit drops Redo (`QWidgetLineControl::addCommand`,
    /// qwidgetlinecontrol.cpp:782-792), not a caret move or a focus change;
    /// `setText` clears the history (:748).
    #[test]
    fn redo_outlives_a_caret_move_and_set_text_clears_the_history() {
        use egui::{Key, Modifiers};
        use egui_kittest::kittest::Queryable;
        let mut h = field_harness("3");
        let key = |h: &mut egui_kittest::Harness<'static, Field>, modifiers, key| {
            h.key_press_modifiers(modifiers, key);
            // Past `Undoer`'s 1 s, which makes an undo point.
            h.run_steps(8);
        };
        let typed = |h: &mut egui_kittest::Harness<'static, Field>, text: &str| {
            h.get_all_by_role(egui::accesskit::Role::TextInput)
                .next()
                .expect("line edit")
                .type_text(text);
            h.run_steps(8);
        };
        let (command, shift) = (Modifiers::COMMAND, Modifiers::SHIFT);
        line_edit_keys::focus(&mut h, 0);
        key(&mut h, command, Key::A);
        typed(&mut h, "1");
        typed(&mut h, "2");
        key(&mut h, command, Key::Z);
        assert_eq!(shown(&h), "1");
        key(&mut h, Modifiers::NONE, Key::ArrowLeft);
        key(&mut h, command, Key::Y);
        assert_eq!(shown(&h), "12", "a caret move keeps Redo");
        key(&mut h, command, Key::Z);
        key(&mut h, Modifiers::NONE, Key::Home);
        key(&mut h, command | shift, Key::Z);
        assert_eq!(shown(&h), "12");

        key(&mut h, command, Key::Z);
        typed(&mut h, "5");
        key(&mut h, command, Key::Y);
        assert_eq!(shown(&h), "15", "a new edit drops Redo");

        click_elsewhere(&mut h);
        assert_eq!(h.state().value, "15");
        line_edit_keys::focus(&mut h, 0);
        key(&mut h, command, Key::Z);
        assert_eq!(shown(&h), "1", "focus-out keeps the history");

        click_elsewhere(&mut h);
        h.state_mut().value = "7".into();
        h.run();
        line_edit_keys::focus(&mut h, 0);
        key(&mut h, command, Key::Z);
        assert_eq!(shown(&h), "7");
        assert!(h.query_by_label("Elsewhere").is_some());
    }

    /// An edit that turns the text Invalid is undone as it is typed
    /// (qwidgetlinecontrol.cpp:675-700): `1` then `-` leaves `1`.
    #[test]
    fn an_invalid_edit_is_undone() {
        let mut h = field_harness("3");
        type_into(&mut h, "1-");
        assert_eq!(shown(&h), "1");
        type_into(&mut h, "x");
        assert_eq!(shown(&h), "1", "select-all and an Invalid character");
    }

    /// A [`checkable_group_box`] around one `Inner` button, counting the
    /// title's changed responses.
    fn checkable_harness(checked: bool) -> egui_kittest::Harness<'static, (bool, usize)> {
        egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .with_size(egui::vec2(200.0, 120.0))
            .build_ui_state(
                |ui, (checked, changes): &mut (bool, usize)| {
                    let title = checkable_group_box(ui, "Title", checked, |ui| {
                        let _ = ui.button("Inner");
                    });
                    *changes += usize::from(title.response.changed());
                },
                (checked, 0),
            )
    }

    fn disabled<S>(h: &egui_kittest::Harness<'_, S>, label: &str) -> bool {
        use egui_kittest::kittest::{NodeT, Queryable};
        h.get_by_label(label).accesskit_node().is_disabled()
    }

    /// `QGroupBox::setChecked(false)` disables the children, never the box
    /// and its title (qgroupbox.cpp:607-645).
    #[test]
    fn unchecking_a_group_box_disables_its_contents_only() {
        let mut h = checkable_harness(true);
        h.run();
        assert!(!disabled(&h, "Inner"));
        assert!(!disabled(&h, "Title"));
        h.state_mut().0 = false;
        h.run();
        assert!(disabled(&h, "Inner"));
        assert!(!disabled(&h, "Title"));
    }

    /// A press released on the indicator or the label toggles the box, a
    /// click in the 4 px between them (the frame's, by
    /// `hitTestComplexControl`) does not (qgroupbox.cpp:668-728).
    #[test]
    fn a_click_on_the_title_toggles_the_group_box() {
        use egui_kittest::kittest::Queryable;
        let mut h = checkable_harness(true);
        h.run();
        let title = h.get_by_label("Title").rect();
        let mut click = |x: f32| {
            let pos = egui::pos2(title.min.x + x, title.center().y);
            h.hover_at(pos);
            h.run();
            for pressed in [true, false] {
                h.event(egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                });
                h.run();
            }
            *h.state()
        };
        assert_eq!(click(CHECK_INDICATOR + 12.0), (false, 1), "the label");
        assert_eq!(click(CHECK_INDICATOR / 2.0), (true, 2), "the indicator");
        assert_eq!(click(CHECK_INDICATOR + 2.0), (true, 2), "the gap");
    }

    /// With focus, Space presses the title and its release toggles the box;
    /// a release without the press, an auto-repeat or Enter does not
    /// (qgroupbox.cpp:330-346, 733-744).
    #[test]
    fn space_toggles_the_group_box_on_release() {
        use egui_kittest::kittest::Queryable;
        let mut h = checkable_harness(true);
        h.run();
        h.get_by_label("Title").focus();
        h.run();
        h.key_down(egui::Key::Space);
        h.run();
        assert_eq!(*h.state(), (true, 0), "held");
        h.event(egui::Event::Key {
            key: egui::Key::Space,
            pressed: true,
            modifiers: egui::Modifiers::NONE,
            repeat: true,
            physical_key: None,
        });
        h.run();
        assert_eq!(*h.state(), (true, 0), "auto-repeat");
        h.key_up(egui::Key::Space);
        h.run();
        assert_eq!(*h.state(), (false, 1), "released");
        h.key_up(egui::Key::Space);
        h.run();
        assert_eq!(*h.state(), (false, 1), "a release alone");
        h.key_press(egui::Key::Enter);
        h.run();
        assert_eq!(*h.state(), (false, 1), "Enter");
        h.key_press(egui::Key::Space);
        h.run();
        assert_eq!(
            *h.state(),
            (true, 2),
            "a press and its release in one frame"
        );
    }

    /// `fusion_groupbox.png` is translucent (qfusionstyle.cpp:327-336): the
    /// frame darkens its backdrop, so its 236 fill over a 239 window is 248
    /// over a tab page's 251, and its 215 outline is 225.
    #[test]
    fn the_group_box_frame_darkens_its_backdrop() {
        use egui_kittest::kittest::Queryable;
        for (backdrop, fill, outline) in [(239, 236, 215), (251, 248, 225)] {
            let mut h = egui_kittest::Harness::builder()
                .with_accessibility_check(false)
                .with_size(egui::vec2(200.0, 120.0))
                .renderer(egui_kittest::wgpu::WgpuTestRenderer::from_render_state(
                    crate::test_util::render_state(),
                ))
                .build_ui(move |ui| {
                    ui.painter().rect_filled(
                        ui.max_rect(),
                        0.0,
                        egui::Color32::from_gray(backdrop),
                    );
                    group_box(ui, "Title", |ui| ui.add_space(40.0));
                });
            h.run();
            let title = h.get_by_label("Title").rect();
            let img = h.render().expect("headless wgpu render");
            let at = |x: f32, y: f32| img.get_pixel(x as u32, y as u32).0;
            let gray = |v: u8| [v, v, v, 255];
            let x = title.center().x;
            assert_eq!(at(x, title.max.y + 20.0), gray(fill), "over {backdrop}");
            let bottom = (title.max.y as u32..120)
                .find(|&y| at(x, y as f32) != gray(fill))
                .expect("the frame's bottom edge");
            assert_eq!(
                at(x, bottom as f32 + 1.0),
                gray(outline),
                "outline over {backdrop}"
            );
        }
    }

    /// Tab onto a checkable title outlines its indicator in
    /// `highlightedOutline` and lays Fusion's focus rect over the label, at
    /// the colours of Qt's grab; focus the program gives draws neither
    /// (qfusionstyle.cpp:568-627, 685-705, 1750-1755).
    #[test]
    fn a_title_focused_by_tab_is_outlined() {
        use egui_kittest::kittest::Queryable;
        let mut h = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .with_size(egui::vec2(200.0, 120.0))
            .renderer(egui_kittest::wgpu::WgpuTestRenderer::from_render_state(
                crate::test_util::render_state(),
            ))
            .build_ui_state(
                |ui, checked: &mut bool| {
                    ui.ctx()
                        .set_visuals(crate::widget::palette::fusion_visuals());
                    checkable_group_box(ui, "Title", checked, |ui| {
                        let _ = ui.button("Inner");
                    });
                },
                true,
            );
        h.run();
        // The indicator and the label; the focus rect is the label 2 px
        // wider and 1 px taller on each side.
        let title = h.get_by_label("Title").rect();
        fn strip(h: &mut egui_kittest::Harness<'_, bool>, title: Rect) -> Vec<[u8; 4]> {
            let img = h.render().expect("headless wgpu render");
            let (x0, y0) = (title.min.x as u32 - 1, title.min.y as u32 - 1);
            let (x1, y1) = (title.max.x as u32 + 2, title.max.y as u32 + 1);
            (y0..y1)
                .flat_map(|y| (x0..x1).map(move |x| (x, y)))
                .map(|(x, y)| img.get_pixel(x, y).0)
                .collect()
        }
        let plain = strip(&mut h, title);

        h.key_press(egui::Key::Tab);
        h.run_steps(3);
        assert!(h.get_by_label("Title").is_focused());
        let img = h.render().expect("render");
        let at = |x: f32, y: f32| {
            let p = img.get_pixel(x as u32, y as u32).0;
            [p[0], p[1], p[2]]
        };
        let near = |got: [u8; 3], want: [u8; 3], what: &str| {
            let off = (0..3).map(|i| got[i].abs_diff(want[i])).max().unwrap_or(0);
            assert!(off <= 2, "{what}: {got:?}, Qt {want:?}");
        };
        let (top, right) = (title.min.y - 1.0, title.max.x + 1.0);
        assert_eq!(
            at(title.min.x, title.center().y),
            [38, 112, 158],
            "indicator"
        );
        near(
            at(title.max.x - 4.0, top),
            [167, 191, 206],
            "focus rect edge",
        );
        near(
            at(right - 1.0, title.min.y),
            [218, 232, 240],
            "first fill row",
        );
        near(at(right, top), [221, 228, 231], "focus rect corner");

        h.key_press(egui::Key::Tab);
        h.run_steps(3);
        assert!(h.get_by_label("Inner").is_focused());
        assert!(strip(&mut h, title) == plain, "unfocused");
        h.get_by_label("Title").focus();
        h.run_steps(3);
        assert!(h.get_by_label("Title").is_focused());
        assert!(strip(&mut h, title) == plain, "program focus");
    }

    /// The tick's pen is 1.5 until 0.13 h passes it (h = 11.54), and never
    /// more than 0.20 h (qfusionstyle.cpp:611-613).
    #[test]
    fn the_check_pen_width_follows_qts_bounds() {
        assert_eq!(check_pen_width(11.0), 1.5);
        assert!((check_pen_width(12.0) - 1.56).abs() < 1e-6);
        assert!((check_pen_width(13.0) - 1.69).abs() < 1e-6);
        assert!((check_pen_width(5.0) - 1.0).abs() < 1e-6);
    }

    /// Qt's pen is `window.darker(140).lighter(110)`, the top gradient row
    /// `base.darker(115)` mixed 0.56 of the way to base, and a sunken box
    /// `mergedColors(base, text, 85)`, on silx's 239 window and 255 base.
    #[test]
    fn the_indicator_colours_are_qts_formulas() {
        let ctx = egui::Context::default();
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(100.0, 100.0),
            )),
            ..Default::default()
        };
        let shapes = |sunken: bool| {
            let mut out = ctx.run_ui(input.clone(), |ui| {
                ui.visuals_mut().dark_mode = false;
                ui.visuals_mut().panel_fill = egui::Color32::from_gray(239);
                ui.visuals_mut().extreme_bg_color = egui::Color32::from_gray(255);
                ui.visuals_mut().override_text_color = Some(egui::Color32::BLACK);
                let rect = Rect::from_min_size(egui::pos2(10.0, 10.0), egui::vec2(14.0, 14.0));
                fusion_check_indicator(ui, rect, false, sunken, false);
            });
            out.textures_delta.clear();
            out.shapes
        };
        let fills = |shapes: &[egui::epaint::ClippedShape]| -> Vec<egui::Color32> {
            shapes
                .iter()
                .filter_map(|s| match &s.shape {
                    egui::epaint::Shape::Rect(r) if r.fill != egui::Color32::TRANSPARENT => {
                        Some(r.fill)
                    }
                    _ => None,
                })
                .collect()
        };
        let released = shapes(false);
        assert_eq!(fills(&released)[0], egui::Color32::from_gray(255));
        assert_eq!(fills(&released)[1], egui::Color32::from_gray(240));
        let stroke = released
            .iter()
            .find_map(|s| match &s.shape {
                egui::epaint::Shape::Rect(r) if r.stroke.width > 0.0 => Some(r.stroke.color),
                _ => None,
            })
            .expect("outline");
        assert_eq!(stroke, egui::Color32::from_gray(188));
        let sunk = shapes(true);
        assert_eq!(fills(&sunk), vec![egui::Color32::from_gray(216)]);
    }
}
