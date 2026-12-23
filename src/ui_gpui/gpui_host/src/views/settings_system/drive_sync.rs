//! Google Drive desktop folder sync. Drafts live only on the general page.
//! Never route passphrases through generic configuration or cached RPC results.
use super::*;
use gpui_kit::component::input::InputState;
use gpui_kit::AppContext;

const DRAFT: &str = "_drive_sync_draft";
const FOLDER: &str = "drive-folder";
const PASS: &str = "drive-pass";
const SAVING: &str = "_drive_sync_saving";

const FLAGS: [(&str, bool); 11] = [
    ("enabled", false),
    ("syncText", true),
    ("syncImages", true),
    ("syncPinned", true),
    ("syncDeletes", false),
    ("autoCopy", false),
    ("showDevice", true),
    ("encrypted", true),
    ("syncJson", false),
    ("syncCodec", false),
    ("syncCurl", false),
];

fn label(key: &str) -> String {
    i18n::t_str(&format!("driveSync.{key}"))
}

fn settings(value: &Value) -> Option<Value> {
    let src = value.get("settings").unwrap_or(value);
    if value["ok"] == false || !src["enabled"].is_boolean() {
        return None;
    }
    let mut draft = json!({});
    for (key, default) in FLAGS {
        draft[key] = json!(src[key].as_bool().unwrap_or(default));
    }
    draft["intervalSeconds"] = json!(src["intervalSeconds"].as_u64().unwrap_or(5));
    for key in ["folder", "deviceName", "hasPassphrase", "status"] {
        draft[key] = src[key].clone();
    }
    Some(draft)
}

fn payload(draft: &Value, folder: &str, passphrase: &str) -> Value {
    let mut body = json!({
        "folder": folder.trim(),
        "intervalSeconds": draft["intervalSeconds"],
    });
    for (key, default) in FLAGS {
        body[key] = json!(draft[key].as_bool().unwrap_or(default));
    }
    if draft["encrypted"] == true && !passphrase.is_empty() {
        body["passphrase"] = json!(passphrase);
    }
    body
}

impl SettingsAppView {
    pub(in crate::views::settings_view) fn handle_drive_sync(
        &mut self,
        tag: &str,
        result: Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if tag == "_drive_pick" {
            if let (Some(folder), Some(input)) = (
                result.as_str().filter(|s| !s.is_empty()),
                self.text_inputs.get(FOLDER),
            ) {
                input.update(cx, |s, cx| s.set_value(folder.to_string(), window, cx));
            }
            return;
        }
        let saved = tag == "_drive_saved";
        if saved {
            self.ui_flags.remove(SAVING);
        }
        if self.active_page != "general" {
            return;
        }
        let Some(form) = settings(&result) else {
            self.toast_text = Some((label("failed"), true));
            self.ui_flags.remove("_drive_loading");
            return;
        };
        self.ui_flags.remove("_drive_loading");
        if saved {
            self.toast_text = Some((label("saved"), false));
        }
        if tag == "_drive_status" {
            if let Some(draft) = self.domains.get_mut(DRAFT) {
                draft["status"] = form["status"].clone();
            }
        } else {
            self.domains.insert(DRAFT.to_string(), form);
            self.text_inputs.remove(FOLDER);
            self.text_inputs.remove(PASS);
        }
    }

    fn save_drive_sync(&mut self, cx: &mut Context<Self>) {
        if !is_ipc_connected() || self.ui_flags.contains_key(SAVING) {
            return;
        }
        let Some(draft) = self.domains.get(DRAFT) else {
            return;
        };
        let folder = self
            .text_inputs
            .get(FOLDER)
            .map(|i| i.read(cx).value().to_string())
            .unwrap_or_else(|| draft["folder"].as_str().unwrap_or_default().to_string());
        let pass = self
            .text_inputs
            .remove(PASS)
            .map(|i| i.read(cx).value().to_string())
            .unwrap_or_default();
        let body = payload(draft, &folder, &pass);
        self.ui_flags.insert(SAVING.to_string(), true);
        self.fetch_rpc_into("_drive_saved", "clipboard.setDriveSync", body, cx);
        cx.notify();
    }

    pub(super) fn render_drive_sync_card(
        &mut self,
        pal: GpuiPalette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let mut card = elevated_card(pal).p(px(16.0)).gap(px(12.0));
        let title = h_dir()
            .items_center()
            .gap(px(8.0))
            .child(lucide_svg("cloud", 16.0).text_color(pal.text_secondary))
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(label("title")),
            );
        let Some(draft) = self.domains.get(DRAFT).cloned() else {
            if is_ipc_connected() && !self.ui_flags.contains_key("_drive_requested") {
                self.ui_flags.insert("_drive_requested".into(), true);
                self.ui_flags.insert("_drive_loading".into(), true);
                self.fetch_rpc_into("_drive_init", "clipboard.getDriveSync", json!({}), cx);
            }
            return card.child(title).child(
                std_button(
                    "drive-load",
                    if self.ui_flags.contains_key("_drive_loading") {
                        i18n::t_str("common.loading")
                    } else {
                        i18n::t_str("common.refresh")
                    },
                    BTN_H_COMPACT,
                )
                .disabled(!is_ipc_connected() || self.ui_flags.contains_key("_drive_loading"))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.ui_flags.remove("_drive_requested");
                    cx.notify();
                })),
            );
        };
        let enabled = draft["enabled"] == true;
        let encrypted = draft["encrypted"] == true;
        let saving = self.ui_flags.contains_key(SAVING);
        let (state, color) = match draft["status"].as_str().unwrap_or_default() {
            "ok" => ("ok", pal.success),
            "off" => ("off", pal.text_muted),
            "folder" => ("folder", pal.warning),
            "locked" => ("locked", pal.warning),
            "waiting" => ("waiting", pal.text_muted),
            _ => ("error", pal.danger),
        };
        if saving {
            return card.child(title).child(i18n::t("common.loading"));
        }
        card = card
            .child(
                h_dir()
                    .w_full()
                    .items_center()
                    .flex_wrap()
                    .justify_between()
                    .gap(px(8.0))
                    .child(title)
                    .child(
                        h_dir()
                            .items_center()
                            .gap(px(8.0))
                            .child(status_pill(color, label(state), pal))
                            .child(Switch::new("drive-enable").checked(enabled).on_change(
                                cx.listener(|this, checked: &bool, _, cx| {
                                    if let Some(draft) = this.domains.get_mut(DRAFT) {
                                        draft["enabled"] = json!(*checked);
                                        if !*checked {
                                            this.text_inputs.remove(PASS);
                                        }
                                    }
                                    cx.notify();
                                }),
                            )),
                    ),
            )
            .child(div().text_color(pal.text_muted).child(label("hint")));
        if enabled {
            card = card.child(
                div()
                    .text_color(pal.text_secondary)
                    .child(label("scopeNote")),
            );
            let folder = self
                .text_inputs
                .entry(FOLDER.into())
                .or_insert_with(|| {
                    cx.new(|cx| {
                        let mut state = InputState::new(window, cx)
                            .placeholder(i18n::t("backup.folderPathPlaceholder"));
                        state.set_value(
                            draft["folder"].as_str().unwrap_or_default().to_string(),
                            window,
                            cx,
                        );
                        state
                    })
                })
                .clone();
            let mut intervals = h_dir()
                .items_center()
                .flex_wrap()
                .gap(px(6.0))
                .child(label("interval"));
            for seconds in [5u64, 10, 30, 60] {
                intervals = intervals.child(
                    selectable_chip(
                        ("drive-interval", seconds as usize),
                        format!("{seconds} s"),
                        draft["intervalSeconds"] == seconds,
                        pal,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(draft) = this.domains.get_mut(DRAFT) {
                            draft["intervalSeconds"] = json!(seconds);
                        }
                        cx.notify();
                    })),
                );
            }
            card = card
                .child(
                    h_dir()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(t3k_input(&folder, BTN_H_STANDARD).cleanable(true)),
                        )
                        .child(
                            std_button("drive-browse", i18n::t("backup.browseBtn"), BTN_H_STANDARD)
                                .outline()
                                .icon(t3k_btn_icon("folder-open"))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.fetch_rpc_into(
                                        "_drive_pick",
                                        "backup.browseDirectory",
                                        json!({}),
                                        cx,
                                    );
                                })),
                        ),
                )
                .child(intervals);
            for (title, fields) in [
                (
                    i18n::t_str("nav.clipboard"),
                    &["syncText", "syncImages", "syncPinned", "autoCopy"][..],
                ),
                (
                    i18n::t_str("devToolboxSettings.title"),
                    &["syncJson", "syncCodec", "syncCurl"][..],
                ),
                (
                    label("options"),
                    &["syncDeletes", "showDevice", "encrypted"][..],
                ),
            ] {
                let mut group = h_dir().items_center().flex_wrap().gap(px(6.0)).child(title);
                for &key in fields {
                    let active = draft[key] == true;
                    group = group.child(selectable_chip(key, label(key), active, pal).on_click(
                        cx.listener(move |this, _, _, cx| {
                            if key == "encrypted" {
                                this.text_inputs.remove(PASS);
                            }
                            if let Some(draft) = this.domains.get_mut(DRAFT) {
                                draft[key] = json!(!active);
                            }
                            cx.notify();
                        }),
                    ));
                }
                card = card.child(group);
            }
            if encrypted {
                let input = self.text_inputs.entry(PASS.into()).or_insert_with(|| {
                    let hint = if draft["hasPassphrase"] == true {
                        "backup.secretSavedPlaceholder"
                    } else {
                        "backup.passphraseLabel"
                    };
                    cx.new(|cx| {
                        InputState::new(window, cx)
                            .placeholder(i18n::t(hint))
                            .masked(true)
                    })
                });
                card = card.child(t3k_input(input, BTN_H_STANDARD));
            } else {
                card = card.child(div().text_color(pal.warning).child(label("plain")));
            }
            if draft["syncCurl"] == true || draft["syncCodec"] == true {
                card = card.child(div().text_color(pal.warning).child(label("sensitive")));
            }
        }
        card.child(
            h_dir()
                .items_center()
                .gap(px(8.0))
                .flex_wrap()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_color(pal.text_muted)
                        .child(draft["deviceName"].as_str().unwrap_or_default().to_string()),
                )
                .child(
                    std_button("drive-refresh", i18n::t("common.refresh"), BTN_H_STANDARD)
                        .outline()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.fetch_rpc_into(
                                "_drive_status",
                                "clipboard.getDriveSync",
                                json!({}),
                                cx,
                            )
                        })),
                )
                .child(
                    std_button("drive-save", i18n::t("common.save"), BTN_H_STANDARD)
                        .primary()
                        .on_click(cx.listener(|this, _, _, cx| this.save_drive_sync(cx))),
                ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sync_draft_never_caches_or_resends_a_saved_passphrase() {
        let draft = settings(
            &json!({"enabled":true,"folder":"docs","passphrase":"sample","hasPassphrase":true}),
        )
        .unwrap();
        assert!(draft.get("passphrase").is_none());
        assert_eq!(draft["encrypted"], true);
        assert_eq!(draft["autoCopy"], false);
        assert_eq!(draft["syncCurl"], false);
        let body = payload(&draft, "  docs  ", "");
        assert_eq!(body["folder"], "docs");
        assert!(body.get("passphrase").is_none());
        assert!(body.get("hasPassphrase").is_none());
        assert_eq!(
            payload(&draft, "docs", "  sample  ")["passphrase"],
            "  sample  "
        );
        assert!(settings(&json!({"ok":false})).is_none());
    }
}
