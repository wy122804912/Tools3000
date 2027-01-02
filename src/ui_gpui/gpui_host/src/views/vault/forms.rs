use super::*;
use crate::typography::{TYPE_BODY, TYPE_CAPTION, TYPE_TITLE, fpx};
use gpui_kit::{Div, FontWeight};

fn field(label: &str, input: &Entity<InputState>, p: &GpuiPalette) -> Div {
    v_flex()
        .w_full()
        .gap(px(6.))
        .child(
            div()
                .text_color(p.text_secondary)
                .text_size(fpx(TYPE_CAPTION))
                .child(tr(label)),
        )
        .child(t3k_input(input, 36.))
}
fn heading(title: &str, desc: &str, icon: &str, p: &GpuiPalette) -> Div {
    h_flex()
        .w_full()
        .items_center()
        .gap(px(14.))
        .child(
            h_flex()
                .size(px(42.))
                .flex_shrink_0()
                .items_center()
                .justify_center()
                .rounded(px(12.))
                .bg(p.accent_soft)
                .child(lucide_svg(icon, 21.).text_color(p.accent_text)),
        )
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .gap(px(4.))
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_size(fpx(TYPE_TITLE))
                        .child(tr(title)),
                )
                .child(
                    div()
                        .text_size(fpx(TYPE_CAPTION))
                        .text_color(p.text_secondary)
                        .child(tr(desc)),
                ),
        )
}
impl Vault {
    fn button(
        &self,
        op: &'static str,
        title: &'static str,
        icon: &'static str,
        primary: bool,
        p: &GpuiPalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let danger = op == "disable"
            || op == "accept"
                && matches!(self.prompt, Some(("deleteConfirm" | "disableConfirm", _)));
        let (bg, fg, border, hover) = if danger && primary {
            (p.danger, p.on_accent, p.danger, p.danger.opacity(0.86))
        } else if primary {
            (p.accent, p.on_accent, p.accent, p.accent_hover)
        } else {
            (
                p.surface_bg,
                if danger { p.danger } else { p.text_primary },
                p.border_subtle,
                p.surface_hover,
            )
        };
        h_flex()
            .id(op)
            .items_center()
            .justify_center()
            .h(px(34.))
            .px(px(13.))
            .gap(px(6.))
            .flex_shrink_0()
            .cursor_pointer()
            .rounded(px(7.))
            .border_1()
            .border_color(border)
            .bg(bg)
            .text_color(fg)
            .text_size(fpx(TYPE_BODY))
            .hover(move |s| s.bg(hover))
            .when(!icon.is_empty(), |s| {
                s.child(lucide_svg(icon, 15.).text_color(fg))
            })
            .child(tr(title))
            .on_click(cx.listener(move |v, _, w, cx| v.action(op, vec![], w, cx)))
            .into_any_element()
    }
    pub(super) fn confirmation(&self, p: &GpuiPalette, cx: &mut Context<Self>) -> AnyElement {
        let mut card = v_flex()
            .w(px(450.))
            .max_h(px(400.))
            .rounded(px(16.))
            .border_1()
            .border_color(p.border_subtle)
            .bg(p.surface_bg)
            .p(px(24.))
            .gap(px(20.));
        if let Some((op, txt)) = &self.prompt {
            let (title, label, icon) = match *op {
                "deleteConfirm" => ("删除密码", "确认删除", "trash-2"),
                "disableConfirm" => ("停用自动备份", "停用", "archive"),
                "restoreConfirm" => ("恢复密码库", "合并恢复", "history"),
                "configureConfirm" => ("自动备份", "确认并备份", "shield-check"),
                _ => ("导入预览", "确认导入", "folder-input"),
            };
            card = card
                .child(heading(title, "", icon, p))
                .child(
                    div()
                        .id("prompt-body")
                        .min_h_0()
                        .overflow_y_scroll()
                        .text_color(p.text_secondary)
                        .child(tr(txt)),
                )
                .child(
                    h_flex()
                        .w_full()
                        .items_center()
                        .justify_end()
                        .gap(px(10.))
                        .child(self.button("cancel", "取消", "", false, p, cx))
                        .child(self.button("accept", label, "", true, p, cx)),
                );
        } else {
            card = card.child(heading(
                "正在处理…",
                "如 Windows 提示验证，请在系统窗口完成。",
                "shield-check",
                p,
            ))
        }
        v_flex()
            .flex_1()
            .min_h_0()
            .w_full()
            .items_center()
            .justify_center()
            .bg(p.paper_bg)
            .child(card)
            .into_any_element()
    }
    pub(super) fn form(&self, p: &GpuiPalette, cx: &mut Context<Self>) -> AnyElement {
        let mut card = v_flex()
            .w_full()
            .max_w(px(620.))
            .rounded(px(15.))
            .border_1()
            .border_color(p.border_subtle)
            .bg(p.surface_bg)
            .p(px(24.))
            .gap(px(17.))
            .flex_shrink_0();
        if self.page == Page::Edit {
            let (title, desc) = if self.transfer {
                (
                    "转为密码",
                    "仅保留纯文本。保存后删除原普通记录，系统历史、同步和备份里可能仍有副本。",
                )
            } else if self.editing.is_some() {
                ("编辑条目", "可修改描述、分类、账号与 2FA 密钥，已保存的密码保持不变。")
            } else {
                ("新建密码", "密码与 2FA 密钥在本机加密保存，列表只显示描述、账号和分类。")
            };
            let editing_has_totp = self
                .editing
                .and_then(|id| self.rows.iter().find(|r| r.id == id))
                .is_some_and(|r| r.has_totp);
            card = card
                .child(heading(title, desc, "shield-check", p))
                .child(field("描述", &self.name, p))
                .child(field("账号（可选，用于自动键入）", &self.username, p))
                .child(field("分类（可选）", &self.category, p));
            let categories: BTreeSet<_> = self
                .rows
                .iter()
                .filter(|r| !r.category.is_empty())
                .map(|r| r.category.clone())
                .collect();
            if !categories.is_empty() {
                let mut tags = h_flex().flex_wrap().gap(px(6.)).w_full();
                for (i, name) in categories.into_iter().enumerate() {
                    let hover = p.accent_soft;
                    tags = tags.child(
                        div()
                            .id(("category-tag", i))
                            .rounded(px(6.))
                            .bg(p.surface_elevated)
                            .max_w(px(240.))
                            .text_ellipsis()
                            .px(px(9.))
                            .py(px(4.))
                            .text_size(fpx(TYPE_CAPTION))
                            .text_color(p.text_secondary)
                            .hover(move |s| s.bg(hover))
                            .cursor_pointer()
                            .child(name.clone())
                            .on_click(cx.listener(move |v, _, w, cx| {
                                v.category
                                    .update(cx, |s, cx| s.set_value(name.clone(), w, cx))
                            })),
                    );
                }
                card = card.child(
                    div()
                        .id("category-tags")
                        .max_h(px(76.))
                        .overflow_y_scroll()
                        .child(tags),
                );
            }
            if !self.transfer && self.editing.is_none() {
                card = card.child(field("密码", &self.password, p));
            }
            if !self.transfer {
                let totp_label = if editing_has_totp {
                    "更新 2FA 密钥 / otpauth://（留空保持不变）"
                } else {
                    "2FA 密钥 / otpauth://（可选）"
                };
                card = card.child(field(totp_label, &self.totp, p));
                if editing_has_totp {
                    let clearing = self.clear_totp;
                    card = card.child(
                        h_flex()
                            .id("vault-clear-totp")
                            .items_center()
                            .gap(px(6.))
                            .cursor_pointer()
                            .text_size(fpx(TYPE_CAPTION))
                            .text_color(if clearing { p.danger } else { p.text_secondary })
                            .child(
                                lucide_svg(
                                    if clearing { "square-check" } else { "square" },
                                    14.,
                                )
                                .text_color(if clearing { p.danger } else { p.text_muted }),
                            )
                            .child(tr("保存时清除已绑定的 2FA 验证码"))
                            .on_click(cx.listener(|v, _, _, cx| {
                                v.clear_totp = !v.clear_totp;
                                cx.notify();
                            })),
                    );
                }
            }
            card = card.child(
                h_flex()
                    .w_full()
                    .items_center()
                    .justify_end()
                    .gap(px(10.))
                    .pt(px(4.))
                    .child(self.button("cancel", "取消", "", false, p, cx))
                    .child(self.button("save", "保存", "check", true, p, cx)),
            );
        } else {
            card = card
                .child(heading(
                    "备份与恢复",
                    if self.backup_enabled {
                        "已开启自动备份，每次修改后保存，保留最近 30 份。"
                    } else {
                        "自动备份未开启。开启后每次修改会保存加密备份，保留最近 30 份。"
                    },
                    "shield-check",
                    p,
                ))
                .child(
                    h_flex()
                        .w_full()
                        .items_end()
                        .gap(px(8.))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(field("备份目录", &self.folder, p)),
                        )
                        .child(self.button("pickFolder", "选择目录", "folder-open", false, p, cx)),
                )
                .child(field(
                    "主密码（至少 12 个字符，恢复时填写原主密码）",
                    &self.master,
                    p,
                ))
                .child(field("确认主密码（仅设置备份时填写）", &self.confirm, p))
                .child(
                    div()
                        .text_size(fpx(TYPE_CAPTION))
                        .text_color(p.text_secondary)
                        .child(tr(
                            "请妥善保存主密码，遗忘后无法找回。恢复时合并去重，不覆盖现有条目。",
                        )),
                )
                .child(
                    h_flex()
                        .items_center()
                        .w_full()
                        .gap(px(8.))
                        .child(self.button("restore", "从文件恢复", "history", false, p, cx))
                        .when(self.backup_enabled, |el| {
                            el.child(self.button("backup", "立即备份", "archive", false, p, cx))
                                .child(self.button("disable", "停用自动备份", "", false, p, cx))
                        }),
                )
                .child(
                    h_flex()
                        .items_center()
                        .w_full()
                        .justify_end()
                        .border_t_1()
                        .border_color(p.divider)
                        .pt(px(16.))
                        .gap(px(10.))
                        .child(self.button("cancel", "返回", "", false, p, cx))
                        .child(self.button("configure", "保存设置并备份", "check", true, p, cx)),
                );
        }
        div()
            .id("vault-form")
            .w_full()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .bg(p.paper_bg)
            .child(
                v_flex()
                    .w_full()
                    .items_center()
                    .p(px(26.))
                    .when(self.transfer, |el| el.pt(px(55.)))
                    .child(card),
            )
            .into_any_element()
    }
}
