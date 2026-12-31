//! Split long physical lines on UTF-8 boundaries off the foreground thread.
//! Only the rows requested by GPUI are styled. The source is never wrapped
//! or re-encoded for copy, search, history or saving.
use super::*;
use crate::typography::fpx;
use crate::theme_bridge::cached_mono_font_family;
use crate::views::quicklook::code_markdown::json_palette;
use gpui_kit::{Font, ScrollStrategy, StyledText, TextRun, UniformListScrollHandle};
use std::ops::Range;

#[derive(Clone, Copy, Debug, PartialEq)]
#[repr(u8)]
enum Kind {
    Normal,
    Key,
    String,
    Number,
    Bool,
    Null,
}
fn token(b: &[u8], i: usize) -> (usize, Kind) {
    let mut end = i + 1;
    let kind = match b[i] {
        b'"' => {
            while end < b.len() {
                let c = b[end];
                end += 1;
                if c == b'\\' {
                    end = (end + 1).min(b.len());
                }
                if c == b'"' {
                    break;
                }
            }
            if b[end..].iter().find(|x| !x.is_ascii_whitespace()) == Some(&b':') {
                Kind::Key
            } else {
                Kind::String
            }
        }
        b'-' | b'0'..=b'9' => {
            while end < b.len() && matches!(b[end], b'0'..=b'9' | b'e' | b'E' | b'.' | b'+' | b'-')
            {
                end += 1
            }
            Kind::Number
        }
        b'n' | b't' | b'f' => {
            while end < b.len() && b[end].is_ascii_alphabetic() {
                end += 1
            }
            if b[i] == b'n' {
                Kind::Null
            } else {
                Kind::Bool
            }
        }
        _ => {
            while end < b.len() && (b[end] & 0xc0) == 0x80 {
                end += 1
            }
            Kind::Normal
        }
    };
    (end, kind)
}

#[derive(Clone, Copy)]
struct Row {
    start: u32,
    number: u32,
    continuation: Kind,
    until: u32,
}

pub(super) struct Document {
    pub text: Arc<String>,
    pub chars: usize,
    rows: Vec<Row>,
    pub columns: usize,
    json: bool,
}
impl Document {
    pub fn new(text: Arc<String>, json: bool) -> Self {
        Self::layout(text, json, 42)
    }
    pub fn wrap(&self, columns: usize) -> Arc<Self> {
        Arc::new(Self::layout(self.text.clone(), self.json, columns))
    }
    fn layout(text: Arc<String>, json: bool, columns: usize) -> Self {
        let mut rows = Vec::new();
        let mut number = 1;
        let mut chars = 0;
        let mut start = 0;
        let mut width = 0;
        let mut until = 0;
        let mut kind = Kind::Normal;
        let mut push = |start, number, kind, until| {
            rows.push(Row {
                start: start as u32,
                number,
                continuation: kind,
                until: until as u32,
            })
        };
        push(0, number, kind, until);
        for (i, c) in text.char_indices() {
            chars += 1;
            if c == '\n' {
                number += 1;
                start = i + 1;
                width = 0;
                push(start, number, Kind::Normal, start);
                continue;
            }
            if width >= columns && i > start {
                start = i;
                width = 0;
                push(i, number, kind, until);
            }
            width += match c {
                '\t' => 4,
                '\u{0}'..='\u{ff}' => 1,
                _ => 2,
            };
            if json && i >= until {
                (until, kind) = token(text.as_bytes(), i);
            }
        }
        Self {
            text,
            rows,
            columns,
            json,
            chars,
        }
    }
    pub fn locate(&self, offset: usize, handle: &UniformListScrollHandle) {
        let i = self
            .rows
            .partition_point(|r| r.start as usize <= offset)
            .saturating_sub(1);
        handle.scroll_to_item_strict(i.saturating_sub(2), ScrollStrategy::Top);
    }
    fn row(
        &self,
        index: usize,
        p: GpuiPalette,
        hit: &Range<usize>,
        selected: &Range<usize>,
        layouts: &mut Vec<(Range<usize>, gpui_kit::TextLayout)>,
    ) -> impl IntoElement + use<> {
        let row = self.rows[index];
        let start = row.start as usize;
        let end = self
            .rows
            .get(index + 1)
            .map_or(self.text.len(), |r| r.start as usize);
        let line = self.text[start..end].trim_end_matches(['\r', '\n']);
        let end = start + line.len();
        let colors = json_palette(p);
        let mut runs: Vec<TextRun> = Vec::new();
        let font = Font {
            family: cached_mono_font_family(),
            ..Default::default()
        };
        // A search match or selection may split the paint run inside a
        // string. Only advance the lexer at the end of the original token.
        let (mut until, mut k) = if self.json {
            (row.until as usize, row.continuation)
        } else {
            (end, Kind::Normal)
        };
        let mut i = start;
        while i < end {
            if i >= until {
                (until, k) = token(self.text.as_bytes(), i);
            }
            let mut next = until.min(end);
            for b in [hit.start, hit.end, selected.start, selected.end] {
                if i < b && b < next {
                    next = b;
                }
            }
            let bg = if selected.contains(&i) {
                Some(crate::theme_bridge::hex_alpha(
                    p.accent_hex,
                    if p.dark { 0x85 } else { 0x52 },
                ))
            } else {
                hit.contains(&i).then_some(p.accent_soft)
            };
            let fg = colors[k as usize];
            if let Some(prev) = runs
                .last_mut()
                .filter(|r| r.color == fg && r.background_color == bg)
            {
                prev.len += next - i;
            } else {
                runs.push(TextRun {
                    len: next - i,
                    font: font.clone(),
                    color: fg,
                    background_color: bg,
                    underline: None,
                    strikethrough: None,
                });
            }
            i = next;
        }
        let label = if index > 0 && self.rows[index - 1].number == row.number {
            String::from("·")
        } else {
            row.number.to_string()
        };
        let styled = StyledText::new(line.to_string()).with_runs(runs);
        layouts.push((start..end, styled.layout().clone()));
        h_flex()
            .h(px(22.))
            .gap(px(12.))
            .whitespace_nowrap()
            .child(
                div()
                    .w(px(56.))
                    .pr(px(8.))
                    .text_right()
                    .text_size(fpx(crate::typography::TYPE_CAPTION))
                    .text_color(p.text_muted)
                    .child(label),
            )
            .child(styled)
    }

    pub fn render(
        self: &Arc<Self>,
        id: &'static str,
        p: GpuiPalette,
        hit: Range<usize>,
        handle: &UniformListScrollHandle,
        selection: Option<&selection::Selection>,
    ) -> impl IntoElement {
        let doc = self.clone();
        let selected = selection.map_or(0..0, |s| s.range());
        let visible = selection.map(|s| s.rows.clone());
        use gpui_kit::component::scroll::ScrollableElement as _;
        div()
            .size_full()
            .relative()
            .child(
                gpui_kit::uniform_list(id, self.rows.len(), move |range, _, _| {
                    let mut layouts = Vec::with_capacity(range.len());
                    let items = range
                        .map(|ix| doc.row(ix, p, &hit, &selected, &mut layouts))
                        .collect::<Vec<_>>();
                    if let Some(rows) = &visible {
                        rows.update(layouts)
                    }
                    items
                })
                .size_full()
                .track_scroll(handle)
                .with_horizontal_sizing_behavior(
                    gpui_kit::ListHorizontalSizingBehavior::Unconstrained,
                ),
            )
            .vertical_scrollbar(handle)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn colored_tokens_and_long_lines_preserve_offsets() {
        let s = format!(
            "{{\"a\":\"{}\\\"中文\",\"b\":-3.2e-5,\"c\":true,\"d\":null}}\n[]",
            "😄".repeat(600)
        );
        let d = Document::new(Arc::new(s.clone()), true);
        assert_eq!(token(s.as_bytes(), 1).1, Kind::Key);
        assert!(d
            .rows
            .iter()
            .skip(1)
            .take(20)
            .all(|r| r.continuation == Kind::String));
        assert!(d.rows.iter().all(|r| s.is_char_boundary(r.start as usize)));
        assert_eq!(d.rows.last().unwrap().number, 2);
        assert_eq!(d.chars, s.chars().count());
        for (part, kind) in [
            ("-3.2e-5", Kind::Number),
            ("true", Kind::Bool),
            ("null", Kind::Null),
        ] {
            let pos = s.find(part).unwrap();
            assert_eq!(token(s.as_bytes(), pos), (pos + part.len(), kind));
        }
    }
}
