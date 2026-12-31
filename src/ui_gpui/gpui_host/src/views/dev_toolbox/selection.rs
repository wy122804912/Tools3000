//! Selection belongs to the original result, not to the recycled display rows.
//! Keep only the visible glyph layouts for mouse hit testing.
use super::*;
use gpui_kit::{
    FocusHandle, MouseButton, MouseDownEvent, MouseMoveEvent, Pixels, Point, Task, TextLayout,
};
use std::{cell::RefCell, ops::Range, rc::Rc};

#[derive(Default, Clone)]
pub(super) struct VisibleRows(Rc<RefCell<Vec<(Range<usize>, TextLayout)>>>);

impl VisibleRows {
    pub fn update(&self, rows: Vec<(Range<usize>, TextLayout)>) {
        self.0.replace(rows);
    }

    fn offset(&self, position: Point<Pixels>) -> Option<usize> {
        let rows = self.0.borrow();
        let (range, layout) = rows.iter().min_by_key(|(_, line)| {
            let b = line.bounds();
            (position.y - (b.top() + b.size.height / 2.)).abs()
        })?;
        let b = layout.bounds();
        if position.y > b.bottom() + px(2.) || position.x >= b.right() {
            return Some(range.end);
        }
        if position.y < b.top() - px(2.) || position.x <= b.left() || range.is_empty() {
            return Some(range.start);
        }
        let relative = gpui_kit::point(position.x - b.left(), px(0.));
        let index = layout
            .line_layouts()
            .first()?
            .closest_index_for_position(relative, layout.line_height())
            .unwrap_or_else(|i| i);
        Some(range.start + index.min(range.len()))
    }
}

pub(super) struct Selection {
    pub focus: FocusHandle,
    pub rows: VisibleRows,
    pub anchor: usize,
    pub head: usize,
    drag: Option<Task<()>>,
}
impl Selection {
    pub fn new(cx: &mut App) -> Self {
        Self {
            focus: cx.focus_handle(),
            rows: VisibleRows::default(),
            anchor: 0,
            head: 0,
            drag: None,
        }
    }
    pub fn range(&self) -> Range<usize> {
        self.anchor.min(self.head)..self.anchor.max(self.head)
    }
    pub fn reset(&mut self) {
        self.anchor = 0;
        self.head = 0;
        self.drag = None;
        self.rows = VisibleRows::default();
    }
}

// A double click selects one identifier, including non-ASCII letters and digits.
// A triple click selects the physical line even if it wraps in the viewport.
fn unit(text: &str, offset: usize, whole_line: bool) -> Range<usize> {
    if text.is_empty() {
        return 0..0;
    }
    let pos = if offset >= text.len() {
        text.char_indices().next_back().unwrap().0
    } else {
        offset
    };
    if whole_line {
        let start = text[..pos].rfind('\n').map_or(0, |i| i + 1);
        let end = text[pos..].find('\n').map_or(text.len(), |i| pos + i);
        return start..end;
    }
    let word = |ch: char| ch.is_alphanumeric() || ch == '_';
    let first = text[pos..].chars().next().unwrap();
    if !word(first) {
        return pos..pos + first.len_utf8();
    }
    let start = text[..pos]
        .rfind(|ch| !word(ch))
        .map_or(0, |i| i + text[i..].chars().next().unwrap().len_utf8());
    let end = text[pos..]
        .find(|ch| !word(ch))
        .map_or(text.len(), |i| pos + i);
    start..end
}

impl Toolbox {
    pub(super) fn result_view(
        &self,
        doc: &Arc<Document>,
        p: GpuiPalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let content = if self.options.tool == Tool::Calculator {
            let range = self.selection.range();
            let styled = gpui_kit::StyledText::new(doc.text.as_str().to_owned()).with_highlights(
                (!range.is_empty()).then_some((
                    range,
                    gpui_kit::HighlightStyle {
                        background_color: Some(crate::theme_bridge::hex_alpha(p.accent_hex, 0x66)),
                        ..Default::default()
                    },
                )),
            );
            self.selection
                .rows
                .update(vec![(0..doc.text.len(), styled.layout().clone())]);
            div()
                .id("number-result")
                .size_full()
                .whitespace_nowrap()
                .overflow_x_scroll()
                .child(styled)
                .into_any_element()
        } else {
            doc.render(
                "result",
                p,
                self.hit.clone(),
                &self.result_scroll,
                Some(&self.selection),
            )
            .into_any_element()
        };
        div()
            .id("result-selection")
            .size_full()
            .track_focus(&self.selection.focus)
            .cursor_text()
            .child(content)
            .on_mouse_down(MouseButton::Left, cx.listener(Self::start_selection))
            .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, _, cx| {
                if this.selection.drag.is_some() && ev.pressed_button == Some(MouseButton::Left) {
                    this.extend_selection(ev.position, cx);
                }
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::finish_selection))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::finish_selection))
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                if !this.selection.range().is_empty() {
                    this.selection.reset();
                    cx.notify()
                }
            }))
    }

    fn start_selection(&mut self, ev: &MouseDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        let Some(offset) = self.selection.rows.offset(ev.position) else {
            return;
        };
        let Some(doc) = &self.output else { return };
        if !doc.text.is_char_boundary(offset) {
            return;
        }
        w.focus(&self.selection.focus, cx);
        self.selection.drag = None;
        if ev.click_count >= 2 {
            let range = unit(&doc.text, offset, ev.click_count >= 3);
            self.selection.anchor = range.start;
            self.selection.head = range.end;
        } else {
            if !ev.modifiers.shift {
                self.selection.anchor = offset;
            }
            self.selection.head = offset;
            // Continue extending the selection when the pointer is held just
            // outside the viewport. Drop the timer on mouse-up or new output.
            self.selection.drag = Some(cx.spawn_in(w, async move |this, cx| loop {
                cx.background_executor()
                    .timer(Duration::from_millis(35))
                    .await;
                if this
                    .update_in(cx, |this, w, cx| {
                        let handle = this.result_scroll.0.borrow().base_handle.clone();
                        let bounds = handle.bounds();
                        let pos = w.mouse_position();
                        let delta = if pos.y < bounds.top() {
                            px(22.)
                        } else if pos.y > bounds.bottom() {
                            px(-22.)
                        } else {
                            return;
                        };
                        let mut offset = handle.offset();
                        offset.y = (offset.y + delta).clamp(-handle.max_offset().y, px(0.));
                        if offset != handle.offset() {
                            handle.set_offset(offset);
                            cx.notify();
                        }
                        this.extend_selection(pos, cx);
                    })
                    .is_err()
                {
                    break;
                }
            }));
        }
        cx.notify();
    }

    fn finish_selection(
        &mut self,
        ev: &gpui_kit::MouseUpEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.selection.drag.take().is_some() {
            self.extend_selection(ev.position, cx)
        }
    }
    fn extend_selection(&mut self, pos: Point<Pixels>, cx: &mut Context<Self>) {
        if let Some(end) = self.selection.rows.offset(pos) {
            if end != self.selection.head
                && self
                    .output
                    .as_ref()
                    .is_some_and(|d| d.text.is_char_boundary(end))
            {
                self.selection.head = end;
                cx.notify();
            }
        }
    }

    pub(super) fn selection_key(
        &mut self,
        key: &str,
        ctrl: bool,
        shift: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(doc) = &self.output else {
            return false;
        };
        let text = doc.text.as_str();
        match key {
            "a" if ctrl => {
                self.selection.anchor = 0;
                self.selection.head = text.len();
            }
            "c" | "insert" if ctrl => {
                if let Some(selected) = text.get(self.selection.range()).filter(|s| !s.is_empty()) {
                    self.copy_text(selected.to_owned(), cx);
                }
            }
            "left" | "right" if shift => {
                let pos = self.selection.head;
                self.selection.head = if key == "left" {
                    text[..pos].char_indices().next_back().map_or(0, |(i, _)| i)
                } else {
                    pos + text[pos..].chars().next().map_or(0, char::len_utf8)
                };
            }
            _ => return false,
        }
        cx.notify();
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn selects_unicode_identifiers_and_physical_lines() {
        let text = "key\n  \"账户_id\": \"😀\"\nend";
        assert_eq!(&text[unit(text, 7, false)], "账户_id");
        assert_eq!(&text[unit(text, text.find('😀').unwrap(), false)], "😀");
        assert_eq!(&text[unit(text, 7, true)], "  \"账户_id\": \"😀\"");
        assert_eq!(&text[unit(text, text.len(), false)], "end");
        assert!(unit("", 0, true).is_empty());
    }
}
