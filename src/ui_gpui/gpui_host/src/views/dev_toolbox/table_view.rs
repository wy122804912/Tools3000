//! Data table: virtual rows, four-column paging, filtered export and column stats.
use super::*;
use crate::ui_primitives::{t3k_input, BTN_H_STANDARD};
use engine::table::{Format, Table};
use gpui_kit::{component::input::Textarea, uniform_list, Div};
use view::button;

const PAGE: usize = 4;
pub(super) struct TableState {
    pub(super) input: Entity<TextareaState>,
    query: Entity<InputState>,
    name: Entity<InputState>,
    result: Option<Arc<Table>>,
    note: String,
    first: usize,
    selected: usize,
    stats: String,
    task: Option<gpui_kit::Task<()>>,
    scroll: UniformListScrollHandle,
}

impl TableState {
    pub(super) fn refresh_placeholders(&self, w: &mut Window, cx: &mut Context<Toolbox>) {
        self.input.update(cx, |ed, cx| ed.set_placeholder(tr("粘贴 JSON 对象数组、CSV 或 Excel 表格，首行为列名"), w, cx));
        self.query.update(cx, |ed, cx| ed.set_placeholder(tr("筛选整行 · 导出仅含筛选结果"), w, cx));
        self.name.update(cx, |ed, cx| ed.set_placeholder(tr("MySQL 表名"), w, cx));
    }

    pub(super) fn new(w: &mut Window, cx: &mut Context<Toolbox>) -> Self {
        let input = cx.new(|cx| {
            TextareaState::new(w, cx)
                .placeholder(tr("粘贴 JSON 对象数组、CSV 或 Excel 表格，首行为列名"))
                .rows(4)
                .soft_wrap(false)
        });
        let query =
            cx.new(|cx| InputState::new(w, cx).placeholder(tr("筛选整行 · 导出仅含筛选结果")));
        let name = cx.new(|cx| {
            InputState::new(w, cx)
                .placeholder(tr("MySQL 表名"))
                .default_value("my_table")
        });
        cx.subscribe_in(&input, w, |this, _, e: &InputEvent, _, cx| {
            if matches!(e, InputEvent::Change) && this.options.tool == Tool::Table {
                this.refresh_table(cx);
            }
        })
        .detach();
        cx.subscribe_in(&query, w, |this, _, e: &InputEvent, _, cx| {
            if matches!(e, InputEvent::Change) && this.options.tool == Tool::Table {
                this.refresh_table(cx);
            }
        })
        .detach();
        Self {
            input,
            query,
            name,
            result: None,
            note: String::new(),
            first: 0,
            selected: 0,
            stats: String::new(),
            task: None,
            scroll: UniformListScrollHandle::default(),
        }
    }
}

impl Toolbox {
    pub(super) fn open_table(&mut self, body: &str, w: &mut Window, cx: &mut Context<Self>) {
        self.switch(Tool::Table, w, cx);
        self.table
            .query
            .update(cx, |ed, cx| ed.set_value("", w, cx));
        self.table
            .input
            .update(cx, |ed, cx| ed.set_value(body, w, cx));
        self.refresh_table(cx);
    }

    pub(super) fn refresh_table(&mut self, cx: &mut Context<Self>) {
        let raw = self.table.input.read(cx).value().to_string();
        let query = self.table.query.read(cx).value().to_string();
        self.table.task = None;
        self.table.result = None;
        self.table.note.clear();
        self.table.stats.clear();
        self.table.first = 0;
        self.table.selected = 0;
        cx.notify();
        if raw.trim().is_empty() {
            return;
        }
        self.table.note = tr("处理中…").to_string();
        self.table.task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(180))
                .await;
            let result = cx
                .background_executor()
                .spawn(async move {
                    Table::parse(&raw, &query).map(|data| {
                        let stats = data.stats(0);
                        (Arc::new(data), stats)
                    })
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok((data, stats)) => {
                        this.table.result = Some(data);
                        this.table.stats = stats;
                        this.table.note.clear();
                        this.table
                            .scroll
                            .scroll_to_item(0, gpui_kit::ScrollStrategy::Top);
                    }
                    Err(message) => this.table.note = errors::localize(&message),
                }
                cx.notify();
            });
        }));
    }

    fn export_table(&mut self, fmt: Format, save: bool, cx: &mut Context<Self>) {
        let Some(data) = self.table.result.clone() else {
            return;
        };
        let name = self.table.name.read(cx).value().to_string();
        let filename = if fmt == Format::Excel {
            "table.xlsx"
        } else {
            "table.csv"
        };
        let rx = save.then(|| cx.prompt_for_new_path(&self.root, Some(filename)));
        self.table.note = tr("处理中…").to_string();
        cx.notify();
        self.table.task = Some(cx.spawn(async move |this, cx| {
            let target = if let Some(rx) = rx {
                match rx.await {
                    Ok(Ok(Some(path))) => Some(path),
                    _ => {
                        let _ = this.update(cx, |this, cx| {
                            this.table.note.clear();
                            cx.notify();
                        });
                        return;
                    }
                }
            } else {
                None
            };
            let rendered = cx
                .background_executor()
                .spawn(async move {
                    if let (Format::Excel, Some(path)) = (fmt, &target) {
                        let bytes = data.workbook().map_err(|e| e.to_string())?;
                        fs::write(path, bytes).map_err(|e| e.to_string())?;
                        return Ok(None);
                    }
                    let text = data.render(fmt, &name)?;
                    if let Some(path) = target {
                        fs::write(path, format!("\u{feff}{text}")).map_err(|e| e.to_string())?;
                        Ok::<_, String>(None)
                    } else {
                        Ok(Some(text))
                    }
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.table.note = match rendered {
                    Ok(None) => tr("已保存").to_string(),
                    Ok(Some(text)) => {
                        cx.write_to_clipboard(ClipboardItem::new_string(text));
                        tr("已复制").to_string()
                    }
                    Err(err) => errors::localize(&err),
                };
                cx.notify();
            });
        }));
    }

    fn select_table_column(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some(data) = self.table.result.as_ref() {
            self.table.first = index / PAGE * PAGE;
            self.table.selected = index;
            self.table.stats = data.stats(index);
            self.table.note.clear();
            cx.notify();
        }
    }

    pub(super) fn render_table(&self, p: GpuiPalette, cx: &mut Context<Self>) -> Div {
        let mut page = v_flex().w_full().flex_1().min_h_0().gap(px(8.)).py(px(10.));
        page = page
            .child(
                h_flex()
                    .w_full()
                    .gap(px(6.))
                    .child(
                        div()
                            .flex_1()
                            .child(t3k_input(&self.table.query, BTN_H_STANDARD)),
                    )
                    .child(
                        div()
                            .w(px(160.))
                            .child(t3k_input(&self.table.name, BTN_H_STANDARD)),
                    )
                    .child(
                        button("table-reset", "trash-2", tr("清空"), p, false).on_click(
                            cx.listener(|this, _, w, cx| {
                                this.table
                                    .input
                                    .update(cx, |ed, cx| ed.set_value("", w, cx));
                                this.table
                                    .query
                                    .update(cx, |ed, cx| ed.set_value("", w, cx));
                                this.refresh_table(cx);
                            }),
                        ),
                    ),
            )
            .child(
                div()
                    .w_full()
                    .h(px(105.))
                    .flex_shrink_0()
                    .bg(p.surface_bg)
                    .rounded(px(7.))
                    .overflow_hidden()
                    .border_1()
                    .border_color(p.border_subtle)
                    .child(Textarea::new(&self.table.input)),
            );
        let Some(data) = self.table.result.clone() else {
            return page.child(div().text_color(p.text_muted).child(if self.table.note.is_empty(){tr("支持 JSON 数组、data / records / list 响应和带表头的 CSV、TSV。表格文本按字符串导入。").to_string()}else{self.table.note.clone()}));
        };
        let mut bar = h_flex().w_full().gap(px(5.)).flex_wrap().flex_shrink_0();
        for (id, label, fmt) in [
            ("table-json", "复制 JSON", Format::Json),
            ("table-csv", "复制 CSV", Format::Csv),
            ("table-tsv", "复制到 Excel", Format::Excel),
            ("table-sql", "复制 INSERT", Format::Sql),
            (
                "table-col",
                "复制选中列",
                Format::Column(self.table.selected),
            ),
        ] {
            bar = bar
                .child(button(id, "copy", tr(label), p, false).on_click(
                    cx.listener(move |this, _, _, cx| this.export_table(fmt, false, cx)),
                ));
        }
        bar = bar.child(
            button("table-save", "download", tr("导出 CSV"), p, false)
                .on_click(cx.listener(|this, _, _, cx| this.export_table(Format::Csv, true, cx))),
        );
        bar = bar.child(
            button("table-xlsx", "download", tr("导出 Excel"), p, false)
                .on_click(cx.listener(|this, _, _, cx| this.export_table(Format::Excel, true, cx))),
        );
        page = page.child(bar);
        let first = self.table.first;
        let end = (first + PAGE).min(data.headers.len());
        let mut nav = h_flex()
            .w_full()
            .gap(px(6.))
            .flex_shrink_0()
            .child(engine::table::labels(
                "{}  ·  {}/{} 行  ·  {}–{}/{} 列",
                &[
                    &data.source,
                    &data.rows.len(),
                    &data.total,
                    &(first + 1),
                    &end,
                    &data.headers.len(),
                ],
            ));
        if first > 0 {
            nav = nav.child(
                button("table-prev", "chevron-left", tr("上一组"), p, false).on_click(
                    cx.listener(move |this, _, _, cx| this.select_table_column(first - PAGE, cx)),
                ),
            );
        }
        if end < data.headers.len() {
            nav = nav.child(
                button("table-next", "chevron-right", tr("下一组"), p, false)
                    .on_click(cx.listener(move |this, _, _, cx| this.select_table_column(end, cx))),
            );
        }
        page = page.child(
            nav.child(
                div()
                    .flex_1()
                    .text_color(p.accent_text)
                    .child(self.table.note.clone()),
            ),
        );
        let selected = self.table.selected;
        let mut head = h_flex()
            .w_full()
            .flex_shrink_0()
            .bg(p.surface_bg)
            .child(div().w(px(55.)).px(px(6.)).child("#"));
        for i in first..end {
            head = head.child(
                div()
                    .id(("table-head", i))
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .cursor_pointer()
                    .px(px(6.))
                    .py(px(5.))
                    .text_color(if selected == i {
                        p.accent_text
                    } else {
                        p.text_muted
                    })
                    .child(preview(&data.headers[i]))
                    .on_click(cx.listener(move |this, _, _, cx| this.select_table_column(i, cx))),
            );
        }
        page = page.child(head);
        let list = uniform_list(
            "table-rows",
            data.rows.len(),
            cx.processor(move |_, range: std::ops::Range<usize>, _, _| {
                range
                    .map(|i| {
                        let row = &data.rows[i];
                        let mut line = h_flex()
                            .w_full()
                            .h(px(29.))
                            .border_b_1()
                            .border_color(p.border_subtle)
                            .child(
                                div()
                                    .w(px(55.))
                                    .px(px(6.))
                                    .text_color(p.text_muted)
                                    .child((i + 1).to_string()),
                            );
                        for j in first..end {
                            let text = row
                                .get(j)
                                .and_then(Option::as_ref)
                                .map(|cell| preview(&cell.text))
                                .unwrap_or_else(|| "—".into());
                            let mut item =
                                div().flex_1().min_w_0().truncate().px(px(6.)).child(text);
                            if j == selected {
                                item = item.text_color(p.accent_text);
                            }
                            line = line.child(item);
                        }
                        line
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .size_full()
        .track_scroll(&self.table.scroll);
        page.child(
            div()
                .w_full()
                .flex_1()
                .min_h_0()
                .overflow_hidden()
                .child(list),
        )
        .child(
            div().text_color(p.text_muted).child(
                crate::i18n::tr_zh_str("点击列名选择  ·  {}").replace("{}", &self.table.stats),
            ),
        )
        .child(div().text_color(p.text_muted).child(tr(
            "导出保留原始内容。请勿在电子表格中执行不可信公式，长编号建议按文本导入。",
        )))
    }
}

fn preview(value: &str) -> String {
    let mut text = value
        .chars()
        .take(140)
        .collect::<String>()
        .replace(['\r', '\n', '\t'], " ");
    if value.chars().nth(140).is_some() {
        text.push('…')
    }
    text
}
