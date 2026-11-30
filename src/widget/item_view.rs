//! The current index of Qt's `QAbstractItemView` and the Fusion frame it is
//! drawn with. Table-agnostic: a table owns a [`CurrentIndex`], tells it about
//! the window's focus, and asks it which cell to frame.

/// `QAbstractItemView::currentIndex`, with the state `focusInEvent` reads. A
/// row is its model identity `K`, not its place in the sorted table, so the
/// current item stays where the sort moves it (`QPersistentModelIndex`); the
/// table maps keys to display rows each frame.
#[derive(Clone, Debug, Default)]
pub(crate) struct CurrentIndex<K> {
    current: Option<(K, usize)>,
    /// `QAbstractItemViewPrivate::currentIndexSet`: `setCurrentIndex` was
    /// called since the last reset (qabstractitemview.cpp:1136, 1176).
    explicit: bool,
    /// The view had focus on the last [`Self::update_focus`].
    focused: bool,
}

impl<K: Clone + PartialEq> CurrentIndex<K> {
    #[cfg(test)]
    pub(crate) fn current(&self) -> Option<&(K, usize)> {
        self.current.as_ref()
    }

    /// `QAbstractItemView::focusInEvent` (qabstractitemview.cpp:2329-2348):
    /// gaining focus with no valid current index nor a `setCurrentIndex` makes
    /// `first`, the first visible index, current. Qt skips that for a mouse
    /// focus; the press's [`Self::set_current`] follows it here in the same
    /// pass and takes over.
    pub(crate) fn update_focus(&mut self, has_focus: bool, first: Option<(K, usize)>) {
        let gained = has_focus && !self.focused;
        self.focused = has_focus;
        if gained && !self.explicit && self.current.is_none() {
            self.current = first;
        }
    }

    /// `QAbstractItemView::setCurrentIndex`, as a press on a cell does.
    pub(crate) fn set_current(&mut self, row: K, column: usize) {
        self.current = Some((row, column));
        self.explicit = true;
    }

    /// The model now has the rows `keys` and `columns` columns: a current
    /// index outside it is gone, and `reset` (qabstractitemview.cpp:1176)
    /// clears `explicit`.
    pub(crate) fn retain(&mut self, keys: &[K], columns: usize) {
        if self
            .current
            .as_ref()
            .is_some_and(|(k, c)| *c >= columns || !keys.contains(k))
        {
            self.current = None;
            self.explicit = false;
        }
    }

    /// Whether the cell of row `key` and `column` is drawn with the focus
    /// frame: the current index of a view that has focus
    /// (qtableview.cpp:1072-1075).
    pub(crate) fn frames(&self, key: &K, column: usize) -> bool {
        self.focused
            && self
                .current
                .as_ref()
                .is_some_and(|(k, c)| k == key && *c == column)
    }
}

/// Fusion's `PE_FrameFocusRect` on an item (qfusionstyle.cpp:685-706) over a
/// cell `rect`: a rounded outline and a vertical gradient, both the highlight
/// outline `Highlight.darker(125)` at a low alpha.
pub(crate) fn paint_current_cell(painter: &egui::Painter, rect: egui::Rect) {
    const OUTLINE: [u8; 3] = [38, 112, 158];
    const LIGHT: [u8; 3] = [61, 179, 253];
    let tint = |[r, g, b]: [u8; 3], alpha| egui::Color32::from_rgba_unmultiplied(r, g, b, alpha);
    let inner = rect.shrink(1.0);
    let mut fill = egui::Mesh::default();
    let (top, bottom) = (tint(LIGHT, 30), tint(OUTLINE, 30));
    for (pos, color) in [
        (inner.left_top(), top),
        (inner.right_top(), top),
        (inner.right_bottom(), bottom),
        (inner.left_bottom(), bottom),
    ] {
        fill.colored_vertex(pos, color);
    }
    fill.add_triangle(0, 1, 2);
    fill.add_triangle(0, 2, 3);
    painter.add(egui::Shape::mesh(fill));
    painter.rect_stroke(
        rect,
        egui::CornerRadius::same(1),
        egui::Stroke::new(1.0, tint([44, 109, 150], 94)),
        egui::StrokeKind::Inside,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_is_current_before_the_view_has_focus() {
        let mut view = CurrentIndex::<usize>::default();
        view.update_focus(false, Some((0, 0)));
        assert_eq!(view.current(), None);
        assert!(!view.frames(&0, 0));
    }

    #[test]
    fn gaining_focus_makes_the_first_index_current() {
        let mut view = CurrentIndex::<usize>::default();
        view.update_focus(false, Some((0, 0)));
        view.update_focus(true, Some((0, 0)));
        assert_eq!(view.current(), Some(&(0, 0)));
        assert!(view.frames(&0, 0));
        view.update_focus(false, Some((0, 0)));
        assert_eq!(view.current(), Some(&(0, 0)), "losing focus keeps it");
        assert!(!view.frames(&0, 0), "but the frame needs focus");
    }

    #[test]
    fn a_press_moves_the_current_index_and_focus_does_not_take_it_back() {
        let mut view = CurrentIndex::<usize>::default();
        view.update_focus(true, Some((0, 0)));
        view.set_current(2, 1);
        assert_eq!(view.current(), Some(&(2, 1)));
        view.update_focus(false, Some((0, 0)));
        view.update_focus(true, Some((0, 0)));
        assert_eq!(view.current(), Some(&(2, 1)));
    }

    #[test]
    fn a_press_before_focus_keeps_the_pressed_cell() {
        let mut view = CurrentIndex::<usize>::default();
        view.set_current(1, 1);
        view.update_focus(true, Some((0, 0)));
        assert_eq!(view.current(), Some(&(1, 1)));
    }

    #[test]
    fn a_reset_model_lets_focus_in_pick_the_first_index_again() {
        let mut view = CurrentIndex::<usize>::default();
        view.set_current(3, 0);
        view.retain(&[0, 1], 4);
        assert_eq!(view.current(), None);
        view.update_focus(false, Some((0, 0)));
        view.update_focus(true, Some((0, 0)));
        assert_eq!(view.current(), Some(&(0, 0)));
    }
}
