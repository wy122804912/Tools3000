//! Password browser. The child receives only display metadata and stable row IDs.
use super::*;
use crate::{
    assets_icons::lucide_svg,
    typography::{TYPE_BODY, TYPE_CAPTION, TYPE_SUBHEAD, TYPE_TITLE, fpx},
    ui_primitives::t3k_input,
};
use gpui_kit::{
    ClickEvent, Div, FontWeight, MouseButton, MouseDownEvent, ScrollStrategy, Stateful,
    component::tooltip::Tooltip, prelude::FluentBuilder as _,
};
use std::collections::BTreeMap;

fn matches_filter(row: &Row, filter: &Filter) -> bool {
    match filter {
        Filter::Hidden => row.hidden,
        Filter::All => !row.hidden,
        Filter::Pinned => !row.hidden && row.pinned,
        Filter::Uncategorized => !row.hidden && row.category.is_empty(),
        Filter::Category(name) => !row.hidden && &row.category == name,
    }
}

// Return positions for the virtual list. Actions always carry the original ID,
// never the item's transient position in a sorted/filtered view.
fn visible_rows(rows: &[Row], filter: &Filter, query: &str) -> Vec<usize> {
    let query = query.trim().to_lowercase();
    let mut pinned = Vec::new();
    let mut regular = Vec::new();
    for (pos, row) in rows.iter().enumerate() {
        if matches_filter(row, filter)
            && (query.is_empty()
                || row.name.to_lowercase().contains(&query)
                || row.username.to_lowercase().contains(&query)
                || row.category.to_lowercase().contains(&query))
        {
            if row.pinned {
                pinned.push(pos);
            } else {
                regular.push(pos);
            }
        }
    }
    pinned.extend(regular);
    pinned
}

fn button(
    id: impl Into<gpui_kit::ElementId>,
    icon: &str,
    label: &'static str,
    p: GpuiPalette,
) -> Stateful<Div> {
    let id = id.into();
    h_flex()
        .id(id)
        .h(px(32.))
        .px(px(9.))
        .gap(px(6.))
        .rounded(px(7.))
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .whitespace_nowrap()
        .text_size(fpx(TYPE_BODY))
        .text_color(p.text_secondary)
        .cursor_pointer()
        .hover(move |s| s.bg(p.surface_hover))
        .child(lucide_svg(icon, 15.).text_color(match icon {
            "plus" => p.on_accent,
            "square-check" | "copy" | "pin-off" => p.accent_text,
            "trash-2" if !label.is_empty() => p.danger,
            _ => p.text_secondary,
        }))
        .when(!label.is_empty(), |el| el.child(tr(label)))
}

impl Vault {
    pub(super) fn search_changed(&mut self, cx: &mut Context<Self>) {
        self.selected.clear();
        self.anchor = None;
        self.scroll.scroll_to_item(0, ScrollStrategy::Top);
        cx.notify();
    }

    fn visible(&self, cx: &Context<Self>) -> Vec<usize> {
        visible_rows(
            &self.rows,
            &self.filter,
            &self.search.read(cx).value().to_string(),
        )
    }

    pub(super) fn select_all(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.selected = self
            .visible(cx)
            .into_iter()
            .map(|i| self.rows[i].id)
            .collect();
        self.anchor = None;
        cx.notify();
    }

    fn select_row(
        &mut self,
        id: usize,
        toggle: bool,
        shift: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.busy {
            return;
        }
        window.focus(&self.focus, cx);
        if shift && let Some(anchor) = self.anchor {
            let visible = self.visible(cx);
            let pos = |target| visible.iter().position(|&i| self.rows[i].id == target);
            if let (Some(a), Some(b)) = (pos(anchor), pos(id)) {
                if !toggle {
                    self.selected.clear();
                }
                self.selected.extend(
                    visible[a.min(b)..=a.max(b)]
                        .iter()
                        .map(|&i| self.rows[i].id),
                );
                cx.notify();
                return;
            }
        }
        self.anchor = Some(id);
        if !toggle {
            self.selected.clear();
        }
        if !self.selected.insert(id) {
            self.selected.remove(&id);
        }
        cx.notify();
    }

    fn nav_item(
        &self,
        ix: usize,
        filter: Filter,
        icon: &'static str,
        title: SharedString,
        count: usize,
        p: GpuiPalette,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let active = self.filter == filter;
        let hint = title.clone();
        h_flex()
            .id(("vault-nav", ix))
            .w_full()
            .flex_shrink_0()
            .h(px(35.))
            .rounded(px(7.))
            .px(px(9.))
            .gap(px(9.))
            .items_center()
            .cursor_pointer()
            .text_size(fpx(TYPE_BODY))
            .text_color(if active {
                p.accent_text
            } else {
                p.text_secondary
            })
            .when(active, |el| {
                el.bg(p.accent_soft).font_weight(FontWeight::SEMIBOLD)
            })
            .when(!active, |el| el.hover(move |s| s.bg(p.surface_hover)))
            .child(lucide_svg(icon, 16.).text_color(if active {
                p.accent_text
            } else {
                p.text_secondary
            }))
            .child(div().flex_1().min_w_0().truncate().child(title))
            .child(
                div()
                    .text_size(fpx(TYPE_CAPTION))
                    .text_color(if active { p.accent_text } else { p.text_muted })
                    .child(count.to_string()),
            )
            .tooltip(move |win, cx| Tooltip::new(hint.clone()).build(win, cx))
            .on_click(cx.listener(move |this, _, window, cx| {
                if this.busy {
                    return;
                }
                window.focus(&this.focus, cx);
                this.filter = filter.clone();
                this.search_changed(cx);
            }))
    }

    fn sidebar(&self, p: GpuiPalette, cx: &mut Context<Self>) -> AnyElement {
        let mut categories = BTreeMap::<&str, usize>::new();
        let mut hidden = 0;
        let mut pinned = 0;
        for r in &self.rows {
            if r.hidden {
                hidden += 1;
                continue;
            }
            if r.pinned {
                pinned += 1;
            }
            *categories.entry(&r.category).or_default() += 1;
        }
        let unassigned = categories.remove("").unwrap_or_default();
        let mut list = v_flex()
            .id("vault-categories")
            .w_full()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .gap(px(3.))
            .child(self.nav_item(
                3,
                Filter::Uncategorized,
                "folder",
                tr("未分类"),
                unassigned,
                p,
                cx,
            ));
        for (n, (name, count)) in categories.into_iter().enumerate() {
            list = list.child(self.nav_item(
                4 + n,
                Filter::Category(name.to_owned()),
                "folder",
                name.to_owned().into(),
                count,
                p,
                cx,
            ));
        }
        v_flex()
            .w(px(188.))
            .h_full()
            .flex_shrink_0()
            .bg(p.sidebar_bg)
            .border_r_1()
            .border_color(p.divider)
            .px(px(12.))
            .py(px(14.))
            .gap(px(3.))
            .child(self.nav_item(
                0,
                Filter::All,
                "layers",
                tr("全部密码"),
                self.rows.len() - hidden,
                p,
                cx,
            ))
            .child(self.nav_item(1, Filter::Pinned, "pin", tr("已置顶"), pinned, p, cx))
            .child(self.nav_item(2, Filter::Hidden, "eye-off", tr("已隐藏"), hidden, p, cx))
            .child(
                div()
                    .mx(px(9.))
                    .mt(px(16.))
                    .mb(px(5.))
                    .text_color(p.text_muted)
                    .text_size(fpx(TYPE_CAPTION))
                    .child(tr("分类")),
            )
            .child(list)
            .child(div().w_full().h(px(1.)).my(px(7.)).bg(p.divider))
            .child(
                button("vault-import", "folder-input", "导入文件", p)
                    .justify_start()
                    .on_click(cx.listener(|this, _, w, cx| this.action("import", vec![], w, cx))),
            )
            .child(
                button("vault-backups", "archive", "备份与恢复", p)
                    .justify_start()
                    .on_click(cx.listener(|this, _, w, cx| this.action("archive", vec![], w, cx))),
            )
            .into_any_element()
    }

    fn browse_row(&self, row: &Row, p: GpuiPalette, cx: &mut Context<Self>) -> AnyElement {
        let id = row.id;
        let selected = self.selected.contains(&id);
        let name = row.name.clone();
        let category: SharedString = if row.category.is_empty() {
            tr("未分类")
        } else {
            row.category.clone().into()
        };
        let sub_text: SharedString = if row.username.is_empty() {
            category.clone()
        } else {
            format!("{}  ·  {}", category, row.username).into()
        };
        let hint = if row.username.is_empty() {
            format!("{}  ·  {}", name, category)
        } else {
            format!("{}  ·  {}  ·  {}", name, row.username, category)
        };
        let mut label = h_flex().min_w_0().w_full().gap(px(6.)).items_center();
        if row.pinned {
            label = label.child(
                lucide_svg("pin", 13.)
                    .text_color(p.accent_text)
                    .flex_shrink_0(),
            );
        }
        label = label.child(
            div()
                .min_w_0()
                .truncate()
                .text_color(p.text_primary)
                .font_weight(FontWeight::MEDIUM)
                .text_size(fpx(TYPE_SUBHEAD))
                .child(name),
        );
        let body = v_flex()
            .id(("vault-label", id))
            .flex_1()
            .min_w_0()
            .h_full()
            .justify_center()
            .gap(px(3.))
            .cursor_pointer()
            .child(label)
            .child(
                div()
                    .truncate()
                    .text_size(fpx(TYPE_CAPTION))
                    .text_color(p.text_muted)
                    .child(sub_text),
            )
            .tooltip(move |w, cx| Tooltip::new(hint.clone()).build(w, cx))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, ev: &MouseDownEvent, w, cx| {
                    if this.busy {
                        return;
                    }
                    let mods = ev.modifiers;
                    if ev.click_count == 2
                        && this.anchor == Some(id)
                        && !mods.control
                        && !mods.shift
                    {
                        this.action("copy", vec![id], w, cx);
                    } else {
                        this.select_row(id, mods.control, mods.shift, w, cx);
                    }
                }),
            );
        let mut card = h_flex()
            .id(("vault-row", id))
            .size_full()
            .items_center()
            .gap(px(5.))
            .px(px(9.))
            .rounded(px(9.))
            .border_1()
            .border_color(if selected {
                p.accent_border
            } else {
                p.border_hairline
            })
            .bg(if selected {
                p.accent_soft
            } else {
                p.surface_bg
            })
            .when(!selected, |el| {
                el.hover(move |s| s.border_color(p.border_strong))
            })
            .child(
                button(
                    ("vault-check", id),
                    if selected { "square-check" } else { "square" },
                    "",
                    p,
                )
                .text_color(if selected {
                    p.accent_text
                } else {
                    p.text_muted
                })
                .on_click(cx.listener(move |this, ev: &ClickEvent, w, cx| {
                    this.select_row(id, true, ev.modifiers().shift, w, cx)
                })),
            )
            .child(body);
        if row.has_totp {
            let live = self.totp_codes.get(&id);
            let urgent = live.is_some_and(|c| c.remaining_secs <= 5);
            let chip_text: SharedString = match live {
                Some(c) if c.code.len() == 6 => {
                    format!("{} {} · {}s", &c.code[..3], &c.code[3..], c.remaining_secs).into()
                }
                Some(c) => format!("{} · {}s", c.code, c.remaining_secs).into(),
                None => "2FA".into(),
            };
            card = card.child(
                h_flex()
                    .id(("vault-totp", id))
                    .h(px(28.))
                    .px(px(8.))
                    .gap(px(5.))
                    .rounded(px(7.))
                    .flex_shrink_0()
                    .items_center()
                    .cursor_pointer()
                    .bg(if urgent {
                        p.danger.opacity(0.14)
                    } else {
                        p.accent_soft
                    })
                    .text_size(fpx(TYPE_CAPTION))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(if urgent { p.danger } else { p.accent_text })
                    .hover(move |s| s.opacity(0.88))
                    .child(
                        lucide_svg("shield-check", 13.)
                            .text_color(if urgent { p.danger } else { p.accent_text }),
                    )
                    .child(chip_text)
                    .tooltip(|w, cx| Tooltip::new(tr("点击复制 2FA 验证码（Shift+点击自动键入）")).build(w, cx))
                    .on_click(cx.listener(move |this, ev: &ClickEvent, w, cx| {
                        let op = if ev.modifiers().shift {
                            "typeTotp"
                        } else {
                            "copyTotp"
                        };
                        this.action(op, vec![id], w, cx);
                    })),
            );
        }
        for (op, icon, tip) in [
            if row.pinned {
                ("pin", "pin-off", "取消置顶")
            } else {
                ("pin", "pin", "置顶")
            },
            ("edit", "pencil", "编辑"),
            if row.hidden {
                ("hide", "eye", "取消隐藏")
            } else {
                ("hide", "eye-off", "隐藏")
            },
            ("delete", "trash-2", "删除"),
        ] {
            card = card.child(
                button((op, id), icon, "", p)
                    .when(op == "delete", |el| {
                        el.hover(move |s| s.text_color(p.danger))
                    })
                    .tooltip(move |w, cx| Tooltip::new(tr(tip)).build(w, cx))
                    .on_click(cx.listener(move |this, _, w, cx| this.action(op, vec![id], w, cx))),
            );
        }
        if !row.username.is_empty() {
            card = card.child(
                button(("vault-type-login", id), "user-check", "", p)
                    .tooltip(|w, cx| Tooltip::new(tr("安全键入账号 + Tab + 密码（不经剪贴板）")).build(w, cx))
                    .on_click(cx.listener(move |this, _, w, cx| {
                        this.action("typeLogin", vec![id], w, cx)
                    })),
            );
        }
        card = card.child(
            button(("vault-type-pw", id), "keyboard", "", p)
                .tooltip(|w, cx| Tooltip::new(tr("安全键入密码（不经剪贴板）")).build(w, cx))
                .on_click(cx.listener(move |this, _, w, cx| {
                    this.action("typePassword", vec![id], w, cx)
                })),
        );
        card = card.child(
            button(("vault-copy", id), "copy", "复制", p)
                .bg(if selected {
                    p.surface_bg
                } else {
                    p.accent_soft
                })
                .text_color(p.accent_text)
                .tooltip(|w, cx| Tooltip::new(tr("复制密码")).build(w, cx))
                .on_click(cx.listener(move |this, _, w, cx| this.action("copy", vec![id], w, cx))),
        );
        div()
            .w_full()
            .h(px(68.))
            .pb(px(6.))
            .child(card)
            .into_any_element()
    }

    pub(super) fn browse(
        &mut self,
        p: &GpuiPalette,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = *p;
        let rows = self.visible(cx);
        let count = rows.len();
        let title: SharedString = match &self.filter {
            Filter::All => tr("全部密码"),
            Filter::Pinned => tr("已置顶"),
            Filter::Hidden => tr("已隐藏"),
            Filter::Uncategorized => tr("未分类"),
            Filter::Category(c) => c.clone().into(),
        };
        let header = h_flex()
            .w_full()
            .items_center()
            .gap(px(10.))
            .flex_shrink_0()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(p.text_primary)
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_size(fpx(TYPE_TITLE))
                    .child(title),
            )
            .child(
                div().w(px(245.)).child(
                    t3k_input(&self.search, 32.)
                        .prefix(lucide_svg("search", 15.).text_color(p.text_muted))
                        .cleanable(true),
                ),
            )
            .child(
                button("vault-add", "plus", "新建密码", p)
                    .bg(p.accent)
                    .text_color(p.on_accent)
                    .hover(move |s| s.bg(p.accent_hover))
                    .on_click(cx.listener(|this, _, w, cx| this.action("add", vec![], w, cx))),
            );
        let chosen: Vec<_> = rows
            .iter()
            .map(|&pos| self.rows[pos].id)
            .filter(|id| self.selected.contains(id))
            .collect();
        let all = count > 0 && chosen.len() == count;
        let mut tools = h_flex()
            .w_full()
            .flex_shrink_0()
            .h(px(44.))
            .items_center()
            .gap(px(6.))
            .text_size(fpx(TYPE_CAPTION))
            .text_color(p.text_muted);
        if count > 0 {
            tools = tools.child(
                button(
                    "vault-toggle-all",
                    if all { "square-check" } else { "square" },
                    if all { "取消全选" } else { "全选" },
                    p,
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    if this.busy {
                        return;
                    }
                    window.focus(&this.focus, cx);
                    if all {
                        this.selected.clear();
                        this.anchor = None;
                        cx.notify();
                    } else {
                        this.select_all(cx);
                    }
                })),
            );
            if !chosen.is_empty() {
                tools = tools
                    .child(div().flex_1().text_color(p.accent_text).child(format!(
                        "{} {} / {}",
                        tr("已选择"),
                        chosen.len(),
                        count
                    )))
                    .child(
                        button("vault-clear", "x", "取消选择", p).on_click(cx.listener(
                            |this, _, _, cx| {
                                this.selected.clear();
                                this.anchor = None;
                                cx.notify();
                            },
                        )),
                    )
                    .child(
                        button("vault-delete-selection", "trash-2", "删除所选", p)
                            .text_color(p.danger)
                            .on_click(cx.listener(move |this, _, w, cx| {
                                this.action("delete", chosen.clone(), w, cx)
                            })),
                    );
            } else {
                tools = tools.child(
                    div()
                        .flex_1()
                        .truncate()
                        .child(tr("双击复制密码，Ctrl+Enter 安全键入，Ctrl/Shift 多选")),
                );
            }
        }
        let body = if count == 0 {
            let searching = !self.search.read(cx).value().trim().is_empty();
            v_flex()
                .size_full()
                .items_center()
                .justify_center()
                .gap(px(12.))
                .child(
                    h_flex()
                        .size(px(52.))
                        .rounded(px(16.))
                        .items_center()
                        .justify_center()
                        .bg(p.accent_soft)
                        .child(
                            lucide_svg(if searching { "search" } else { "shield-check" }, 24.)
                                .text_color(p.accent_text),
                        ),
                )
                .child(
                    div()
                        .text_color(p.text_primary)
                        .text_size(fpx(TYPE_TITLE))
                        .child(tr(if searching {
                            "没有匹配的密码"
                        } else if self.busy {
                            "正在加载…"
                        } else {
                            "暂无密码"
                        })),
                )
                .child(
                    div()
                        .text_size(fpx(TYPE_BODY))
                        .text_color(p.text_muted)
                        .child(tr(if searching {
                            "请调整关键词或切换分类"
                        } else if self.rows.is_empty() {
                            "新建密码或从文件导入"
                        } else {
                            "当前分类中没有条目"
                        })),
                )
                .into_any_element()
        } else {
            gpui_kit::uniform_list(
                "vault-entries",
                count,
                cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                    range
                        .filter_map(|i| {
                            this.rows
                                .get(*rows.get(i)?)
                                .map(|row| this.browse_row(row, p, cx))
                        })
                        .collect::<Vec<_>>()
                }),
            )
            .size_full()
            .track_scroll(&self.scroll)
            .into_any_element()
        };
        h_flex()
            .w_full()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .child(self.sidebar(p, cx))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .px(px(20.))
                    .pt(px(16.))
                    .pb(px(10.))
                    .bg(p.paper_bg)
                    .child(header)
                    .child(tools)
                    .child(div().flex_1().min_h_0().w_full().child(body)),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vault_browser_keeps_pinned_order_and_excludes_hidden_from_every_normal_filter() {
        let entry = |id, name: &str, category: &str, pinned, hidden| Row {
            id,
            name: name.to_owned(),
            category: category.to_owned(),
            username: String::new(),
            has_totp: false,
            pinned,
            hidden,
        };
        let rows = [
            entry(91, "Alpha", "工作", false, false),
            entry(20, "隐私", "工作", false, true),
            entry(21, "Beta", "", true, false),
            entry(31, "Gamma", "工作", true, false),
            entry(77, "Delta", "", false, false),
        ];
        let ids = |f, q: &str| {
            visible_rows(&rows, &f, q)
                .into_iter()
                .map(|pos| rows[pos].id)
                .collect::<Vec<_>>()
        };
        assert_eq!(ids(Filter::All, ""), [21, 31, 91, 77]);
        assert_eq!(ids(Filter::Pinned, ""), [21, 31]);
        assert_eq!(ids(Filter::All, "工作"), [31, 91]);
        assert_eq!(ids(Filter::Category("工作".to_owned()), "  ALP  "), [91]);
        assert_eq!(ids(Filter::Uncategorized, ""), [21, 77]);
        assert!(ids(Filter::All, "隐私").is_empty());
        assert_eq!(ids(Filter::Hidden, "工作"), [20]);
    }
}
